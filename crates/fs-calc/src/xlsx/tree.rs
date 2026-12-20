//! Small pieces of a sheet's XML as a tree: the rules this crate owns
//! (AutoFilter, conditional formats, data validation) are read into it, and
//! what a typed view doesn't understand is written back from it.

use super::xml::{Tok, Tokens, attr_value, attrs, local, unescape_into};

/// Excel's revision ids (`xr:uid`): they mean nothing once a rule changed.
const REVISION_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/201";

/// An element with its attributes, child elements and text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Elem {
    /// As written (`x14:cfRule`), without the main namespace's prefix.
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Elem>,
    pub text: String,
}

/// What a worksheet's root tag declares.
#[derive(Debug, Clone, Default)]
pub struct Root {
    /// The main namespace's prefix with its colon (empty for most files).
    pub prefix: String,
    /// (prefix, URI).
    pub namespaces: Vec<(String, String)>,
}

impl Elem {
    pub fn new(name: &str) -> Elem {
        Elem {
            name: name.to_owned(),
            ..Elem::default()
        }
    }

    /// With attribute `key` set to `value`.
    pub fn with(mut self, key: &str, value: impl Into<String>) -> Elem {
        self.set(key, value);
        self
    }

    /// An element holding only text.
    pub fn of_text(name: &str, text: impl Into<String>) -> Elem {
        Elem {
            text: text.into(),
            ..Elem::new(name)
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.attrs.push((key.to_owned(), value)),
        }
    }

    /// The number in attribute `key`.
    pub fn num<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.attr(key)?.trim().parse().ok()
    }

    /// The yes or no in attribute `key`.
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.attr(key).map(|v| matches!(v, "1" | "true" | "on"))
    }

    /// The name without its prefix.
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    pub fn child(&self, name: &str) -> Option<&Elem> {
        self.children.iter().find(|c| c.local() == name)
    }

    pub fn write(&self, out: &mut String) {
        let esc = crate::style::escape_xml;
        out.push('<');
        out.push_str(&self.name);
        for (key, value) in &self.attrs {
            out.push(' ');
            out.push_str(key);
            out.push_str("=\"");
            esc(value, out);
            out.push('"');
        }
        if self.children.is_empty() && self.text.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        esc(&self.text, out);
        for c in &self.children {
            c.write(out);
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }

    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    /// Every element of the tree, changed by `f`.
    pub fn walk(&mut self, f: &mut impl FnMut(&mut Elem)) {
        f(self);
        for c in &mut self.children {
            c.walk(f);
        }
    }

    fn prefixes(&self, used: &mut Vec<String>, declared: &mut Vec<String>) {
        let mut note = |name: &str| {
            if let Some((p, _)) = name.split_once(':')
                && p != "xml"
                && p != "xmlns"
                && !used.iter().any(|u| u == p)
            {
                used.push(p.to_owned());
            }
        };
        note(&self.name);
        for (k, _) in &self.attrs {
            match k.strip_prefix("xmlns:") {
                Some(p) => declared.push(p.to_owned()),
                None => note(k),
            }
        }
        for c in &self.children {
            c.prefixes(used, declared);
        }
    }

    /// Declares on this element the prefixes it uses from `root`, so it
    /// stands on its own; revision ids go.
    fn stand_alone(&mut self, root: &Root) {
        let revision: Vec<String> = root
            .namespaces
            .iter()
            .filter(|(_, uri)| uri.starts_with(REVISION_NS) && uri.contains("revision"))
            .map(|(p, _)| format!("{p}:"))
            .collect();
        self.walk(&mut |e| {
            e.attrs
                .retain(|(k, _)| !revision.iter().any(|p| k.starts_with(p.as_str())));
        });
        let (mut used, mut declared) = (Vec::new(), Vec::new());
        self.prefixes(&mut used, &mut declared);
        for p in used {
            if !declared.contains(&p)
                && let Some((_, uri)) = root.namespaces.iter().find(|(q, _)| *q == p)
            {
                self.attrs.push((format!("xmlns:{p}"), uri.clone()));
            }
        }
    }
}

/// The name as written in the tag that starts at `at`.
fn raw_name(text: &[u8], at: usize) -> Result<String, String> {
    let rest = &text[at + 1..];
    let end = rest
        .iter()
        .position(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>'))
        .unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end])
        .map(str::to_owned)
        .map_err(|_| "a tag isn't UTF-8".to_owned())
}

fn attributes(raw: &[u8]) -> Result<Vec<(String, String)>, String> {
    attrs(raw)
        .map(|(k, v)| {
            Ok((
                String::from_utf8_lossy(k).into_owned(),
                attr_value(v)?.into_owned(),
            ))
        })
        .collect()
}

/// What the `<worksheet>` tag in `head` declares.
pub fn root_of(head: &[u8]) -> Result<Root, String> {
    let mut tokens = Tokens::new(head);
    loop {
        let before = tokens.pos();
        let Some(tok) = tokens.next()? else {
            return Ok(Root::default());
        };
        if let Tok::Start(b"worksheet", raw) = tok {
            // Comments and declarations are skipped inside `next`.
            let at = memchr::memmem::rfind(&head[before..tokens.pos() - raw.len()], b"<")
                .map_or(before, |i| before + i);
            let name = raw_name(head, at)?;
            let mut root = Root {
                prefix: name
                    .rsplit_once(':')
                    .map(|(p, _)| format!("{p}:"))
                    .unwrap_or_default(),
                namespaces: Vec::new(),
            };
            for (k, v) in attributes(raw)? {
                if let Some(p) = k.strip_prefix("xmlns:") {
                    root.namespaces.push((p.to_owned(), v));
                }
            }
            return Ok(root);
        }
    }
}

/// The element whose tag starts at `start` of `text` (and where it ends).
fn element(text: &[u8], start: usize, prefix: &str) -> Result<(Elem, usize), String> {
    let mut tokens = Tokens::new(&text[start..]);
    let mut open: Vec<Elem> = Vec::new();
    loop {
        let before = tokens.pos();
        let Some(tok) = tokens.next()? else {
            return Err("an element isn't closed".to_owned());
        };
        let done = match tok {
            Tok::Start(_, raw) | Tok::Empty(_, raw) => {
                let tag = &text[start + before..start + tokens.pos()];
                // A comment in front is skipped by the tokenizer.
                let close = if matches!(tok, Tok::Empty(..)) { 2 } else { 1 };
                let upto = tag.len().saturating_sub(close + raw.len());
                let at = memchr::memrchr(b'<', &tag[..upto]).unwrap_or(0);
                let name = raw_name(tag, at)?;
                let e = Elem {
                    name: name
                        .strip_prefix(prefix)
                        .filter(|_| !prefix.is_empty())
                        .map_or_else(|| name.clone(), str::to_owned),
                    attrs: attributes(raw)?,
                    ..Elem::default()
                };
                if matches!(tok, Tok::Start(..)) {
                    open.push(e);
                    None
                } else {
                    Some(e)
                }
            }
            Tok::End(_) => open.pop(),
            Tok::Text(raw) => {
                if let Some(e) = open.last_mut() {
                    unescape_into(raw, &mut e.text)?;
                }
                None
            }
            Tok::CData(raw) => {
                if let Some(e) = open.last_mut() {
                    e.text.push_str(
                        std::str::from_utf8(raw).map_err(|_| "text isn't UTF-8".to_owned())?,
                    );
                }
                None
            }
        };
        if let Some(mut e) = done {
            // Line breaks between child elements aren't content.
            if !e.children.is_empty() && e.text.trim().is_empty() {
                e.text.clear();
            }
            match open.last_mut() {
                Some(parent) => parent.children.push(e),
                None => return Ok((e, start + tokens.pos())),
            }
        }
    }
}

/// The first element named `name` before the sheet's columns and cells,
/// standing on its own.
pub fn find(head: &[u8], root: &Root, name: &str) -> Result<Option<Elem>, String> {
    let mut tokens = Tokens::new(head);
    loop {
        let before = tokens.pos();
        match tokens.next()? {
            Some(Tok::Start(n, _) | Tok::Empty(n, _)) if local(n) == name.as_bytes() => {
                let (mut e, _) = element(head, before, &root.prefix)?;
                e.stand_alone(root);
                return Ok(Some(e));
            }
            Some(Tok::Start(n, _) | Tok::Empty(n, _))
                if matches!(local(n), b"cols" | b"sheetData") =>
            {
                return Ok(None);
            }
            None => return Ok(None),
            _ => {}
        }
    }
}

/// Takes the sheet's own elements named in `names` out of `xml` (what
/// comes after its cells, or a whole sheet), in order, each standing on
/// its own.
pub fn take(xml: &mut Vec<u8>, root: &Root, names: &[&str]) -> Result<Vec<Elem>, String> {
    if !names
        .iter()
        .any(|n| memchr::memmem::find(xml, n.as_bytes()).is_some())
    {
        return Ok(Vec::new());
    }
    let mut spans = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    let mut depth = 0_i32;
    loop {
        let mut tokens = Tokens::new(&xml[at..]);
        let before = at;
        let Some(tok) = tokens.next()? else { break };
        let after = at + tokens.pos();
        at = after;
        match tok {
            Tok::Start(name, _) | Tok::Empty(name, _)
                if depth == 0 && names.iter().any(|n| n.as_bytes() == local(name)) =>
            {
                let (mut e, end) = element(xml, before, &root.prefix)?;
                e.stand_alone(root);
                spans.push((before, end));
                found.push(e);
                at = end;
            }
            Tok::Start(b"worksheet", _) => {}
            Tok::Start(..) => depth += 1,
            // The end of `<sheetData>` or `<worksheet>`, opened before.
            Tok::End(_) => depth = (depth - 1).max(0),
            _ => {}
        }
    }
    for (start, end) in spans.into_iter().rev() {
        xml.drain(start..end);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_elements_that_stand_alone() {
        let head = br#"<?xml version="1.0"?><!-- x --><x:worksheet xmlns:x="m" xmlns:x14="fourteen" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision"><x:sheetData>"#;
        let root = root_of(head).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(root.prefix, "x:");
        let mut tail = br#"</x:sheetData><x:autoFilter ref="A1:B3" xr:uid="{1}"><x:filterColumn colId="0"><x:filters><x:filter val="a&amp;b"/></x:filters></x:filterColumn><x14:more a="1">t&lt;</x14:more></x:autoFilter><x:mergeCells/></x:worksheet>"#.to_vec();
        let got = take(&mut tail, &root, &["autoFilter"]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tail, b"</x:sheetData><x:mergeCells/></x:worksheet>");
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].to_xml(),
            r#"<autoFilter ref="A1:B3" xmlns:x14="fourteen"><filterColumn colId="0"><filters><filter val="a&amp;b"/></filters></filterColumn><x14:more a="1">t&lt;</x14:more></autoFilter>"#
        );
    }

    #[test]
    fn nested_elements_of_the_same_name_stay() {
        let mut xml =
            b"<worksheet><customSheetViews><v><autoFilter ref=\"A1\"/></v></customSheetViews></worksheet>"
                .to_vec();
        let before = xml.clone();
        let got = take(&mut xml, &Root::default(), &["autoFilter"]);
        assert_eq!(got, Ok(Vec::new()));
        assert_eq!(xml, before);
    }
}
