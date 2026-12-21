//! Find and Replace (Ctrl+F, Ctrl+H) and Go To (F5, Ctrl+G, the name box),
//! as Excel does them.
//!
//! Find looks through the cells in Excel's order (by rows from the active
//! cell, wrapping around; the next sheets too with "Within: Workbook"),
//! in their formulas or in their values as shown. `*` and `?` are
//! wildcards, `~` takes them literally. Replace works on formulas and is
//! one undoable edit however many cells it changes.
//!
//! The searches read only the engine, so a search through a big workbook
//! can run on the worker ([`Search`], [`crate::Workbook::start_search`]).

use sg_calc::{CellArea, Engine, formula_references};

use crate::command::{Batch, Command, SetCells};
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{CellRef, MAX_COLS, MAX_ROWS};

/// Where to look ("Look in").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LookIn {
    /// What the cells hold: formulas, and constants as typed.
    #[default]
    Formulas,
    /// What the cells show.
    Values,
}

/// Find and Replace's options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FindOptions {
    pub what: String,
    pub match_case: bool,
    /// "Match entire cell contents".
    pub whole_cell: bool,
    pub look_in: LookIn,
    /// "Within: Workbook" (else the active sheet).
    pub workbook: bool,
    /// "Search: By Columns" (else by rows).
    pub by_columns: bool,
}

/// Excel's messages.
pub const NOT_FOUND: &str =
    "We couldn't find what you were looking for. Select Options for more ways to search.";

/// A pattern with Excel's wildcards.
#[derive(Debug, Clone)]
struct Pattern {
    tokens: Vec<Token>,
    match_case: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Char(char),
    Any,
    Many,
}

impl Pattern {
    fn new(what: &str, match_case: bool) -> Self {
        let mut tokens = Vec::new();
        let mut chars = what.chars();
        while let Some(c) = chars.next() {
            tokens.push(match c {
                '~' => match chars.next() {
                    Some(n) => Token::Char(n),
                    None => Token::Char('~'),
                },
                '?' => Token::Any,
                '*' => Token::Many,
                c => Token::Char(c),
            });
        }
        Self { tokens, match_case }
    }

    fn same(&self, a: char, b: char) -> bool {
        a == b || (!self.match_case && a.to_lowercase().eq(b.to_lowercase()))
    }

    /// The longest match of the pattern starting at `at`: its end.
    fn match_at(&self, text: &[char], at: usize) -> Option<usize> {
        self.match_from(text, at, 0)
    }

    fn match_from(&self, text: &[char], at: usize, t: usize) -> Option<usize> {
        let Some(token) = self.tokens.get(t) else {
            return Some(at);
        };
        match token {
            Token::Char(c) => {
                let ch = *text.get(at)?;
                if self.same(ch, *c) {
                    self.match_from(text, at + 1, t + 1)
                } else {
                    None
                }
            }
            Token::Any => {
                text.get(at)?;
                self.match_from(text, at + 1, t + 1)
            }
            // Greedy: the longest that lets the rest match.
            Token::Many => (at..=text.len())
                .rev()
                .find_map(|end| self.match_from(text, end, t + 1)),
        }
    }

    /// Whether `text` matches: all of it (`whole`), or somewhere in it.
    fn matches(&self, text: &str, whole: bool) -> bool {
        let chars: Vec<char> = text.chars().collect();
        if whole {
            return self.match_at(&chars, 0) == Some(chars.len());
        }
        (0..=chars.len()).any(|i| self.match_at(&chars, i).is_some())
    }

    /// `text` with every match replaced by `with`; `None` when nothing
    /// matched.
    fn replace(&self, text: &str, with: &str, whole: bool) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        if whole {
            return (self.match_at(&chars, 0) == Some(chars.len())).then(|| with.to_owned());
        }
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        let mut any = false;
        while i <= chars.len() {
            match self.match_at(&chars, i) {
                Some(end) if end > i => {
                    out.push_str(with);
                    i = end;
                    any = true;
                }
                _ => {
                    if let Some(c) = chars.get(i) {
                        out.push(*c);
                    }
                    i += 1;
                }
            }
        }
        any.then_some(out)
    }
}

/// What a cell holds or shows, as Find reads it.
fn cell_text(engine: &dyn Engine, sheet: u32, row: u32, col: u32, look_in: LookIn) -> String {
    match look_in {
        LookIn::Formulas => engine.content(sheet, row, col).unwrap_or_default(),
        LookIn::Values => engine
            .display(sheet, row, col)
            .map(|s| s.text)
            .unwrap_or_default(),
    }
}

/// The cells of `sheet` that hold something, in `area` (or all of them),
/// in search order.
fn candidates(
    engine: &dyn Engine,
    sheet: u32,
    area: Option<CellArea>,
    by_columns: bool,
) -> Vec<(u32, u32)> {
    let area = match area {
        Some(a) => a,
        None => match engine.used_extent(sheet).ok().flatten() {
            Some((r, c)) => CellArea {
                top: 1,
                left: 1,
                bottom: r,
                right: c,
            },
            None => return Vec::new(),
        },
    };
    let mut cells = engine.filled_cells(sheet, area).unwrap_or_default();
    if by_columns {
        cells.sort_unstable_by_key(|&(r, c)| (c, r));
    } else {
        cells.sort_unstable();
    }
    cells
}

/// Where Find looks: the sheets in order from `sheet`, and the area of
/// each (the selection when it is more than one cell, as in Excel).
fn sheets_in_order(engine: &dyn Engine, options: &FindOptions, sheet: u32) -> Vec<u32> {
    let count = u32::try_from(engine.sheet_names().len()).unwrap_or(1);
    if !options.workbook || count <= 1 {
        return vec![sheet];
    }
    (0..count)
        .map(|i| (sheet + i) % count)
        .filter(|&s| !engine.sheet_hidden(s))
        .collect()
}

/// The next cell (after `from` on `sheet`; before it with `backwards`)
/// that matches, wrapping around. `within`: the selection, when Find
/// should stay inside it.
pub fn find_next(
    engine: &dyn Engine,
    options: &FindOptions,
    sheet: u32,
    from: CellRef,
    within: Option<CellRange>,
    backwards: bool,
) -> Option<(u32, CellRef)> {
    if options.what.is_empty() {
        return None;
    }
    let pattern = Pattern::new(&options.what, options.match_case);
    let area = within.map(|r| area(&r));
    let key = |r: u32, c: u32| {
        if options.by_columns { (c, r) } else { (r, c) }
    };
    let here = key(from.row, from.col);
    let mut sheets = sheets_in_order(engine, options, sheet);
    if backwards {
        sheets[1..].reverse();
    }
    // The active sheet after the cell, the other sheets, then the active
    // sheet again up to the cell (wrapping).
    let mut passes: Vec<(u32, bool)> = sheets.iter().map(|&s| (s, false)).collect();
    passes.push((sheet, true));
    for (s, wrapped) in passes {
        let mut cells = candidates(
            engine,
            s,
            if s == sheet { area } else { None },
            options.by_columns,
        );
        if backwards {
            cells.reverse();
        }
        for (r, c) in cells {
            if s == sheet {
                let k = key(r, c);
                let after = if backwards { k < here } else { k > here };
                if after == wrapped && k != here {
                    continue;
                }
                if k == here && !wrapped {
                    continue;
                }
            }
            let text = cell_text(engine, s, r, c, options.look_in);
            if pattern.matches(&text, options.whole_cell) {
                return Some((s, CellRef { row: r, col: c }));
            }
        }
    }
    None
}

/// The new content of a cell for Replace, or `None` when it doesn't match.
pub fn replaced(content: &str, options: &FindOptions, with: &str) -> Option<String> {
    if options.what.is_empty() {
        return None;
    }
    Pattern::new(&options.what, options.match_case).replace(content, with, options.whole_cell)
}

/// Replace All: one edit for every match (by sheet), and how many cells
/// it changes. `None` when nothing matches.
pub fn replace_all(
    engine: &dyn Engine,
    options: &FindOptions,
    with: &str,
    sheet: u32,
    within: Option<CellRange>,
) -> Option<(Box<dyn Command>, usize)> {
    if options.what.is_empty() {
        return None;
    }
    let pattern = Pattern::new(&options.what, options.match_case);
    let area = within.map(|r| area(&r));
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    let mut count = 0;
    for s in sheets_in_order(engine, options, sheet) {
        let mut cells = Vec::new();
        let mut inputs = Vec::new();
        for (r, c) in candidates(engine, s, if s == sheet { area } else { None }, false) {
            let content = engine.content(s, r, c).unwrap_or_default();
            if let Some(new) = pattern.replace(&content, with, options.whole_cell) {
                cells.push((r, c));
                inputs.push(new);
            }
        }
        if !cells.is_empty() {
            count += cells.len();
            commands.push(Box::new(SetCells::replacing(s, cells, inputs)));
        }
    }
    match commands.len() {
        0 => None,
        1 => commands.pop().map(|c| (c, count)),
        _ => Some((Box::new(Batch::new("Replace", commands)), count)),
    }
}

/// How many cells a search may read: the used area of the sheets it looks
/// through (to choose between here and the worker).
pub fn search_size(engine: &dyn Engine, options: &FindOptions, sheet: u32) -> u64 {
    sheets_in_order(engine, options, sheet)
        .into_iter()
        .map(|s| engine.cell_count(s))
        .sum()
}

/// What a search found.
#[derive(Debug)]
pub enum Searched {
    /// Find Next: the sheet and cell.
    Next(Option<(u32, CellRef)>),
    /// Replace All: the edit and how many cells it changes.
    All(Option<(Box<dyn Command>, usize)>),
    /// What a filter's button offers.
    Filter(Result<sg_calc::FilterList, String>),
    /// What a cell's list offers.
    List(Vec<sg_calc::ListItem>),
    /// Whether a cell's validation accepts what was typed.
    Accepts(bool),
    /// What is wrong with a validation to make.
    Rule(Option<sg_calc::ValidProblem>),
}

impl PartialEq for Searched {
    /// Edits compare by how many cells they change.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Searched::Next(a), Searched::Next(b)) => a == b,
            (Searched::Filter(a), Searched::Filter(b)) => a == b,
            (Searched::List(a), Searched::List(b)) => a == b,
            (Searched::Accepts(a), Searched::Accepts(b)) => a == b,
            (Searched::Rule(a), Searched::Rule(b)) => a == b,
            (Searched::All(a), Searched::All(b)) => {
                a.as_ref().map(|x| x.1) == b.as_ref().map(|x| x.1)
            }
            _ => false,
        }
    }
}

/// A search to run on the worker, reading the engine there (it may try
/// something in it and take it back).
pub type Search = Box<dyn FnOnce(&mut dyn Engine) -> Searched + Send>;
/// Excel's message after Replace All.
pub fn replaced_message(count: usize) -> String {
    if count == 1 {
        "All done. We made 1 replacement.".to_owned()
    } else {
        format!("All done. We made {count} replacements.")
    }
}

fn area(r: &CellRange) -> CellArea {
    CellArea {
        top: r.top,
        left: r.left,
        bottom: r.bottom,
        right: r.right,
    }
}

/// Where Go To (or the name box) goes: a sheet and the cells to select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoTo {
    pub sheet: u32,
    pub range: CellRange,
}

/// The message Excel gives for a reference it can't go to.
pub const BAD_REFERENCE: &str = "Reference isn't valid.";

/// Reads what was typed into Go To or the name box: `B7`, `A1:C5`, `D:D`,
/// `3:5`, `Sheet2!B2`, `'My sheet'!A1:B2`, or a defined name. `sheet`: the
/// active sheet.
pub fn go_to(wb: &Workbook, text: &str, sheet: u32) -> Result<GoTo, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(BAD_REFERENCE);
    }
    let names = wb.engine().sheet_names();
    // A defined name (the sheet's own first).
    let defined = wb.engine().defined_names();
    let found = defined
        .iter()
        .filter(|(n, _, _)| n.eq_ignore_ascii_case(text))
        .min_by_key(|(_, scope, _)| match scope {
            Some(s) if *s == sheet => 0,
            None => 1,
            Some(_) => 2,
        });
    if let Some((_, scope, formula)) = found {
        let refs = formula_references(&format!("={formula}"));
        let first = refs.first().ok_or(BAD_REFERENCE)?;
        let on = match &first.sheet {
            Some(n) => names
                .iter()
                .position(|s| s.eq_ignore_ascii_case(n))
                .and_then(|i| u32::try_from(i).ok())
                .ok_or(BAD_REFERENCE)?,
            None => scope.unwrap_or(sheet),
        };
        return Ok(GoTo {
            sheet: on,
            range: CellRange {
                top: first.area.top,
                left: first.area.left,
                bottom: first.area.bottom.min(MAX_ROWS),
                right: first.area.right.min(MAX_COLS),
            },
        });
    }
    let (on, reference) = match text.rfind('!') {
        Some(at) => {
            let name = text[..at].trim();
            let name = name
                .strip_prefix('\'')
                .and_then(|n| n.strip_suffix('\''))
                .map_or_else(|| name.to_owned(), |n| n.replace("''", "'"));
            let index = names
                .iter()
                .position(|s| s.eq_ignore_ascii_case(&name))
                .and_then(|i| u32::try_from(i).ok())
                .ok_or(BAD_REFERENCE)?;
            (index, &text[at + 1..])
        }
        None => (sheet, text),
    };
    let range = CellRange::parse(reference).map_err(|_| BAD_REFERENCE)?;
    Ok(GoTo { sheet: on, range })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    use sg_calc::CalcError;

    fn ok<T>(r: Result<T, CalcError>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn sample() -> Workbook {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        ok(wb.set_input(0, 1, 1, "Apple"));
        ok(wb.set_input(0, 2, 1, "pineapple"));
        ok(wb.set_input(0, 3, 2, "=1+1"));
        ok(wb.set_input(0, 4, 1, "apple pie"));
        ok(wb.set_input(0, 5, 3, "0.5"));
        wb.recalculate();
        wb
    }

    fn at(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    fn opts(what: &str) -> FindOptions {
        FindOptions {
            what: what.to_owned(),
            ..FindOptions::default()
        }
    }

    #[test]
    fn wildcards_like_excel() {
        let p = Pattern::new("a*e", false);
        assert!(p.matches("Apple", true));
        assert!(!p.matches("Apples", true));
        assert!(p.matches("pineapples", false));
        let p = Pattern::new("b?d", true);
        assert!(p.matches("bad", true));
        assert!(!p.matches("Bad", true));
        let p = Pattern::new("~*", false);
        assert!(p.matches("5*3", false));
        assert!(!p.matches("53", false));
        assert_eq!(
            Pattern::new("p", false).replace("Pop", "x", false),
            Some("xox".to_owned())
        );
        assert_eq!(
            Pattern::new("a*c", false).replace("abcabc!", "-", false),
            Some("-!".to_owned())
        );
    }

    #[test]
    fn finds_in_order_and_wraps() {
        let wb = sample();
        let o = opts("apple");
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(1, 1), None, false),
            Some((0, at(2, 1)))
        );
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(2, 1), None, false),
            Some((0, at(4, 1)))
        );
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(4, 1), None, false),
            Some((0, at(1, 1)))
        );
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(4, 1), None, true),
            Some((0, at(2, 1)))
        );
        let whole = FindOptions {
            whole_cell: true,
            ..opts("apple")
        };
        assert_eq!(
            find_next(wb.engine(), &whole, 0, at(1, 1), None, false),
            Some((0, at(1, 1)))
        );
        let case = FindOptions {
            match_case: true,
            ..opts("Apple")
        };
        assert_eq!(
            find_next(wb.engine(), &case, 0, at(1, 1), None, false),
            Some((0, at(1, 1)))
        );
        // Formulas or values.
        assert_eq!(
            find_next(wb.engine(), &opts("+"), 0, at(1, 1), None, false),
            Some((0, at(3, 2)))
        );
        let values = FindOptions {
            look_in: LookIn::Values,
            ..opts("2")
        };
        assert_eq!(
            find_next(wb.engine(), &values, 0, at(1, 1), None, false),
            Some((0, at(3, 2)))
        );
        assert_eq!(
            find_next(wb.engine(), &opts("zzz"), 0, at(1, 1), None, false),
            None
        );
        // Inside the selection only.
        let sel = CellRange {
            top: 3,
            left: 1,
            bottom: 5,
            right: 3,
        };
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(3, 1), Some(sel), false),
            Some((0, at(4, 1)))
        );
    }

    #[test]
    fn finds_and_replaces_through_the_workbook() {
        let mut wb = sample();
        let mut h = History::new();
        let add = crate::structure::AddSheet::new(&wb, 1);
        ok(h.run(&mut wb, Box::new(add)));
        ok(wb.set_input(1, 2, 2, "Crab apple"));
        let o = FindOptions {
            workbook: true,
            ..opts("crab")
        };
        assert_eq!(
            find_next(wb.engine(), &o, 0, at(1, 1), None, false),
            Some((1, at(2, 2)))
        );
        let o = FindOptions {
            workbook: true,
            ..opts("apple")
        };
        let Some((cmd, n)) = replace_all(wb.engine(), &o, "pear", 0, None) else {
            panic!("nothing replaced");
        };
        assert_eq!(n, 4);
        assert_eq!(replaced_message(n), "All done. We made 4 replacements.");
        ok(h.run(&mut wb, cmd));
        assert_eq!(wb.engine().content(0, 2, 1), Ok("pinepear".to_owned()));
        assert_eq!(wb.engine().content(1, 2, 2), Ok("Crab pear".to_owned()));
        ok(h.undo(&mut wb));
        assert_eq!(wb.engine().content(0, 2, 1), Ok("pineapple".to_owned()));
        assert_eq!(wb.engine().content(1, 2, 2), Ok("Crab apple".to_owned()));
        assert_eq!(replaced("=1+1", &opts("1"), "2"), Some("=2+2".to_owned()));
    }

    #[test]
    fn go_to_references_sheets_and_names() {
        let mut wb = sample();
        let mut h = History::new();
        let add = crate::structure::AddSheet::new(&wb, 1);
        ok(h.run(&mut wb, Box::new(add)));
        let rename = crate::structure::RenameSheet::new(&wb, 1, "My data".to_owned());
        ok(h.run(&mut wb, Box::new(rename)));
        let cell = |r, c| CellRange {
            top: r,
            left: c,
            bottom: r,
            right: c,
        };
        assert_eq!(
            go_to(&wb, "b7", 0),
            Ok(GoTo {
                sheet: 0,
                range: cell(7, 2)
            })
        );
        assert_eq!(
            go_to(&wb, "'my data'!C3", 0),
            Ok(GoTo {
                sheet: 1,
                range: cell(3, 3)
            })
        );
        assert_eq!(go_to(&wb, "Sheet1!A1:B2", 1).map(|g| g.range.bottom), Ok(2));
        assert_eq!(go_to(&wb, "D:D", 0).map(|g| g.range.bottom), Ok(MAX_ROWS));
        assert_eq!(go_to(&wb, "Nope!A1", 0), Err(BAD_REFERENCE));
        assert_eq!(go_to(&wb, "hello there", 0), Err(BAD_REFERENCE));
    }
}
