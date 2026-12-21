//! Defined names that list several areas (`Sheet1!$A:$A,Sheet1!$1:$2`, as
//! print titles are). IronCalc parses every name when it reads and when it
//! writes a file, and stops at the first comma: what follows would be lost.
//! So these keep the text they have.

use ironcalc::base::types::Workbook;

use super::xml::{Tok, Tokens, attr_value, attrs, escape_into, unescape_into};

/// Whether `formula` is a list: it has a comma that isn't in a quoted name
/// or text, between a function's arguments, or in an array or a table
/// reference.
fn is_list(formula: &str) -> bool {
    let mut quote: Option<char> = None;
    // For every open bracket, whether commas in it part a list.
    let mut open: Vec<bool> = Vec::new();
    let mut before = None;
    for c in formula.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '(' => open.push(
                    !before.is_some_and(|b: char| b.is_alphanumeric() || matches!(b, '_' | '.')),
                ),
                '{' | '[' => open.push(false),
                ')' | '}' | ']' => {
                    open.pop();
                }
                ',' if open.iter().all(|lists| *lists) => return true,
                _ => {}
            },
        }
        before = Some(c);
    }
    false
}

/// A `<definedName>` of a workbook part.
struct Named {
    name: String,
    formula: String,
    /// Where its text is in the part.
    from: usize,
    to: usize,
}

/// The names a workbook part defines, in its order.
fn defined(xml: &[u8]) -> Result<Vec<Named>, String> {
    let mut out: Vec<Named> = Vec::new();
    let mut tokens = Tokens::new(xml);
    let mut inside = false;
    loop {
        let at = tokens.pos();
        let Some(token) = tokens.next()? else {
            return Ok(out);
        };
        match token {
            Tok::Start(b"definedName", a) | Tok::Empty(b"definedName", a) => {
                let name = attrs(a).find(|(key, _)| *key == b"name");
                let name = name.map(|(_, v)| attr_value(v)).transpose()?;
                inside = matches!(token, Tok::Start(..));
                out.push(Named {
                    name: name.unwrap_or_default().into_owned(),
                    formula: String::new(),
                    from: tokens.pos(),
                    to: tokens.pos(),
                });
            }
            Tok::End(b"definedName") => {
                if let Some(n) = out.last_mut() {
                    n.to = at;
                }
                inside = false;
            }
            Tok::Text(raw) if inside => {
                if let Some(n) = out.last_mut() {
                    unescape_into(raw, &mut n.formula)?;
                }
            }
            Tok::CData(raw) if inside => {
                if let Some(n) = out.last_mut() {
                    n.formula.push_str(&String::from_utf8_lossy(raw));
                }
            }
            _ => {}
        }
    }
}

/// Gives `workbook` the lists of its file's workbook part `xml` whole.
pub(crate) fn restore_lists(workbook: &mut Workbook, xml: &[u8]) -> Result<(), String> {
    let names = defined(xml)?;
    // IronCalc reads them in the file's order.
    if names.len() != workbook.defined_names.len() {
        return Err("the defined names couldn't be matched to the file's".to_owned());
    }
    for (ours, file) in workbook.defined_names.iter_mut().zip(names) {
        if ours.name == file.name && is_list(&file.formula) {
            ours.formula = file.formula;
        }
    }
    Ok(())
}

/// The lists among a workbook's names, by their place.
pub(crate) fn lists(workbook: &Workbook) -> Vec<(usize, String)> {
    let names = workbook.defined_names.iter().enumerate();
    names
        .filter(|(_, n)| is_list(&n.formula))
        .map(|(i, n)| (i, n.formula.trim_start_matches('=').to_owned()))
        .collect()
}

/// Writes `lists` whole into the workbook part IronCalc wrote.
pub(crate) fn put_lists(xml: &mut Vec<u8>, lists: &[(usize, String)]) -> Result<(), String> {
    if lists.is_empty() {
        return Ok(());
    }
    let names = defined(xml)?;
    // From the last on, so the places before stay.
    for (index, formula) in lists.iter().rev() {
        let n = names
            .get(*index)
            .ok_or("the engine left out a defined name")?;
        let mut text = Vec::with_capacity(formula.len());
        escape_into(formula, &mut text);
        xml.splice(n.from..n.to, text);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_told_from_other_formulas() {
        for list in [
            "S!$A:$A,S!$1:$2",
            "'a,b'!$A$1,'it''s'!$B$2",
            "(S!$A$1,S!$B$2)",
        ] {
            assert!(is_list(list), "{list}");
        }
        for other in [
            "S!$A$1:$B$2",
            "'a,b'!$A$1",
            "OFFSET(S!$A$1,0,0,(1+2),1)",
            "LET(x,1,x)",
            "{1,2;3,4}",
            "T[[#Headers],[a]]",
            "\"a,b\"",
        ] {
            assert!(!is_list(other), "{other}");
        }
    }

    #[test]
    fn lists_go_back_where_they_were() {
        let xml = b"<workbook><definedNames><definedName name=\"a\">S!$A$1</definedName>\
            <definedName name=\"b\" localSheetId=\"0\">'R&amp;D'!$A:$A</definedName>\
            <definedName name=\"c\"/></definedNames></workbook>";
        let names = defined(xml).unwrap_or_else(|e| panic!("{e}"));
        let seen: Vec<(&str, &str)> = names
            .iter()
            .map(|n| (n.name.as_str(), n.formula.as_str()))
            .collect();
        assert_eq!(seen, [("a", "S!$A$1"), ("b", "'R&D'!$A:$A"), ("c", "")]);
        let mut out = xml.to_vec();
        let whole = "'R&D'!$A:$A,'R&D'!$1:$2".to_owned();
        assert_eq!(put_lists(&mut out, &[(1, whole.clone())]), Ok(()));
        let names = defined(&out).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(names[1].formula, whole);
        assert_eq!(names[0].formula, "S!$A$1");
        assert!(put_lists(&mut out, &[(9, whole)]).is_err());
    }
}
