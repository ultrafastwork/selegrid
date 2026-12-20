//! Inserting, deleting and hiding rows and columns, and adding, removing,
//! renaming and moving sheets (M6), as Excel does them.
//!
//! IronCalc's own `insert_rows` and `delete_rows` type every moved cell in
//! again and then rewrite every formula of the workbook through its text,
//! which takes minutes on a sheet of a million rows. Here cells are moved
//! as they are stored: a formula is kept in a form relative to its cell
//! (`R[-1]C[0]`), so a formula that moves along with what it points at
//! reads the same, and only formulas whose references really change get a
//! new text. Undo moves the cells back and puts back the few that changed.
//!
//! Sheets: IronCalc's parsed formulas name sheets by their place in the
//! workbook, so adding, removing and moving a sheet parses the formulas
//! again (`rebuild`, without the full recalculation IronCalc's own sheet
//! functions make; the app recalculates after the edit anyway).
//!
//! What the file keeps by position outside the engine (pictures, data
//! validation, tables, notes, charts' ranges) is moved when the workbook is
//! saved: each change is logged ([`SheetChange`]) and handed to the writer
//! with the workbook (`fs-io` applies them).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ironcalc::base::Model;
use ironcalc::base::types::{
    ArrayKind, Cell, Col, Color, Comment, DefinedName, FormulaValue, Link, MergedCell, Row,
    SheetState, Table, TableColumn, Worksheet,
};

use crate::clip::{Block, Coord, RcRef, column_letters, column_number, rc_refs};
use crate::filter::FilterUndo;
use crate::valid::RuleSet;
use crate::xlsx::SheetFormulas;
use crate::{CalcError, CellArea, IronCalcEngine, MAX_COLS, MAX_ROWS, formula_references};

/// Rows or columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    Rows,
    Cols,
}

impl Axis {
    /// The last row or column of a sheet.
    pub fn max(self) -> u32 {
        match self {
            Axis::Rows => MAX_ROWS,
            Axis::Cols => MAX_COLS,
        }
    }
}

/// One block of lines of a change to several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    first: u32,
    last: u32,
    /// How many lines the blocks before it hold.
    before: u32,
}

impl Run {
    /// The lines of it and of the blocks before it.
    fn through(&self) -> u32 {
        self.before + (self.last - self.first + 1)
    }
}

/// Lines inserted into a sheet, or deleted from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineShift {
    pub axis: Axis,
    /// The first line inserted or deleted.
    pub at: u32,
    pub count: u32,
    pub insert: bool,
    /// Several separate blocks deleted at once (the rows a filter shows),
    /// or put back by undo: sorted, apart from each other.
    runs: Option<Arc<[Run]>>,
    /// Only cells shift, not whole lines: the columns (for rows: how far
    /// down or up cells go) or rows they are in, first and last.
    band: Option<(u32, u32)>,
}

impl LineShift {
    /// The cells of `area` inserted (the ones there go down or right) or
    /// deleted (the ones after them come up or left).
    pub fn cells(axis: Axis, area: CellArea, insert: bool) -> Self {
        let (at, end, band) = match axis {
            Axis::Rows => (area.top, area.bottom, (area.left, area.right)),
            Axis::Cols => (area.left, area.right, (area.top, area.bottom)),
        };
        let lines = if insert { Self::insert } else { Self::delete };
        Self {
            band: Some(band),
            ..lines(axis, at, end - at + 1)
        }
    }

    /// Whether only some of the lines' cells shift.
    pub fn is_cells(&self) -> bool {
        self.band.is_some()
    }

    /// Whether what spans the lines `first..=last` of the other axis goes
    /// along: all of it must lie in the cells that shift.
    pub fn covers(&self, first: u32, last: u32) -> bool {
        self.band.is_none_or(|(a, b)| a <= first && last <= b)
    }

    /// As [`LineShift::covers`], for the cells of `a`.
    pub fn covers_area(&self, a: &CellArea) -> bool {
        match self.axis {
            Axis::Rows => self.covers(a.left, a.right),
            Axis::Cols => self.covers(a.top, a.bottom),
        }
    }

    /// Where the cell at (`row`, `col`) goes, `None` when it is deleted or
    /// pushed off the sheet.
    pub fn cell(&self, row: u32, col: u32) -> Option<(u32, u32)> {
        match self.axis {
            Axis::Rows if self.covers(col, col) => Some((self.line(row)?, col)),
            Axis::Cols if self.covers(row, row) => Some((row, self.line(col)?)),
            _ => Some((row, col)),
        }
    }

    /// Where the cells of `a` go, with what is inserted between them;
    /// `None` when all are deleted.
    pub fn moved_area(&self, a: &CellArea) -> Option<CellArea> {
        if !self.covers_area(a) {
            return Some(*a);
        }
        Some(match self.axis {
            Axis::Rows => {
                let (top, bottom) = self.span(a.top, a.bottom)?;
                CellArea { top, bottom, ..*a }
            }
            Axis::Cols => {
                let (left, right) = self.span(a.left, a.right)?;
                CellArea { left, right, ..*a }
            }
        })
    }

    /// Whether only a part of `a` goes along, which takes it apart.
    pub fn pulls(&self, a: &CellArea) -> bool {
        !self.covers_area(a) && crate::rules::overlap(a, &self.reach()).is_some()
    }

    /// The cells that may move or go: from the first line on, in the band.
    pub fn reach(&self) -> CellArea {
        let mut all = self.area();
        match self.axis {
            Axis::Rows => all.bottom = MAX_ROWS,
            Axis::Cols => all.right = MAX_COLS,
        }
        all
    }

    /// `count` new lines before line `at`.
    pub fn insert(axis: Axis, at: u32, count: u32) -> Self {
        Self {
            axis,
            at,
            count,
            insert: true,
            runs: None,
            band: None,
        }
    }

    /// Lines `at` to `at + count - 1` deleted.
    pub fn delete(axis: Axis, at: u32, count: u32) -> Self {
        Self {
            axis,
            at,
            count,
            insert: false,
            runs: None,
            band: None,
        }
    }

    /// The rows of every block (first, last) deleted at once: one pass over
    /// the sheet, however many blocks there are.
    pub fn delete_rows(mut blocks: Vec<(u32, u32)>) -> Self {
        blocks.sort_unstable();
        let mut runs: Vec<Run> = Vec::with_capacity(blocks.len());
        for (first, last) in blocks {
            let last = last.max(first);
            match runs.last_mut() {
                Some(run) if first <= run.last.saturating_add(1) => run.last = run.last.max(last),
                before => {
                    let before = before.map_or(0, |r| r.through());
                    runs.push(Run {
                        first,
                        last,
                        before,
                    });
                }
            }
        }
        let at = runs.first().map_or(0, |r| r.first);
        let count = runs.last().map_or(0, Run::through);
        Self {
            runs: (runs.len() > 1).then(|| runs.into()),
            ..Self::delete(Axis::Rows, at, count)
        }
    }

    /// The deleted block that line `p` is in or after, if any.
    fn run_at(runs: &[Run], p: u32) -> Option<&Run> {
        runs[..runs.partition_point(|r| r.first <= p)].last()
    }

    /// Where the lines after the deleted line `p` start now: what stood on
    /// it goes there.
    pub fn closed_at(&self, p: u32) -> u32 {
        match self.runs.as_deref().and_then(|runs| Self::run_at(runs, p)) {
            Some(run) => run.first - run.before,
            None => self.at,
        }
    }

    /// Whether some of the lines `first..=last` are deleted, but not all.
    fn deletes_part(&self, first: u32, last: u32) -> bool {
        let Some(runs) = self.runs.as_deref() else {
            let overlaps = first <= self.last() && last >= self.at;
            let inside = first >= self.at && last <= self.last();
            return overlaps && !inside;
        };
        let gone_by =
            |p: u32| Self::run_at(runs, p).map_or(0, |r| r.before + (p.min(r.last) - r.first + 1));
        let gone = gone_by(last) - first.checked_sub(1).map_or(0, gone_by);
        gone > 0 && gone <= last - first
    }

    /// The change that takes this one back.
    pub fn inverse(&self) -> Self {
        Self {
            insert: !self.insert,
            ..self.clone()
        }
    }

    /// The last line inserted or deleted.
    pub fn last(&self) -> u32 {
        match self.runs.as_deref().and_then(<[Run]>::last) {
            Some(run) => run.last,
            None => self.at + self.count - 1,
        }
    }

    /// Where line `p` goes: `None` when it is deleted or pushed off the
    /// sheet.
    pub fn line(&self, p: u32) -> Option<u32> {
        if p < self.at {
            return Some(p);
        }
        if let Some(runs) = &self.runs {
            if self.insert {
                // Undo: the blocks open up again where they were.
                let open = runs.partition_point(|r| r.first - r.before <= p);
                let by = runs[..open].last().map_or(0, Run::through);
                return p.checked_add(by).filter(|&q| q <= self.axis.max());
            }
            let run = Self::run_at(runs, p)?;
            return (p > run.last).then(|| p - run.through());
        }
        if self.insert {
            let moved = u64::from(p) + u64::from(self.count);
            u32::try_from(moved).ok().filter(|&q| q <= self.axis.max())
        } else if p <= self.last() {
            None
        } else {
            Some(p - self.count)
        }
    }

    /// Where the lines `first..=last` of a range go, as Excel moves a
    /// reference: the range grows when lines are inserted inside it and
    /// shrinks when some of its lines are deleted; `None` when all of them
    /// are deleted (or pushed off). A range over every line (`A:A` for
    /// rows) stays as it is.
    pub fn span(&self, first: u32, last: u32) -> Option<(u32, u32)> {
        let (first, last) = (first.min(last), first.max(last));
        let max = self.axis.max();
        if first <= 1 && last >= max {
            return Some((first, last));
        }
        if self.runs.is_some() {
            if self.insert {
                return Some((self.line(first)?, self.line(last).unwrap_or(max)));
            }
            let f = self.line(first).unwrap_or_else(|| self.closed_at(first));
            let l = self
                .line(last)
                .unwrap_or_else(|| self.closed_at(last).saturating_sub(1));
            return (f <= l).then_some((f, l));
        }
        if self.insert {
            let f = self.line(first)?;
            let l = if last >= self.at {
                u32::try_from(u64::from(last) + u64::from(self.count))
                    .unwrap_or(max)
                    .min(max)
            } else {
                last
            };
            return Some((f, l));
        }
        let end = self.last();
        if first >= self.at && last <= end {
            return None;
        }
        let f = if first < self.at {
            first
        } else if first <= end {
            self.at
        } else {
            first - self.count
        };
        let l = if last < self.at {
            last
        } else if last <= end {
            self.at - 1
        } else {
            last - self.count
        };
        Some((f, l))
    }

    /// The cells of the lines inserted or deleted.
    pub fn area(&self) -> CellArea {
        let (first, last) = self.band.unwrap_or((
            1,
            match self.axis {
                Axis::Rows => MAX_COLS,
                Axis::Cols => MAX_ROWS,
            },
        ));
        match self.axis {
            Axis::Rows => CellArea {
                top: self.at,
                left: first,
                bottom: self.last(),
                right: last,
            },
            Axis::Cols => CellArea {
                top: first,
                left: self.at,
                bottom: last,
                right: self.last(),
            },
        }
    }

    fn check(&self) -> Result<(), CalcError> {
        let max = self.axis.max();
        if self.count == 0 || self.at == 0 || self.at > max || self.last() > max {
            return Err(CalcError(format!(
                "lines {}..{} are outside the sheet",
                self.at,
                u64::from(self.at) + u64::from(self.count)
            )));
        }
        Ok(())
    }
}

/// A change to the layout of the workbook, kept for what the file holds by
/// position outside the engine (`fs-io` moves it when saving).
#[derive(Debug, Clone, PartialEq)]
pub enum SheetChange {
    /// Lines inserted or deleted in a sheet, then named `name`.
    Lines {
        sheet_id: u32,
        name: String,
        shift: LineShift,
        /// Columns added to tables by inserting columns inside them: (table
        /// name, place among the table's columns, 0-based, column name).
        table_columns: Vec<(String, u32, String)>,
    },
    /// A sheet renamed.
    Renamed {
        sheet_id: u32,
        old: String,
        new: String,
    },
    /// A sheet deleted.
    Removed { sheet_id: u32, name: String },
    /// Cells holding notes moved by a sort, all at once.
    Moved { sheet_id: u32, cells: CellMoves },
}

/// (row, column) pairs: where a cell was, and where it went.
pub type CellMoves = Vec<((u32, u32), (u32, u32))>;

// ----- A1 text ------------------------------------------------------------

/// One side of an A1 reference: `$A$1`, `B`, `$3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    col: Option<(bool, u32)>,
    row: Option<(bool, u32)>,
}

fn parse_part(s: &str) -> Option<Part> {
    let b = s.as_bytes();
    let mut i = 0;
    let first_dollar = b.first() == Some(&b'$');
    if first_dollar {
        i += 1;
    }
    let letters = b[i..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    let col = if letters > 0 {
        let n = column_number(s.get(i..i + letters)?)?;
        i += letters;
        Some((first_dollar, n))
    } else {
        None
    };
    let mut row_abs = letters == 0 && first_dollar;
    if letters > 0 && b.get(i) == Some(&b'$') {
        row_abs = true;
        i += 1;
    }
    let digits = s.get(i..)?;
    let row = if digits.is_empty() {
        None
    } else {
        if !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let n: u32 = digits.parse().ok()?;
        if n == 0 || n > MAX_ROWS {
            return None;
        }
        Some((row_abs, n))
    };
    if col.is_none() && row.is_none() {
        return None;
    }
    Some(Part { col, row })
}

fn write_part(p: Part, out: &mut String) {
    if let Some((abs, n)) = p.col {
        if abs {
            out.push('$');
        }
        out.push_str(&column_letters(n));
    }
    if let Some((abs, n)) = p.row {
        if abs {
            out.push('$');
        }
        out.push_str(&n.to_string());
    }
}

/// The A1 reference `token` (`$A$1`, `Sheet1!B2:C3`, `D:D`, `4:5`) after
/// `shift` on the sheet it points at: `#REF!` (after the sheet name, as
/// Excel writes it) when all it points at is deleted. `None` when `token`
/// isn't a reference.
pub fn shift_reference(token: &str, shift: &LineShift) -> Option<String> {
    let (prefix, refs) = match token.rfind('!') {
        Some(at) => token.split_at(at + 1),
        None => ("", token),
    };
    let texts: Vec<&str> = refs.split(':').collect();
    if texts.len() > 2 {
        return None;
    }
    let mut parts = Vec::with_capacity(2);
    for t in &texts {
        parts.push(parse_part(t)?);
    }
    let coord = |p: &Part| match shift.axis {
        Axis::Rows => p.row,
        Axis::Cols => p.col,
    };
    if parts.iter().any(|p| coord(p).is_none()) {
        // Whole lines of the other kind (`A:A` when rows move).
        return Some(token.to_owned());
    }
    if shift.is_cells() {
        let across = |p: &Part| match shift.axis {
            Axis::Rows => p.col,
            Axis::Cols => p.row,
        };
        let a = across(&parts[0]).map(|c| c.1);
        let b = across(&parts[parts.len() - 1]).map(|c| c.1);
        // Whole lines reach past the cells that shift.
        let inside = match (a, b) {
            (Some(a), Some(b)) => shift.covers(a.min(b), a.max(b)),
            _ => false,
        };
        if !inside {
            return Some(token.to_owned());
        }
    }
    let a = coord(&parts[0]).map_or(0, |c| c.1);
    let b = coord(&parts[parts.len() - 1]).map_or(0, |c| c.1);
    let Some((f, l)) = shift.span(a, b) else {
        return Some(format!("{prefix}#REF!"));
    };
    let (new_a, new_b) = if a <= b { (f, l) } else { (l, f) };
    let n = parts.len();
    for (i, p) in parts.iter_mut().enumerate() {
        let value = if i + 1 == n { new_b } else { new_a };
        let slot = match shift.axis {
            Axis::Rows => &mut p.row,
            Axis::Cols => &mut p.col,
        };
        if let Some((_, v)) = slot {
            *v = value;
        }
    }
    let mut out = String::from(prefix);
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        write_part(*p, &mut out);
    }
    Some(out)
}

/// A formula's text (with or without its `=`) in sheet `here`, its
/// references to sheet `sheet` moved by `shift`.
pub fn shift_formula_text(text: &str, here: &str, sheet: &str, shift: &LineShift) -> String {
    rewrite_references(text, |r, token| {
        let on = r
            .sheet
            .as_deref()
            .map_or(here.eq_ignore_ascii_case(sheet), |n| {
                n.eq_ignore_ascii_case(sheet)
            });
        if on {
            shift_reference(token, shift)
        } else {
            None
        }
    })
}

/// A list of ranges (`sqref`: `A1:B2 D5`) after `shift`; `None` when none
/// of them is left.
pub fn shift_sqref(sqref: &str, shift: &LineShift) -> Option<String> {
    let parts: Vec<String> = sqref
        .split_whitespace()
        .filter_map(|p| shift_reference(p, shift))
        .filter(|p| !p.ends_with("#REF!"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// A sheet's name as a formula writes it: in quotes when it needs them
/// (`'My sheet'`, `'2024'`, `'A1'`).
pub fn quote_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !name.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && parse_part(name).is_none()
        && !looks_like_r1c1(name);
    if plain {
        name.to_owned()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

fn looks_like_r1c1(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    let b = u.as_bytes();
    if b.first() != Some(&b'R') {
        return false;
    }
    let mut i = 1;
    while b.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i == b.len() {
        return true;
    }
    if b.get(i) != Some(&b'C') {
        return false;
    }
    b[i + 1..].iter().all(u8::is_ascii_digit)
}

/// A formula's text with the references naming sheet `old` naming `new`.
pub fn rename_in_formula(text: &str, old: &str, new: &str) -> String {
    let quoted = quote_sheet(new);
    rewrite_references(text, |r, token| {
        if !r
            .sheet
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(old))
        {
            return None;
        }
        let at = token.rfind('!')?;
        Some(format!("{quoted}{}", &token[at..]))
    })
}

/// A formula's text with the references to the deleted sheet `name` made
/// `#REF!`.
pub fn remove_sheet_in_formula(text: &str, name: &str) -> String {
    rewrite_references(text, |r, _| {
        r.sheet
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            .then(|| "#REF!".to_owned())
    })
}

/// `text` with each reference replaced by what `change` makes of it.
pub(crate) fn rewrite_references(
    text: &str,
    mut change: impl FnMut(&crate::FormulaRef, &str) -> Option<String>,
) -> String {
    let (body, had_eq) = match text.strip_prefix('=') {
        Some(b) => (b, true),
        None => (text, false),
    };
    let full = format!("={body}");
    let refs = formula_references(&full);
    if refs.is_empty() {
        return text.to_owned();
    }
    let chars: Vec<char> = full.chars().collect();
    let mut out = String::with_capacity(full.len());
    let mut at = 0;
    for r in &refs {
        if r.start < at || r.end > chars.len() {
            continue;
        }
        let token: String = chars[r.start..r.end].iter().collect();
        let Some(new) = change(r, &token) else {
            continue;
        };
        out.extend(&chars[at..r.start]);
        out.push_str(&new);
        at = r.end;
    }
    out.extend(&chars[at.min(chars.len())..]);
    if had_eq { out } else { out.split_off(1) }
}

// ----- IronCalc's relative text -------------------------------------------

/// The sheet a reference points at, by index; `None` for a sheet the
/// workbook doesn't have.
fn resolve(sheet: &Option<String>, here: u32, names: &[String]) -> Option<u32> {
    match sheet {
        None => Some(here),
        Some(n) => names
            .iter()
            .position(|s| s.eq_ignore_ascii_case(n))
            .and_then(|i| u32::try_from(i).ok()),
    }
}

fn coord_text(c: Coord, letter: char, out: &mut String) {
    out.push(letter);
    match c {
        Coord::Rel(n) => {
            out.push('[');
            out.push_str(&n.to_string());
            out.push(']');
        }
        Coord::Abs(n) => out.push_str(&n.to_string()),
    }
}

/// `c` re-expressed for a cell now at `base`, pointing at `target`.
fn coord_for(c: Coord, target: i64, base: u32) -> Coord {
    match c {
        Coord::Rel(_) => Coord::Rel(target - i64::from(base)),
        Coord::Abs(_) => Coord::Abs(target),
    }
}

/// The text of a formula (IronCalc's relative form `rc`, its references
/// `refs`) for a cell of sheet `here` moving from `from` to `to` while
/// `shift` changes sheet `target`. `None` when it reads the same.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shifted_rc(
    rc: &str,
    refs: &[RcRef],
    here: u32,
    from: (u32, u32),
    to: (u32, u32),
    target: u32,
    shift: &LineShift,
    names: &[String],
) -> Option<String> {
    let mut out: Option<String> = None;
    let mut at = 0;
    let in_sheet = |v: i64, max: u32| v >= 1 && v <= i64::from(max);
    for r in refs {
        let Some(on) = resolve(&r.sheet, here, names) else {
            continue;
        };
        let mut rows = (r.first.0.at(from.0), r.last.0.at(from.0));
        let mut cols = (r.first.1.at(from.1), r.last.1.at(from.1));
        if !(in_sheet(rows.0, MAX_ROWS)
            && in_sheet(rows.1, MAX_ROWS)
            && in_sheet(cols.0, MAX_COLS)
            && in_sheet(cols.1, MAX_COLS))
        {
            continue;
        }
        let mut gone = false;
        let across = match shift.axis {
            Axis::Rows => (cols.0.min(cols.1) as u32, cols.0.max(cols.1) as u32),
            Axis::Cols => (rows.0.min(rows.1) as u32, rows.0.max(rows.1) as u32),
        };
        if on == target && shift.covers(across.0, across.1) {
            let lines = match shift.axis {
                Axis::Rows => &mut rows,
                Axis::Cols => &mut cols,
            };
            let (a, b) = (lines.0 as u32, lines.1 as u32);
            match shift.span(a, b) {
                None => gone = true,
                Some((f, l)) => {
                    let (na, nb) = if a <= b { (f, l) } else { (l, f) };
                    *lines = (i64::from(na), i64::from(nb));
                }
            }
        }
        let new_first = (
            coord_for(r.first.0, rows.0, to.0),
            coord_for(r.first.1, cols.0, to.1),
        );
        let new_last = (
            coord_for(r.last.0, rows.1, to.0),
            coord_for(r.last.1, cols.1, to.1),
        );
        let single = r.first == r.last && rc.get(r.start..r.end).is_some_and(|t| !t.contains(':'));
        if !gone && new_first == r.first && new_last == r.last {
            continue;
        }
        let text = out.get_or_insert_with(|| String::with_capacity(rc.len() + 8));
        if gone {
            // `Sheet2!#REF!`: the sheet's name stays, as Excel writes it.
            text.push_str(rc.get(at..r.start)?);
            text.push_str("#REF!");
        } else {
            text.push_str(rc.get(at..r.start)?);
            coord_text(new_first.0, 'R', text);
            coord_text(new_first.1, 'C', text);
            if !single {
                text.push(':');
                coord_text(new_last.0, 'R', text);
                coord_text(new_last.1, 'C', text);
            }
        }
        at = r.end;
    }
    let mut text = out?;
    text.push_str(rc.get(at..)?);
    Some(text)
}

/// IronCalc's relative text as A1 text for the cell at `at` (to give it to
/// the parser), or `None` when a reference falls outside the sheet.
pub(crate) fn rc_to_a1(rc: &str, refs: &[RcRef], at: (u32, u32)) -> Option<String> {
    let mut out = String::with_capacity(rc.len());
    let mut from = 0;
    let corner = |c: (Coord, Coord), out: &mut String| -> Option<()> {
        let row = c.0.at(at.0);
        let col = c.1.at(at.1);
        if row < 1 || row > i64::from(MAX_ROWS) || col < 1 || col > i64::from(MAX_COLS) {
            return None;
        }
        write_part(
            Part {
                col: Some((matches!(c.1, Coord::Abs(_)), u32::try_from(col).ok()?)),
                row: Some((matches!(c.0, Coord::Abs(_)), u32::try_from(row).ok()?)),
            },
            out,
        );
        Some(())
    };
    for r in refs {
        out.push_str(rc.get(from..r.start)?);
        corner(r.first, &mut out)?;
        if rc.get(r.start..r.end).is_some_and(|t| t.contains(':')) {
            out.push(':');
            corner(r.last, &mut out)?;
        }
        from = r.end;
    }
    out.push_str(rc.get(from..)?);
    Some(out)
}

/// `rc` with the references naming sheet `old` naming `new`.
fn renamed_rc(rc: &str, refs: &[RcRef], old: &str, new: &str) -> Option<String> {
    let mut out: Option<String> = None;
    let mut at = 0;
    let quoted = quote_sheet(new);
    for r in refs {
        if !r
            .sheet
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(old))
        {
            continue;
        }
        let text = out.get_or_insert_with(String::new);
        text.push_str(rc.get(at..r.sheet_start)?);
        text.push_str(&quoted);
        // The `!` and the reference follow.
        at = r.start.checked_sub(1)?;
    }
    let mut text = out?;
    text.push_str(rc.get(at..)?);
    Some(text)
}

/// `rc` with the references to the deleted sheet `name` made `#REF!`.
fn removed_rc(rc: &str, refs: &[RcRef], name: &str) -> Option<String> {
    let mut out: Option<String> = None;
    let mut at = 0;
    for r in refs {
        if !r
            .sheet
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let text = out.get_or_insert_with(String::new);
        text.push_str(rc.get(at..r.sheet_start)?);
        text.push_str("#REF!");
        at = r.end;
    }
    let mut text = out?;
    text.push_str(rc.get(at..)?);
    Some(text)
}

/// The formula a cell names, with another formula.
fn with_formula(cell: &Cell, f: i32) -> Cell {
    match cell {
        Cell::CellFormula { s, .. } => Cell::CellFormula {
            f,
            s: *s,
            v: FormulaValue::Unevaluated,
        },
        Cell::ArrayFormula { s, r, kind, .. } => Cell::ArrayFormula {
            f,
            s: *s,
            r: *r,
            kind: kind.clone(),
            v: FormulaValue::Unevaluated,
        },
        other => other.clone(),
    }
}

// ----- The engine ---------------------------------------------------------

/// A formula's text, its references, and whether one points at the sheet
/// that changes.
type FormulaFacts = (Arc<str>, Vec<RcRef>, bool);

/// A formula cell whose text changes: where it was and goes, its new text,
/// and the cell as it was.
struct Rewrite {
    sheet: u32,
    from: (i32, i32),
    to: (i32, i32),
    rc: String,
    old: Cell,
    edited: bool,
}

/// What takes back [`IronCalcEngine::shift_lines`]. Opaque.
#[derive(Debug)]
pub struct LinesUndo {
    sheet: u32,
    shift: LineShift,
    /// The cells of the deleted lines.
    deleted: Option<Block>,
    /// Formula cells given a new text, as they were (sheet, row, column,
    /// cell, edited since opened), where they were.
    rewritten: Vec<(u32, i32, i32, Cell, bool)>,
    /// Row records deleted or pushed off the sheet.
    rows_gone: Vec<Row>,
    cols: Vec<Col>,
    merged: Vec<MergedCell>,
    /// Every sheet's rules (others read this sheet too).
    rules: RuleSet,
    links: HashMap<(i32, i32), Link>,
    comments: Vec<Comment>,
    names: Vec<DefinedName>,
    tables: HashMap<String, Table>,
    /// Every sheet's formula texts from the file, as they were.
    texts: Arc<Vec<SheetFormulas>>,
    /// The model was parsed again (names or tables changed).
    rebuilt: bool,
    /// The sheet's filter before.
    filter: Option<FilterUndo>,
}

/// What takes back a sheet's removal. Opaque.
#[derive(Debug)]
pub struct SheetUndo {
    index: u32,
    worksheet: Box<Worksheet>,
    texts: Option<SheetFormulas>,
    edited: HashSet<(i32, i32)>,
    names: Vec<DefinedName>,
    tables: HashMap<String, Table>,
    /// Formula cells of other sheets made `#REF!` (sheet index before the
    /// removal, row, column, cell, edited).
    rewritten: Vec<(u32, i32, i32, Cell, bool)>,
    rules: RuleSet,
}

pub(crate) const ARRAY_PART: &str = "You can't change part of an array.";

impl IronCalcEngine {
    pub(crate) fn sheet_count(&self) -> u32 {
        u32::try_from(self.model.workbook.worksheets.len()).unwrap_or(u32::MAX)
    }

    /// The cells of the tables on `sheet`.
    pub(crate) fn tables_of(&self, sheet: u32) -> Vec<CellArea> {
        let names = self.sheet_names_list();
        let Some(name) = names.get(sheet as usize) else {
            return Vec::new();
        };
        let tables = self.model.workbook.tables.values();
        tables
            .filter(|t| t.sheet_name.eq_ignore_ascii_case(name))
            .filter_map(|t| table_area(&t.reference))
            .collect()
    }

    /// Parses every formula and name again for the sheets as they are now
    /// (their places in the workbook changed, or names or tables did),
    /// keeping the cells' values: no recalculation.
    pub(crate) fn rebuild(&mut self) -> Result<(), CalcError> {
        let mut spare = Model::new_empty("Book1", "en", "UTC", "en")?;
        std::mem::swap(&mut spare.workbook, &mut self.model.workbook);
        let workbook = spare.workbook;
        match Model::from_workbook(workbook, "en") {
            Ok(model) => {
                self.model = model;
                // The new one hasn't worked out any value yet.
                self.evaluated = false;
                self.index_lines();
                Ok(())
            }
            Err(why) => Err(CalcError(format!(
                "The workbook couldn't be read again after the change: {why}"
            ))),
        }
    }

    /// Checks that `shift` can be made on `sheet` as Excel would allow it.
    fn check_shift(&self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        shift.check()?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let line_of = |r: i32, c: i32| -> u32 {
            match shift.axis {
                Axis::Rows => crate::to_u32(r),
                Axis::Cols => crate::to_u32(c),
            }
        };
        let covered = |r: i32, c: i32| match shift.axis {
            Axis::Rows => shift.covers(crate::to_u32(c), crate::to_u32(c)),
            Axis::Cols => shift.covers(crate::to_u32(r), crate::to_u32(r)),
        };
        if shift.is_cells() {
            self.check_cells(sheet, shift)?;
        }
        if shift.insert {
            // Excel refuses to push anything but formats off the sheet.
            let room = shift.axis.max() - shift.count;
            for (r, c, cell) in ws.sheet_data.cells() {
                if line_of(r, c) > room && covered(r, c) && !matches!(*cell, Cell::EmptyCell { .. })
                {
                    return Err(CalcError(
                        "To prevent possible loss of data, FastSpreadsheet can't shift nonblank \
                         cells off of the worksheet. Select another location in which to insert \
                         new cells, or delete data from the end of your worksheet."
                            .to_owned(),
                    ));
                }
            }
        }
        for (r, c, cell) in ws.sheet_data.cells() {
            let Cell::ArrayFormula {
                r: (w, h),
                kind: ArrayKind::Cse,
                ..
            } = &*cell
            else {
                continue;
            };
            let (first, size) = match shift.axis {
                Axis::Rows => (crate::to_u32(r), crate::to_u32(*h)),
                Axis::Cols => (crate::to_u32(c), crate::to_u32(*w)),
            };
            let last = first + size.max(1) - 1;
            let whole = array_area(r, c, *w, *h);
            let broken = if !shift.covers_area(&whole) {
                crate::rules::overlap(&whole, &shift.reach()).is_some()
            } else if shift.insert {
                first < shift.at && shift.at <= last
            } else {
                shift.deletes_part(first, last)
            };
            if broken {
                return Err(CalcError(ARRAY_PART.to_owned()));
            }
        }
        Ok(())
    }

    /// What Excel refuses when only cells shift: taking a part of a table or
    /// a filter's list along.
    fn check_cells(&self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        let reach = shift.reach();
        let pulls = |a: &CellArea| shift.pulls(a);
        if self.tables_of(sheet).iter().any(pulls) {
            return Err(CalcError(
                "This won't work because it would move cells in a table on your worksheet."
                    .to_owned(),
            ));
        }
        let ws = self.model.workbook.worksheet(sheet)?;
        if let Some(f) = self.filters.get(&ws.sheet_id)
            && (pulls(&f.area) || f.is_active() && crate::rules::overlap(&f.area, &reach).is_some())
        {
            return Err(CalcError(
                "This won't work because it would move cells in a filtered list. Clear the \
                 filter first, or insert or delete whole rows or columns."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// The formula cells whose text `shift` on `sheet` changes.
    fn plan_rewrites(&self, sheet: u32, shift: &LineShift, names: &[String]) -> Vec<Rewrite> {
        let mut plan = Vec::new();
        for (index, ws) in self.model.workbook.worksheets.iter().enumerate() {
            let here = u32::try_from(index).unwrap_or(u32::MAX);
            // Per formula: its text and references, and whether any of them
            // points at `sheet`.
            let mut facts: HashMap<i32, Option<FormulaFacts>> = HashMap::new();
            for (row, col, cell) in ws.sheet_data.cells() {
                let Some(f) = cell.get_formula() else {
                    continue;
                };
                let from = (crate::to_u32(row), crate::to_u32(col));
                let to = if here == sheet {
                    shift.cell(from.0, from.1)
                } else {
                    Some(from)
                };
                let Some(to) = to else {
                    continue;
                };
                let entry = facts.entry(f).or_insert_with(|| {
                    let rc = ws.shared_formulas.get(usize::try_from(f).ok()?)?;
                    let refs = rc_refs(rc)?;
                    let touches = refs
                        .iter()
                        .any(|r| resolve(&r.sheet, here, names) == Some(sheet));
                    Some((Arc::from(rc.as_str()), refs, touches))
                });
                let Some((rc, refs, touches)) = entry else {
                    continue;
                };
                if here != sheet && !*touches {
                    continue;
                }
                if let Some(new) = shifted_rc(rc, refs, here, from, to, sheet, shift, names) {
                    plan.push(Rewrite {
                        sheet: here,
                        from: (row, col),
                        to: (to.0 as i32, to.1 as i32),
                        rc: new,
                        old: cell.into_owned(),
                        edited: self.is_edited(here, row, col),
                    });
                }
            }
        }
        plan
    }

    /// Moves the cells of `sheet` as `shift` moves its lines, as they are
    /// stored. Cells of deleted lines, and cells pushed off the sheet, go.
    fn move_lines(&mut self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let data = &mut ws.sheet_data;
        let at = i32::try_from(shift.at).unwrap_or(i32::MAX);
        let place = |p: i32| -> Option<i32> {
            shift
                .line(u32::try_from(p).ok()?)
                .and_then(|q| i32::try_from(q).ok())
        };
        if shift.is_cells() {
            return self.move_cells_of(sheet, shift);
        }
        // The anchor of an array's cell moves with it.
        let fix = |cell: Cell| -> Cell {
            match cell {
                Cell::SpillCell { s, a, v } => {
                    let a = match shift.axis {
                        Axis::Rows => (place(a.0).unwrap_or(a.0), a.1),
                        Axis::Cols => (a.0, place(a.1).unwrap_or(a.1)),
                    };
                    Cell::SpillCell { s, a, v }
                }
                other => other,
            }
        };
        match shift.axis {
            Axis::Rows => {
                let mut rows = data.rows();
                rows.retain(|&r| r >= at);
                if shift.insert {
                    rows.reverse();
                }
                for r in rows {
                    let cells: Vec<(i32, Cell)> = data
                        .cells_in_row(r)
                        .into_iter()
                        .map(|(c, cell)| (c, fix(cell.into_owned())))
                        .collect();
                    data.remove_row(r);
                    if let Some(to) = place(r) {
                        data.set_row(to, cells);
                    }
                }
            }
            Axis::Cols => {
                for r in data.rows() {
                    let cells = data.cells_in_row(r);
                    if cells.last().is_none_or(|(c, _)| *c < at) {
                        continue;
                    }
                    let moved: Vec<(i32, Cell)> = cells
                        .into_iter()
                        .filter_map(|(c, cell)| place(c).map(|to| (to, fix(cell.into_owned()))))
                        .collect();
                    data.set_row(r, moved);
                }
            }
        }
        Ok(())
    }

    /// As [`IronCalcEngine::move_lines`], when only cells shift.
    fn move_cells_of(&mut self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        let place = |r: i32, c: i32| -> Option<(i32, i32)> {
            let (r, c) = shift.cell(u32::try_from(r).ok()?, u32::try_from(c).ok()?)?;
            Some((i32::try_from(r).ok()?, i32::try_from(c).ok()?))
        };
        let reach = shift.reach();
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let data = &mut ws.sheet_data;
        let mut moving = Vec::new();
        for r in data.rows() {
            if !(reach.top..=reach.bottom).contains(&crate::to_u32(r)) {
                continue;
            }
            for (c, cell) in data.cells_in_row(r) {
                if (reach.left..=reach.right).contains(&crate::to_u32(c)) {
                    moving.push((r, c, cell.into_owned()));
                }
            }
        }
        self.remove_cells(sheet, moving.iter().map(|&(r, c, _)| (r, c)))?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        for (r, c, cell) in moving {
            let Some((r, c)) = place(r, c) else {
                continue;
            };
            let cell = match cell {
                Cell::SpillCell { s, a, v } => Cell::SpillCell {
                    s,
                    a: place(a.0, a.1).unwrap_or(a),
                    v,
                },
                other => other,
            };
            ws.sheet_data.set_cell(r, c, cell);
        }
        Ok(())
    }

    /// Dynamic array formulas of `sheet` lose their spilled cells (the next
    /// recalculation spills them again where they now are).
    pub(crate) fn reset_spills(&mut self, sheet: u32) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let mut anchors = Vec::new();
        let mut spilled = Vec::new();
        for (r, c, cell) in ws.sheet_data.cells() {
            match &*cell {
                Cell::ArrayFormula {
                    kind: ArrayKind::Dynamic,
                    ..
                } => anchors.push((r, c)),
                Cell::SpillCell { a, .. } => spilled.push((r, c, *a)),
                _ => {}
            }
        }
        let dynamic: HashSet<(i32, i32)> = anchors.iter().copied().collect();
        for (r, c, a) in spilled {
            if dynamic.contains(&a) {
                ws.sheet_data.remove_cell(r, c);
            }
        }
        for (r, c) in anchors {
            if let Some(Cell::ArrayFormula { f, s, .. }) = ws.cell(r, c).as_deref().cloned() {
                ws.sheet_data.set_cell(
                    r,
                    c,
                    Cell::ArrayFormula {
                        f,
                        s,
                        r: (1, 1),
                        kind: ArrayKind::Dynamic,
                        v: FormulaValue::Unevaluated,
                    },
                );
            }
        }
        Ok(())
    }

    /// Gives the cell at `to` of `sheet` the formula `rc` (IronCalc's
    /// relative text), reusing the sheet's formula with that text when
    /// there is one.
    pub(crate) fn give_formula(
        &mut self,
        sheet: u32,
        to: (i32, i32),
        rc: &str,
        lookup: &mut HashMap<(u32, String), i32>,
    ) -> Result<(), CalcError> {
        let existing = match lookup.get(&(sheet, rc.to_owned())) {
            Some(f) => Some(*f),
            None => {
                let ws = self.model.workbook.worksheet(sheet)?;
                let found = ws
                    .shared_formulas
                    .iter()
                    .position(|t| t == rc)
                    .and_then(|i| i32::try_from(i).ok());
                if let Some(f) = found {
                    lookup.insert((sheet, rc.to_owned()), f);
                }
                found
            }
        };
        let ws = self.model.workbook.worksheet(sheet)?;
        let Some(current) = ws.cell(to.0, to.1).map(|c| c.into_owned()) else {
            return Ok(());
        };
        let f = match existing {
            Some(f) => f,
            None => {
                let refs = rc_refs(rc).unwrap_or_default();
                let at = (crate::to_u32(to.0), crate::to_u32(to.1));
                let Some(a1) = rc_to_a1(rc, &refs, at) else {
                    log::warn!("a moved formula couldn't be written again: {rc}");
                    return Ok(());
                };
                self.model
                    .update_cell_with_formula(sheet, to.0, to.1, format!("={a1}"))
                    .map_err(CalcError)?;
                let ws = self.model.workbook.worksheet(sheet)?;
                let Some(f) = ws.cell(to.0, to.1).and_then(|c| c.get_formula()) else {
                    return Ok(());
                };
                // Other cells may share it only if IronCalc kept the text
                // as relative as ours (a sheet's `#REF!` it keeps as typed,
                // A1 for this cell).
                let stored = usize::try_from(f)
                    .ok()
                    .and_then(|i| ws.shared_formulas.get(i));
                if stored.is_some_and(|t| t == rc) {
                    lookup.insert((sheet, rc.to_owned()), f);
                }
                f
            }
        };
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        ws.sheet_data
            .set_cell(to.0, to.1, with_formula(&current, f));
        Ok(())
    }

    /// Inserts or deletes lines of `sheet` as Excel does: cells move,
    /// formulas everywhere keep pointing at what they pointed at (`#REF!`
    /// when it is deleted, ranges grow and shrink), and so do merged
    /// cells, row and column sizes and formats, conditional formats,
    /// hyperlinks, notes, names and tables. Inserted lines take the format
    /// of the line before them.
    pub(crate) fn shift_lines(
        &mut self,
        sheet: u32,
        shift: LineShift,
    ) -> Result<LinesUndo, CalcError> {
        self.check_shift(sheet, &shift)?;
        let names = self.sheet_names_list();
        let target_name = names.get(sheet as usize).cloned().unwrap_or_default();
        let deleted = if shift.insert {
            None
        } else {
            let gone = |line: u32| shift.line(line).is_none();
            Some(match shift.axis {
                Axis::Rows if !shift.is_cells() => {
                    self.copy_rows_where(sheet, shift.area(), true, gone)?
                }
                _ => self.copy_cells(sheet, shift.area(), true)?,
            })
        };
        let plan = self.plan_rewrites(sheet, &shift, &names);
        let ws = self.model.workbook.worksheet(sheet)?;
        let sheet_id = ws.sheet_id;
        let mut undo = LinesUndo {
            sheet,
            shift: shift.clone(),
            deleted,
            rewritten: plan
                .iter()
                .map(|p| (p.sheet, p.from.0, p.from.1, p.old.clone(), p.edited))
                .collect(),
            rows_gone: Vec::new(),
            cols: ws.cols.clone(),
            merged: ws.merged_cells.clone(),
            rules: self.rule_set(),
            links: ws.links.clone(),
            comments: ws.comments.clone(),
            names: self.model.workbook.defined_names.clone(),
            tables: self.model.workbook.tables.clone(),
            texts: Arc::clone(&self.formulas),
            rebuilt: false,
            filter: None,
        };
        self.reset_spills(sheet)?;
        self.move_lines(sheet, &shift)?;

        let mut lookup = HashMap::new();
        for p in &plan {
            self.give_formula(p.sheet, p.to, &p.rc, &mut lookup)?;
        }
        self.shift_records(sheet, &shift, &mut undo)?;
        let table_columns = self.shift_tables(sheet, &target_name, &shift)?;
        let names_before = self.model.workbook.defined_names.clone();
        for name in &mut self.model.workbook.defined_names {
            name.formula = shift_formula_text(&name.formula, "", &target_name, &shift);
        }
        if shift.insert {
            self.copy_formats_into(sheet, &shift)?;
        }
        // The texts kept from the file move too: moved formulas aren't edits.
        self.shift_edits(sheet, &shift, &names);

        self.changes.push(SheetChange::Lines {
            sheet_id,
            name: target_name,
            shift: shift.clone(),
            table_columns,
        });
        if names_before != self.model.workbook.defined_names
            || undo.tables != self.model.workbook.tables
        {
            self.rebuild()?;
            undo.rebuilt = true;
        } else {
            self.index_lines();
        }
        undo.filter = self.shift_filter(sheet, &shift)?;
        self.shift_rules(&names, sheet, &shift);
        self.shift_drawings(sheet, &shift);
        if let Some(page) = self.pages.get(&sheet_id).and_then(|p| p.shifted(&shift)) {
            self.pages.insert(sheet_id, Arc::new(page));
        }
        Ok(undo)
    }

    /// Moves the sheet's filter. When a column that filtered or the header
    /// row was deleted, the rows it hid show again.
    fn shift_filter(
        &mut self,
        sheet: u32,
        shift: &LineShift,
    ) -> Result<Option<FilterUndo>, CalcError> {
        let sheet_id = self.model.workbook.worksheet(sheet)?.sheet_id;
        let Some(old) = self.filters.get(&sheet_id).cloned() else {
            return Ok(None);
        };
        if !shift.covers_area(&old.area) {
            return Ok(None);
        }
        let (new, lost) = old.shifted(shift);
        if lost {
            // What it covers now, so that what it hid is found.
            let mut here = (*old).clone();
            if shift.axis == Axis::Rows {
                let (top, bottom) = shift.span(old.area.top, old.area.bottom).unwrap_or((2, 1));
                let header = u32::from(shift.line(old.area.top).is_none());
                (here.area.top, here.area.bottom) = (top - header, bottom);
            }
            self.filters.insert(sheet_id, Arc::new(here));
            let mut undo = self.put_filter(sheet, new)?;
            undo.set_filter(Some(old));
            return Ok(Some(undo));
        }
        match new {
            Some(f) => self.filters.insert(sheet_id, Arc::new(f)),
            None => self.filters.remove(&sheet_id),
        };
        Ok(Some(FilterUndo::only(sheet, sheet_id, old)))
    }

    /// Takes back [`IronCalcEngine::shift_lines`].
    pub(crate) fn unshift_lines(&mut self, undo: LinesUndo) -> Result<(), CalcError> {
        let LinesUndo {
            sheet,
            shift,
            deleted,
            rewritten,
            rows_gone,
            cols,
            merged,
            rules,
            links,
            comments,
            names,
            tables,
            texts,
            rebuilt,
            filter,
        } = undo;
        if let Some(filter) = filter {
            self.take_back_filter(filter)?;
        }
        let back = shift.inverse();
        self.reset_spills(sheet)?;
        self.move_lines(sheet, &back)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        if shift.axis == Axis::Rows && !shift.is_cells() {
            let rows = std::mem::take(&mut ws.rows);
            ws.rows = rows
                .into_iter()
                .filter_map(|mut r| {
                    r.r = i32::try_from(back.line(u32::try_from(r.r).ok()?)?).ok()?;
                    Some(r)
                })
                .chain(rows_gone)
                .collect();
            ws.rows.sort_by_key(|r| r.r);
        }
        ws.cols = cols;
        ws.merged_cells = merged;
        ws.links = links;
        ws.comments = comments;
        self.model.workbook.defined_names = names;
        self.model.workbook.tables = tables;
        self.put_rule_set(rules);
        if let Some(block) = &deleted {
            // The lines just opened up: there is nothing to clear.
            self.put_back(block)?;
        }
        let names = self.sheet_names_list();
        self.shift_edits(sheet, &back, &names);
        for (here, row, col, cell, edited) in rewritten {
            let ws = self.model.workbook.worksheet_mut(here)?;
            ws.sheet_data.set_cell(row, col, cell);
            self.set_edited(here, row, col, edited);
        }
        self.formulas = texts;
        // The change is no longer made: what the file keeps stays put.
        if let Some(pos) = self
            .changes
            .iter()
            .rposition(|c| matches!(c, SheetChange::Lines { shift: s, .. } if *s == shift))
        {
            self.changes.remove(pos);
        }
        if rebuilt {
            self.rebuild()
        } else {
            self.index_lines();
            Ok(())
        }
    }

    /// Moves the sheet's records of rows and columns, merged cells,
    /// hyperlinks and notes.
    fn shift_records(
        &mut self,
        sheet: u32,
        shift: &LineShift,
        undo: &mut LinesUndo,
    ) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let line =
            |p: i32| -> Option<i32> { i32::try_from(shift.line(u32::try_from(p).ok()?)?).ok() };
        let span = |a: i32, b: i32| -> Option<(i32, i32)> {
            let (f, l) = shift.span(u32::try_from(a).ok()?, u32::try_from(b).ok()?)?;
            Some((i32::try_from(f).ok()?, i32::try_from(l).ok()?))
        };
        match shift.axis {
            _ if shift.is_cells() => {}
            Axis::Rows => {
                let rows = std::mem::take(&mut ws.rows);
                let mut kept = Vec::with_capacity(rows.len());
                for mut r in rows {
                    match line(r.r) {
                        Some(to) => {
                            r.r = to;
                            kept.push(r);
                        }
                        None => undo.rows_gone.push(r),
                    }
                }
                ws.rows = kept;
            }
            Axis::Cols => {
                let cols = std::mem::take(&mut ws.cols);
                ws.cols = cols
                    .into_iter()
                    .filter_map(|mut c| {
                        let to_the_end = c.max >= MAX_COLS as i32;
                        let (min, max) = span(c.min, c.max)?;
                        c.min = min;
                        // A format reaching the sheet's last column still
                        // does after a deletion, as in Excel.
                        c.max = if to_the_end { MAX_COLS as i32 } else { max };
                        Some(c)
                    })
                    .collect();
            }
        }
        let merged = std::mem::take(&mut ws.merged_cells);
        ws.merged_cells = merged
            .into_iter()
            .filter_map(|mut m| {
                // Merged cells that are pulled apart are merged no more.
                if shift.pulls(&CellArea {
                    top: crate::to_u32(m.row),
                    left: crate::to_u32(m.column),
                    bottom: crate::to_u32(m.last_row()),
                    right: crate::to_u32(m.last_column()),
                }) {
                    return None;
                }
                match shift.axis {
                    Axis::Rows
                        if !shift
                            .covers(crate::to_u32(m.column), crate::to_u32(m.last_column())) => {}
                    Axis::Cols
                        if !shift.covers(crate::to_u32(m.row), crate::to_u32(m.last_row())) => {}
                    Axis::Rows => {
                        let (f, l) = span(m.row, m.last_row())?;
                        m.row = f;
                        m.height = l - f + 1;
                    }
                    Axis::Cols => {
                        let (f, l) = span(m.column, m.last_column())?;
                        m.column = f;
                        m.width = l - f + 1;
                    }
                }
                (m.width > 1 || m.height > 1).then_some(m)
            })
            .collect();
        let links = std::mem::take(&mut ws.links);
        ws.links = links
            .into_iter()
            .filter_map(|((r, c), link)| {
                let (r, c) = shift.cell(u32::try_from(r).ok()?, u32::try_from(c).ok()?)?;
                Some(((i32::try_from(r).ok()?, i32::try_from(c).ok()?), link))
            })
            .collect();
        let comments = std::mem::take(&mut ws.comments);
        ws.comments = comments
            .into_iter()
            .filter_map(|mut c| {
                let moved = shift_reference(&c.cell_ref, shift)?;
                if moved.ends_with("#REF!") {
                    return None;
                }
                c.cell_ref = moved;
                Some(c)
            })
            .collect();
        Ok(())
    }

    /// Moves the tables of the sheet; columns inserted inside a table get
    /// a header (`Column1`), as Excel names them. Returns those columns.
    fn shift_tables(
        &mut self,
        sheet: u32,
        sheet_name: &str,
        shift: &LineShift,
    ) -> Result<Vec<(String, u32, String)>, CalcError> {
        let mut added = Vec::new();
        let mut headers = Vec::new();
        let tables = std::mem::take(&mut self.model.workbook.tables);
        let mut kept = HashMap::with_capacity(tables.len());
        for (key, mut table) in tables {
            if !table.sheet_name.eq_ignore_ascii_case(sheet_name) {
                kept.insert(key, table);
                continue;
            }
            let Some(area) = table_area(&table.reference) else {
                kept.insert(key, table);
                continue;
            };
            let Some(moved) = shift_sqref(&table.reference, shift) else {
                // All of it deleted: Excel deletes the table.
                continue;
            };
            if shift.axis == Axis::Cols && shift.covers_area(&area) {
                let (left, right) = (area.left, area.right);
                if shift.insert && left < shift.at && shift.at <= right {
                    let place = shift.at - left;
                    for k in 0..shift.count {
                        let name = free_column_name(&table.columns);
                        let id = table.columns.iter().map(|c| c.id).max().unwrap_or(0) + 1;
                        let at = usize::try_from(place + k).unwrap_or(usize::MAX);
                        table.columns.insert(
                            at.min(table.columns.len()),
                            TableColumn {
                                id,
                                name: name.clone(),
                                totals_row_label: None,
                                header_row_dxf_id: None,
                                data_dxf_id: None,
                                totals_row_dxf_id: None,
                                totals_row_function: None,
                            },
                        );
                        if table.header_row_count > 0 {
                            headers.push((area.top, shift.at + k, name.clone()));
                        }
                        added.push((table.name.clone(), place + k, name));
                    }
                } else if !shift.insert {
                    let first = shift.at.max(left);
                    let last = shift.last().min(right);
                    if first <= last {
                        let from = usize::try_from(first - left).unwrap_or(0);
                        let to = usize::try_from(last - left + 1).unwrap_or(0);
                        if from < to && to <= table.columns.len() {
                            table.columns.drain(from..to);
                        }
                    }
                }
            }
            table.reference = moved;
            kept.insert(key, table);
        }
        self.model.workbook.tables = kept;
        for (row, col, name) in headers {
            let (r, c) = crate::coords(row, col)?;
            let style = self.style_at(sheet, r, c);
            self.model
                .set_user_input(sheet, r, c, name)
                .map_err(CalcError)?;
            let ws = self.model.workbook.worksheet_mut(sheet)?;
            if let Some(cell) = ws.sheet_data.cell_mut(r, c) {
                cell.set_style(i32::try_from(style).unwrap_or(0));
            }
        }
        Ok(added)
    }

    /// Inserted lines take the format of the line before them (Excel's
    /// "Format Same As Above / Left"): its row or column record (format and
    /// size) and its cells' formats.
    fn copy_formats_into(&mut self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        if shift.at <= 1 {
            return Ok(());
        }
        if shift.is_cells() {
            return self.copy_cell_formats(sheet, shift);
        }
        let before = i32::try_from(shift.at - 1).unwrap_or(1);
        let first = i32::try_from(shift.at).unwrap_or(1);
        let last = i32::try_from(shift.last()).unwrap_or(1);
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        match shift.axis {
            Axis::Rows => {
                if let Some(record) = ws.rows.iter().find(|r| r.r == before).cloned()
                    && (record.custom_format || record.custom_height)
                {
                    for r in first..=last {
                        ws.rows.push(Row {
                            r,
                            hidden: false,
                            ..record.clone()
                        });
                    }
                    ws.rows.sort_by_key(|r| r.r);
                }
                let styles: Vec<(i32, i32)> = ws
                    .sheet_data
                    .cells_in_row(before)
                    .into_iter()
                    .map(|(c, cell)| (c, cell.get_style()))
                    .filter(|&(_, s)| s != 0)
                    .collect();
                if !styles.is_empty() {
                    for r in first..=last {
                        ws.sheet_data
                            .set_row(r, styles.iter().map(|&(c, s)| (c, Cell::EmptyCell { s })));
                    }
                }
            }
            Axis::Cols => {
                let covered = ws.cols.iter().any(|c| c.min <= first && first <= c.max);
                if !covered
                    && let Some(record) = ws
                        .cols
                        .iter()
                        .find(|c| c.min <= before && before <= c.max)
                        .cloned()
                {
                    ws.cols.push(Col {
                        min: first,
                        max: last,
                        hidden: false,
                        ..record
                    });
                    ws.cols.sort_by_key(|c| c.min);
                }
                let mut styled = Vec::new();
                for r in ws.sheet_data.rows() {
                    if let Some(cell) = ws.sheet_data.cell(r, before)
                        && cell.get_style() != 0
                    {
                        styled.push((r, cell.get_style()));
                    }
                }
                for (r, s) in styled {
                    for c in first..=last {
                        ws.sheet_data.set_cell(r, c, Cell::EmptyCell { s });
                    }
                }
            }
        }
        Ok(())
    }

    /// As [`IronCalcEngine::copy_formats_into`], when only cells shift.
    fn copy_cell_formats(&mut self, sheet: u32, shift: &LineShift) -> Result<(), CalcError> {
        let new = shift.area();
        let before = match shift.axis {
            Axis::Rows => CellArea {
                top: new.top - 1,
                bottom: new.top - 1,
                ..new
            },
            Axis::Cols => CellArea {
                left: new.left - 1,
                right: new.left - 1,
                ..new
            },
        };
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let data = &mut ws.sheet_data;
        let mut styled = Vec::new();
        for r in data.rows() {
            if !(before.top..=before.bottom).contains(&crate::to_u32(r)) {
                continue;
            }
            for (c, cell) in data.cells_in_row(r) {
                if (before.left..=before.right).contains(&crate::to_u32(c)) && cell.get_style() != 0
                {
                    styled.push((r, c, cell.get_style()));
                }
            }
        }
        for (r, c, s) in styled {
            for k in 1..=i32::try_from(shift.count).unwrap_or(0) {
                let (r, c) = match shift.axis {
                    Axis::Rows => (r + k, c),
                    Axis::Cols => (r, c + k),
                };
                data.set_cell(r, c, Cell::EmptyCell { s });
            }
        }
        Ok(())
    }

    /// Moves the sheet's record of edited cells and its formula texts from
    /// the file with its lines; the texts of other sheets' formulas follow
    /// the lines they point at (`names`: every sheet's name). A kept text
    /// stays as the file wrote it (Excel's parentheses, …), so a moved
    /// formula needn't count as edited.
    fn shift_edits(&mut self, sheet: u32, shift: &LineShift, names: &[String]) {
        let name = names.get(sheet as usize).map_or("", String::as_str);
        let place = |(r, c): (i32, i32)| -> Option<(i32, i32)> {
            let (r, c) = shift.cell(u32::try_from(r).ok()?, u32::try_from(c).ok()?)?;
            Some((i32::try_from(r).ok()?, i32::try_from(c).ok()?))
        };
        if let Some(cells) = self.edited.get_mut(sheet as usize)
            && !cells.is_empty()
        {
            let old = std::mem::take(cells);
            *cells = old.into_iter().filter_map(place).collect();
        }
        if !self
            .formulas
            .iter()
            .any(|f| !f.texts.is_empty() || !f.groups.is_empty())
        {
            return;
        }
        let all = Arc::make_mut(&mut self.formulas);
        for (index, kept) in all.iter_mut().enumerate() {
            let here = names.get(index).map_or("", String::as_str);
            if index == sheet as usize {
                let old = std::mem::take(&mut kept.texts);
                kept.texts = old
                    .into_iter()
                    .filter_map(|(at, text)| {
                        Some((place(at)?, shift_formula_text(&text, name, name, shift)))
                    })
                    .collect();
                let groups = std::mem::take(&mut kept.groups);
                kept.groups = groups
                    .into_iter()
                    .filter_map(|mut g| {
                        let (r1, c1, r2, c2) = g.range;
                        if shift.is_cells() {
                            let all = CellArea {
                                top: crate::to_u32(r1),
                                left: crate::to_u32(c1),
                                bottom: crate::to_u32(r2),
                                right: crate::to_u32(c2),
                            };
                            if !shift.covers_area(&all) {
                                // Pulled apart, they share no text; else it
                                // stays, with its references moved.
                                let apart = crate::rules::overlap(&all, &shift.reach()).is_some();
                                g.text = shift_formula_text(&g.text, name, name, shift);
                                return (!apart).then_some(g);
                            }
                        }
                        g.anchor = place(g.anchor)?;
                        let span = |a: i32, b: i32| -> Option<(i32, i32)> {
                            let (f, l) =
                                shift.span(u32::try_from(a).ok()?, u32::try_from(b).ok()?)?;
                            Some((i32::try_from(f).ok()?, i32::try_from(l).ok()?))
                        };
                        g.range = match shift.axis {
                            Axis::Rows => {
                                let (f, l) = span(r1, r2)?;
                                (f, c1, l, c2)
                            }
                            Axis::Cols => {
                                let (f, l) = span(c1, c2)?;
                                (r1, f, r2, l)
                            }
                        };
                        g.text = shift_formula_text(&g.text, name, name, shift);
                        Some(g)
                    })
                    .collect();
            } else {
                // Only a reference to another sheet can point at it.
                for text in kept.texts.values_mut() {
                    if text.contains('!') {
                        *text = shift_formula_text(text, here, name, shift);
                    }
                }
                for g in &mut kept.groups {
                    if g.text.contains('!') {
                        g.text = shift_formula_text(&g.text, here, name, shift);
                    }
                }
            }
            // The cells sharing a formula hold it as its anchor now does
            // (the writer shares it only with the cells that still match).
            let Some(ws) = self.model.workbook.worksheets.get(index) else {
                continue;
            };
            for g in &mut kept.groups {
                let rc = ws
                    .cell(g.anchor.0, g.anchor.1)
                    .and_then(|c| c.get_formula())
                    .and_then(|f| usize::try_from(f).ok())
                    .and_then(|f| ws.shared_formulas.get(f));
                if let Some(rc) = rc
                    && *rc != g.rc
                {
                    g.rc = rc.clone();
                }
            }
        }
    }

    /// Hides or shows lines; returns the ones that changed (for undo).
    pub(crate) fn set_lines_hidden(
        &mut self,
        sheet: u32,
        axis: Axis,
        lines: &[(u32, u32)],
        hidden: bool,
    ) -> Result<Vec<(u32, u32)>, CalcError> {
        for &(first, last) in lines {
            if first == 0 || last > axis.max() || first > last {
                return Err(CalcError(format!(
                    "lines {first}..{last} are outside the sheet"
                )));
            }
        }
        let default_height = default_row_height()?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let mut changed: Vec<(u32, u32)> = Vec::new();
        let mut note = |p: u32| match changed.last_mut() {
            Some((_, l)) if *l + 1 == p => *l = p,
            _ => changed.push((p, p)),
        };
        match axis {
            Axis::Rows => {
                // By row number: hiding many rows stays quick.
                let mut records: std::collections::BTreeMap<i32, Row> =
                    std::mem::take(&mut ws.rows)
                        .into_iter()
                        .map(|r| (r.r, r))
                        .collect();
                for &(first, last) in lines {
                    for p in first..=last {
                        let r = i32::try_from(p).unwrap_or(1);
                        let record = records.entry(r).or_insert_with(|| Row {
                            r,
                            height: default_height,
                            custom_format: false,
                            custom_height: false,
                            s: 0,
                            hidden: false,
                        });
                        if record.hidden != hidden {
                            record.hidden = hidden;
                            note(p);
                        }
                    }
                }
                // A record that says nothing any more goes.
                ws.rows = records
                    .into_values()
                    .filter(|r| {
                        r.hidden || r.custom_format || r.custom_height || r.height != default_height
                    })
                    .collect();
            }
            Axis::Cols => {
                for &(first, last) in lines {
                    for p in first..=last {
                        let c = i32::try_from(p).unwrap_or(1);
                        let is = ws.cols.iter().any(|x| x.min <= c && c <= x.max && x.hidden);
                        if is != hidden {
                            ws.set_column_hidden(c, hidden).map_err(CalcError)?;
                            note(p);
                        }
                    }
                }
            }
        }
        self.index_lines();
        Ok(changed)
    }

    /// The hidden lines of a sheet, sorted.
    pub(crate) fn hidden_lines(&self, sheet: u32, axis: Axis) -> Vec<u32> {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return Vec::new();
        };
        hidden_in(ws, axis)
    }

    // ----- Sheets ---------------------------------------------------------

    /// A sheet name Excel accepts, or the message Excel gives.
    pub(crate) fn check_sheet_name(
        &self,
        name: &str,
        except: Option<u32>,
    ) -> Result<(), CalcError> {
        let bad = |m: &str| Err(CalcError(m.to_owned()));
        if name.trim().is_empty() {
            return bad("The sheet name can't be blank.");
        }
        if name.chars().count() > 31 {
            return bad("The sheet name can't be longer than 31 characters.");
        }
        if name
            .chars()
            .any(|c| matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
        {
            return bad("The sheet name can't contain any of these characters: : \\ / ? * [ ]");
        }
        if name.starts_with('\'') || name.ends_with('\'') {
            return bad("The sheet name can't begin or end with an apostrophe.");
        }
        if name.eq_ignore_ascii_case("History") {
            return bad("\"History\" is a name Excel reserves; choose another one.");
        }
        let taken = self
            .model
            .workbook
            .worksheets
            .iter()
            .enumerate()
            .any(|(i, ws)| {
                Some(u32::try_from(i).unwrap_or(u32::MAX)) != except
                    && ws.get_name().to_lowercase() == name.to_lowercase()
            });
        if taken {
            return bad("That name is already taken. Try a different one.");
        }
        Ok(())
    }

    /// The name Excel gives a new sheet: `Sheet` and the first number no
    /// sheet has.
    pub(crate) fn new_sheet_name(&self) -> String {
        let names: HashSet<String> = self
            .sheet_names_list()
            .iter()
            .map(|n| n.to_lowercase())
            .collect();
        let mut n = 1;
        loop {
            let name = format!("Sheet{n}");
            if !names.contains(&name.to_lowercase()) {
                return name;
            }
            n += 1;
        }
    }

    /// Adds an empty sheet at `index`; returns its place.
    pub(crate) fn add_sheet(&mut self, index: u32, name: &str) -> Result<u32, CalcError> {
        self.check_sheet_name(name, None)?;
        let index = index.min(self.sheet_count());
        let mut spare = Model::new_empty("Book1", "en", "UTC", "en")?;
        let mut worksheet = spare.workbook.worksheets.remove(0);
        worksheet.name = name.to_owned();
        self.max_sheet_id = self.max_sheet_id.max(
            self.model
                .workbook
                .worksheets
                .iter()
                .map(|w| w.sheet_id)
                .max()
                .unwrap_or(0),
        );
        self.max_sheet_id += 1;
        worksheet.sheet_id = self.max_sheet_id;
        self.insert_worksheet(index, Box::new(worksheet), None, HashSet::new())?;
        Ok(index)
    }

    /// Puts `worksheet` at `index` with what the engine keeps for it.
    fn insert_worksheet(
        &mut self,
        index: u32,
        worksheet: Box<Worksheet>,
        texts: Option<SheetFormulas>,
        edited: HashSet<(i32, i32)>,
    ) -> Result<(), CalcError> {
        let at = usize::try_from(index).unwrap_or(usize::MAX);
        let count = self.model.workbook.worksheets.len();
        if at > count {
            return Err(CalcError(format!("there is no place {index} for a sheet")));
        }
        self.model.workbook.worksheets.insert(at, *worksheet);
        let formulas = Arc::make_mut(&mut self.formulas);
        if !formulas.is_empty() || texts.is_some() {
            formulas.resize_with(count, SheetFormulas::default);
            formulas.insert(at, texts.unwrap_or_default());
        }
        if !self.edited.is_empty() || !edited.is_empty() {
            self.edited.resize_with(count, HashSet::new);
            self.edited.insert(at, edited);
        }
        self.rebuild()
    }

    /// Deletes the sheet at `index`. Formulas and names pointing at it
    /// become `#REF!`, as in Excel.
    pub(crate) fn remove_sheet(&mut self, index: u32) -> Result<SheetUndo, CalcError> {
        let visible = self
            .model
            .workbook
            .worksheets
            .iter()
            .enumerate()
            .filter(|(i, w)| {
                u32::try_from(*i).ok() != Some(index) && w.state == SheetState::Visible
            })
            .count();
        if visible == 0 {
            return Err(CalcError(
                "A workbook must contain at least one visible worksheet.".to_owned(),
            ));
        }
        let at = usize::try_from(index).unwrap_or(usize::MAX);
        let names = self.sheet_names_list();
        let Some(name) = names.get(at).cloned() else {
            return Err(CalcError(format!("there is no sheet {index}")));
        };
        // Formulas of the other sheets that point at it.
        let mut plan: Vec<(u32, i32, i32, String, Cell, bool)> = Vec::new();
        for (i, ws) in self.model.workbook.worksheets.iter().enumerate() {
            if i == at {
                continue;
            }
            let here = u32::try_from(i).unwrap_or(u32::MAX);
            let mut facts: HashMap<i32, Option<String>> = HashMap::new();
            for (row, col, cell) in ws.sheet_data.cells() {
                let Some(f) = cell.get_formula() else {
                    continue;
                };
                let new = facts
                    .entry(f)
                    .or_insert_with(|| {
                        let rc = ws.shared_formulas.get(usize::try_from(f).ok()?)?;
                        removed_rc(rc, &rc_refs(rc)?, &name)
                    })
                    .clone();
                if let Some(new) = new {
                    plan.push((
                        here,
                        row,
                        col,
                        new,
                        cell.into_owned(),
                        self.is_edited(here, row, col),
                    ));
                }
            }
        }
        let names_before = self.model.workbook.defined_names.clone();
        let tables_before = self.model.workbook.tables.clone();
        let worksheet = self.model.workbook.worksheets.remove(at);
        let sheet_id = worksheet.sheet_id;
        // Its id isn't given to a new sheet (what the file kept for it).
        self.max_sheet_id = self.max_sheet_id.max(sheet_id);
        self.model
            .workbook
            .defined_names
            .retain(|n| n.sheet_id != Some(sheet_id));
        for n in &mut self.model.workbook.defined_names {
            n.formula = remove_sheet_in_formula(&n.formula, &name);
        }
        self.model
            .workbook
            .tables
            .retain(|_, t| !t.sheet_name.eq_ignore_ascii_case(&name));
        let texts = if at < self.formulas.len() {
            Some(Arc::make_mut(&mut self.formulas).remove(at))
        } else {
            None
        };
        let edited = if at < self.edited.len() {
            self.edited.remove(at)
        } else {
            HashSet::new()
        };
        if let Err(err) = self.rebuild() {
            log::error!("removing sheet {name}: {err}");
            return Err(err);
        }
        let mut lookup = HashMap::new();
        let mut rewritten = Vec::with_capacity(plan.len());
        for (here, row, col, rc, old, edited) in plan {
            let now = if here > index { here - 1 } else { here };
            self.give_formula(now, (row, col), &rc, &mut lookup)?;
            self.set_edited(now, row, col, true);
            rewritten.push((here, row, col, old, edited));
        }
        let rules = self.rule_set();
        self.conds.remove(&sheet_id);
        self.valids.remove(&sheet_id);
        self.drawings.remove(&sheet_id);
        self.pages.remove(&sheet_id);
        self.change_rule_formulas(&|f| remove_sheet_in_formula(f, &name));
        self.changes.push(SheetChange::Removed { sheet_id, name });
        Ok(SheetUndo {
            rules,
            index,
            worksheet: Box::new(worksheet),
            texts,
            edited,
            names: names_before,
            tables: tables_before,
            rewritten,
        })
    }

    /// Takes back [`IronCalcEngine::remove_sheet`].
    pub(crate) fn restore_sheet(&mut self, undo: SheetUndo) -> Result<(), CalcError> {
        let SheetUndo {
            index,
            worksheet,
            texts,
            edited,
            names,
            tables,
            rewritten,
            rules,
        } = undo;
        self.put_rule_set(rules);
        let sheet_id = worksheet.sheet_id;
        self.model.workbook.defined_names = names;
        self.model.workbook.tables = tables;
        self.insert_worksheet(index, worksheet, texts, edited)?;
        for (here, row, col, cell, edited) in rewritten {
            let ws = self.model.workbook.worksheet_mut(here)?;
            ws.sheet_data.set_cell(row, col, cell);
            self.set_edited(here, row, col, edited);
        }
        if let Some(pos) = self.changes.iter().rposition(
            |c| matches!(c, SheetChange::Removed { sheet_id: id, .. } if *id == sheet_id),
        ) {
            self.changes.remove(pos);
        }
        Ok(())
    }

    /// Renames the sheet at `index`; formulas, names and tables naming it
    /// follow. Returns the old name.
    pub(crate) fn rename_sheet_to(&mut self, index: u32, new: &str) -> Result<String, CalcError> {
        self.check_sheet_name(new, Some(index))?;
        let old = self
            .sheet_names_list()
            .get(index as usize)
            .cloned()
            .ok_or_else(|| CalcError(format!("there is no sheet {index}")))?;
        if old == new {
            return Ok(old);
        }
        for ws in &mut self.model.workbook.worksheets {
            for rc in &mut ws.shared_formulas {
                if let Some(refs) = rc_refs(rc)
                    && let Some(text) = renamed_rc(rc, &refs, &old, new)
                {
                    *rc = text;
                }
            }
        }
        for n in &mut self.model.workbook.defined_names {
            n.formula = rename_in_formula(&n.formula, &old, new);
        }
        for t in self.model.workbook.tables.values_mut() {
            if t.sheet_name.eq_ignore_ascii_case(&old) {
                t.sheet_name = new.to_owned();
            }
        }
        if let Some(texts) = self
            .formulas
            .iter()
            .any(|f| !f.texts.is_empty() || !f.groups.is_empty())
            .then(|| Arc::make_mut(&mut self.formulas))
        {
            for sheet in texts.iter_mut() {
                for text in sheet.texts.values_mut() {
                    *text = rename_in_formula(text, &old, new);
                }
                for g in &mut sheet.groups {
                    g.text = rename_in_formula(&g.text, &old, new);
                }
            }
        }
        self.change_rule_formulas(&|f| rename_in_formula(f, &old, new));
        let ws = self.model.workbook.worksheet_mut(index)?;
        ws.name = new.to_owned();
        let sheet_id = ws.sheet_id;
        self.changes.push(SheetChange::Renamed {
            sheet_id,
            old: old.clone(),
            new: new.to_owned(),
        });
        self.rebuild()?;
        Ok(old)
    }

    /// Moves the sheet at `from` to place `to`.
    pub(crate) fn move_sheet_to(&mut self, from: u32, to: u32) -> Result<(), CalcError> {
        let count = self.model.workbook.worksheets.len();
        let (f, t) = (from as usize, to as usize);
        if f >= count || t >= count {
            return Err(CalcError(format!("can't move sheet {from} to {to}")));
        }
        if f == t {
            return Ok(());
        }
        let ws = self.model.workbook.worksheets.remove(f);
        self.model.workbook.worksheets.insert(t, ws);
        if f < self.formulas.len() && t < self.formulas.len() {
            let formulas = Arc::make_mut(&mut self.formulas);
            let x = formulas.remove(f);
            formulas.insert(t, x);
        }
        if f < self.edited.len() && t < self.edited.len() {
            let x = self.edited.remove(f);
            self.edited.insert(t, x);
        }
        self.rebuild()
    }

    /// The tab color of a sheet (`RRGGBB` or a theme color), as stored.
    pub(crate) fn sheet_color(&self, index: u32) -> Option<SheetColor> {
        let ws = self.model.workbook.worksheet(index).ok()?;
        match &ws.color {
            Color::Rgb(rgb) => Some(SheetColor::Rgb(rgb.clone())),
            Color::Theme(i, tint) => Some(SheetColor::Theme(*i, *tint)),
            Color::None => None,
        }
    }

    pub(crate) fn set_sheet_color(
        &mut self,
        index: u32,
        color: Option<SheetColor>,
    ) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet_mut(index)?;
        ws.color = match color {
            Some(SheetColor::Rgb(rgb)) => Color::Rgb(rgb),
            Some(SheetColor::Theme(i, tint)) => Color::Theme(i, tint),
            None => Color::None,
        };
        Ok(())
    }

    pub(crate) fn sheet_hidden(&self, index: u32) -> bool {
        self.model
            .workbook
            .worksheet(index)
            .is_ok_and(|w| w.state != SheetState::Visible)
    }

    pub(crate) fn set_sheet_hidden(&mut self, index: u32, hidden: bool) -> Result<(), CalcError> {
        if hidden {
            let others = self
                .model
                .workbook
                .worksheets
                .iter()
                .enumerate()
                .filter(|(i, w)| {
                    u32::try_from(*i).ok() != Some(index) && w.state == SheetState::Visible
                })
                .count();
            if others == 0 {
                return Err(CalcError(
                    "A workbook must contain at least one visible worksheet.".to_owned(),
                ));
            }
        }
        let ws = self.model.workbook.worksheet_mut(index)?;
        ws.state = if hidden {
            SheetState::Hidden
        } else {
            SheetState::Visible
        };
        Ok(())
    }
}

/// A sheet tab's color.
#[derive(Debug, Clone, PartialEq)]
pub enum SheetColor {
    /// `FFRRGGBB` or `RRGGBB`.
    Rgb(String),
    /// A theme color and its tint.
    Theme(i32, f64),
}

/// The hidden lines of a worksheet, sorted.
fn hidden_in(ws: &ironcalc::base::types::Worksheet, axis: Axis) -> Vec<u32> {
    let mut out: Vec<u32> = match axis {
        Axis::Rows => ws
            .rows
            .iter()
            .filter(|r| r.hidden && r.r >= 1)
            .map(|r| crate::to_u32(r.r))
            .collect(),
        Axis::Cols => ws
            .cols
            .iter()
            .filter(|c| c.hidden)
            .flat_map(|c| crate::to_u32(c.min.max(1))..=crate::to_u32(c.max.max(1)))
            .collect(),
    };
    out.sort_unstable();
    out.dedup();
    out
}

/// Its hidden rows, and its hidden columns.
pub(crate) fn hidden_of(ws: &ironcalc::base::types::Worksheet) -> (Vec<u32>, Vec<u32>) {
    (hidden_in(ws, Axis::Rows), hidden_in(ws, Axis::Cols))
}

/// The height IronCalc gives a row record it makes (its constant is
/// private): read from a row it makes.
fn default_row_height() -> Result<f64, CalcError> {
    static HEIGHT: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    if let Some(h) = HEIGHT.get() {
        return Ok(*h);
    }
    let mut spare = Model::new_empty("Book1", "en", "UTC", "en")?;
    let ws = spare.workbook.worksheet_mut(0)?;
    ws.set_row_hidden(1, true).map_err(CalcError)?;
    let h = ws.rows.first().map_or(15.0, |r| r.height);
    Ok(*HEIGHT.get_or_init(|| h))
}

/// The cells of a table's reference (`A1:D20`).
fn array_area(r: i32, c: i32, w: i32, h: i32) -> CellArea {
    let (top, left) = (crate::to_u32(r), crate::to_u32(c));
    CellArea {
        top,
        left,
        bottom: top + crate::to_u32(h).max(1) - 1,
        right: left + crate::to_u32(w).max(1) - 1,
    }
}

fn table_area(reference: &str) -> Option<CellArea> {
    let mut parts = reference.split(':');
    let a = parse_part(parts.next()?)?;
    let b = match parts.next() {
        Some(p) => parse_part(p)?,
        None => a,
    };
    Some(CellArea {
        top: a.row?.1,
        left: a.col?.1,
        bottom: b.row?.1,
        right: b.col?.1,
    })
}

/// `Column1`, `Column2`, … the first a table doesn't have.
fn free_column_name(columns: &[TableColumn]) -> String {
    let mut n = 1;
    loop {
        let name = format!("Column{n}");
        if !columns.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
            return name;
        }
        n += 1;
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;
    use crate::Engine;

    fn engine() -> IronCalcEngine {
        match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("no workbook: {err}"),
        }
    }

    fn set(e: &mut IronCalcEngine, sheet: u32, row: u32, col: u32, input: &str) {
        if let Err(err) = Engine::set_input(e, sheet, row, col, input) {
            panic!("set {row},{col}: {err}");
        }
    }

    fn content(e: &IronCalcEngine, sheet: u32, row: u32, col: u32) -> String {
        e.content(sheet, row, col)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn shown(e: &IronCalcEngine, sheet: u32, row: u32, col: u32) -> String {
        e.display_value(sheet, row, col)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn ok<T>(r: Result<T, CalcError>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn formulas_sharing_a_deleted_reference_keep_their_own_cells() {
        // Found against Excel on a real workbook: two cells sharing one
        // formula, both losing a reference to another sheet's deleted rows.
        let mut e = engine();
        ok(e.add_sheet(1, "Map M2"));
        let other = "'Map M2'";
        for row in 5..=8 {
            set(&mut e, 0, row, 2, &row.to_string());
            set(&mut e, 0, row, 3, &format!("=B{row}*{other}!C{}", row + 24));
        }
        ok(e.shift_lines(1, LineShift::delete(Axis::Rows, 30, 2)));
        assert_eq!(content(&e, 0, 5, 3), format!("=B5*{other}!C29"));
        assert_eq!(content(&e, 0, 6, 3), format!("=B6*{other}!#REF!"));
        assert_eq!(content(&e, 0, 7, 3), format!("=B7*{other}!#REF!"));
        assert_eq!(content(&e, 0, 8, 3), format!("=B8*{other}!C30"));
    }

    #[test]
    fn a_format_to_the_last_column_stays_there() {
        let mut e = engine();
        let ws = &mut e.model.workbook.worksheets[0];
        ws.cols.push(Col {
            min: 3,
            max: MAX_COLS as i32,
            width: 12.0,
            custom_width: false,
            hidden: false,
            style: Some(1),
        });
        let undo = ok(e.shift_lines(0, LineShift::delete(Axis::Cols, 2, 1)));
        let cols = &e.model.workbook.worksheets[0].cols;
        assert_eq!((cols[0].min, cols[0].max), (2, MAX_COLS as i32));
        ok(e.unshift_lines(undo));
        let cols = &e.model.workbook.worksheets[0].cols;
        assert_eq!((cols[0].min, cols[0].max), (3, MAX_COLS as i32));
    }

    /// Every cell's content of the first `rows` × `cols` of every sheet.
    fn picture(e: &IronCalcEngine, rows: u32, cols: u32) -> Vec<String> {
        let mut out = Vec::new();
        for s in 0..e.sheet_count() {
            for r in 1..=rows {
                for c in 1..=cols {
                    out.push(content(e, s, r, c));
                }
            }
        }
        out
    }

    fn sample() -> IronCalcEngine {
        let mut e = engine();
        for r in 1..=5 {
            set(&mut e, 0, r, 1, &r.to_string());
        }
        set(&mut e, 0, 1, 2, "=SUM(A1:A5)");
        set(&mut e, 0, 6, 3, "=A3*2");
        set(&mut e, 0, 7, 3, "=$A$4+A2");
        e.evaluate();
        e
    }

    #[test]
    fn inserting_rows_moves_cells_and_references() {
        let mut e = sample();
        let before = picture(&e, 9, 3);
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::insert(Axis::Rows, 2, 2),
        ));
        e.evaluate();
        assert_eq!(content(&e, 0, 1, 1), "1");
        assert_eq!(content(&e, 0, 2, 1), "");
        assert_eq!(content(&e, 0, 4, 1), "2");
        assert_eq!(content(&e, 0, 1, 2), "=SUM(A1:A7)");
        assert_eq!(content(&e, 0, 8, 3), "=A5*2");
        assert_eq!(content(&e, 0, 9, 3), "=$A$6+A4");
        assert_eq!(shown(&e, 0, 1, 2), "15");
        assert_eq!(shown(&e, 0, 8, 3), "6");
        ok(Engine::unshift_lines(&mut e, undo));
        e.evaluate();
        assert_eq!(picture(&e, 9, 3), before);
        assert_eq!(shown(&e, 0, 6, 3), "6");
        assert!(e.changes.is_empty());
    }

    #[test]
    fn deleting_rows_gives_ref_errors_like_excel() {
        let mut e = sample();
        let before = picture(&e, 9, 3);
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::delete(Axis::Rows, 3, 1),
        ));
        e.evaluate();
        assert_eq!(content(&e, 0, 3, 1), "4");
        assert_eq!(content(&e, 0, 1, 2), "=SUM(A1:A4)");
        assert_eq!(content(&e, 0, 5, 3), "=#REF!*2");
        assert_eq!(shown(&e, 0, 5, 3), "#REF!");
        assert_eq!(content(&e, 0, 6, 3), "=$A$3+A2");
        assert_eq!(shown(&e, 0, 1, 2), "12");
        ok(Engine::unshift_lines(&mut e, undo));
        e.evaluate();
        assert_eq!(picture(&e, 9, 3), before);
        assert_eq!(shown(&e, 0, 1, 2), "15");
    }

    #[test]
    fn columns_and_other_sheets_follow() {
        let mut e = sample();
        ok(Engine::add_sheet(&mut e, 1, "Data"));
        set(&mut e, 1, 1, 1, "=Sheet1!A5+Sheet1!C6");
        set(&mut e, 1, 2, 1, "=SUM(Sheet1!A:A)");
        e.evaluate();
        let before = picture(&e, 9, 4);
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::insert(Axis::Cols, 1, 1),
        ));
        e.evaluate();
        assert_eq!(content(&e, 0, 1, 3), "=SUM(B1:B5)");
        assert_eq!(content(&e, 0, 6, 4), "=B3*2");
        assert_eq!(content(&e, 1, 1, 1), "=Sheet1!B5+Sheet1!D6");
        assert_eq!(content(&e, 1, 2, 1), "=SUM(Sheet1!B:B)");
        assert_eq!(shown(&e, 1, 1, 1), "11");
        ok(Engine::unshift_lines(&mut e, undo));
        assert_eq!(picture(&e, 9, 4), before);
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::delete(Axis::Rows, 1, 2),
        ));
        assert_eq!(content(&e, 1, 1, 1), "=Sheet1!A3+Sheet1!C4");
        ok(Engine::unshift_lines(&mut e, undo));
        assert_eq!(picture(&e, 9, 4), before);
    }

    #[test]
    fn merges_rows_and_names_move() {
        let mut e = sample();
        ok(Engine::merge(
            &mut e,
            0,
            CellArea {
                top: 3,
                left: 2,
                bottom: 4,
                right: 3,
            },
        ));
        ok(Engine::set_row_height(&mut e, 0, 4, 30.0));
        e.model.workbook.defined_names.push(DefinedName {
            name: "Total".to_owned(),
            formula: "Sheet1!$A$2:$A$5".to_owned(),
            sheet_id: None,
        });
        ok(e.rebuild());
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::insert(Axis::Rows, 1, 1),
        ));
        assert_eq!(
            Engine::merged_areas(&e, 0),
            vec![CellArea {
                top: 4,
                left: 2,
                bottom: 5,
                right: 3
            }]
        );
        assert_eq!(ok(e.custom_row_heights(0)), vec![(5, 30.0)]);
        assert_eq!(
            e.model.workbook.defined_names[0].formula,
            "Sheet1!$A$3:$A$6"
        );
        ok(Engine::unshift_lines(&mut e, undo));
        assert_eq!(
            Engine::merged_areas(&e, 0),
            vec![CellArea {
                top: 3,
                left: 2,
                bottom: 4,
                right: 3
            }]
        );
        assert_eq!(ok(e.custom_row_heights(0)), vec![(4, 30.0)]);
        assert_eq!(
            e.model.workbook.defined_names[0].formula,
            "Sheet1!$A$2:$A$5"
        );
    }

    #[test]
    fn inserted_rows_take_the_format_above() {
        let mut e = engine();
        set(&mut e, 0, 2, 1, "x");
        let bold = ok(Engine::style_with(
            &mut e,
            0,
            &crate::style::FormatChange::Bold(true),
        ));
        ok(Engine::set_style_index(&mut e, 0, 2, 1, bold));
        ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::insert(Axis::Rows, 3, 2),
        ));
        assert_eq!(Engine::style_index(&e, 0, 3, 1), bold);
        assert_eq!(Engine::style_index(&e, 0, 4, 1), bold);
        assert_eq!(content(&e, 0, 3, 1), "");
    }

    #[test]
    fn table_references_give_their_cells() {
        let area = table_area("B2:D20");
        let cells = area.map(|a| (a.top, a.left, a.bottom, a.right));
        assert_eq!(cells, Some((2, 2, 20, 4)));
        assert!(engine().tables_of(0).is_empty());
    }

    #[test]
    fn many_blocks_of_rows_delete_at_once() {
        let build = || {
            let mut e = engine();
            for r in 1..=30 {
                set(&mut e, 0, r, 1, &r.to_string());
                set(&mut e, 0, r, 2, &format!("=A{r}*2+A$12"));
            }
            set(&mut e, 0, 3, 4, "=SUM(A4:A20)");
            set(&mut e, 0, 5, 4, "=A6+A21");
            set(&mut e, 0, 22, 4, "=SUM(A9:A10)");
            ok(Engine::set_row_height(&mut e, 0, 8, 40.0));
            ok(Engine::set_row_height(&mut e, 0, 21, 50.0));
            e.evaluate();
            e
        };
        let state = |e: &IronCalcEngine| {
            let cells: Vec<String> = (1..=32)
                .flat_map(|r| (1..=4).map(move |c| (r, c)))
                .map(|(r, c)| format!("{} {}", content(e, 0, r, c), shown(e, 0, r, c)))
                .collect();
            (cells, e.custom_row_heights(0))
        };
        let blocks = vec![(6, 6), (8, 10), (12, 13), (20, 20)];
        let (mut one, mut all) = (build(), build());
        let before = state(&all);
        for (a, b) in blocks.iter().rev() {
            ok(Engine::shift_lines(
                &mut one,
                0,
                LineShift::delete(Axis::Rows, *a, b - a + 1),
            ));
        }
        let undo = ok(Engine::shift_lines(
            &mut all,
            0,
            LineShift::delete_rows(blocks),
        ));
        one.evaluate();
        all.evaluate();
        assert_eq!(state(&all), state(&one));
        assert_eq!(content(&all, 0, 3, 4), "=SUM(A4:A13)");
        ok(Engine::unshift_lines(&mut all, undo));
        all.evaluate();
        assert_eq!(state(&all), before);
    }

    fn cells_of(text: &str, axis: Axis, insert: bool) -> LineShift {
        let area = table_area(text).unwrap_or_else(|| panic!("{text}"));
        LineShift::cells(axis, area, insert)
    }

    /// As Excel moved them (asked by script, M11).
    #[test]
    fn cells_shift_with_what_points_at_them() {
        let mut e = engine();
        for row in 1..=10 {
            for col in 1..=4 {
                set(&mut e, 0, row, col, &(row * 10 + col).to_string());
            }
        }
        let formulas = [
            "=SUM(B2:B8)",
            "=SUM(A2:C8)",
            "=B5",
            "=SUM(B4:B5)",
            "=SUM(B:B)",
            "=SUM(2:8)",
        ];
        for (row, f) in (1..).zip(formulas) {
            set(&mut e, 0, row, 6, f);
        }
        set(&mut e, 0, 9, 2, "=A9+B8");
        e.evaluate();
        let before = picture(&e, 12, 6);
        let texts = |e: &IronCalcEngine| -> Vec<String> {
            (1..=6).map(|row| content(e, 0, row, 6)).collect()
        };

        let down = ok(e.shift_lines(0, cells_of("B4:B5", Axis::Rows, true)));
        assert_eq!(
            texts(&e),
            [
                "=SUM(B2:B10)",
                "=SUM(A2:C8)",
                "=B7",
                "=SUM(B6:B7)",
                "=SUM(B:B)",
                "=SUM(2:8)"
            ]
        );
        assert_eq!(content(&e, 0, 4, 2), "");
        assert_eq!(content(&e, 0, 6, 2), "42");
        assert_eq!(content(&e, 0, 6, 3), "63", "the column beside it stays");
        assert_eq!(content(&e, 0, 11, 2), "=A9+B10");
        ok(e.unshift_lines(down));
        e.evaluate();
        assert_eq!(picture(&e, 12, 6), before);

        let up = ok(e.shift_lines(0, cells_of("B5:B5", Axis::Rows, false)));
        assert_eq!(
            texts(&e)[..4],
            ["=SUM(B2:B7)", "=SUM(A2:C8)", "=#REF!", "=SUM(B4:B4)"]
        );
        assert_eq!(content(&e, 0, 5, 2), "62");
        ok(e.unshift_lines(up));
        e.evaluate();
        assert_eq!(picture(&e, 12, 6), before);

        let right = ok(e.shift_lines(0, cells_of("B3:B4", Axis::Cols, true)));
        assert_eq!(content(&e, 0, 3, 3), "32");
        assert_eq!(content(&e, 0, 3, 7), "=B5");
        assert_eq!(content(&e, 0, 5, 2), "52");
        ok(e.unshift_lines(right));
        let left = ok(e.shift_lines(0, cells_of("A1:A1", Axis::Cols, false)));
        assert_eq!(content(&e, 0, 1, 5), "=SUM(B2:B8)");
        assert_eq!(content(&e, 0, 1, 1), "12");
        ok(e.unshift_lines(left));
        e.evaluate();
        assert_eq!(picture(&e, 12, 6), before);
    }

    #[test]
    fn inserted_cells_take_the_format_before_them_and_merges_come_apart() {
        let mut e = engine();
        let bold = ok(e.style_with(0, &crate::style::FormatChange::Bold(true)));
        ok(e.set_style_index(0, 3, 5, bold));
        ok(e.shift_lines(0, cells_of("E4:E5", Axis::Rows, true)));
        assert!(e.style_look(e.style_index(0, 5, 5)).font.bold);
        ok(e.merge(
            0,
            CellArea {
                top: 10,
                left: 2,
                bottom: 11,
                right: 3,
            },
        ));
        let undo = ok(e.shift_lines(0, cells_of("B2:B2", Axis::Rows, true)));
        assert!(e.merged_areas(0).is_empty());
        ok(e.unshift_lines(undo));
        assert_eq!(e.merged_areas(0).len(), 1);
        ok(e.shift_lines(0, cells_of("B2:C2", Axis::Rows, true)));
        assert_eq!(e.merged_areas(0)[0].top, 11);
        // Below the merged cells nothing comes apart.
        ok(e.shift_lines(0, cells_of("B20:B20", Axis::Rows, true)));
        assert_eq!(e.merged_areas(0).len(), 1);
    }

    #[test]
    fn refuses_what_excel_refuses() {
        let mut e = engine();
        set(&mut e, 0, MAX_ROWS, 1, "last");
        assert!(Engine::shift_lines(&mut e, 0, LineShift::insert(Axis::Rows, 1, 1)).is_err());
        assert!(Engine::shift_lines(&mut e, 0, LineShift::delete(Axis::Rows, 1, 1)).is_ok());
        assert!(Engine::shift_lines(&mut e, 0, LineShift::insert(Axis::Rows, 0, 1)).is_err());
    }

    #[test]
    fn a_million_rows_shift_quickly() {
        let mut e = engine();
        for r in (1..=200_000).step_by(1) {
            set(&mut e, 0, r, 1, "1");
        }
        set(&mut e, 0, 1, 2, "=SUM(A1:A200000)");
        let start = std::time::Instant::now();
        let undo = ok(Engine::shift_lines(
            &mut e,
            0,
            LineShift::insert(Axis::Rows, 2, 1),
        ));
        assert_eq!(content(&e, 0, 1, 2), "=SUM(A1:A200001)");
        ok(Engine::unshift_lines(&mut e, undo));
        assert!(
            start.elapsed().as_secs() < 20,
            "took {:?} even in a debug build",
            start.elapsed()
        );
    }

    #[test]
    fn sheets_add_rename_move_and_delete() {
        let mut e = sample();
        assert_eq!(e.new_sheet_name(), "Sheet2");
        ok(Engine::add_sheet(&mut e, 1, "Data"));
        set(&mut e, 0, 10, 1, "=Data!B2*2");
        set(&mut e, 1, 2, 2, "21");
        set(&mut e, 1, 3, 2, "=Sheet1!A1");
        e.evaluate();
        assert_eq!(shown(&e, 0, 10, 1), "42");
        // Excel's rules.
        assert!(e.check_sheet_name("sheet1", None).is_err());
        assert!(e.check_sheet_name("a/b", None).is_err());
        assert!(e.check_sheet_name("'x", None).is_err());
        assert!(e.check_sheet_name(&"x".repeat(32), None).is_err());
        assert!(e.check_sheet_name("Sheet1", Some(0)).is_ok());
        ok(Engine::rename_sheet(&mut e, 1, "My data"));
        assert_eq!(content(&e, 0, 10, 1), "='My data'!B2*2");
        ok(Engine::rename_sheet(&mut e, 0, "First"));
        assert_eq!(content(&e, 1, 3, 2), "=First!A1");
        ok(Engine::move_sheet(&mut e, 1, 0));
        assert_eq!(
            e.sheet_names(),
            vec!["My data".to_owned(), "First".to_owned()]
        );
        e.evaluate();
        assert_eq!(shown(&e, 1, 10, 1), "42");
        assert_eq!(content(&e, 0, 3, 2), "=First!A1");
        // Delete "My data": what points at it reads #REF!.
        let undo = ok(Engine::remove_sheet(&mut e, 0));
        e.evaluate();
        assert_eq!(e.sheet_names(), vec!["First".to_owned()]);
        assert_eq!(content(&e, 0, 10, 1), "=#REF!*2");
        assert_eq!(shown(&e, 0, 10, 1), "#REF!");
        assert!(
            Engine::remove_sheet(&mut e, 0).is_err(),
            "the last sheet stays"
        );
        ok(Engine::restore_sheet(&mut e, undo));
        e.evaluate();
        assert_eq!(content(&e, 1, 10, 1), "='My data'!B2*2");
        assert_eq!(shown(&e, 1, 10, 1), "42");
        // A new sheet doesn't take a deleted sheet's id.
        let ids: Vec<u32> = e
            .model
            .workbook
            .worksheets
            .iter()
            .map(|w| w.sheet_id)
            .collect();
        let undo = ok(Engine::remove_sheet(&mut e, 0));
        let _ = undo;
        ok(Engine::add_sheet(&mut e, 1, "New"));
        let new_id = e.model.workbook.worksheets[1].sheet_id;
        assert!(!ids.contains(&new_id), "{new_id} in {ids:?}");
    }

    #[test]
    fn hiding_lines() {
        let mut e = engine();
        let changed = ok(Engine::set_lines_hidden(
            &mut e,
            0,
            Axis::Rows,
            &[(2, 4), (6, 6)],
            true,
        ));
        assert_eq!(changed, vec![(2, 4), (6, 6)]);
        assert_eq!(Engine::hidden_lines(&e, 0, Axis::Rows), vec![2, 3, 4, 6]);
        let changed = ok(Engine::set_lines_hidden(
            &mut e,
            0,
            Axis::Rows,
            &[(1, 3)],
            false,
        ));
        assert_eq!(changed, vec![(2, 3)]);
        ok(Engine::set_lines_hidden(
            &mut e,
            0,
            Axis::Cols,
            &[(3, 4)],
            true,
        ));
        assert_eq!(Engine::hidden_lines(&e, 0, Axis::Cols), vec![3, 4]);
        assert!(Engine::set_sheet_hidden(&mut e, 0, true).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows_in(at: u32, n: u32) -> LineShift {
        LineShift::insert(Axis::Rows, at, n)
    }
    fn rows_out(at: u32, n: u32) -> LineShift {
        LineShift::delete(Axis::Rows, at, n)
    }

    #[test]
    fn lines_and_spans_move_like_excel() {
        let s = rows_in(5, 2);
        assert_eq!(s.line(4), Some(4));
        assert_eq!(s.line(5), Some(7));
        assert_eq!(s.span(3, 10), Some((3, 12)));
        assert_eq!(s.span(5, 10), Some((7, 12)));
        assert_eq!(
            s.span(1, MAX_ROWS),
            Some((1, MAX_ROWS)),
            "whole columns stay"
        );
        assert_eq!(s.line(MAX_ROWS), None);
        let d = rows_out(4, 2);
        assert_eq!(d.line(4), None);
        assert_eq!(d.line(6), Some(4));
        assert_eq!(d.span(3, 7), Some((3, 5)));
        assert_eq!(d.span(4, 5), None);
        assert_eq!(d.span(4, 7), Some((4, 5)));
        assert_eq!(d.span(1, 4), Some((1, 3)));
    }

    #[test]
    fn many_blocks_at_once_are_as_one_by_one() {
        let blocks = [(3, 3), (5, 8), (9, 9), (15, 20), (30, 31)];
        let all = LineShift::delete_rows(blocks.to_vec());
        assert_eq!((all.at, all.count, all.last()), (3, 14, 31));
        // From the last block up, as separate deletions.
        let one_by_one: Vec<LineShift> = blocks
            .iter()
            .rev()
            .map(|(a, b)| rows_out(*a, b - a + 1))
            .collect();
        for p in 1..40 {
            let mut at = Some(p);
            for s in &one_by_one {
                at = at.and_then(|p| s.line(p));
            }
            assert_eq!(all.line(p), at, "line {p}");
            if let Some(now) = at {
                assert_eq!(all.inverse().line(now), Some(p), "back to {p}");
            }
            for q in p..40 {
                let mut span = Some((p, q));
                for s in &one_by_one {
                    span = span.and_then(|(a, b)| s.span(a, b));
                }
                assert_eq!(all.span(p, q), span, "{p}..{q}");
                let gone = (p..=q).filter(|p| all.line(*p).is_none()).count();
                let part = gone > 0 && gone < (p..=q).count();
                assert_eq!(all.deletes_part(p, q), part, "{p}..{q}");
            }
        }
        assert_eq!(all.closed_at(17), 9);
        assert_eq!(LineShift::delete_rows(vec![(4, 4), (5, 5)]), rows_out(4, 2));
    }

    #[test]
    fn a1_references_move_like_excel() {
        let d = rows_out(4, 2);
        assert_eq!(shift_reference("A7", &d).as_deref(), Some("A5"));
        assert_eq!(shift_reference("$B$4", &d).as_deref(), Some("#REF!"));
        assert_eq!(
            shift_reference("Data!$A$3:B7", &d).as_deref(),
            Some("Data!$A$3:B5")
        );
        assert_eq!(
            shift_reference("Data!A4:A5", &d).as_deref(),
            Some("Data!#REF!")
        );
        assert_eq!(shift_reference("C:D", &d).as_deref(), Some("C:D"));
        assert_eq!(shift_reference("3:$9", &d).as_deref(), Some("3:$7"));
        let c = LineShift::insert(Axis::Cols, 2, 1);
        assert_eq!(shift_reference("A1:C3", &c).as_deref(), Some("A1:D3"));
        assert_eq!(shift_reference("$B:$B", &c).as_deref(), Some("$C:$C"));
        assert_eq!(shift_reference("5:5", &c).as_deref(), Some("5:5"));
        assert_eq!(
            shift_formula_text("=SUM(A1:A9)+Data!A9+'My x'!A9", "Sheet1", "Sheet1", &d),
            "=SUM(A1:A7)+Data!A9+'My x'!A9"
        );
        assert_eq!(
            shift_formula_text("Sheet1!$A$5", "", "Sheet1", &d),
            "Sheet1!#REF!"
        );
        assert_eq!(shift_sqref("A1:A3 B4 C9", &d).as_deref(), Some("A1:A3 C7"));
        assert_eq!(shift_sqref("B4:C5", &d), None);
    }

    #[test]
    fn sheet_names_in_formulas() {
        assert_eq!(quote_sheet("Data"), "Data");
        assert_eq!(quote_sheet("My sheet"), "'My sheet'");
        assert_eq!(quote_sheet("A1"), "'A1'");
        assert_eq!(quote_sheet("2024"), "'2024'");
        assert_eq!(quote_sheet("Bob's"), "'Bob''s'");
        assert_eq!(
            rename_in_formula("=Data!A1+'data'!B2+Other!C3", "Data", "My data"),
            "='My data'!A1+'My data'!B2+Other!C3"
        );
        assert_eq!(
            remove_sheet_in_formula("=SUM(Data!A1:B2)*2", "Data"),
            "=SUM(#REF!)*2"
        );
    }

    #[test]
    fn relative_texts_follow_the_shift() {
        let names = vec!["Sheet1".to_owned(), "Data".to_owned()];
        let rc = "R[-1]C[0]+R2C1+Data!R[0]C[1]+SUM(R1C[0]:R10C[0])";
        let refs = rc_refs(rc).unwrap_or_default();
        // A cell at row 5 moving to 7 when 2 rows go in at row 4.
        let s = rows_in(4, 2);
        let new = shifted_rc(rc, &refs, 0, (5, 2), (7, 2), 0, &s, &names);
        assert_eq!(
            new.as_deref(),
            Some("R[-1]C[0]+R2C1+Data!R[-2]C[1]+SUM(R1C[0]:R12C[0])")
        );
        // A cell above the insertion whose formula reads below it.
        let rc = "R[5]C[0]";
        let refs = rc_refs(rc).unwrap_or_default();
        assert_eq!(
            shifted_rc(rc, &refs, 0, (1, 1), (1, 1), 0, &s, &names).as_deref(),
            Some("R[7]C[0]")
        );
        // Nothing to change.
        assert_eq!(
            shifted_rc(rc, &refs, 0, (10, 1), (12, 1), 0, &s, &names),
            None
        );
        // Deleted: #REF!.
        let d = rows_out(6, 1);
        assert_eq!(
            shifted_rc(rc, &refs, 0, (1, 1), (1, 1), 0, &d, &names).as_deref(),
            Some("#REF!")
        );
        let rc = "Data!R6C1*2";
        let refs = rc_refs(rc).unwrap_or_default();
        assert_eq!(
            shifted_rc(rc, &refs, 0, (1, 1), (1, 1), 1, &d, &names).as_deref(),
            Some("Data!#REF!*2")
        );
        assert_eq!(
            rc_to_a1(
                "R[-1]C[0]+R2C1+SUM(R1C[0]:R12C[0])",
                &rc_refs("R[-1]C[0]+R2C1+SUM(R1C[0]:R12C[0])").unwrap_or_default(),
                (7, 2)
            )
            .as_deref(),
            Some("B6+$A$2+SUM(B$1:B$12)")
        );
        let rc = "'My x'!R1C1+Data!R2C2";
        let refs = rc_refs(rc).unwrap_or_default();
        assert_eq!(
            renamed_rc(rc, &refs, "data", "New one").as_deref(),
            Some("'My x'!R1C1+'New one'!R2C2")
        );
        assert_eq!(
            removed_rc(rc, &refs, "My x").as_deref(),
            Some("#REF!+Data!R2C2")
        );
    }
}
