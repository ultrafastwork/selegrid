//! Sorting rows as Excel does (M8): Excel's order of mixed values, and
//! moving the rows' cells.
//!
//! What Excel does (checked with the installed Excel, `scripts/excel-structure.ps1`):
//!
//! - Numbers (dates are numbers) come first, then text, FALSE, TRUE,
//!   errors, and blanks last; descending turns all of it round but the
//!   blanks, which stay last. Equal rows keep their order.
//! - Text ignores case. Letters with accents sort after the plain letter;
//!   hyphens and apostrophes only count between texts that are otherwise
//!   the same.
//! - Hidden rows stay where they are.
//! - Cells move with their values, formulas and formats, hyperlinks and
//!   notes; row heights, conditional formats and data validation stay.
//! - A moved formula's relative references shift as in a copy, but those
//!   naming a sheet (even their own) keep pointing where they pointed.
//! - Merged cells and parts of arrays are refused.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ironcalc::base::expressions::parser::Node;
use ironcalc::base::types::{Cell, Comment, FormulaValue, Link, SpillValue};

use crate::clip::{Coord, RcRef, column_letters, rc_refs, shifted_text};
use crate::structure::{ARRAY_PART, Axis, CellMoves, SheetChange, SortedRows};
use crate::{CalcError, CellArea, IronCalcEngine, MAX_ROWS, coords, to_u32};

const MERGED: &str = "To do this, all the merged cells need to be the same size.";

/// What a level of a sort looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOn {
    #[default]
    Values,
    /// Cells filled with this color (0xRRGGBB; `None`: no fill) go first.
    Fill(Option<u32>),
    /// Cells with this font color (0xRRGGBB; `None`: automatic) go first.
    FontColor(Option<u32>),
}

/// One level of a sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey {
    pub col: u32,
    /// Largest first; for a color: last instead of first.
    pub descending: bool,
    pub on: SortOn,
}

/// A value's place in Excel's order: its kind, then the start of its key
/// (all of it for a number), then the whole key in the arena.
#[derive(Debug, Clone, Copy)]
struct SortValue {
    kind: u8,
    prefix: u64,
    start: u32,
    len: u32,
}

const NUMBER: u8 = 0;
const TEXT: u8 = 1;
const BOOLEAN: u8 = 2;
const ERROR: u8 = 3;
const BLANK: u8 = 4;

impl SortValue {
    fn plain(kind: u8, prefix: u64) -> Self {
        Self {
            kind,
            prefix,
            start: 0,
            len: 0,
        }
    }

    fn number(v: f64) -> Self {
        // The bits of a float in an order integers have.
        let v = if v == 0.0 { 0.0 } else { v };
        let bits = v.to_bits();
        let ordered = if bits >> 63 == 1 {
            !bits
        } else {
            bits | (1 << 63)
        };
        Self::plain(NUMBER, ordered)
    }

    fn compare(&self, other: &Self, keys: &[u8], descending: bool) -> Ordering {
        // Blanks are last both ways.
        match (self.kind == BLANK, other.kind == BLANK) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        let order = self
            .kind
            .cmp(&other.kind)
            .then(self.prefix.cmp(&other.prefix))
            .then_with(|| self.key(keys).cmp(other.key(keys)));
        if descending { order.reverse() } else { order }
    }

    fn key<'a>(&self, keys: &'a [u8]) -> &'a [u8] {
        let start = self.start as usize;
        keys.get(start..start + self.len as usize).unwrap_or(&[])
    }
}

/// Accented Latin letters by accent, in the order Windows weighs them: the
/// letters, and the plain letters they sort with.
const ACCENTS: [(u8, &str, &str); 15] = [
    (3, "áéíóúýćĺńŕśźÁÉÍÓÚÝĆĹŃŔŚŹ", "aeiouyclnrszaeiouyclnrsz"),
    (4, "àèìòùÀÈÌÒÙ", "aeiouaeiou"),
    (5, "ċėġıżĊĖĠİŻ", "cegizcegiz"),
    (6, "âêîôûĉĝĥĵŝŵŷÂÊÎÔÛĈĜĤĴŜŴŶ", "aeioucghjswyaeioucghjswy"),
    (7, "äëïöüÿÄËÏÖÜŸ", "aeiouyaeiouy"),
    (8, "čďěľňřšťžČĎĚĽŇŘŠŤŽ", "cdelnrstzcdelnrstz"),
    (9, "ăĕğĭŏŭĂĔĞĬŎŬ", "aegiouaegiou"),
    (10, "ãĩñõũÃĨÑÕŨ", "ainouainou"),
    (11, "āēīōūĀĒĪŌŪ", "aeiouaeiou"),
    (12, "åůÅŮ", "auau"),
    (13, "ąęįųĄĘĮŲ", "aeiuaeiu"),
    (14, "çģķļņŗşţÇĢĶĻŅŖŞŢ", "cgklnrstcgklnrst"),
    (15, "őűŐŰ", "ouou"),
    (16, "øđħłŧØĐĦŁŦ", "odhltodhlt"),
    (17, "ðÐ", "dd"),
];

/// Signs in Excel's order (the installed Excel sorted them), but for dashes
/// and the apostrophe.
const SIGNS: &str = " \u{a0}\u{200b}!\"#$%&()*,./:;?@[\\]^_`{|}~¡¦¨¯´¸¿’“”′″‹›¢£¤¥₩€₹+<=≠>±«»×÷≈≤≥■▲▼►●→←§©¬®°µ¶·…☆★✓✔†‡•‰";

/// Dashes and the apostrophe, which only count between texts that are
/// otherwise the same, in Excel's order.
const IGNORED: &str = "\u{ad}'-\u{ff0d}\u{2212}\u{2010}\u{2011}\u{2043}\u{2012}–—\u{2015}";

// First weights: signs from 4, then these, with room for a half (½) after 0.
const OTHER_SIGN: u32 = 100;
const DIGIT: u32 = 110;
const LETTER: u32 = 140;
/// After every letter that follows `n` in `№`, `t` in `™`.
const LAST: u32 = 0xEE;

/// `c`'s place in `signs`, counted from 0.
fn place_in(signs: &str, c: char) -> Option<u32> {
    signs
        .chars()
        .position(|s| s == c)
        .and_then(|i| u32::try_from(i).ok())
}

/// The accented letter's plain letter and accent.
fn accent_of(c: char) -> Option<(char, u8)> {
    ACCENTS.iter().find_map(|&(weight, letters, plain)| {
        let at = letters.chars().position(|l| l == c)?;
        Some((plain.chars().nth(at)?, weight))
    })
}

/// Appends to `out` the key `text` sorts by: comparing two keys byte by
/// byte is Excel's order of the texts.
pub(crate) fn collation_key(text: &str, match_case: bool, out: &mut Vec<u8>) {
    // First the letters, then the accents, then the case, then hyphens and
    // apostrophes: each only matters when all before it is the same.
    let mut accents: Vec<u8> = Vec::new();
    let mut cases: Vec<u8> = Vec::new();
    let mut ignored: Vec<(u16, u8)> = Vec::new();
    let mut at: u16 = 0;
    let mut put = |out: &mut Vec<u8>, weight: u32, accent: u8, upper: bool| {
        if weight < 0xF0 {
            out.push(u8::try_from(weight).unwrap_or(0xEF));
        } else {
            let [_, a, b, c] = weight.to_be_bytes();
            out.extend([0xF0, a, b, c]);
        }
        accents.push(accent);
        cases.push(if upper { 3 } else { 2 });
        at = at.saturating_add(1);
        at
    };
    let mut place: u16 = 0;
    let letter = |c: char| LETTER + (c.to_ascii_lowercase() as u32 - 'a' as u32);
    let digit = |d: u32| DIGIT + 2 * d;
    for c in text.chars() {
        match c {
            '-' => ignored.push((place, 4)),
            '\'' => ignored.push((place, 3)),
            'a'..='z' | 'A'..='Z' => place = put(out, letter(c), 2, c.is_ascii_uppercase()),
            '0'..='9' => place = put(out, digit(c as u32 - '0' as u32), 2, false),
            _ if c.is_ascii() => {
                // Control characters before everything.
                let weight = place_in(SIGNS, c).map_or(2, |i| 4 + i);
                place = put(out, weight, 2, false);
            }
            'æ' | 'Æ' => {
                put(out, letter('a'), 2, c == 'Æ');
                place = put(out, letter('e'), 2, c == 'Æ');
            }
            'œ' | 'Œ' => {
                put(out, letter('o'), 2, c == 'Œ');
                place = put(out, letter('e'), 2, c == 'Œ');
            }
            'ß' => {
                put(out, letter('s'), 2, false);
                place = put(out, letter('s'), 2, false);
            }
            // As the space, the digits, and letters of their own.
            '\u{3000}' => place = put(out, 4, 3, false),
            '¼' => place = put(out, digit(0) + 1, 2, false),
            '½' => place = put(out, digit(0) + 1, 3, false),
            '¾' => place = put(out, digit(0) + 1, 4, false),
            '¹' => place = put(out, digit(1), 3, false),
            '²' => place = put(out, digit(2), 3, false),
            '³' => place = put(out, digit(3), 3, false),
            '∞' => place = put(out, digit(9) + 1, 2, false),
            '№' => {
                put(out, letter('n'), 2, false);
                place = put(out, LAST, 2, false);
            }
            '™' => {
                put(out, letter('t'), 2, false);
                place = put(out, LAST, 2, false);
            }
            _ => {
                if let Some(i) = place_in(IGNORED, c) {
                    ignored.push((place, 2 + u8::try_from(i).unwrap_or(0)));
                } else if let Some(i) = place_in(SIGNS, c) {
                    place = put(out, 4 + i, 2, false);
                } else if let Some((plain, accent)) = accent_of(c) {
                    place = put(out, letter(plain), accent, c.is_uppercase());
                } else if c.is_alphanumeric() {
                    // Other scripts after Latin, by their code points.
                    for l in c.to_lowercase() {
                        place = put(out, 0x1_0000 + l as u32, 2, c.is_uppercase());
                    }
                } else {
                    // Other signs after those, by their code points.
                    put(out, OTHER_SIGN, 2, false);
                    place = put(out, 0x1_0000 + c as u32, 2, false);
                }
            }
        }
    }
    let trim = |v: &mut Vec<u8>| {
        while v.last() == Some(&2) {
            v.pop();
        }
    };
    out.push(1);
    trim(&mut accents);
    out.append(&mut accents);
    out.push(1);
    if match_case {
        trim(&mut cases);
        out.append(&mut cases);
    }
    out.push(1);
    for (place, weight) in ignored {
        // Further on in the text sorts first.
        out.extend((u16::MAX - place).to_be_bytes());
        out.push(weight);
    }
}

/// Compares two texts as Excel sorts them.
pub fn compare_texts(a: &str, b: &str) -> Ordering {
    text_key(a).cmp(&text_key(b))
}

/// Texts whose keys are in order sort as Excel sorts them (a filter's
/// value list).
pub fn text_key(text: &str) -> Vec<u8> {
    let mut key = Vec::new();
    collation_key(text, false, &mut key);
    key
}

/// Builds sort values, each text's key made once.
struct Keys {
    arena: Vec<u8>,
    match_case: bool,
    /// By shared string.
    shared: Vec<Option<SortValue>>,
}

impl Keys {
    fn text(&mut self, text: &str) -> SortValue {
        let start = self.arena.len();
        collation_key(text, self.match_case, &mut self.arena);
        let key = &self.arena[start..];
        let mut first = [0u8; 8];
        for (to, from) in first.iter_mut().zip(key) {
            *to = *from;
        }
        SortValue {
            kind: TEXT,
            prefix: u64::from_be_bytes(first),
            // Four gigabytes of keys: past it, only their starts compare.
            start: u32::try_from(start).unwrap_or(u32::MAX),
            len: u32::try_from(key.len()).unwrap_or(0),
        }
    }

    fn cell(&mut self, cell: &Cell, strings: &[String]) -> SortValue {
        let boolean = |b: bool| SortValue::plain(BOOLEAN, u64::from(b));
        let error = SortValue::plain(ERROR, 0);
        match cell {
            Cell::EmptyCell { .. } => SortValue::plain(BLANK, 0),
            Cell::BooleanCell { v, .. } => boolean(*v),
            Cell::NumberCell { v, .. } => SortValue::number(*v),
            Cell::ErrorCell { .. } => error,
            Cell::SharedString { si, .. } => {
                let at = usize::try_from(*si).unwrap_or(usize::MAX);
                if let Some(Some(known)) = self.shared.get(at) {
                    return *known;
                }
                let made = self.text(strings.get(at).map_or("", String::as_str));
                if let Some(slot) = self.shared.get_mut(at) {
                    *slot = Some(made);
                }
                made
            }
            Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                FormulaValue::Unevaluated => SortValue::number(0.0),
                FormulaValue::Boolean(b) => boolean(*b),
                FormulaValue::Number(n) => SortValue::number(*n),
                FormulaValue::Text(t) => self.text(t),
                FormulaValue::Error { ei, .. } => {
                    if *ei == ironcalc::base::expressions::token::Error::CIRC {
                        SortValue::number(0.0)
                    } else {
                        error
                    }
                }
            },
            Cell::SpillCell { v, .. } => match v {
                SpillValue::Boolean(b) => boolean(*b),
                SpillValue::Number(n) => SortValue::number(*n),
                SpillValue::Text(t) => self.text(t),
                SpillValue::Error(_) => error,
            },
        }
    }
}

/// What takes back [`IronCalcEngine::reorder_rows`]. Opaque.
#[derive(Debug)]
pub struct SortUndo {
    sheet: u32,
    left: i32,
    right: i32,
    /// (row, the row its cells came from), for the rows that changed.
    moves: Vec<(i32, i32)>,
    /// Formulas given a new text, as they were, where they were.
    rewritten: Vec<(i32, i32, Cell)>,
    edited: Option<HashSet<(i32, i32)>>,
    links: Option<HashMap<(i32, i32), Link>>,
    comments: Option<Vec<Comment>>,
    logged: bool,
    /// The sheet has drawings: its rows' moves were logged too.
    drawn: bool,
}

/// What a formula needs when its cell moves to another row.
enum Moving {
    /// Nothing: its relative text means the same there.
    Same,
    /// A new text when a reference names a sheet (`always`: one is relative
    /// to the row) or a range would leave the sheet.
    Refs {
        rc: Arc<str>,
        refs: Vec<RcRef>,
        always: bool,
    },
    /// IronCalc couldn't read it (a link to another workbook): its text as
    /// typed, shifted here.
    Unread(Arc<str>),
}

/// The row an end of a reference points at from row `to`, if it is on the
/// sheet.
fn on_sheet(row: Coord, to: i32) -> Option<i64> {
    let at = row.at(to_u32(to));
    (1..=i64::from(MAX_ROWS)).contains(&at).then_some(at)
}

/// Whether one end of the range `r` (and only one) leaves the sheet for a
/// cell in row `to`: Excel's sort then stops it at the sheet's edge.
fn half_off(r: &RcRef, to: i32) -> bool {
    r.sheet.is_none() && on_sheet(r.first.0, to).is_some() != on_sheet(r.last.0, to).is_some()
}

/// `rc` for a cell moving from row `from` to row `to`: references that name
/// a sheet keep pointing at the same rows, ranges stop at the sheet's edge,
/// what lies outside it is `#REF!`.
fn moved_rc(rc: &str, refs: &[RcRef], from: i32, to: i32) -> String {
    let by = i64::from(from) - i64::from(to);
    let corner = |(row, col): (Coord, Coord), out: &mut String| {
        match row {
            Coord::Rel(n) => out.push_str(&format!("R[{n}]")),
            Coord::Abs(n) => out.push_str(&format!("R{n}")),
        }
        match col {
            Coord::Rel(n) => out.push_str(&format!("C[{n}]")),
            Coord::Abs(n) => out.push_str(&format!("C{n}")),
        }
    };
    let mut out = String::with_capacity(rc.len() + 8);
    let mut at = 0;
    for r in refs {
        let (mut first, mut last) = (r.first, r.last);
        let half = half_off(r, to);
        for row in [&mut first.0, &mut last.0] {
            if let Coord::Rel(n) = row {
                if r.sheet.is_some() {
                    *n += by;
                } else if half {
                    let edge = row.at(to_u32(to)).clamp(1, i64::from(MAX_ROWS));
                    *row = Coord::Rel(edge - i64::from(to));
                }
            }
        }
        out.push_str(rc.get(at..r.start).unwrap_or(""));
        if r.sheet.is_none() && on_sheet(first.0, to).is_none() {
            out.push_str("#REF!");
        } else {
            corner(first, &mut out);
            if rc.get(r.start..r.end).is_some_and(|t| t.contains(':')) {
                out.push(':');
                corner(last, &mut out);
            }
        }
        at = r.end;
    }
    out.push_str(rc.get(at..).unwrap_or(""));
    out
}
impl IronCalcEngine {
    /// The visible rows of `area`, in Excel's order by `keys`: the first
    /// one goes to the first visible row, and so on.
    pub(crate) fn sort_rows(
        &self,
        sheet: u32,
        area: CellArea,
        keys: &[SortKey],
        match_case: bool,
    ) -> Result<Vec<u32>, CalcError> {
        coords(area.top, area.left)?;
        coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let hidden: HashSet<u32> = self.hidden_lines(sheet, Axis::Rows).into_iter().collect();
        let rows: Vec<u32> = (area.top..=area.bottom)
            .filter(|r| !hidden.contains(r))
            .collect();
        let strings = &self.model.workbook.shared_strings;
        let mut made = Keys {
            arena: Vec::new(),
            match_case,
            shared: vec![None; strings.len()],
        };
        let blank = SortValue::plain(BLANK, 0);
        let mut columns: Vec<(Vec<SortValue>, bool)> = Vec::with_capacity(keys.len());
        for key in keys {
            let (_, col) = coords(1, key.col)?;
            let mut looks: HashMap<u32, bool> = HashMap::new();
            let values = rows
                .iter()
                .map(|&r| {
                    let r = r as i32;
                    let (want, font) = match key.on {
                        SortOn::Values => {
                            return ws
                                .sheet_data
                                .cell(r, col)
                                .map_or(blank, |c| made.cell(&c, strings));
                        }
                        SortOn::Fill(rgb) => (rgb, false),
                        SortOn::FontColor(rgb) => (rgb, true),
                    };
                    let style = self.style_at(sheet, r, col);
                    let first = *looks.entry(style).or_insert_with(|| {
                        self.styles.look(style).color_of(font) == want.filter(|&c| !font || c != 0)
                    });
                    SortValue::plain(NUMBER, u64::from(!first))
                })
                .collect();
            columns.push((values, key.descending));
        }
        let mut order: Vec<u32> = (0..u32::try_from(rows.len()).unwrap_or(0)).collect();
        let arena = &made.arena;
        order.sort_by(|&a, &b| {
            for (values, descending) in &columns {
                let order = values[a as usize].compare(&values[b as usize], arena, *descending);
                if order != Ordering::Equal {
                    return order;
                }
            }
            Ordering::Equal
        });
        Ok(order.into_iter().map(|i| rows[i as usize]).collect())
    }

    /// Why Excel would refuse to reorder the rows of `area`.
    fn check_reorder(&self, sheet: u32, area: &CellArea) -> Result<(), CalcError> {
        let overlaps = |top: u32, left: u32, bottom: u32, right: u32| {
            top <= area.bottom && bottom >= area.top && left <= area.right && right >= area.left
        };
        if self
            .merges(sheet)
            .iter()
            .any(|m| overlaps(m.top, m.left, m.bottom, m.right))
        {
            return Err(CalcError(MERGED.to_owned()));
        }
        let ws = self.model.workbook.worksheet(sheet)?;
        for (r, c, cell) in ws.sheet_data.cells() {
            if let Cell::ArrayFormula { r: (w, h), .. } = &*cell
                && (*w > 1 || *h > 1)
            {
                let (r, c) = (to_u32(r), to_u32(c));
                if overlaps(r, c, r + to_u32(*h) - 1, c + to_u32(*w) - 1) {
                    return Err(CalcError(ARRAY_PART.to_owned()));
                }
            }
        }
        Ok(())
    }

    /// Moves the cells of `area`'s visible rows into the order `rows`
    /// gives (from [`IronCalcEngine::sort_rows`]).
    pub(crate) fn reorder_rows(
        &mut self,
        sheet: u32,
        area: CellArea,
        rows: &[u32],
    ) -> Result<SortUndo, CalcError> {
        let (_, left) = coords(area.top, area.left)?;
        let (_, right) = coords(area.bottom, area.right)?;
        self.check_reorder(sheet, &area)?;
        let mut targets = rows.to_vec();
        targets.sort_unstable();
        let moves: Vec<(i32, i32)> = targets
            .iter()
            .zip(rows)
            .filter(|(to, from)| to != from)
            .map(|(&to, &from)| (to as i32, from as i32))
            .collect();
        self.move_rows(sheet, left, right, moves)
    }

    fn move_rows(
        &mut self,
        sheet: u32,
        left: i32,
        right: i32,
        moves: Vec<(i32, i32)>,
    ) -> Result<SortUndo, CalcError> {
        let edited = self
            .tracks_edits(sheet)
            .then(|| self.edited.get(sheet as usize).cloned())
            .flatten();
        let ws = self.model.workbook.worksheet(sheet)?;
        let sheet_id = ws.sheet_id;
        let parsed = self.model.parsed_formulas.get(sheet as usize);
        // Formulas whose text isn't the same in their new row.
        let mut moving: HashMap<i32, Moving> = HashMap::new();
        let mut rewrites: Vec<(i32, i32, String)> = Vec::new();
        let mut rewritten = Vec::new();
        for &(to, from) in &moves {
            for (col, cell) in ws.sheet_data.cells_in_row_between(from, left, right) {
                let Some(f) = cell.get_formula() else {
                    continue;
                };
                let facts = moving.entry(f).or_insert_with(|| {
                    let Some((rc, i)) = usize::try_from(f)
                        .ok()
                        .and_then(|i| Some((ws.shared_formulas.get(i)?, i)))
                    else {
                        return Moving::Same;
                    };
                    let node = parsed.and_then(|p| p.get(i)).map(|p| &*p.0);
                    if matches!(node, Some(Node::ParseErrorKind { .. })) {
                        return Moving::Unread(Arc::from(rc.as_str()));
                    }
                    let Some(refs) = rc_refs(rc) else {
                        return Moving::Same;
                    };
                    let relative = |r: &RcRef| {
                        matches!(
                            (r.first.0, r.last.0),
                            (Coord::Rel(_), _) | (_, Coord::Rel(_))
                        )
                    };
                    let always = refs.iter().any(|r| r.sheet.is_some() && relative(r));
                    if always || refs.iter().any(|r| r.first.0 != r.last.0 && relative(r)) {
                        let rc = Arc::from(rc.as_str());
                        Moving::Refs { rc, refs, always }
                    } else {
                        Moving::Same
                    }
                });
                let text = match facts {
                    Moving::Same => continue,
                    Moving::Refs { rc, refs, always } => {
                        if !*always && !refs.iter().any(|r| half_off(r, to)) {
                            continue;
                        }
                        moved_rc(rc, refs, from, to)
                    }
                    Moving::Unread(text) => {
                        let shifted = shifted_text(text, (i64::from(to - from), 0), true);
                        if shifted == **text {
                            continue;
                        }
                        shifted
                    }
                };
                rewrites.push((to, col, text));
                rewritten.push((from, col, cell.into_owned()));
            }
        }
        let place: HashMap<i32, i32> = moves.iter().map(|&(to, from)| (from, to)).collect();
        let inside = |r: i32, c: i32| {
            (left..=right)
                .contains(&c)
                .then(|| place.get(&r).copied())
                .flatten()
        };
        let links = ws
            .links
            .keys()
            .any(|&(r, c)| inside(r, c).is_some())
            .then(|| ws.links.clone());
        let mut notes: CellMoves = Vec::new();
        for note in &ws.comments {
            let Some(at) = cell_of(&note.cell_ref) else {
                continue;
            };
            if let Some(to) = inside(at.0, at.1) {
                let col = to_u32(at.1);
                notes.push(((to_u32(at.0), col), (to_u32(to), col)));
            }
        }
        let comments = (!notes.is_empty()).then(|| ws.comments.clone());

        self.permute_cells(sheet, left, right, &moves)?;
        let mut lookup = HashMap::new();
        for (row, col, rc) in &rewrites {
            self.give_formula(sheet, (*row, *col), rc, &mut lookup)?;
        }
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        if links.is_some() {
            ws.links = std::mem::take(&mut ws.links)
                .into_iter()
                .map(|((r, c), link)| ((inside(r, c).unwrap_or(r), c), link))
                .collect();
        }
        if comments.is_some() {
            for note in &mut ws.comments {
                if let Some((r, c)) = cell_of(&note.cell_ref)
                    && let Some(to) = inside(r, c)
                {
                    note.cell_ref = format!("{}{to}", column_letters(to_u32(c)));
                }
            }
            self.changes.push(SheetChange::Moved {
                sheet_id,
                cells: notes,
            });
        }
        if edited.is_some() {
            self.mark_moved(sheet, left, right, &moves)?;
        }
        let drawn = self.drawn.contains(&sheet_id) && !moves.is_empty();
        if drawn {
            self.log_sorted(sheet, left, right, &moves)?;
        }
        Ok(SortUndo {
            sheet,
            left,
            right,
            moves,
            rewritten,
            edited,
            logged: comments.is_some(),
            drawn,
            links,
            comments,
        })
    }

    /// Logs where the rows went, for the pictures on them.
    fn log_sorted(
        &mut self,
        sheet: u32,
        left: i32,
        right: i32,
        moves: &[(i32, i32)],
    ) -> Result<(), CalcError> {
        let mut by_from: Vec<(u32, u32)> = moves
            .iter()
            .map(|&(to, from)| (to_u32(from), to_u32(to)))
            .collect();
        by_from.sort_unstable();
        let widths = crate::Engine::custom_column_widths(self, sheet)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let moved = |row: u32| by_from.binary_search_by_key(&row, |m| m.0).is_ok();
        let heights = ws
            .rows
            .iter()
            .map(|r| (to_u32(r.r), r.height))
            .filter(|r| moved(r.0))
            .collect();
        let rows = Arc::new(SortedRows {
            left: to_u32(left),
            right: to_u32(right),
            heights,
            widths,
            moves: by_from,
        });
        self.changes.push(SheetChange::Sorted {
            sheet_id: ws.sheet_id,
            rows,
        });
        Ok(())
    }

    /// Every moved cell's file text is another cell's now.
    fn mark_moved(
        &mut self,
        sheet: u32,
        left: i32,
        right: i32,
        moves: &[(i32, i32)],
    ) -> Result<(), CalcError> {
        let ws = self.model.workbook.worksheet(sheet)?;
        let mut cells = Vec::new();
        for &(to, _) in moves {
            for (col, cell) in ws.sheet_data.cells_in_row_between(to, left, right) {
                if cell.get_formula().is_some() {
                    cells.push((to, col));
                }
            }
        }
        for (row, col) in cells {
            self.set_edited(sheet, row, col, true);
        }
        Ok(())
    }

    /// Gives each row `to` the cells row `from` has between two columns,
    /// following the moves round so only one row is out at a time.
    fn permute_cells(
        &mut self,
        sheet: u32,
        left: i32,
        right: i32,
        moves: &[(i32, i32)],
    ) -> Result<(), CalcError> {
        self.reset_spills(sheet)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let data = &mut ws.sheet_data;
        // Sorted by row, so each row's source is found by a search.
        let mut sources = moves.to_vec();
        sources.sort_unstable();
        let mut done = vec![false; sources.len()];
        let find = |row: i32| sources.binary_search_by_key(&row, |m| m.0).ok();
        let take = |data: &ironcalc::base::sheet_data::SheetData, row: i32| -> Vec<(i32, Cell)> {
            data.cells_in_row_between(row, left, right)
                .map(|(c, cell)| (c, cell.into_owned()))
                .collect()
        };
        let put = |data: &mut ironcalc::base::sheet_data::SheetData,
                   row: i32,
                   cells: Vec<(i32, Cell)>| {
            let mut all: Vec<(i32, Cell)> = Vec::with_capacity(cells.len());
            let mut cells = Some(cells);
            for (c, cell) in data.cells_in_row(row) {
                if c >= left
                    && let Some(cells) = cells.take()
                {
                    all.extend(cells);
                }
                if c < left || c > right {
                    all.push((c, cell.into_owned()));
                }
            }
            if let Some(cells) = cells {
                all.extend(cells);
            }
            if all.is_empty() {
                data.remove_row(row);
            } else {
                data.set_row(row, all);
            }
        };
        for start in 0..sources.len() {
            if done[start] {
                continue;
            }
            let first = sources[start].0;
            let held = take(data, first);
            let mut at = start;
            loop {
                done[at] = true;
                let (to, from) = sources[at];
                if from == first {
                    put(data, to, held);
                    break;
                }
                let cells = take(data, from);
                put(data, to, cells);
                match find(from) {
                    Some(next) if !done[next] => at = next,
                    _ => return Err(CalcError("the rows to sort don't match".to_owned())),
                }
            }
        }
        Ok(())
    }

    /// Takes back a sort.
    pub(crate) fn unsort(&mut self, undo: SortUndo) -> Result<(), CalcError> {
        let SortUndo {
            sheet,
            left,
            right,
            moves,
            rewritten,
            edited,
            links,
            comments,
            logged,
            drawn,
        } = undo;
        let back: Vec<(i32, i32)> = moves.iter().map(|&(to, from)| (from, to)).collect();
        self.permute_cells(sheet, left, right, &back)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        for (row, col, cell) in rewritten {
            ws.sheet_data.set_cell(row, col, cell);
        }
        if let Some(links) = links {
            ws.links = links;
        }
        if let Some(comments) = comments {
            ws.comments = comments;
        }
        if logged
            && let Some(at) = self
                .changes
                .iter()
                .rposition(|c| matches!(c, SheetChange::Moved { .. }))
        {
            self.changes.remove(at);
        }
        if drawn
            && let Some(at) = self
                .changes
                .iter()
                .rposition(|c| matches!(c, SheetChange::Sorted { .. }))
        {
            self.changes.remove(at);
        }
        if let Some(edited) = edited
            && let Some(slot) = self.edited.get_mut(sheet as usize)
        {
            *slot = edited;
        }
        Ok(())
    }
}

/// The row and column of `B7` or `$B$7`.
fn cell_of(a1: &str) -> Option<(i32, i32)> {
    let plain = a1.replace('$', "");
    let letters = plain.bytes().take_while(u8::is_ascii_alphabetic).count();
    let col = crate::clip::column_number(plain.get(..letters)?)?;
    let row: i32 = plain.get(letters..)?.parse().ok()?;
    Some((row, i32::try_from(col).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::style::{Color, FormatChange};

    fn ok<T>(r: Result<T, CalcError>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    fn engine(rows: &[&[&str]]) -> IronCalcEngine {
        let mut e = ok(IronCalcEngine::new_empty());
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    ok(e.set_input(0, r as u32 + 1, c as u32 + 1, text));
                }
            }
        }
        e.evaluate();
        e
    }

    fn by(col: u32, descending: bool) -> SortKey {
        SortKey {
            col,
            descending,
            on: SortOn::Values,
        }
    }

    fn area(bottom: u32, right: u32) -> CellArea {
        CellArea {
            top: 1,
            left: 1,
            bottom,
            right,
        }
    }

    fn sort(e: &mut IronCalcEngine, area: CellArea, keys: &[SortKey]) -> SortUndo {
        let rows = ok(e.sort_rows(0, area, keys, false));
        ok(e.reorder_rows(0, area, &rows))
    }

    fn column(e: &IronCalcEngine, col: u32, rows: u32) -> Vec<String> {
        (1..=rows).map(|r| ok(e.content(0, r, col))).collect()
    }

    fn sorted(texts: &[&str]) -> Vec<String> {
        let mut texts: Vec<String> = texts.iter().map(|t| (*t).to_owned()).collect();
        texts.sort_by(|a, b| compare_texts(a, b));
        texts
    }

    #[test]
    fn mixed_values_sort_in_excels_order() {
        let rows: Vec<[&str; 1]> = [
            "b", "10", "", "TRUE", "=1/0", "A", "-5", "a", "=NA()", "FALSE", "'10", "B", "=\"\"",
            "2.5",
        ]
        .iter()
        .map(|t| [*t])
        .collect();
        let rows: Vec<&[&str]> = rows.iter().map(|r| r.as_slice()).collect();
        let mut e = engine(&rows);
        let before = column(&e, 1, 14);
        let undo = sort(&mut e, area(14, 1), &[by(1, false)]);
        assert_eq!(
            column(&e, 1, 14),
            [
                "-5", "2.5", "10", "=\"\"", "'10", "A", "a", "b", "B", "FALSE", "TRUE", "=1/0",
                "=NA()", ""
            ]
        );
        ok(e.unsort(undo));
        assert_eq!(column(&e, 1, 14), before);
        sort(&mut e, area(14, 1), &[by(1, true)]);
        assert_eq!(
            column(&e, 1, 14),
            [
                "=1/0", "=NA()", "TRUE", "FALSE", "b", "B", "A", "a", "'10", "=\"\"", "10", "2.5",
                "-5", ""
            ]
        );
    }

    #[test]
    fn texts_sort_as_the_installed_excel_sorted_them() {
        let expected = [
            "_b", "a", "a-", "-a", "ä", "Å", "a1", "a10", "a2", "ae", "b", "co op", "con", "coop",
            "co-op", "coop-a", "cooq", "e", "é", "è", "f", "n", "ñ", "o", "ø", "oneil", "o'neil",
            "oneim", "ss", "st", "z",
        ];
        let mut mixed = expected;
        mixed.reverse();
        assert_eq!(sorted(&mixed), expected);
        let expected = [
            "a b", "a\"b", "a$b", "a(b", "a,b", "a.b", "a/b", "a_b", "a~b", "a+b", "a<b", "a1",
            "aa", "AB", "a'b", "A-B", "A-B ",
        ];
        let mut mixed = expected;
        mixed.reverse();
        assert_eq!(sorted(&mixed), expected);
        assert_eq!(compare_texts("ABC", "abc"), Ordering::Equal);
        assert_eq!(compare_texts("Straße", "strasse"), Ordering::Equal);
        assert_eq!(compare_texts("z", "я"), Ordering::Less);
        let expected = [
            "-",
            "–",
            " a",
            "\u{3000}b",
            " c",
            "\u{a0}b",
            "\u{200b}b",
            "$5",
            "£5",
            "€5",
            "+5",
            "→",
            "•",
            "½",
            "1",
            "¹",
            "1/2",
            "10",
            "12",
            "1a",
            "2",
            "²",
            "5",
            "9",
            "∞",
            "a",
            "a-",
            "a–",
            "–a",
            "no",
            "nz",
            "№",
            "tm",
            "to",
            "™",
        ];
        let mut mixed = expected;
        mixed.reverse();
        assert_eq!(sorted(&mixed), expected);
    }

    #[test]
    fn match_case_puts_lower_case_first() {
        let mut e = engine(&[&["ABC"], &["abc"], &["Abc"], &["abb"]]);
        let rows = ok(e.sort_rows(0, area(4, 1), &[by(1, false)], true));
        ok(e.reorder_rows(0, area(4, 1), &rows));
        assert_eq!(column(&e, 1, 4), ["abb", "abc", "Abc", "ABC"]);
    }

    #[test]
    fn several_levels_and_equal_rows_keep_their_order() {
        let mut e = engine(&[
            &["b", "1", "first"],
            &["a", "2", "x"],
            &["b", "1", "second"],
            &["a", "3", "y"],
        ]);
        sort(&mut e, area(4, 3), &[by(1, false), by(2, true)]);
        assert_eq!(column(&e, 3, 4), ["y", "x", "first", "second"]);
    }

    #[test]
    fn formulas_move_as_excel_moves_them() {
        // Excel's answers for the same cells.
        let mut e = engine(&[
            &[
                "3",
                "=A2",
                "=SUM(A1:A3)",
                "=A$1+$A1",
                "=SUM(Other!A1:B2)+A1",
            ],
            &[
                "1",
                "=A1",
                "=SUM(A$1:A2)",
                "=OFFSET(A2,1,0)",
                "=Other!A$3+Sheet1!$B2",
            ],
            &["2", "=A3", "x", "=G3", "=A1"],
        ]);
        ok(e.add_sheet(1, "Other"));
        ok(e.set_input(0, 1, 5, "=SUM(Other!A1:B2)+A1"));
        ok(e.set_input(0, 2, 5, "=Other!A$3+Sheet1!$B2"));
        let before: Vec<Vec<String>> = (1..=5).map(|c| column(&e, c, 3)).collect();
        let undo = sort(&mut e, area(3, 5), &[by(1, false)]);
        let row = |e: &IronCalcEngine, r: u32| -> Vec<String> {
            (2..=5).map(|c| ok(e.content(0, r, c))).collect()
        };
        assert_eq!(
            row(&e, 1),
            [
                "=#REF!",
                "=SUM(A$1:A1)",
                "=OFFSET(A1,1,0)",
                "=Other!A$3+Sheet1!$B2"
            ]
        );
        assert_eq!(row(&e, 2), ["=A2", "x", "=G2", "=#REF!"]);
        assert_eq!(
            row(&e, 3),
            ["=A4", "=SUM(A3:A5)", "=A$1+$A3", "=SUM(Other!A1:B2)+A3"]
        );
        ok(e.unsort(undo));
        let after: Vec<Vec<String>> = (1..=5).map(|c| column(&e, c, 3)).collect();
        assert_eq!(after, before);
    }

    #[test]
    fn ranges_stop_at_the_sheets_edge_and_links_shift() {
        // Excel's answers: sorted from row 8 to row 2.
        for (formula, sorted) in [
            ("=SUM(D5:D7)", "=SUM(D1:D1)"),
            // Excel swaps the ends (`D$1:D2`): the same cells.
            ("=SUM(D$2:D7)", "=SUM(D$2:D1)"),
            ("=SUM(D2:D4)", "=SUM(#REF!:#REF!)"),
            ("=SUM(D3:E$9)", "=SUM(D1:E$9)"),
            (
                "=D8-'[Other book.xlsx]Sheet1'!H56",
                "=D2-'[Other book.xlsx]Sheet1'!H56",
            ),
        ] {
            let mut e = engine(&[&[], &["2"], &["3"], &["4"], &["5"], &["6"], &["7"], &["1"]]);
            ok(e.set_input(0, 8, 2, formula));
            e.evaluate();
            let range = CellArea {
                top: 2,
                left: 1,
                bottom: 8,
                right: 2,
            };
            let undo = sort(&mut e, range, &[by(1, false)]);
            assert_eq!(ok(e.content(0, 2, 2)), sorted, "{formula}");
            ok(e.unsort(undo));
            assert_eq!(ok(e.content(0, 8, 2)), formula);
        }
    }

    #[test]
    fn hidden_rows_and_other_columns_stay() {
        let mut e = engine(&[
            &["4", "a", "keep1"],
            &["3", "b", "keep2"],
            &["2", "c", "keep3"],
            &["1", "d", "keep4"],
        ]);
        let red = ok(e.style_with(0, &FormatChange::Fill(Some(Color::rgb(0xFF_0000)))));
        ok(e.set_style_index(0, 1, 2, red));
        ok(Engine::set_lines_hidden(
            &mut e,
            0,
            Axis::Rows,
            &[(3, 3)],
            true,
        ));
        sort(&mut e, area(4, 2), &[by(1, false)]);
        assert_eq!(column(&e, 1, 4), ["1", "3", "2", "4"]);
        assert_eq!(column(&e, 2, 4), ["d", "b", "c", "a"]);
        assert_eq!(column(&e, 3, 4), ["keep1", "keep2", "keep3", "keep4"]);
        assert_eq!(e.style_index(0, 4, 2), red, "formats move with the cells");
        // The colored cell on top, then at the bottom.
        let color = |descending| SortKey {
            col: 2,
            descending,
            on: SortOn::Fill(Some(0xFF_0000)),
        };
        sort(&mut e, area(4, 2), &[color(false)]);
        assert_eq!(column(&e, 2, 4), ["a", "d", "c", "b"]);
        sort(&mut e, area(4, 2), &[color(true)]);
        assert_eq!(column(&e, 2, 4), ["d", "b", "c", "a"]);
    }

    #[test]
    fn refuses_what_excel_refuses() {
        let mut e = engine(&[&["3", ""], &["1", ""], &["2", ""]]);
        ok(e.merge(
            0,
            CellArea {
                top: 1,
                left: 1,
                bottom: 1,
                right: 2,
            },
        ));
        let rows = ok(e.sort_rows(0, area(3, 2), &[by(1, false)], false));
        let err = e.reorder_rows(0, area(3, 2), &rows);
        assert_eq!(err.err().map(|e| e.to_string()).as_deref(), Some(MERGED));
        assert_eq!(column(&e, 1, 3), ["3", "1", "2"]);
    }

    /// Run with `cargo test -p fs-calc --profile dev-release -- --ignored
    /// --nocapture a_million_rows_sort`.
    #[test]
    #[ignore = "a measurement"]
    fn a_million_rows_sort() {
        let mut e = ok(IronCalcEngine::new_empty());
        let ws = e
            .model
            .workbook
            .worksheet_mut(0)
            .unwrap_or_else(|err| panic!("{err}"));
        let mut x = 1u64;
        for r in 1..=1_000_000 {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ws.sheet_data.set_row(
                r,
                (1..=10).map(|c| {
                    let v = ((x >> 20) % 1_000_000) as f64 + f64::from(c);
                    (c, Cell::NumberCell { v, s: 0 })
                }),
            );
        }
        let all = area(1_000_000, 10);
        let t = std::time::Instant::now();
        let rows = ok(e.sort_rows(0, all, &[by(1, false)], false));
        println!("order {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let undo = ok(e.reorder_rows(0, all, &rows));
        println!("move {:?}", t.elapsed());
        let t = std::time::Instant::now();
        ok(e.unsort(undo));
        println!("undo {:?}", t.elapsed());
    }
}
