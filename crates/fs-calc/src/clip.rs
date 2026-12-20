//! Copying and pasting blocks of cells inside the engine (M5).
//!
//! IronCalc keeps each sheet's formulas once, in a form relative to the
//! cell that holds them (`R[-1]C[0]`), and a cell only names its formula.
//! So a formula cell copied as it is to another cell of the same sheet
//! reads there exactly as Excel's copy makes it (`=A1` in B2 is `=B2` in
//! C3, `$A$1` stays, references pushed off the sheet become `#REF!`): a
//! paste writes cells without parsing anything, which keeps pasting a
//! million cells quick. Only a cut, whose formulas keep pointing where they
//! pointed, and a paste into another sheet need formula text.

use std::collections::HashMap;
use std::sync::Arc;

use ironcalc::base::expressions::parser::{Node, stringify::to_english_string};
use ironcalc::base::expressions::types::{Area, CellReferenceIndex, CellReferenceRC};
use ironcalc::base::types::{ArrayKind, Cell, FormulaValue, SpillValue, Worksheet};

use crate::cond::{CondCopy, CondRule};
use crate::drawing::Drawn;
use crate::rules::{RuleList, Ruled};
use crate::style::CellLook;
use crate::valid::{ValidCopy, Validation};
use crate::{
    CalcError, CellArea, IronCalcEngine, MAX_COLS, MAX_ROWS, coords, formula_references, to_u32,
};

/// Pictures aren't repeated over more copies of their cells than this (one
/// cell pasted over a whole column).
const MOST_REPEATS: u64 = 10_000;

/// Cells copied from a sheet: what they held when copied, whatever happens
/// to the sheet afterwards. Opaque: only the engine that made it reads it.
#[derive(Debug, Clone)]
pub struct Block {
    sheet: u32,
    area: CellArea,
    /// The cells that existed (values, formulas and formats), row by row;
    /// positions are offsets from the area's top-left corner.
    cells: Vec<Copied>,
    /// The formulas the cells name, by their index on the sheet.
    formulas: HashMap<i32, Arc<Formula>>,
    /// Merged areas inside the block, as offsets.
    merges: Vec<CellArea>,
    /// The conditional formats of its cells.
    conds: Vec<CondRule>,
    /// Their validations.
    valids: Vec<Validation>,
    /// The pictures on them, where they lay.
    drawings: Vec<Drawn>,
}

#[derive(Debug, Clone)]
struct Copied {
    row: u32,
    col: u32,
    cell: Cell,
    /// A spilled text copied as a value (the cell is then empty, with the
    /// format).
    text: Option<String>,
    /// Edited since the file was opened (for putting it back on undo).
    edited: bool,
}

/// A formula as the sheet held it.
#[derive(Debug)]
struct Formula {
    /// IronCalc's relative text: the formula is still the sheet's formula
    /// `f` while the sheet's text at `f` is this.
    rc: String,
    node: Arc<Node>,
    /// Its references, read from `rc`; `None` when it has some this module
    /// can't read (then a cut rewrites it by its text).
    refs: Option<Vec<RcRef>>,
}

/// One coordinate of a reference in IronCalc's relative text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coord {
    /// `R[n]`: n away from the cell.
    Rel(i64),
    /// `Rn`.
    Abs(i64),
}

impl Coord {
    pub(crate) fn at(self, base: u32) -> i64 {
        match self {
            Coord::Rel(n) => i64::from(base) + n,
            Coord::Abs(n) => n,
        }
    }
}

/// A reference (`R[1]C2`) or range (`R1C1:R[2]C[0]`) in a formula.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RcRef {
    pub(crate) sheet: Option<String>,
    pub(crate) first: (Coord, Coord),
    pub(crate) last: (Coord, Coord),
    /// Byte offsets of the reference in the text (after any sheet name),
    /// end exclusive.
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// Where the sheet name in front starts (`start` when there is none).
    pub(crate) sheet_start: usize,
}

/// What a paste takes from the copied cells (Paste Special).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PasteWhat {
    /// Everything: values, formulas and formats.
    #[default]
    All,
    /// Formulas and values; the cells keep their formats.
    Formulas,
    /// What the cells show (formulas' results); the cells keep their formats.
    Values,
}

/// How to paste a [`Block`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PasteOptions {
    pub what: PasteWhat,
    /// Rows become columns.
    pub transpose: bool,
    /// Blank copied cells leave the cell under them as it is.
    pub skip_blanks: bool,
    /// A fill: conditional formats widen instead of being copied.
    pub fill: bool,
}

/// A copied cell's value, for writing it out (the clipboard's text and
/// HTML).
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    /// Excel's error text (`#DIV/0!`).
    Error(String),
}

/// A copied cell as other programs get it.
#[derive(Debug, Clone, PartialEq)]
pub struct DataCell {
    /// Offsets from the block's top-left corner.
    pub row: u32,
    pub col: u32,
    pub value: CellValue,
    /// Its format: a key of [`BlockData::looks`].
    pub style: u32,
    /// Its formula in Excel's R1C1 notation (`=R[-1]C+1`).
    pub formula: Option<Arc<str>>,
}

/// What a [`Block`] holds, in plain values: enough to write it for other
/// programs on another thread, without the engine.
#[derive(Debug, Clone)]
pub struct BlockData {
    pub rows: u32,
    pub cols: u32,
    /// Row by row; cells holding nothing (not even a format) are left out.
    pub cells: Vec<DataCell>,
    /// The looks of the formats the cells use.
    pub looks: HashMap<u32, CellLook>,
    /// Merged areas, as offsets.
    pub merges: Vec<CellArea>,
}

/// The rows of `top..=bottom` that may hold cells, in order. A small block
/// doesn't list every row of the sheet: a filtered sheet has thousands of
/// them.
pub(crate) fn rows_between(ws: &Worksheet, top: i32, bottom: i32) -> Vec<i32> {
    if bottom - top < 10_000 {
        return (top..=bottom).collect();
    }
    let mut rows = ws.sheet_data.rows();
    rows.retain(|r| (top..=bottom).contains(r));
    rows
}

/// `rules` on the cells of `area` in its row runs `parts`, where they come
/// to when those rows are packed from its top down.
fn packed<R: Ruled>(rules: &[R], area: &CellArea, parts: &[(u32, u32)]) -> Vec<R> {
    rules
        .iter()
        .filter_map(|rule| {
            let mut areas: Vec<CellArea> = Vec::new();
            for a in rule.areas() {
                let (left, right) = (a.left.max(area.left), a.right.min(area.right));
                if left > right {
                    continue;
                }
                let first = areas.len();
                let mut at = area.top;
                for &(top, bottom) in parts {
                    let (from, to) = (a.top.max(top), a.bottom.min(bottom));
                    if from <= to {
                        let (top, bottom) = (at + from - top, at + to - top);
                        match areas.get_mut(first..).and_then(<[_]>::last_mut) {
                            Some(last) if last.bottom + 1 == top => last.bottom = bottom,
                            _ => areas.push(CellArea {
                                top,
                                left,
                                bottom,
                                right,
                            }),
                        }
                    }
                    at += bottom - top + 1;
                }
            }
            if areas.is_empty() {
                return None;
            }
            let mut rule = rule.clone();
            rule.change_areas(areas);
            Some(rule)
        })
        .collect()
}

/// What some cells add up to, for the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tally {
    /// Cells that aren't blank.
    pub filled: u64,
    pub numbers: u64,
    pub sum: f64,
    /// Cells with an error: Excel then shows no sum.
    pub errors: u64,
}

impl Tally {
    fn add(&mut self, cell: &Cell) {
        let number = match cell {
            Cell::EmptyCell { .. } => return,
            Cell::NumberCell { v, .. } => Some(*v),
            Cell::BooleanCell { .. } | Cell::SharedString { .. } => None,
            Cell::ErrorCell { .. } => {
                self.errors += 1;
                None
            }
            Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                FormulaValue::Number(n) => Some(*n),
                FormulaValue::Error { ei, .. }
                    if *ei == ironcalc::base::expressions::token::Error::CIRC =>
                {
                    Some(0.0)
                }
                FormulaValue::Error { .. } => {
                    self.errors += 1;
                    None
                }
                _ => None,
            },
            Cell::SpillCell { v, .. } => match v {
                SpillValue::Number(n) => Some(*n),
                SpillValue::Error(_) => {
                    self.errors += 1;
                    None
                }
                _ => None,
            },
        };
        self.filled += 1;
        if let Some(n) = number {
            self.numbers += 1;
            self.sum += n;
        }
    }
}

impl Block {
    /// The sheet it was copied from.
    pub fn sheet(&self) -> u32 {
        self.sheet
    }

    /// Where it was copied from.
    pub fn area(&self) -> CellArea {
        self.area
    }

    pub fn rows(&self) -> u32 {
        self.area.bottom - self.area.top + 1
    }

    pub fn cols(&self) -> u32 {
        self.area.right - self.area.left + 1
    }

    /// How many cells it holds (values, formulas or formats).
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Merged areas inside it, as offsets from its top-left corner.
    pub fn merges(&self) -> &[CellArea] {
        &self.merges
    }

    /// The conditional formats of its cells, to paste with their formats.
    pub fn conds(&self, transpose: bool) -> CondCopy {
        CondCopy {
            area: self.area,
            rules: self.conds.clone(),
            transpose,
        }
    }

    /// The validations of its cells, to paste with them.
    pub fn valids(&self, transpose: bool) -> ValidCopy {
        ValidCopy {
            area: self.area,
            rules: self.valids.clone(),
            transpose,
        }
    }

    /// The cells holding a value or formula (not only a format), as
    /// offsets, row by row.
    pub fn filled(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.cells
            .iter()
            .filter(|c| !matches!(c.cell, Cell::EmptyCell { .. }))
            .map(|c| (c.row, c.col))
    }
}

/// The references in IronCalc's relative formula text, or `None` when a
/// reference can't be read (a whole row, an unusual form).
pub(crate) fn rc_refs(rc: &str) -> Option<Vec<RcRef>> {
    let b = rc.as_bytes();
    let mut refs = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                // A string: skip to its end ("" is a quote inside).
                i += 1;
                while i < b.len() {
                    if b[i] == b'"' {
                        if b.get(i + 1) == Some(&b'"') {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'R' if i == 0 || !is_name_byte(b[i - 1]) || b[i - 1] == b'!' => {
                let Some((first, end)) = rc_cell(b, i) else {
                    // `R` starting a name (ROUND...): not a reference.
                    i = skip_name(b, i);
                    continue;
                };
                let (sheet, sheet_start) = match sheet_before(rc, i) {
                    Some((name, at)) => (Some(name), at),
                    None => (None, i),
                };
                let (last, end) = match b.get(end) {
                    Some(b':') => rc_cell(b, end + 1)?,
                    _ => (first, end),
                };
                refs.push(RcRef {
                    sheet,
                    first,
                    last,
                    start: i,
                    end,
                    sheet_start,
                });
                i = end;
            }
            c if is_name_byte(c) => i = skip_name(b, i),
            _ => i += 1,
        }
    }
    Some(refs)
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c >= 0x80
}

fn skip_name(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && is_name_byte(b[i]) {
        i += 1;
    }
    i.max(1)
}

/// `R…C…` at `i`: its coordinates and where it ends.
fn rc_cell(b: &[u8], i: usize) -> Option<((Coord, Coord), usize)> {
    if b.get(i) != Some(&b'R') {
        return None;
    }
    let (row, i) = rc_coord(b, i + 1)?;
    if b.get(i) != Some(&b'C') {
        return None;
    }
    let (col, i) = rc_coord(b, i + 1)?;
    if b.get(i).is_some_and(|&c| is_name_byte(c)) {
        return None;
    }
    Some(((row, col), i))
}

fn rc_coord(b: &[u8], i: usize) -> Option<(Coord, usize)> {
    let number = |from: usize| {
        let mut j = from;
        if b.get(j) == Some(&b'-') {
            j += 1;
        }
        while b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        let text = std::str::from_utf8(b.get(from..j)?).ok()?;
        Some((text.parse::<i64>().ok()?, j))
    };
    if b.get(i) == Some(&b'[') {
        let (n, j) = number(i + 1)?;
        if b.get(j) != Some(&b']') {
            return None;
        }
        Some((Coord::Rel(n), j + 1))
    } else {
        let (n, j) = number(i)?;
        Some((Coord::Abs(n), j))
    }
}

/// The sheet named before a reference starting at byte `at` (`Sheet2!R1C1`,
/// `'My sheet'!R1C1`), and where its name starts.
fn sheet_before(rc: &str, at: usize) -> Option<(String, usize)> {
    let before = rc.get(..at)?.strip_suffix('!')?;
    if let Some(quoted) = before.strip_suffix('\'') {
        // Back to the opening quote ('' is a quote inside).
        let b = quoted.as_bytes();
        let mut j = b.len();
        while j > 0 {
            j -= 1;
            if b[j] == b'\'' {
                if j > 0 && b[j - 1] == b'\'' {
                    j -= 1;
                    continue;
                }
                return Some((quoted.get(j + 1..)?.replace("''", "'"), j));
            }
        }
        return None;
    }
    let b = before.as_bytes();
    let start = b
        .iter()
        .rposition(|&c| !is_name_byte(c))
        .map_or(0, |p| p + 1);
    Some((before.get(start..)?.to_owned(), start))
}

/// Excel's R1C1 notation from IronCalc's relative text: `R[0]` is `R`,
/// `C[0]` is `C`.
fn excel_r1c1(rc: &str) -> String {
    let mut out = String::with_capacity(rc.len() + 1);
    out.push('=');
    let mut in_string = false;
    let mut rest = rc;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            in_string = !in_string;
        }
        if !in_string
            && let Some(after) = rest
                .strip_prefix("R[0]")
                .or_else(|| rest.strip_prefix("C[0]"))
        {
            out.push(c);
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The value a formula or spill cell shows, as a plain cell (Paste Values).
fn value_cell(
    cell: &Cell,
    style: i32,
    strings: &mut Vec<String>,
    added: &mut HashMap<String, i32>,
) -> Option<Cell> {
    let mut text = |t: &str| {
        let si = match added.get(t) {
            Some(&si) => si,
            None => {
                let si = i32::try_from(strings.len()).unwrap_or(i32::MAX);
                strings.push(t.to_owned());
                added.insert(t.to_owned(), si);
                si
            }
        };
        Cell::SharedString { si, s: style }
    };
    Some(match cell {
        Cell::EmptyCell { .. } => return None,
        Cell::BooleanCell { v, .. } => Cell::BooleanCell { v: *v, s: style },
        Cell::NumberCell { v, .. } => Cell::NumberCell { v: *v, s: style },
        Cell::ErrorCell { ei, .. } => Cell::ErrorCell {
            ei: ei.clone(),
            s: style,
        },
        Cell::SharedString { si, .. } => Cell::SharedString { si: *si, s: style },
        Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
            FormulaValue::Unevaluated => return None,
            FormulaValue::Boolean(b) => Cell::BooleanCell { v: *b, s: style },
            FormulaValue::Number(n) => Cell::NumberCell { v: *n, s: style },
            FormulaValue::Text(t) => text(t),
            FormulaValue::Error { ei, .. } => {
                if *ei == ironcalc::base::expressions::token::Error::CIRC {
                    // Excel keeps a circular formula's last value: 0.
                    Cell::NumberCell { v: 0.0, s: style }
                } else {
                    Cell::ErrorCell {
                        ei: ei.clone(),
                        s: style,
                    }
                }
            }
        },
        Cell::SpillCell { v, .. } => match v {
            SpillValue::Boolean(b) => Cell::BooleanCell { v: *b, s: style },
            SpillValue::Number(n) => Cell::NumberCell { v: *n, s: style },
            SpillValue::Text(t) => text(t),
            SpillValue::Error(ei) => Cell::ErrorCell {
                ei: ei.clone(),
                s: style,
            },
        },
    })
}

/// Shifts the A1 reference text `token` (`$A$1`, `Sheet1!B2:C3`, `D:D`,
/// `4:5`) by `rows` and `cols`, `$` included (a cut moves what it points
/// at). `None` when it isn't a plain reference or leaves the sheet.
pub(crate) fn shift_reference_text(token: &str, rows: i64, cols: i64) -> Option<String> {
    let (prefix, refs) = match token.rfind('!') {
        Some(at) => token.split_at(at + 1),
        None => ("", token),
    };
    let mut out = String::from(prefix);
    for (i, part) in refs.split(':').enumerate() {
        if i > 0 {
            out.push(':');
        }
        let b = part.as_bytes();
        let mut j = 0;
        let mut col_abs = b.get(j) == Some(&b'$');
        if col_abs {
            j += 1;
        }
        let letters = b[j..]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        let col_text = part.get(j..j + letters)?;
        j += letters;
        let mut row_abs = b.get(j) == Some(&b'$');
        if row_abs {
            j += 1;
        }
        if letters == 0 && col_abs {
            // `$5`: the `$` belongs to the row.
            (col_abs, row_abs) = (false, true);
        }
        let row_text = part.get(j..)?;
        if letters == 0 && row_text.is_empty() {
            return None;
        }
        if !row_text.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if letters > 0 {
            let col = column_number(col_text)?;
            let col = i64::from(col) + cols;
            if col < 1 || col > i64::from(MAX_COLS) {
                return None;
            }
            if col_abs {
                out.push('$');
            }
            out.push_str(&column_letters(u32::try_from(col).ok()?));
        }
        if !row_text.is_empty() {
            let row: i64 = row_text.parse().ok()?;
            let row = row + rows;
            if row < 1 || row > i64::from(MAX_ROWS) {
                return None;
            }
            if row_abs {
                out.push('$');
            }
            out.push_str(&row.to_string());
        }
    }
    Some(out)
}

/// Formula `text` of the cell at `from`, rewritten for the cell at `to` of a
/// transposed paste, as Excel does: a reference with a relative row and
/// column keeps its distance with rows and columns swapped (`B3` in C3 is
/// `K9` in K10); a reference with a `$` (and whole rows or columns) points
/// where it pointed.
fn transposed_text(text: &str, from: (i64, i64), to: (i64, i64)) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in formula_references(text) {
        if r.start < at || r.end > chars.len() {
            continue;
        }
        let token: String = chars[r.start..r.end].iter().collect();
        let (prefix, parts) = match token.rfind('!') {
            Some(i) => token.split_at(i + 1),
            None => ("", token.as_str()),
        };
        let mut new = String::from(prefix);
        for (i, part) in parts.split(':').enumerate() {
            if i > 0 {
                new.push(':');
            }
            let relative = relative_corner(part);
            let moved = match relative {
                Some((row, col)) => {
                    let (dr, dc) = (row - from.0, col - from.1);
                    shift_reference_text(part, to.0 + dc - row, to.1 + dr - col)
                }
                None => Some(part.to_owned()),
            };
            match moved {
                Some(m) => new.push_str(&m),
                None => {
                    new = "#REF!".to_owned();
                    break;
                }
            }
        }
        out.extend(&chars[at..r.start]);
        out.push_str(&new);
        at = r.end;
    }
    out.extend(&chars[at.min(chars.len())..]);
    out
}

/// The A1 formula `text` (with or without its `=`) for a cell `by` (rows,
/// columns) further on, for formulas IronCalc couldn't read: its relative
/// references shift, `$` ones stay. `pin_sheets`: those naming a sheet
/// keep their rows too (a sort).
pub(crate) fn shifted_text(text: &str, by: (i64, i64), pin_sheets: bool) -> String {
    let typed = text.starts_with('=');
    let full = if typed {
        text.to_owned()
    } else {
        format!("={text}")
    };
    let chars: Vec<char> = full.chars().collect();
    let mut out = String::with_capacity(full.len());
    let mut at = 0;
    for r in formula_references(&full) {
        if r.start < at || r.end > chars.len() {
            continue;
        }
        let token: String = chars[r.start..r.end].iter().collect();
        let (prefix, parts) = match token.rfind('!') {
            Some(i) => token.split_at(i + 1),
            None => ("", token.as_str()),
        };
        out.extend(&chars[at..r.start]);
        at = r.end;
        if pin_sheets && !prefix.is_empty() {
            out.push_str(&token);
            continue;
        }
        let moved: Option<Vec<String>> = parts
            .split(':')
            .map(|part| {
                let row_stays = part.get(1..).is_some_and(|p| p.contains('$'))
                    || part
                        .strip_prefix('$')
                        .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()));
                let col_stays = part.starts_with('$');
                shift_reference_text(
                    part,
                    if row_stays { 0 } else { by.0 },
                    if col_stays { 0 } else { by.1 },
                )
            })
            .collect();
        match moved {
            Some(parts) => {
                out.push_str(prefix);
                out.push_str(&parts.join(":"));
            }
            None => out.push_str("#REF!"),
        }
    }
    out.extend(&chars[at..]);
    if typed { out } else { out.split_off(1) }
}

/// The row and column of a cell reference without `$` (`B3`), else `None`.
fn relative_corner(part: &str) -> Option<(i64, i64)> {
    let letters = part.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = part.get(letters..)?;
    if letters == 0 || digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = column_number(part.get(..letters)?)?;
    Some((digits.parse().ok()?, i64::from(col)))
}

/// `A` → 1, `XFD` → 16384 (any case); `None` past the sheet.
pub(crate) fn column_number(letters: &str) -> Option<u32> {
    let mut n: u32 = 0;
    for c in letters.bytes() {
        if !c.is_ascii_alphabetic() {
            return None;
        }
        n = n
            .checked_mul(26)?
            .checked_add(u32::from(c.to_ascii_uppercase() - b'A') + 1)?;
    }
    (1..=MAX_COLS).contains(&n).then_some(n)
}

/// 1 → `A`, 28 → `AB`.
pub fn column_letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(b'A' + u8::try_from(rem).unwrap_or(0));
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn inside(area: &CellArea, row: i64, col: i64) -> bool {
    row >= i64::from(area.top)
        && row <= i64::from(area.bottom)
        && col >= i64::from(area.left)
        && col <= i64::from(area.right)
}

impl IronCalcEngine {
    /// The formula `f` of `sheet` as it stands.
    fn formula_facts(&self, sheet: u32, f: i32) -> Option<Arc<Formula>> {
        let ws = self.model.workbook.worksheet(sheet).ok()?;
        let i = usize::try_from(f).ok()?;
        let rc = ws.shared_formulas.get(i)?.clone();
        let node = self
            .model
            .parsed_formulas
            .get(sheet as usize)?
            .get(i)?
            .0
            .clone();
        let refs = rc_refs(&rc);
        Some(Arc::new(Formula { rc, node, refs }))
    }

    /// Whether `formula` is still the sheet's formula `f`.
    fn still_formula(&self, sheet: u32, f: i32, formula: &Formula) -> bool {
        self.model
            .workbook
            .worksheet(sheet)
            .ok()
            .and_then(|ws| ws.shared_formulas.get(usize::try_from(f).ok()?))
            .is_some_and(|rc| *rc == formula.rc)
    }

    /// The cells of `area`. `for_undo`: to put back later, where spilled
    /// values are left out (their formula spills them again); otherwise
    /// they are copied as values, as Excel copies them, unless their
    /// formula comes along.
    pub(crate) fn copy_cells(
        &self,
        sheet: u32,
        area: CellArea,
        for_undo: bool,
    ) -> Result<Block, CalcError> {
        self.copy_rows_where(sheet, area, for_undo, |_| true)
    }

    /// As [`IronCalcEngine::copy_cells`], of the rows `wanted` only.
    pub(crate) fn copy_rows_where(
        &self,
        sheet: u32,
        area: CellArea,
        for_undo: bool,
        wanted: impl Fn(u32) -> bool,
    ) -> Result<Block, CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let data = &ws.sheet_data;
        let mut rows = rows_between(ws, top, bottom);
        rows.retain(|r| wanted(to_u32(*r)));
        let mut cells = Vec::new();
        let mut formulas: HashMap<i32, Arc<Formula>> = HashMap::new();
        for row in rows {
            for (col, cell) in data.cells_in_row_between(row, left, right) {
                let mut text = None;
                let cell = match &*cell {
                    Cell::SpillCell { a, s, v } => {
                        let anchor_in =
                            (top..=bottom).contains(&a.0) && (left..=right).contains(&a.1);
                        if for_undo {
                            continue;
                        }
                        if anchor_in {
                            Cell::EmptyCell { s: *s }
                        } else if let SpillValue::Text(t) = v {
                            text = Some(t.clone());
                            Cell::EmptyCell { s: *s }
                        } else {
                            let mut strings = Vec::new();
                            let mut added = HashMap::new();
                            value_cell(&cell, *s, &mut strings, &mut added)
                                .unwrap_or(Cell::EmptyCell { s: *s })
                        }
                    }
                    other => other.clone(),
                };
                if let Some(f) = cell.get_formula()
                    && f >= 0
                    && !formulas.contains_key(&f)
                    && let Some(facts) = self.formula_facts(sheet, f)
                {
                    formulas.insert(f, facts);
                }
                cells.push(Copied {
                    row: to_u32(row - top),
                    col: to_u32(col - left),
                    cell,
                    text,
                    edited: self.is_edited(sheet, row, col),
                });
            }
        }
        let merges = self
            .merges(sheet)
            .into_iter()
            .filter(|m| {
                m.top >= area.top
                    && m.bottom <= area.bottom
                    && m.left >= area.left
                    && m.right <= area.right
            })
            .map(|m| CellArea {
                top: m.top - area.top,
                left: m.left - area.left,
                bottom: m.bottom - area.top,
                right: m.right - area.left,
            })
            .collect();
        let conds = match self.cond_formats_of(sheet) {
            Some(c) if !for_undo => c.within(&area),
            _ => Vec::new(),
        };
        let valids = match self.validations_of(sheet) {
            Some(v) if !for_undo => v.within(&area),
            _ => Vec::new(),
        };
        let drawings = if for_undo {
            Vec::new()
        } else {
            self.drawings_on(sheet, &area)
        };
        Ok(Block {
            sheet,
            area,
            cells,
            formulas,
            merges,
            conds,
            valids,
            drawings,
        })
    }

    /// The cells of `area` in the rows not in `skip` ((first, last) runs, in
    /// order): as [`Self::copy_cells`] when those rows lie together, else
    /// packed under each other with formulas as their values, as Excel
    /// copies a filtered range.
    pub(crate) fn copy_rows(
        &self,
        sheet: u32,
        area: CellArea,
        skip: &[(u32, u32)],
    ) -> Result<Block, CalcError> {
        let mut parts: Vec<(u32, u32)> = Vec::new();
        let mut top = area.top;
        for &(first, last) in skip {
            if last < top || first > area.bottom {
                continue;
            }
            if first > top {
                parts.push((top, first - 1));
            }
            top = last + 1;
        }
        if top <= area.bottom {
            parts.push((top, area.bottom));
        }
        let part_area = |&(top, bottom): &(u32, u32)| CellArea {
            top,
            bottom,
            ..area
        };
        if let [] | [_] = parts.as_slice() {
            return self.copy_cells(sheet, parts.first().map_or(area, part_area), false);
        }
        let conds = self
            .cond_formats_of(sheet)
            .map(|c| packed(&c.rules, &area, &parts))
            .unwrap_or_default();
        let valids = self
            .validations_of(sheet)
            .map(|v| packed(&v.rules, &area, &parts))
            .unwrap_or_default();
        let mut cells = Vec::new();
        let mut merges = Vec::new();
        let mut drawings: Vec<Drawn> = Vec::new();
        let mut rows = 0;
        for part in &parts {
            let block = self.copy_cells(sheet, part_area(part), false)?;
            for d in block.drawings {
                // One over a gap is on the rows on both sides of it.
                if drawings.iter().all(|x| x.id != d.id) {
                    let up = i64::from(area.top + rows) - i64::from(part.0);
                    let anchor = d.anchor.moved_by(up, 0);
                    drawings.push(Drawn { anchor, ..d });
                }
            }
            let mut strings = Vec::new();
            let mut added = HashMap::new();
            for mut c in block.cells {
                c.row += rows;
                let style = c.cell.get_style();
                match &c.cell {
                    Cell::CellFormula {
                        v: FormulaValue::Text(t),
                        ..
                    }
                    | Cell::ArrayFormula {
                        v: FormulaValue::Text(t),
                        ..
                    } => {
                        c.text = Some(t.clone());
                        c.cell = Cell::EmptyCell { s: style };
                    }
                    Cell::CellFormula { .. } | Cell::ArrayFormula { .. } => {
                        c.cell = value_cell(&c.cell, style, &mut strings, &mut added)
                            .unwrap_or(Cell::EmptyCell { s: style });
                    }
                    _ => {}
                }
                cells.push(c);
            }
            merges.extend(block.merges.into_iter().map(|m| CellArea {
                top: m.top + rows,
                bottom: m.bottom + rows,
                ..m
            }));
            rows += part.1 - part.0 + 1;
        }
        Ok(Block {
            sheet,
            area: CellArea {
                top: area.top,
                bottom: area.top + rows - 1,
                ..area
            },
            cells,
            formulas: HashMap::new(),
            merges,
            conds,
            valids,
            drawings,
        })
    }

    /// Adds the cells of `area` to `tally`.
    pub(crate) fn tally_cells(
        &self,
        sheet: u32,
        area: CellArea,
        tally: &mut Tally,
    ) -> Result<(), CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let data = &self.model.workbook.worksheet(sheet)?.sheet_data;
        for row in top..=bottom {
            if left == right {
                if let Some(cell) = data.cell(row, left) {
                    tally.add(&cell);
                }
            } else {
                for (_, cell) in data.cells_in_row_between(row, left, right) {
                    tally.add(&cell);
                }
            }
        }
        Ok(())
    }

    /// The cells of `area` (row, column, the cell's format, whether it
    /// holds something besides a format).
    fn cells_of(
        &self,
        sheet: u32,
        area: CellArea,
    ) -> Result<Vec<(i32, i32, i32, bool)>, CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let rows = rows_between(ws, top, bottom);
        let mut out = Vec::new();
        for row in rows {
            for (col, cell) in ws.sheet_data.cells_in_row_between(row, left, right) {
                let filled = !matches!(*cell, Cell::EmptyCell { .. });
                out.push((row, col, cell.get_style(), filled));
            }
        }
        Ok(out)
    }

    /// Takes away the cells at `at`, and what dynamic formulas among them
    /// spilled.
    pub(crate) fn remove_cells(
        &mut self,
        sheet: u32,
        at: impl Iterator<Item = (i32, i32)>,
    ) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let mut gone = Vec::new();
        for (row, col) in at {
            if let Some(Cell::ArrayFormula {
                kind: ArrayKind::Dynamic,
                r: (width, height),
                ..
            }) = ws.sheet_data.remove_cell(row, col)
            {
                for r in row..row.saturating_add(height) {
                    for c in col..col.saturating_add(width) {
                        let spilled = matches!(
                            ws.cell(r, c).as_deref(),
                            Some(Cell::SpillCell { a, .. }) if *a == (row, col)
                        );
                        if spilled {
                            ws.sheet_data.remove_cell(r, c);
                        }
                    }
                }
            }
            gone.push((row, col));
        }
        if self.tracks_edits(sheet) {
            for (row, col) in gone {
                self.set_edited(sheet, row, col, true);
            }
        }
        Ok(())
    }

    /// Takes away every cell of `area` (values, formulas and formats), and
    /// what dynamic formulas in it spilled.
    pub(crate) fn clear_cells(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        let cells = self.cells_of(sheet, area)?;
        self.remove_cells(sheet, cells.into_iter().map(|(r, c, _, _)| (r, c)))
    }

    /// Empties the cells of `area`, keeping their formats.
    pub(crate) fn clear_contents(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        let filled: Vec<(i32, i32, i32)> = self
            .cells_of(sheet, area)?
            .into_iter()
            .filter(|c| c.3)
            .map(|(r, c, s, _)| (r, c, s))
            .collect();
        self.remove_cells(sheet, filled.iter().map(|&(r, c, _)| (r, c)))?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        for (row, col, s) in filled {
            if s != 0 {
                ws.sheet_data.set_cell(row, col, Cell::EmptyCell { s });
            }
        }
        Ok(())
    }

    /// The cell to write for a copied formula cell at `to`: the same formula
    /// when the sheet still holds it (`reuse`), else (another sheet, a
    /// formula changed since) its text there, `Err` with that text.
    fn formula_at(
        &self,
        sheet: u32,
        block: &Block,
        copied: &Copied,
        to: (i32, i32),
        reuse: &mut HashMap<i32, bool>,
    ) -> Result<Cell, String> {
        let Some(f) = copied.cell.get_formula() else {
            return Ok(copied.cell.clone());
        };
        let Some(formula) = block.formulas.get(&f) else {
            return Ok(copied.cell.clone());
        };
        if let Node::ParseErrorKind { .. } = &*formula.node {
            // Kept as typed: its references don't shift by themselves.
            let by = (
                i64::from(to.0) - i64::from(block.area.top + copied.row),
                i64::from(to.1) - i64::from(block.area.left + copied.col),
            );
            if by != (0, 0) {
                return Err(format!("={}", shifted_text(&formula.rc, by, false)));
            }
        }
        let same = *reuse
            .entry(f)
            .or_insert_with(|| sheet == block.sheet && self.still_formula(sheet, f, formula));
        if same {
            return Ok(copied.cell.clone());
        }
        let name = self
            .model
            .workbook
            .worksheet(sheet)
            .map(|ws| ws.get_name())
            .unwrap_or_default();
        let context = CellReferenceRC {
            sheet: name,
            row: to.0,
            column: to.1,
        };
        Err(format!("={}", to_english_string(&formula.node, &context)))
    }

    /// A copied formula's text for cell `to` of a transposed paste, or
    /// `None` when the cell holds no formula.
    fn transposed_formula(&self, block: &Block, copied: &Copied, to: (i32, i32)) -> Option<String> {
        let formula = block.formulas.get(&copied.cell.get_formula()?)?;
        let name = self
            .model
            .workbook
            .worksheet(block.sheet)
            .map(|ws| ws.get_name())
            .unwrap_or_default();
        let from = (
            i64::from(block.area.top + copied.row),
            i64::from(block.area.left + copied.col),
        );
        let context = CellReferenceRC {
            sheet: name,
            row: i32::try_from(from.0).ok()?,
            column: i32::try_from(from.1).ok()?,
        };
        let text = format!("={}", to_english_string(&formula.node, &context));
        Some(transposed_text(
            &text,
            from,
            (i64::from(to.0), i64::from(to.1)),
        ))
    }

    /// Pastes `block` into `area`, its top-left corner at `anchor` and
    /// repeated every block size in both directions (so `anchor` may lie
    /// outside `area`: a fill upwards).
    pub(crate) fn paste_cells(
        &mut self,
        sheet: u32,
        area: CellArea,
        anchor: (u32, u32),
        block: &Block,
        options: PasteOptions,
    ) -> Result<(), CalcError> {
        coords(area.top, area.left)?;
        coords(area.bottom, area.right)?;
        let (h, w) = if options.transpose {
            (i64::from(block.cols()), i64::from(block.rows()))
        } else {
            (i64::from(block.rows()), i64::from(block.cols()))
        };
        // The first position at or after `from` that is `start` plus a
        // multiple of `step`.
        let first = |start: i64, from: i64, step: i64| from + (start - from).rem_euclid(step);
        match (options.what, options.skip_blanks) {
            (PasteWhat::All, false) => self.clear_cells(sheet, area)?,
            (_, true) => {}
            (_, false) => self.clear_contents(sheet, area)?,
        }
        let mut texts: Vec<((i32, i32), String, i32)> = Vec::new();
        let mut added = HashMap::new();
        let mut reuse = HashMap::new();
        for copied in &block.cells {
            let blank = matches!(copied.cell, Cell::EmptyCell { .. }) && copied.text.is_none();
            if blank && (options.what != PasteWhat::All || options.skip_blanks) {
                continue;
            }
            let (dr, dc) = if options.transpose {
                (copied.col, copied.row)
            } else {
                (copied.row, copied.col)
            };
            let r0 = i64::from(anchor.0) + i64::from(dr);
            let c0 = i64::from(anchor.1) + i64::from(dc);
            let mut row = first(r0, i64::from(area.top), h);
            while row <= i64::from(area.bottom) {
                let mut col = first(c0, i64::from(area.left), w);
                while col <= i64::from(area.right) {
                    let (r, c) = (
                        i32::try_from(row).unwrap_or(0),
                        i32::try_from(col).unwrap_or(0),
                    );
                    self.paste_one(
                        sheet,
                        block,
                        copied,
                        (r, c),
                        options,
                        &mut texts,
                        &mut added,
                        &mut reuse,
                    )?;
                    col += w;
                }
                row += h;
            }
        }
        if options.what == PasteWhat::All && !options.skip_blanks {
            let copy = block.conds(options.transpose);
            self.paste_cond_copy(sheet, &area, anchor, &copy, options.fill);
            self.paste_valid_copy(sheet, &area, anchor, &block.valids(options.transpose));
        }
        if options.what == PasteWhat::All && !options.transpose && !options.fill {
            self.paste_pictures(sheet, &area, block);
        }
        self.put_texts(sheet, texts)
    }

    /// The copied cells' pictures, at every repeat of the block in `area`.
    fn paste_pictures(&mut self, sheet: u32, area: &CellArea, block: &Block) {
        let times = |size: u32, of: u32| u64::from(size.div_ceil(of));
        let repeats = times(area.bottom - area.top + 1, block.rows())
            * times(area.right - area.left + 1, block.cols());
        if block.drawings.is_empty() || repeats > MOST_REPEATS {
            return;
        }
        let by = |to: u32, from: u32| i64::from(to) - i64::from(from);
        for top in (area.top..=area.bottom).step_by(block.rows() as usize) {
            for left in (area.left..=area.right).step_by(block.cols() as usize) {
                let by = (by(top, block.area.top), by(left, block.area.left));
                self.paste_drawings(sheet, &block.drawings, by);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paste_one(
        &mut self,
        sheet: u32,
        block: &Block,
        copied: &Copied,
        (r, c): (i32, i32),
        options: PasteOptions,
        texts: &mut Vec<((i32, i32), String, i32)>,
        added: &mut HashMap<String, i32>,
        reuse: &mut HashMap<i32, bool>,
    ) -> Result<(), CalcError> {
        let style = match options.what {
            PasteWhat::All => copied.cell.get_style(),
            _ => i32::try_from(self.style_at(sheet, r, c)).unwrap_or(0),
        };
        let cell = if options.what == PasteWhat::Values || copied.text.is_some() {
            let spilled;
            let source = match &copied.text {
                Some(t) => {
                    spilled = Cell::SpillCell {
                        s: style,
                        a: (0, 0),
                        v: SpillValue::Text(t.clone()),
                    };
                    &spilled
                }
                None => &copied.cell,
            };
            let strings = &mut self.model.workbook.shared_strings;
            match value_cell(source, style, strings, added) {
                Some(cell) => cell,
                None => return Ok(()),
            }
        } else if options.transpose
            && let Some(text) = self.transposed_formula(block, copied, (r, c))
        {
            texts.push(((r, c), text, style));
            return Ok(());
        } else {
            match self.formula_at(sheet, block, copied, (r, c), reuse) {
                Ok(mut cell) => {
                    cell.set_style(style);
                    cell
                }
                Err(text) => {
                    texts.push(((r, c), text, style));
                    return Ok(());
                }
            }
        };
        if options.skip_blanks || options.what != PasteWhat::All {
            // Nothing was cleared under it.
            self.remove_cells(sheet, std::iter::once((r, c)))?;
        }
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        ws.sheet_data.set_cell(r, c, cell);
        self.set_edited(sheet, r, c, true);
        Ok(())
    }

    /// Writes cells by their text (formulas pasted into another sheet,
    /// moved formulas), then gives each its format.
    fn put_texts(
        &mut self,
        sheet: u32,
        texts: Vec<((i32, i32), String, i32)>,
    ) -> Result<(), CalcError> {
        for ((r, c), text, style) in texts {
            self.model
                .set_user_input(sheet, r, c, text)
                .map_err(CalcError)?;
            let ws = self.model.workbook.worksheet_mut(sheet)?;
            if let Some(cell) = ws.sheet_data.cell_mut(r, c) {
                cell.set_style(style);
            }
            self.set_edited(sheet, r, c, true);
        }
        Ok(())
    }
    /// Puts a block back where it was copied from, as it was (undo).
    pub(crate) fn restore_cells(&mut self, block: &Block) -> Result<(), CalcError> {
        self.clear_cells(block.sheet, block.area)?;
        self.put_back(block)
    }

    /// As [`IronCalcEngine::restore_cells`], leaving the cells the block
    /// doesn't hold as they are.
    pub(crate) fn put_back(&mut self, block: &Block) -> Result<(), CalcError> {
        let sheet = block.sheet;
        let mut texts = Vec::new();
        let mut reuse = HashMap::new();
        for copied in &block.cells {
            let (row, col) = (block.area.top + copied.row, block.area.left + copied.col);
            let (r, c) = coords(row, col)?;
            match self.formula_at(sheet, block, copied, (r, c), &mut reuse) {
                Ok(cell) => {
                    let ws = self.model.workbook.worksheet_mut(sheet)?;
                    ws.sheet_data.set_cell(r, c, cell);
                    self.set_edited(sheet, r, c, copied.edited);
                }
                Err(text) => texts.push(((r, c), text, copied.cell.get_style())),
            }
        }
        self.put_texts(sheet, texts)
    }

    /// Writes a cut block at (`top`, `left`): its formulas keep pointing at
    /// the cells they pointed at, which move along when they are in the
    /// block, as Excel's cut and paste does. The block's cells must be
    /// cleared first.
    pub(crate) fn move_cells(
        &mut self,
        sheet: u32,
        top: u32,
        left: u32,
        block: &Block,
    ) -> Result<(), CalcError> {
        let target = CellArea {
            top,
            left,
            bottom: top + block.rows() - 1,
            right: left + block.cols() - 1,
        };
        coords(target.bottom, target.right)?;
        let source = block.area;
        let dr = i64::from(top) - i64::from(source.top);
        let dc = i64::from(left) - i64::from(source.left);
        let names: Vec<String> = self.sheet_names_list();
        let source_name = names.get(block.sheet as usize).cloned().unwrap_or_default();
        self.clear_cells(sheet, target)?;
        let mut texts = Vec::new();
        for copied in &block.cells {
            let (row, col) = (top + copied.row, left + copied.col);
            let (r, c) = coords(row, col)?;
            let from = (source.top + copied.row, source.left + copied.col);
            if let Some(t) = &copied.text {
                let style = copied.cell.get_style();
                let spilled = Cell::SpillCell {
                    s: style,
                    a: (0, 0),
                    v: SpillValue::Text(t.clone()),
                };
                let mut added = HashMap::new();
                let strings = &mut self.model.workbook.shared_strings;
                if let Some(cell) = value_cell(&spilled, style, strings, &mut added) {
                    let ws = self.model.workbook.worksheet_mut(sheet)?;
                    ws.sheet_data.set_cell(r, c, cell);
                    self.set_edited(sheet, r, c, true);
                }
                continue;
            }
            let keep = match copied.cell.get_formula() {
                None => true,
                Some(f) => match block.formulas.get(&f) {
                    None => true,
                    Some(formula) => {
                        sheet == block.sheet
                            && self.still_formula(sheet, f, formula)
                            && formula.refs.as_ref().is_some_and(|refs| {
                                refs.iter()
                                    .all(|r| move_keeps(r, from, &source, &source_name, dr, dc))
                            })
                    }
                },
            };
            if keep {
                let ws = self.model.workbook.worksheet_mut(sheet)?;
                ws.sheet_data.set_cell(r, c, copied.cell.clone());
                self.set_edited(sheet, r, c, true);
                continue;
            }
            let Some(formula) = copied
                .cell
                .get_formula()
                .and_then(|f| block.formulas.get(&f))
            else {
                continue;
            };
            let (fr, fc) = coords(from.0, from.1)?;
            let context = CellReferenceRC {
                sheet: source_name.clone(),
                row: fr,
                column: fc,
            };
            let text = format!("={}", to_english_string(&formula.node, &context));
            let moved = self
                .model
                .move_cell_value_to_area(
                    &text,
                    &CellReferenceIndex {
                        sheet: block.sheet,
                        row: fr,
                        column: fc,
                    },
                    &CellReferenceIndex {
                        sheet,
                        row: r,
                        column: c,
                    },
                    &Area {
                        sheet: block.sheet,
                        row: i32::try_from(source.top).unwrap_or(1),
                        column: i32::try_from(source.left).unwrap_or(1),
                        width: i32::try_from(block.cols()).unwrap_or(1),
                        height: i32::try_from(block.rows()).unwrap_or(1),
                    },
                )
                .map_err(CalcError)?;
            texts.push(((r, c), moved, copied.cell.get_style()));
        }
        self.put_texts(sheet, texts)
    }

    pub(crate) fn sheet_names_list(&self) -> Vec<String> {
        self.model
            .workbook
            .worksheets
            .iter()
            .map(|s| s.get_name())
            .collect()
    }

    /// The formulas outside `area` of `sheet` that point into it, rewritten
    /// to point where a cut moves it ((`top`, `left`) on sheet `to_sheet`):
    /// (sheet, row, column, new formula). As in Excel, a range moves only
    /// when it lies wholly inside the area.
    pub(crate) fn references_into(
        &self,
        sheet: u32,
        area: CellArea,
        to_sheet: u32,
        top: u32,
        left: u32,
    ) -> Vec<(u32, u32, u32, String)> {
        let dr = i64::from(top) - i64::from(area.top);
        let dc = i64::from(left) - i64::from(area.left);
        if dr == 0 && dc == 0 && to_sheet == sheet {
            return Vec::new();
        }
        let names = self.sheet_names_list();
        let mut out = Vec::new();
        for (index, ws) in self.model.workbook.worksheets.iter().enumerate() {
            let here = u32::try_from(index).unwrap_or(u32::MAX);
            let mut facts: HashMap<i32, Option<Arc<Formula>>> = HashMap::new();
            for (row, col, cell) in ws.sheet_data.cells() {
                let Some(f) = cell.get_formula() else {
                    continue;
                };
                let (r, c) = (to_u32(row), to_u32(col));
                if here == sheet && inside(&area, i64::from(r), i64::from(c)) {
                    continue;
                }
                let formula = facts
                    .entry(f)
                    .or_insert_with(|| self.formula_facts(here, f))
                    .clone();
                // Only formulas that may point into the area are read as text.
                let maybe = match formula.as_ref().and_then(|f| f.refs.as_ref()) {
                    None => true,
                    Some(refs) => refs.iter().any(|rr| {
                        let on = rr.sheet.as_ref().map_or(here == sheet, |n| {
                            names
                                .get(sheet as usize)
                                .is_some_and(|s| s.eq_ignore_ascii_case(n))
                        });
                        on && inside(&area, rr.first.0.at(r), rr.first.1.at(c))
                            && inside(&area, rr.last.0.at(r), rr.last.1.at(c))
                    }),
                };
                if !maybe {
                    continue;
                }
                let Ok(text) = self.model.get_localized_cell_content(here, row, col) else {
                    continue;
                };
                let to = (to_sheet != sheet).then(|| {
                    (
                        to_sheet,
                        names.get(to_sheet as usize).map_or("", String::as_str),
                    )
                });
                if let Some(new) = moved_text(&text, here, sheet, &names, &area, (dr, dc), to)
                    && new != text
                {
                    out.push((here, r, c, new));
                }
            }
        }
        out
    }

    pub(crate) fn put_value(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        value: &CellValue,
    ) -> Result<(), CalcError> {
        use ironcalc::base::expressions::token::Error;
        let (r, c) = coords(row, col)?;
        let s = i32::try_from(self.style_at(sheet, r, c)).unwrap_or(0);
        let cell = match value {
            CellValue::Empty => Cell::EmptyCell { s },
            CellValue::Number(v) => Cell::NumberCell { v: *v, s },
            CellValue::Bool(v) => Cell::BooleanCell { v: *v, s },
            CellValue::Error(e) => Cell::ErrorCell {
                ei: ironcalc::base::expressions::token::get_error_by_english_name(e)
                    .unwrap_or(Error::NA),
                s,
            },
            CellValue::Text(t) => {
                let strings = &mut self.model.workbook.shared_strings;
                let si = i32::try_from(strings.len()).unwrap_or(i32::MAX);
                strings.push(t.clone());
                Cell::SharedString { si, s }
            }
        };
        self.remove_cells(sheet, std::iter::once((r, c)))?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        ws.sheet_data.set_cell(r, c, cell);
        self.set_edited(sheet, r, c, true);
        Ok(())
    }

    pub(crate) fn block_values(&self, block: &Block) -> BlockData {
        let mut looks = HashMap::new();
        let mut excel: HashMap<i32, Arc<str>> = HashMap::new();
        let mut cells = Vec::with_capacity(block.cells.len());
        let strings = &self.model.workbook.shared_strings;
        let error = |ei: &ironcalc::base::expressions::token::Error| ei.to_string();
        for copied in &block.cells {
            let style = to_u32(copied.cell.get_style());
            looks
                .entry(style)
                .or_insert_with(|| self.styles.look(style));
            let value = match &copied.cell {
                Cell::EmptyCell { .. } => CellValue::Empty,
                Cell::BooleanCell { v, .. } => CellValue::Bool(*v),
                Cell::NumberCell { v, .. } => CellValue::Number(*v),
                Cell::ErrorCell { ei, .. } => CellValue::Error(error(ei)),
                Cell::SharedString { si, .. } => CellValue::Text(
                    usize::try_from(*si)
                        .ok()
                        .and_then(|i| strings.get(i))
                        .cloned()
                        .unwrap_or_default(),
                ),
                Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                    FormulaValue::Unevaluated => CellValue::Empty,
                    FormulaValue::Boolean(b) => CellValue::Bool(*b),
                    FormulaValue::Number(n) => CellValue::Number(*n),
                    FormulaValue::Text(t) => CellValue::Text(t.clone()),
                    FormulaValue::Error { ei, .. } => {
                        if *ei == ironcalc::base::expressions::token::Error::CIRC {
                            CellValue::Number(0.0)
                        } else {
                            CellValue::Error(error(ei))
                        }
                    }
                },
                Cell::SpillCell { v, .. } => match v {
                    SpillValue::Boolean(b) => CellValue::Bool(*b),
                    SpillValue::Number(n) => CellValue::Number(*n),
                    SpillValue::Text(t) => CellValue::Text(t.clone()),
                    SpillValue::Error(ei) => CellValue::Error(error(ei)),
                },
            };
            let formula = copied.cell.get_formula().filter(|f| *f >= 0).and_then(|f| {
                if let Some(text) = excel.get(&f) {
                    return Some(text.clone());
                }
                let text: Arc<str> = Arc::from(excel_r1c1(&block.formulas.get(&f)?.rc));
                excel.insert(f, text.clone());
                Some(text)
            });
            cells.push(DataCell {
                row: copied.row,
                col: copied.col,
                value,
                style,
                formula,
            });
        }
        BlockData {
            rows: block.rows(),
            cols: block.cols(),
            cells,
            looks,
            merges: block.merges.clone(),
        }
    }
}

/// Whether a moved cell's reference `r` reads right when the cell is
/// written as it is (no new text): references into the moved block must
/// follow it (relative coordinates do), others must stay (absolute ones do).
fn move_keeps(
    r: &RcRef,
    from: (u32, u32),
    source: &CellArea,
    source_name: &str,
    dr: i64,
    dc: i64,
) -> bool {
    if r.sheet
        .as_ref()
        .is_some_and(|n| !n.eq_ignore_ascii_case(source_name))
    {
        // Another sheet: its absolute parts stay, relative ones must not move.
        let fixed = |c: Coord, d: i64| matches!(c, Coord::Abs(_)) || d == 0;
        return fixed(r.first.0, dr)
            && fixed(r.last.0, dr)
            && fixed(r.first.1, dc)
            && fixed(r.last.1, dc);
    }
    let into = inside(source, r.first.0.at(from.0), r.first.1.at(from.1))
        && inside(source, r.last.0.at(from.0), r.last.1.at(from.1));
    let ok = |c: Coord, d: i64| match c {
        Coord::Rel(_) => into || d == 0,
        Coord::Abs(_) => !into || d == 0,
    };
    ok(r.first.0, dr) && ok(r.last.0, dr) && ok(r.first.1, dc) && ok(r.last.1, dc)
}

/// `text`, a formula in sheet `here`, with the references wholly inside
/// `area` of sheet `sheet` moved by (`dr`, `dc`), and to sheet `to` (its
/// index and name) when it is another.
fn moved_text(
    text: &str,
    here: u32,
    sheet: u32,
    names: &[String],
    area: &CellArea,
    (dr, dc): (i64, i64),
    to: Option<(u32, &str)>,
) -> Option<String> {
    let refs = formula_references(text);
    if refs.is_empty() {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in refs {
        let on = match &r.sheet {
            None => here == sheet,
            Some(n) => names
                .get(sheet as usize)
                .is_some_and(|s| s.eq_ignore_ascii_case(n)),
        };
        let whole = r.area.top >= area.top
            && r.area.bottom <= area.bottom
            && r.area.left >= area.left
            && r.area.right <= area.right;
        if !on || !whole || r.start < at || r.end > chars.len() {
            continue;
        }
        let token: String = chars[r.start..r.end].iter().collect();
        let bare = token.rsplit_once('!').map_or(token.as_str(), |(_, b)| b);
        let Some(mut shifted) = shift_reference_text(bare, dr, dc) else {
            continue;
        };
        match to {
            Some((index, _)) if index == here => {}
            Some((_, name)) => {
                shifted = format!("{}!{shifted}", crate::structure::quote_sheet(name))
            }
            None => {
                if let Some((prefix, _)) = token.rsplit_once('!') {
                    shifted = format!("{prefix}!{shifted}");
                }
            }
        }
        out.extend(&chars[at..r.start]);
        out.push_str(&shifted);
        at = r.end;
    }
    out.extend(&chars[at.min(chars.len())..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::style::FormatChange;

    fn engine() -> IronCalcEngine {
        match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        }
    }

    fn set(e: &mut IronCalcEngine, row: u32, col: u32, input: &str) {
        if let Err(err) = e.set_input(0, row, col, input) {
            panic!("{err}");
        }
    }

    fn content(e: &IronCalcEngine, row: u32, col: u32) -> String {
        e.content(0, row, col).unwrap_or_else(|err| panic!("{err}"))
    }

    fn shown(e: &IronCalcEngine, row: u32, col: u32) -> String {
        e.display_value(0, row, col)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    fn area(top: u32, left: u32, bottom: u32, right: u32) -> CellArea {
        CellArea {
            top,
            left,
            bottom,
            right,
        }
    }

    fn ok<T>(r: Result<T, CalcError>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn pasting_shifts_relative_references_like_excel() {
        let mut e = engine();
        set(&mut e, 1, 1, "3");
        set(&mut e, 2, 2, "=A1*2+$A$1");
        set(&mut e, 2, 3, "hello");
        let block = ok(e.copy_block(0, area(2, 2, 2, 3), false));
        assert_eq!((block.rows(), block.cols(), block.len()), (1, 2, 2));
        ok(e.paste_block(0, area(5, 3, 5, 4), 5, 3, &block, PasteOptions::default()));
        assert_eq!(content(&e, 5, 3), "=B4*2+$A$1");
        assert_eq!(content(&e, 5, 4), "hello");
        // Transposed: the second cell goes below.
        let options = PasteOptions {
            transpose: true,
            ..PasteOptions::default()
        };
        ok(e.paste_block(0, area(10, 1, 11, 1), 10, 1, &block, options));
        // A1 seen from B2 is one up and left: still so from A10.
        assert_eq!(content(&e, 10, 1), "=#REF!*2+$A$1");
        assert_eq!(content(&e, 11, 1), "hello");
        e.evaluate();
        assert_eq!(shown(&e, 2, 2), "9");
    }

    #[test]
    fn formulas_linking_to_other_workbooks_shift_when_copied() {
        let mut e = engine();
        set(&mut e, 1, 3, "=A1-'[Other book.xlsx]Sheet1'!$H56*B$2");
        let block = ok(e.copy_cells(0, area(1, 3, 1, 3), false));
        let options = PasteOptions::default();
        ok(e.paste_cells(0, area(3, 4, 3, 4), (3, 4), &block, options));
        assert_eq!(content(&e, 3, 4), "=B3-'[Other book.xlsx]Sheet1'!$H58*C$2");
    }

    #[test]
    fn transposing_swaps_relative_references_like_excel() {
        // Excel's answers (Paste Special > Transpose of C3:C4 at K10).
        let mut e = engine();
        set(&mut e, 3, 3, "=B3+$B3+B$3+$B$3+SUM(B2:B4)+D5");
        set(&mut e, 4, 3, "=SUM(B2:D2)");
        let block = ok(e.copy_block(0, area(3, 3, 4, 3), false));
        let options = PasteOptions {
            transpose: true,
            ..PasteOptions::default()
        };
        ok(e.paste_block(0, area(10, 11, 10, 12), 10, 11, &block, options));
        assert_eq!(content(&e, 10, 11), "=K9+$B3+B$3+$B$3+SUM(J9:L9)+M11");
        assert_eq!(content(&e, 10, 12), "=SUM(J9:J11)");
    }

    #[test]
    fn paste_values_and_formulas_keep_the_destinations_format() {
        let mut e = engine();
        set(&mut e, 1, 1, "4");
        set(&mut e, 1, 2, "=A1/8");
        e.evaluate();
        let percent = ok(e.style_with(0, &FormatChange::NumberFormat("0%".to_owned())));
        ok(e.set_style_index(0, 5, 2, percent));
        let block = ok(e.copy_block(0, area(1, 2, 1, 2), false));
        let values = PasteOptions {
            what: PasteWhat::Values,
            ..PasteOptions::default()
        };
        ok(e.paste_block(0, area(5, 2, 5, 2), 5, 2, &block, values));
        assert_eq!(content(&e, 5, 2), "0.5");
        assert_eq!(shown(&e, 5, 2), "50%");
        let formulas = PasteOptions {
            what: PasteWhat::Formulas,
            ..PasteOptions::default()
        };
        ok(e.paste_block(0, area(5, 2, 5, 2), 5, 2, &block, formulas));
        assert_eq!(content(&e, 5, 2), "=A5/8");
        assert_eq!(e.style_index(0, 5, 2), percent);
        // Pasting everything brings the copied (General) format.
        ok(e.paste_block(0, area(5, 2, 5, 2), 5, 2, &block, PasteOptions::default()));
        assert_eq!(e.style_index(0, 5, 2), 0);
    }

    #[test]
    fn blank_cells_clear_unless_skipped() {
        let mut e = engine();
        set(&mut e, 1, 1, "x");
        set(&mut e, 5, 1, "old");
        set(&mut e, 6, 1, "old");
        let block = ok(e.copy_block(0, area(1, 1, 2, 1), false));
        let skip = PasteOptions {
            skip_blanks: true,
            ..PasteOptions::default()
        };
        ok(e.paste_block(0, area(5, 1, 6, 1), 5, 1, &block, skip));
        assert_eq!(
            (content(&e, 5, 1), content(&e, 6, 1)),
            ("x".into(), "old".into())
        );
        ok(e.paste_block(0, area(5, 1, 6, 1), 5, 1, &block, PasteOptions::default()));
        assert_eq!(content(&e, 6, 1), "");
    }

    #[test]
    fn restoring_puts_cells_back() {
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        set(&mut e, 2, 1, "=A1+1");
        let before = ok(e.copy_block(0, area(1, 1, 3, 1), true));
        let source = ok(e.copy_block(0, area(1, 1, 1, 1), false));
        ok(e.paste_block(0, area(2, 1, 2, 1), 2, 1, &source, PasteOptions::default()));
        set(&mut e, 3, 1, "new");
        ok(e.restore_block(&before));
        assert_eq!(content(&e, 2, 1), "=A1+1");
        assert_eq!(content(&e, 3, 1), "");
    }

    #[test]
    fn cutting_moves_cells_and_what_points_at_them() {
        let mut e = engine();
        set(&mut e, 1, 1, "5");
        set(&mut e, 1, 2, "=A1*2+Z1");
        set(&mut e, 1, 3, "=$A$1+B1+SUM(A1:B1)+SUM(A1:A2)");
        let cut = area(1, 1, 1, 2);
        let block = ok(e.copy_block(0, cut, false));
        let refs = e.references_into(0, cut, 0, 5, 1);
        ok(e.clear_block(0, cut));
        ok(e.move_block(0, 5, 1, &block));
        for (s, r, c, text) in refs {
            ok(e.set_input(s, r, c, &text));
        }
        assert_eq!(content(&e, 5, 2), "=A5*2+Z1", "Z1 stays, A1 follows");
        assert_eq!(content(&e, 1, 3), "=$A$5+B5+SUM(A5:B5)+SUM(A1:A2)");
        assert_eq!(content(&e, 1, 1), "");
        e.evaluate();
        assert_eq!(shown(&e, 5, 2), "10");
        assert_eq!(shown(&e, 1, 3), "30");
    }

    #[test]
    fn moving_relative_blocks_needs_no_text() {
        let mut e = engine();
        set(&mut e, 1, 1, "2");
        set(&mut e, 2, 1, "=A1*2");
        let cut = area(1, 1, 2, 1);
        let block = ok(e.copy_block(0, cut, false));
        ok(e.clear_block(0, cut));
        ok(e.move_block(0, 1, 3, &block));
        assert_eq!(content(&e, 2, 3), "=C1*2");
    }

    #[test]
    fn block_data_has_values_and_excels_formulas() {
        let mut e = engine();
        set(&mut e, 1, 1, "2");
        set(&mut e, 2, 1, "=A1*2");
        set(&mut e, 2, 2, "text");
        set(&mut e, 3, 1, "=1/0");
        e.evaluate();
        let block = ok(e.copy_block(0, area(1, 1, 3, 2), false));
        let data = ok(e.block_data(&block));
        assert_eq!((data.rows, data.cols), (3, 2));
        let cell = |r, c| {
            data.cells
                .iter()
                .find(|d| d.row == r && d.col == c)
                .cloned()
        };
        assert_eq!(cell(1, 0).map(|d| d.value), Some(CellValue::Number(4.0)));
        assert_eq!(
            cell(1, 0).and_then(|d| d.formula).as_deref(),
            Some("=R[-1]C*2")
        );
        assert_eq!(
            cell(1, 1).map(|d| d.value),
            Some(CellValue::Text("text".into()))
        );
        assert_eq!(
            cell(2, 0).map(|d| d.value),
            Some(CellValue::Error("#DIV/0!".into()))
        );
        assert!(data.looks.contains_key(&0));
    }

    #[test]
    fn reads_relative_formula_references() {
        let refs =
            rc_refs("R[-1]C[-1]+R3C3+SUM(R[-1]C[-1]:R[0]C[0])+ROUND(R1C[-1]:R1048576C[-1],2)")
                .unwrap_or_default();
        assert_eq!(refs.len(), 4);
        assert_eq!(refs[0].first, (Coord::Rel(-1), Coord::Rel(-1)));
        assert_eq!(refs[1].first, (Coord::Abs(3), Coord::Abs(3)));
        assert_eq!(refs[2].last, (Coord::Rel(0), Coord::Rel(0)));
        assert_eq!(refs[3].last, (Coord::Abs(1_048_576), Coord::Rel(-1)));
        let refs = rc_refs("'My ''x'' sheet'!R1C1&\"R1C1\"&Data!R[2]C").unwrap_or_default();
        // `R[2]C` without a column number is not IronCalc's form: skipped as
        // a name, the quoted text isn't a reference.
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].sheet.as_deref(), Some("My 'x' sheet"));
    }

    #[test]
    fn writes_excels_r1c1() {
        assert_eq!(
            excel_r1c1("R[0]C[-1]+R1C1*R[2]C[0]&\"R[0]C[0]\""),
            "=RC[-1]+R1C1*R[2]C&\"R[0]C[0]\""
        );
    }

    #[test]
    fn shifts_reference_texts() {
        assert_eq!(shift_reference_text("A1", 2, 1).as_deref(), Some("B3"));
        assert_eq!(shift_reference_text("$A$1", 2, 1).as_deref(), Some("$B$3"));
        assert_eq!(
            shift_reference_text("Sheet1!$A1:B$2", 1, 1).as_deref(),
            Some("Sheet1!$B2:C$3")
        );
        assert_eq!(shift_reference_text("D:D", 5, 2).as_deref(), Some("F:F"));
        assert_eq!(shift_reference_text("4:$5", 1, 9).as_deref(), Some("5:$6"));
        assert_eq!(shift_reference_text("A1", -1, 0), None);
        assert_eq!(shift_reference_text("Total", 1, 1), None);
    }
}
