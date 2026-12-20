//! Saving an .xlsx file fast: IronCalc's exporter writes everything but the
//! cells (styles, names, sizes, merged cells, conditional formats, links)
//! from a copy of the workbook without them, and the cells and shared
//! strings are written and compressed here on every core, as IronCalc's
//! exporter would write them (`export/worksheets.rs`, ironcalc 0.9.1)
//! except for:
//!
//! - formulas not edited since the file was opened keep the text the file
//!   had (`=(7*14)+B12` stays so), and shared formulas stay shared;
//! - IronCalc's own error values, which Excel refuses, become ones it knows
//!   (`#CIRC!` → 0, `#ERROR!` and `#N/IMPL` → `#N/A`), and formulas never
//!   calculated are written without a value; either way the file asks Excel
//!   to recalculate when it opens;
//! - shared strings keep their spaces (`xml:space="preserve"`).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ironcalc::base::Model;
use ironcalc::base::expressions::parser::Node;
use ironcalc::base::expressions::parser::stringify::{
    to_excel_array_formula_string, to_excel_string,
};
use ironcalc::base::expressions::token::Error;
use ironcalc::base::expressions::types::CellReferenceRC;
use ironcalc::base::expressions::utils::number_to_column;
use ironcalc::base::types::{
    ArrayKind, Cell, DefinedName, FormulaValue, Row, SheetData, SpillValue, Workbook,
};

use crate::chart::{Cells, Points};
use crate::cond::CondFormats;
use crate::drawing::{DEFAULT_SIZES, Drawings, Sizes};
use crate::filter::AutoFilter;
use crate::page::PageSetup;
use crate::valid::{RuleSet, Validations};
use crate::view::{SheetView, Views};

use super::assemble::SheetFormulas;
use super::tree::Elem;
use super::xml::escape_into;
use super::zip::{Deflated, LEVEL, Streamed};

/// About this many rows go to a worker at a time.
const ROWS_PER_PIECE: usize = 2048;
/// And this many shared strings.
const STRINGS_PER_PIECE: usize = 32_768;

/// Everything saving needs, copied from the engine so it can go back to
/// work while the file is written.
pub struct SaveSnapshot {
    pub(crate) workbook: Workbook,
    /// By sheet, by formula index: the parsed formulas.
    pub(crate) parsed: Vec<Vec<Arc<Node>>>,
    /// By sheet: the formula texts the file had.
    pub(crate) formulas: Arc<Vec<SheetFormulas>>,
    /// By sheet: the cells edited since the file was opened.
    pub(crate) edited: Vec<HashSet<(i32, i32)>>,
    /// The workbook's formats, written instead of IronCalc's.
    pub(crate) styles: crate::style::StyleBook,
    /// Structure changes since the file was opened, for what `fs-io` keeps.
    pub(crate) changes: Vec<crate::structure::SheetChange>,
    /// By sheet id: the AutoFilters.
    pub(crate) filters: HashMap<u32, Arc<AutoFilter>>,
    /// The conditional formats, validations and drawings.
    pub(crate) rules: RuleSet,
    /// By sheet id: the default row height and column width its file gives.
    pub(crate) defaults: HashMap<u32, (f64, f64)>,
    /// Pixels of the default font's widest digit.
    pub(crate) digit: f64,
    /// By sheet id: the `<sheetView>` the file had.
    pub(crate) file_views: HashMap<u32, Arc<Elem>>,
    /// How the sheets are shown now.
    pub(crate) views: Views,
}

/// The row height of a sheet that comes from no file: without it Excel
/// takes one of its own (14.25 points on some screens), and what lies over
/// the cells changes its size.
pub const OWN_ROW_HEIGHT: &str = "<sheetFormatPr defaultRowHeight=\"15\"/>";

impl std::fmt::Debug for SaveSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveSnapshot")
            .field("sheets", &self.workbook.worksheets.len())
            .finish_non_exhaustive()
    }
}

impl SaveSnapshot {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        model: &Model<'_>,
        formulas: Arc<Vec<SheetFormulas>>,
        edited: Vec<HashSet<(i32, i32)>>,
        styles: crate::style::StyleBook,
        changes: Vec<crate::structure::SheetChange>,
        filters: HashMap<u32, Arc<AutoFilter>>,
        rules: RuleSet,
        defaults: HashMap<u32, (f64, f64)>,
        digit: f64,
        file_views: HashMap<u32, Arc<Elem>>,
    ) -> Self {
        SaveSnapshot {
            workbook: model.workbook.clone(),
            parsed: model
                .parsed_formulas
                .iter()
                .map(|sheet| sheet.iter().map(|(node, _)| node.clone()).collect())
                .collect(),
            formulas,
            edited,
            styles,
            changes,
            filters,
            rules,
            defaults,
            digit,
            file_views,
            views: Views::default(),
        }
    }

    /// Saves the sheets as `views` shows them (else as the file did).
    pub fn show(&mut self, views: Views) {
        self.views = views;
    }
}

/// Each sheet's `<sheetView>`.
fn view_texts(workbook: &Workbook, files: &HashMap<u32, Arc<Elem>>, views: &Views) -> Vec<String> {
    let lines = |n: i32| u32::try_from(n).unwrap_or(0);
    let now: HashMap<u32, &SheetView> = views.sheets.iter().map(|(id, v)| (*id, v)).collect();
    (0..)
        .zip(&workbook.worksheets)
        .map(|(index, w): (u32, _)| {
            let file = files.get(&w.sheet_id).map(Arc::as_ref);
            let view = match now.get(&w.sheet_id) {
                Some(view) => (*view).clone(),
                None => file.map(SheetView::from_xml).unwrap_or_default(),
            };
            let frozen = (lines(w.frozen_rows), lines(w.frozen_columns));
            view.write(file, frozen, index == views.active).to_xml()
        })
        .collect()
}

/// A part of the package.
#[derive(Debug, Clone)]
pub enum Body {
    Plain(Vec<u8>),
    Streamed(Streamed),
}

/// The parts of an .xlsx file, ready to be zipped.
#[derive(Debug, Clone, Default)]
pub struct Package {
    /// (path, content) in the order to write them.
    pub parts: Vec<(String, Body)>,
    /// Some cells hold a value Excel must work out again: the file should
    /// ask to be recalculated when it opens (`fullCalcOnLoad`).
    pub recalc_on_load: bool,
    /// Rows and columns inserted or deleted, sheets renamed or deleted
    /// since the file was opened, in order: what the file keeps by position
    /// outside the engine must follow them.
    pub changes: Vec<crate::structure::SheetChange>,
    /// By sheet id: what lies over its cells, with the sizes of its rows and
    /// columns, for `fs-io` to write.
    pub drawings: HashMap<u32, (Drawings, Sizes)>,
    /// What the references of each chart hold now, by its version.
    pub charts: HashMap<u64, Vec<Arc<Points>>>,
}

/// One sheet's cells, taken out of the workbook.
struct SheetCells {
    name: String,
    data: SheetData,
    /// The rows written: those with cells and those with a height or style.
    rows: Vec<i32>,
    row_styles: HashMap<i32, Row>,
    rc: Vec<String>,
    parsed: Vec<Arc<Node>>,
    texts: HashMap<(i32, i32), String>,
    edited: HashSet<(i32, i32)>,
    groups: Groups,
}

/// The shared formulas still whole, to write back as shared.
#[derive(Default)]
struct Groups {
    /// By group: (anchor, `si`, range as written, text), for the groups
    /// whose anchor is unchanged.
    live: Vec<Live>,
    /// Column → (first row, last row, group) sorted by first row.
    by_column: HashMap<i32, Vec<(i32, i32, usize)>>,
    /// The tallest range in each column, to bound the search.
    tallest: HashMap<i32, i32>,
    anchors: HashMap<(i32, i32), usize>,
}

struct Live {
    anchor: (i32, i32),
    range: (i32, i32, i32, i32),
    rc: String,
    text: String,
    si: usize,
    bounds: (i32, i32, i32, i32),
}

enum Formula<'a> {
    Own(std::borrow::Cow<'a, str>),
    SharedAnchor(usize),
    SharedMember(usize),
}

impl SheetCells {
    fn unedited(&self, r: i32, c: i32) -> bool {
        !self.edited.contains(&(r, c))
    }

    /// The group a cell can write its formula as a member of.
    fn group_of(&self, r: i32, c: i32, f: i32) -> Option<usize> {
        let list = self.groups.by_column.get(&c)?;
        let tallest = self.groups.tallest.get(&c).copied().unwrap_or(0);
        let end = list.partition_point(|(first, _, _)| *first <= r);
        let rc = usize::try_from(f).ok().and_then(|f| self.rc.get(f))?;
        for &(first, last, g) in list[..end].iter().rev() {
            if r - first > tallest {
                break;
            }
            if r > last {
                continue;
            }
            let live = &self.groups.live[g];
            let (ar, ac) = live.anchor;
            if (r, c) != live.anchor
                && (ar, ac) < (r, c)
                && live.range.1 <= c
                && c <= live.range.3
                && &live.rc == rc
                && self.unedited(r, c)
            {
                return Some(g);
            }
        }
        None
    }

    fn plan_groups(&mut self, formulas: &SheetFormulas) {
        let mut groups = Groups::default();
        for group in &formulas.groups {
            let (ar, ac) = group.anchor;
            if !self.unedited(ar, ac) {
                continue;
            }
            let anchor_ok = match self.data.cell(ar, ac).as_deref() {
                Some(Cell::CellFormula { f, .. }) => usize::try_from(*f)
                    .ok()
                    .and_then(|f| self.rc.get(f))
                    .is_some_and(|rc| *rc == group.rc),
                _ => false,
            };
            if !anchor_ok || groups.anchors.contains_key(&group.anchor) {
                continue;
            }
            let g = groups.live.len();
            let (r1, c1, r2, c2) = group.range;
            groups.anchors.insert(group.anchor, g);
            for c in c1..=c2 {
                groups.by_column.entry(c).or_default().push((r1, r2, g));
                let t = groups.tallest.entry(c).or_insert(0);
                *t = (*t).max(r2 - r1);
            }
            groups.live.push(Live {
                anchor: group.anchor,
                range: group.range,
                rc: group.rc.clone(),
                text: group.text.clone(),
                si: g,
                bounds: (ar, ac, ar, ac),
            });
        }
        for list in groups.by_column.values_mut() {
            list.sort_unstable();
        }
        self.groups = groups;
        // The cells each group covers now, for its `ref`.
        let mut bounds: Vec<(i32, i32, i32, i32)> =
            self.groups.live.iter().map(|l| l.bounds).collect();
        for live_index in 0..self.groups.live.len() {
            let (r1, c1, r2, c2) = self.groups.live[live_index].range;
            for r in r1..=r2 {
                for (c, cell) in self.data.cells_in_row_between(r, c1, c2) {
                    if let Cell::CellFormula { f, .. } = &*cell
                        && self.group_of(r, c, *f) == Some(live_index)
                    {
                        let b = &mut bounds[live_index];
                        *b = (b.0.min(r), b.1.min(c), b.2.max(r), b.3.max(c));
                    }
                }
            }
        }
        for (live, b) in self.groups.live.iter_mut().zip(bounds) {
            live.bounds = b;
        }
    }

    fn formula(&self, r: i32, c: i32, f: i32, array: bool) -> Option<Formula<'_>> {
        if !array && self.unedited(r, c) {
            if let Some(&g) = self.groups.anchors.get(&(r, c)) {
                return Some(Formula::SharedAnchor(g));
            }
            if let Some(g) = self.group_of(r, c, f) {
                return Some(Formula::SharedMember(g));
            }
        }
        if self.unedited(r, c)
            && let Some(text) = self.texts.get(&(r, c))
        {
            return Some(Formula::Own(text.as_str().into()));
        }
        let node = usize::try_from(f).ok().and_then(|f| self.parsed.get(f))?;
        let context = CellReferenceRC {
            sheet: self.name.clone(),
            row: r,
            column: c,
        };
        Some(Formula::Own(
            if array {
                to_excel_array_formula_string(node, &context)
            } else {
                to_excel_string(node, &context)
            }
            .into(),
        ))
    }
}

/// What a piece of cells found besides its XML.
#[derive(Default, Clone, Copy)]
struct Found {
    /// min row, max row, min column, max column of the cells.
    dimension: Option<(i32, i32, i32, i32)>,
    recalc: bool,
}

fn push_column(out: &mut Vec<u8>, mut column: i32) {
    let mut letters = [0u8; 4];
    let mut n = 0;
    while column > 0 && n < 4 {
        let rem = (column - 1) % 26;
        letters[n] = b'A' + u8::try_from(rem).unwrap_or(0);
        n += 1;
        column = (column - 1) / 26;
    }
    for i in (0..n).rev() {
        out.push(letters[i]);
    }
}

fn push_display(out: &mut Vec<u8>, value: impl std::fmt::Display, scratch: &mut String) {
    scratch.clear();
    let _ = write!(scratch, "{value}");
    out.extend_from_slice(scratch.as_bytes());
}

/// How Excel gets IronCalc's error values.
enum Excel {
    Same(Error),
    Zero,
}

fn excel_error(ei: &Error) -> Excel {
    match ei {
        Error::CIRC => Excel::Zero,
        Error::ERROR | Error::NIMPL => Excel::Same(Error::NA),
        other => Excel::Same(other.clone()),
    }
}

/// Writes rows `rows` of `sheet`.
fn write_rows(sheet: &SheetCells, rows: &[i32], found: &mut Found) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(rows.len() * 64);
    let mut scratch = String::new();
    let grow = |r: i32, c: i32, found: &mut Found| {
        found.dimension = Some(match found.dimension {
            None => (r, r, c, c),
            Some((r1, r2, c1, c2)) => (r1.min(r), r2.max(r), c1.min(c), c2.max(c)),
        });
    };
    for &r in rows {
        out.extend_from_slice(b"<row r=\"");
        push_display(&mut out, r, &mut scratch);
        out.push(b'"');
        if let Some(style) = sheet.row_styles.get(&r) {
            out.extend_from_slice(b" s=\"");
            push_display(&mut out, style.s, &mut scratch);
            if !crate::no_height(style) {
                out.extend_from_slice(b"\" ht=\"");
                push_display(&mut out, style.height, &mut scratch);
            }
            out.extend_from_slice(b"\" customHeight=\"");
            out.push(if style.custom_height { b'1' } else { b'0' });
            out.extend_from_slice(b"\" customFormat=\"");
            out.push(if style.custom_format { b'1' } else { b'0' });
            out.push(b'"');
            if style.hidden {
                out.extend_from_slice(b" hidden=\"1\"");
            }
        }
        out.push(b'>');
        for (c, cell) in sheet.data.cells_in_row_between(r, 1, i32::MAX) {
            grow(r, c, found);
            let start = out.len();
            out.extend_from_slice(b"<c r=\"");
            push_column(&mut out, c);
            push_display(&mut out, r, &mut scratch);
            out.push(b'"');
            let style = |out: &mut Vec<u8>, scratch: &mut String, s: i32| {
                if s != 0 {
                    out.extend_from_slice(b" s=\"");
                    push_display(out, s, scratch);
                    out.push(b'"');
                }
            };
            let error_value =
                |out: &mut Vec<u8>, scratch: &mut String, ei: &Error| match excel_error(ei) {
                    Excel::Same(e) => push_display(out, e, scratch),
                    Excel::Zero => out.push(b'0'),
                };
            match &*cell {
                Cell::EmptyCell { s } => {
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(b"/>");
                }
                Cell::BooleanCell { v, s }
                | Cell::SpillCell {
                    v: SpillValue::Boolean(v),
                    s,
                    ..
                } => {
                    out.extend_from_slice(b" t=\"b\"");
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(if *v {
                        b"><v>1</v></c>"
                    } else {
                        b"><v>0</v></c>"
                    });
                }
                Cell::NumberCell { v, s }
                | Cell::SpillCell {
                    v: SpillValue::Number(v),
                    s,
                    ..
                } => {
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(b"><v>");
                    push_display(&mut out, v, &mut scratch);
                    out.extend_from_slice(b"</v></c>");
                }
                Cell::ErrorCell { ei, s }
                | Cell::SpillCell {
                    v: SpillValue::Error(ei),
                    s,
                    ..
                } => {
                    if !matches!(excel_error(ei), Excel::Zero) {
                        out.extend_from_slice(b" t=\"e\"");
                    }
                    found.recalc |= !matches!(excel_error(ei), Excel::Same(ref e) if e == ei);
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(b"><v>");
                    error_value(&mut out, &mut scratch, ei);
                    out.extend_from_slice(b"</v></c>");
                }
                Cell::SharedString { si, s } => {
                    out.extend_from_slice(b" t=\"s\"");
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(b"><v>");
                    push_display(&mut out, si, &mut scratch);
                    out.extend_from_slice(b"</v></c>");
                }
                Cell::SpillCell {
                    v: SpillValue::Text(v),
                    s,
                    ..
                } => {
                    out.extend_from_slice(b" t=\"str\"");
                    style(&mut out, &mut scratch, *s);
                    out.extend_from_slice(b"><v>");
                    escape_into(v, &mut out);
                    out.extend_from_slice(b"</v></c>");
                }
                Cell::CellFormula { f, v, s } => {
                    let Some(formula) = sheet.formula(r, c, *f, false) else {
                        out.truncate(start);
                        continue;
                    };
                    match v {
                        FormulaValue::Boolean(_) => out.extend_from_slice(b" t=\"b\""),
                        FormulaValue::Text(_) => out.extend_from_slice(b" t=\"str\""),
                        FormulaValue::Error { ei, .. }
                            if !matches!(excel_error(ei), Excel::Zero) =>
                        {
                            out.extend_from_slice(b" t=\"e\"");
                        }
                        _ => {}
                    }
                    style(&mut out, &mut scratch, *s);
                    out.push(b'>');
                    match formula {
                        Formula::Own(text) => {
                            out.extend_from_slice(b"<f>");
                            escape_into(&text, &mut out);
                            out.extend_from_slice(b"</f>");
                        }
                        Formula::SharedAnchor(g) => {
                            let live = &sheet.groups.live[g];
                            let (r1, c1, r2, c2) = live.bounds;
                            out.extend_from_slice(b"<f t=\"shared\" ref=\"");
                            push_column(&mut out, c1);
                            push_display(&mut out, r1, &mut scratch);
                            if (r1, c1) != (r2, c2) {
                                out.push(b':');
                                push_column(&mut out, c2);
                                push_display(&mut out, r2, &mut scratch);
                            }
                            out.extend_from_slice(b"\" si=\"");
                            push_display(&mut out, live.si, &mut scratch);
                            out.extend_from_slice(b"\">");
                            escape_into(&live.text, &mut out);
                            out.extend_from_slice(b"</f>");
                        }
                        Formula::SharedMember(g) => {
                            out.extend_from_slice(b"<f t=\"shared\" si=\"");
                            push_display(&mut out, sheet.groups.live[g].si, &mut scratch);
                            out.extend_from_slice(b"\"/>");
                        }
                    }
                    write_formula_value(&mut out, &mut scratch, v, found);
                    out.extend_from_slice(b"</c>");
                }
                Cell::ArrayFormula {
                    f,
                    v,
                    s,
                    r: size,
                    kind,
                } => {
                    let Some(Formula::Own(text)) = sheet.formula(r, c, *f, true) else {
                        out.truncate(start);
                        continue;
                    };
                    let (Some(c1), Some(c2)) =
                        (number_to_column(c), number_to_column(c + size.0 - 1))
                    else {
                        out.truncate(start);
                        continue;
                    };
                    style(&mut out, &mut scratch, *s);
                    match v {
                        FormulaValue::Boolean(_) => out.extend_from_slice(b" t=\"b\""),
                        FormulaValue::Text(_) => out.extend_from_slice(b" t=\"str\""),
                        FormulaValue::Error { ei, .. }
                            if !matches!(excel_error(ei), Excel::Zero) =>
                        {
                            out.extend_from_slice(b" t=\"e\"");
                        }
                        _ => {}
                    }
                    if matches!(kind, ArrayKind::Dynamic) {
                        out.extend_from_slice(b" cm=\"1\"");
                    }
                    out.extend_from_slice(b"><f t=\"array\" ref=\"");
                    out.extend_from_slice(c1.as_bytes());
                    push_display(&mut out, r, &mut scratch);
                    out.push(b':');
                    out.extend_from_slice(c2.as_bytes());
                    push_display(&mut out, r + size.1 - 1, &mut scratch);
                    out.extend_from_slice(b"\">");
                    escape_into(&text, &mut out);
                    out.extend_from_slice(b"</f>");
                    write_formula_value(&mut out, &mut scratch, v, found);
                    out.extend_from_slice(b"</c>");
                }
            }
        }
        out.extend_from_slice(b"</row>");
    }
    out
}

fn write_formula_value(
    out: &mut Vec<u8>,
    scratch: &mut String,
    v: &FormulaValue,
    found: &mut Found,
) {
    match v {
        FormulaValue::Unevaluated => found.recalc = true,
        FormulaValue::Boolean(b) => {
            out.extend_from_slice(if *b { b"<v>1</v>" } else { b"<v>0</v>" });
        }
        FormulaValue::Number(n) => {
            out.extend_from_slice(b"<v>");
            push_display(out, n, scratch);
            out.extend_from_slice(b"</v>");
        }
        FormulaValue::Text(t) => {
            out.extend_from_slice(b"<v>");
            escape_into(t, out);
            out.extend_from_slice(b"</v>");
        }
        FormulaValue::Error { ei, .. } => {
            out.extend_from_slice(b"<v>");
            match excel_error(ei) {
                Excel::Same(e) => {
                    found.recalc |= &e != ei;
                    push_display(out, e, scratch);
                }
                Excel::Zero => {
                    found.recalc = true;
                    out.push(b'0');
                }
            }
            out.extend_from_slice(b"</v>");
        }
    }
}

enum Job {
    Rows {
        sheet: usize,
        from: usize,
        to: usize,
    },
    Strings {
        from: usize,
        to: usize,
    },
}

fn export_rest(workbook: Workbook) -> Result<Vec<u8>, String> {
    let saved = std::panic::catch_unwind(move || -> Result<Vec<u8>, String> {
        let model = Model::from_workbook(workbook, "en")?;
        ironcalc::export::save_xlsx_to_writer(&model, Cursor::new(Vec::new()))
            .map(Cursor::into_inner)
            .map_err(|e| e.to_string())
    });
    match saved {
        Ok(result) => result,
        Err(_) => Err("the workbook couldn't be written (the engine stopped)".to_owned()),
    }
}

/// What every chart's references hold.
fn chart_values(
    workbook: &Workbook,
    styles: &crate::style::StyleBook,
    rules: &RuleSet,
) -> HashMap<u64, Vec<Arc<Points>>> {
    let drawn = rules.drawings.values().flat_map(|d| d.iter());
    let mut charts = drawn.filter_map(|d| d.chart.as_ref()).peekable();
    if charts.peek().is_none() {
        return HashMap::new();
    }
    let sheets: Vec<String> = workbook.worksheets.iter().map(|w| w.name.clone()).collect();
    let names = crate::names_of(workbook);
    let cells = Cells { workbook, styles };
    charts
        .map(|c| (c.version, cells.read_all(c, &sheets, &names)))
        .collect()
}

/// Writes the workbook in `snapshot` as the parts of an .xlsx file.
pub fn write(snapshot: SaveSnapshot) -> Result<Package, String> {
    let SaveSnapshot {
        mut workbook,
        parsed,
        formulas,
        edited,
        styles,
        changes,
        filters,
        rules,
        defaults,
        digit,
        file_views,
        views,
    } = snapshot;
    let view_xml = view_texts(&workbook, &file_views, &views);
    let drawings = workbook
        .worksheets
        .iter()
        .filter_map(|w| {
            let drawn = rules.drawings.get(&w.sheet_id)?.clone();
            let defaults = defaults.get(&w.sheet_id).copied();
            let defaults = defaults
                .unwrap_or_else(|| (DEFAULT_SIZES.0, crate::widths::default_width(8.0, digit)));
            Some((w.sheet_id, (drawn, Sizes::of(w, defaults, digit))))
        })
        .collect();
    let own_sheets: Vec<bool> = workbook
        .worksheets
        .iter()
        .map(|w| !defaults.contains_key(&w.sheet_id))
        .collect();
    let charts = chart_values(&workbook, &styles, &rules);
    let pages: Vec<Option<Arc<PageSetup>>> = workbook
        .worksheets
        .iter()
        .map(|w| rules.pages.get(&w.sheet_id).cloned())
        .collect();
    let rules: Vec<_> = workbook
        .worksheets
        .iter()
        .map(|w| {
            let id = &w.sheet_id;
            (rules.conds.get(id).cloned(), rules.valids.get(id).cloned())
        })
        .collect();
    let filters: Vec<Option<Arc<AutoFilter>>> = workbook
        .worksheets
        .iter()
        .map(|w| filters.get(&w.sheet_id).cloned())
        .collect();
    name_filters(&mut workbook, &filters);
    let name_lists = super::names::lists(&workbook);
    let strings = std::mem::take(&mut workbook.shared_strings);
    // IronCalc doesn't write tab colors.
    let tab_colors: Vec<Option<String>> = workbook
        .worksheets
        .iter()
        .map(|w| tab_color_xml(&w.color))
        .collect();
    let mut parsed = parsed.into_iter();
    let mut edited = edited.into_iter();
    let mut sheets: Vec<SheetCells> = Vec::with_capacity(workbook.worksheets.len());
    for (index, worksheet) in workbook.worksheets.iter_mut().enumerate() {
        let data = std::mem::take(&mut worksheet.sheet_data);
        let row_list = std::mem::take(&mut worksheet.rows);
        let rc = std::mem::take(&mut worksheet.shared_formulas);
        let mut rows = data.rows();
        let mut row_styles = HashMap::with_capacity(row_list.len());
        for row in row_list {
            rows.push(row.r);
            row_styles.insert(row.r, row);
        }
        rows.sort_unstable();
        rows.dedup();
        let none = SheetFormulas::default();
        let sheet_formulas = formulas.get(index).unwrap_or(&none);
        let mut sheet = SheetCells {
            name: worksheet.name.clone(),
            data,
            rows,
            row_styles,
            rc,
            parsed: parsed.next().unwrap_or_default(),
            texts: HashMap::new(),
            edited: edited.next().unwrap_or_default(),
            groups: Groups::default(),
        };
        sheet.plan_groups(sheet_formulas);
        sheet.texts = sheet_formulas.texts.clone();
        sheets.push(sheet);
    }

    let mut jobs = Vec::new();
    for (i, sheet) in sheets.iter().enumerate() {
        let mut from = 0;
        while from < sheet.rows.len() {
            let to = (from + ROWS_PER_PIECE).min(sheet.rows.len());
            jobs.push(Job::Rows { sheet: i, from, to });
            from = to;
        }
    }
    let mut from = 0;
    while from < strings.len() {
        let to = (from + STRINGS_PER_PIECE).min(strings.len());
        jobs.push(Job::Strings { from, to });
        from = to;
    }

    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    type Slot = Option<Result<(Deflated, Found), String>>;
    let results: Mutex<Vec<Slot>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(jobs.len().max(1));
    let (rest, ()) = std::thread::scope(|scope| {
        let rest = scope.spawn(move || export_rest(workbook));
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    if failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut found = Found::default();
                    let xml = match job {
                        Job::Rows { sheet, from, to } => {
                            let sheet = &sheets[*sheet];
                            write_rows(sheet, &sheet.rows[*from..*to], &mut found)
                        }
                        Job::Strings { from, to } => {
                            let mut out = Vec::new();
                            for s in &strings[*from..*to] {
                                out.extend_from_slice(b"<si><t xml:space=\"preserve\">");
                                escape_into(s, &mut out);
                                out.extend_from_slice(b"</t></si>");
                            }
                            out
                        }
                    };
                    let piece = Deflated::new(&xml, LEVEL, false).map(|d| (d, found));
                    if piece.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    if let Ok(mut r) = results.lock() {
                        r[i] = Some(piece);
                    }
                }
            });
        }
        (
            rest.join()
                .unwrap_or_else(|_| Err("writing the workbook failed".to_owned())),
            (),
        )
    });
    let base = rest?;
    let results = results
        .into_inner()
        .map_err(|_| "writing the cells failed".to_owned())?;

    // Gather the pieces by sheet.
    let mut sheet_pieces: Vec<Vec<Deflated>> = sheets.iter().map(|_| Vec::new()).collect();
    let mut dimensions: Vec<Option<(i32, i32, i32, i32)>> = vec![None; sheets.len()];
    let mut string_pieces = Vec::new();
    let mut recalc_on_load = false;
    for (job, result) in jobs.iter().zip(results) {
        let (piece, found) = result.ok_or("some cells weren't written")??;
        recalc_on_load |= found.recalc;
        match job {
            Job::Rows { sheet, .. } => {
                sheet_pieces[*sheet].push(piece);
                if let Some((r1, r2, c1, c2)) = found.dimension {
                    let d = &mut dimensions[*sheet];
                    *d = Some(match *d {
                        None => (r1, r2, c1, c2),
                        Some((a, b, c, e)) => (a.min(r1), b.max(r2), c.min(c1), e.max(c2)),
                    });
                }
            }
            Job::Strings { .. } => string_pieces.push(piece),
        }
    }

    let mut zip = zip::ZipArchive::new(Cursor::new(base.as_slice())).map_err(|e| e.to_string())?;
    let mut parts = Vec::with_capacity(zip.len());
    let mut sheet_pieces = sheet_pieces.into_iter().zip(dimensions).enumerate();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().map_err(|e| e.to_string())?.into_owned();
        let mut bytes = Vec::with_capacity(usize::try_from(file.size()).unwrap_or(0));
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if name == "xl/sharedStrings.xml" {
            let head = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{0}\" uniqueCount=\"{0}\">",
                strings.len()
            );
            parts.push((
                name,
                Body::Streamed(Streamed {
                    head: head.into_bytes(),
                    pieces: std::mem::take(&mut string_pieces),
                    tail: b"</sst>".to_vec(),
                }),
            ));
        } else if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
            let Some((index, (pieces, dimension))) = sheet_pieces.next() else {
                return Err(format!("the engine wrote an extra sheet ({name})"));
            };
            if name != format!("xl/worksheets/sheet{}.xml", index + 1) {
                return Err(format!("the engine wrote {name} out of order"));
            }
            let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            let at = text
                .find("<sheetData></sheetData>")
                .ok_or_else(|| format!("{name} has no place for its cells"))?;
            let mut head = text[..at + "<sheetData>".len()].to_owned();
            let view = head.find("<sheetView ").zip(head.find("</sheetView>"));
            let (Some((from, to)), Some(view)) = (view, view_xml.get(index)) else {
                return Err(format!("{name} has no place for its view"));
            };
            head.replace_range(from..to + "</sheetView>".len(), view);
            let filter = filters.get(index).and_then(Option::as_ref);
            let tab = tab_colors.get(index).cloned().flatten();
            let filtered = filter.is_some_and(|f| f.is_active());
            let page = pages.get(index).and_then(Option::as_ref);
            let fit = page.and_then(|p| p.properties_xml());
            if tab.is_some() || filtered || fit.is_some() {
                let open = head
                    .find("<worksheet")
                    .and_then(|w| head[w..].find('>').map(|g| w + g + 1))
                    .ok_or_else(|| format!("{name} has no worksheet tag"))?;
                let mode = if filtered { " filterMode=\"1\"" } else { "" };
                let (tab, fit) = (tab.unwrap_or_default(), fit.unwrap_or_default());
                head.insert_str(open, &format!("<sheetPr{mode}>{tab}{fit}</sheetPr>"));
            }
            if own_sheets.get(index).copied().unwrap_or(false) {
                let at = ["<cols>", "<sheetData>"].iter().find_map(|t| head.find(t));
                head.insert_str(at.unwrap_or(head.len()), OWN_ROW_HEIGHT);
            }
            let mut tail = text[at + "<sheetData>".len()..].to_owned();
            if let Some((conds, valids)) = rules.get(index) {
                put_rules(&mut tail, conds.as_deref(), valids.as_deref())?;
            }
            if let Some(page) = page {
                put_page(&mut tail, page)?;
            }
            if let Some(filter) = filter {
                // Right after the cells in the schema's order (what `fs-io`
                // keeps goes around it).
                tail.insert_str("</sheetData>".len(), &filter.to_xml().to_xml());
            }

            let tail = tail.into_bytes();
            if let Some((r1, r2, c1, c2)) = dimension {
                let mut range = Vec::new();
                push_column(&mut range, c1);
                range.extend_from_slice(r1.to_string().as_bytes());
                range.push(b':');
                push_column(&mut range, c2);
                range.extend_from_slice(r2.to_string().as_bytes());
                let range = String::from_utf8_lossy(&range);
                head = head.replacen(
                    "<dimension ref=\"A1:A1\"/>",
                    &format!("<dimension ref=\"{range}\"/>"),
                    1,
                );
            }
            parts.push((
                name,
                Body::Streamed(Streamed {
                    head: head.into_bytes(),
                    pieces,
                    tail,
                }),
            ));
        } else if name == "xl/workbook.xml" {
            super::names::put_lists(&mut bytes, &name_lists)?;
            let mut text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            // Excel hides the names it gives filters' ranges.
            let named = format!("<definedName name=\"{FILTER_NAME}\"");
            text = text.replace(&named, &format!("{named} hidden=\"1\""));
            let tab = text
                .find("activeTab=\"")
                .map(|at| at + "activeTab=\"".len());
            if let Some((from, len)) = tab.and_then(|at| Some((at, text[at..].find('"')?))) {
                text.replace_range(from..from + len, &views.active.to_string());
            }
            if recalc_on_load {
                // Excel works the values out again when it opens the file.
                if !text.contains("<calcPr/>") {
                    return Err("the engine wrote no calculation settings".to_owned());
                }
                text = text.replacen("<calcPr/>", "<calcPr fullCalcOnLoad=\"1\"/>", 1);
            }
            parts.push((name, Body::Plain(text.into_bytes())));
        } else if name == "xl/styles.xml" {
            // Ours, which keep what IronCalc's lose; its conditional
            // formats' `<dxfs>` stand in if it added some.
            let text = String::from_utf8_lossy(&bytes);
            let dxfs = text.find("<dxfs").and_then(|at| {
                text[at..]
                    .find("</dxfs>")
                    .map(|end| &text[at..at + end + 7])
            });
            parts.push((name, Body::Plain(styles.to_xml(dxfs).into_bytes())));
        } else if name == "xl/theme/theme1.xml" && styles.theme_xml.is_some() {
            // The file's own theme (IronCalc writes its own fonts in it).
            let theme = styles.theme_xml.as_deref().cloned().unwrap_or(bytes);
            parts.push((name, Body::Plain(theme)));
        } else {
            parts.push((name, Body::Plain(bytes)));
        }
    }
    if sheet_pieces.next().is_some() {
        return Err("the engine left out a sheet".to_owned());
    }
    Ok(Package {
        parts,
        drawings,
        charts,
        recalc_on_load,
        changes,
    })
}

/// Puts a sheet's rules into what follows its cells: after the merged
/// cells, the newer ones at the end.
fn put_rules(
    tail: &mut String,
    conds: Option<&CondFormats>,
    valids: Option<&Validations>,
) -> Result<(), String> {
    let (mut rules, mut newer) = conds.map(CondFormats::to_xml).unwrap_or_default();
    if let Some((valids, newer_valids)) = valids.map(Validations::to_xml) {
        rules.push_str(&valids);
        if let Some(n) = newer_valids {
            newer.get_or_insert_default().push_str(&n);
        }
    }
    if rules.is_empty() && newer.is_none() {
        return Ok(());
    }
    let at = ["</mergeCells>", "</sheetData>"]
        .iter()
        .find_map(|end| tail.find(end).map(|at| at + end.len()))
        .ok_or("the engine wrote no end of the cells")?;
    tail.insert_str(at, &rules);
    if let Some(newer) = newer {
        let end = tail
            .rfind("</worksheet>")
            .ok_or("the engine wrote no end of the sheet")?;
        tail.insert_str(end, &format!("<extLst>{newer}</extLst>"));
    }
    Ok(())
}

/// Puts a sheet's page setup into what follows its cells: after the links,
/// or the last of the rules.
fn put_page(tail: &mut String, page: &PageSetup) -> Result<(), String> {
    let at = [
        "</hyperlinks>",
        "</dataValidations>",
        "</conditionalFormatting>",
        "</mergeCells>",
        "</sheetData>",
    ]
    .iter()
    .find_map(|end| tail.rfind(end).map(|at| at + end.len()))
    .ok_or("the engine wrote no end of the cells")?;
    tail.insert_str(at, &page.to_xml());
    Ok(())
}

/// The hidden name Excel gives a sheet's filtered range.
pub(crate) const FILTER_NAME: &str = "_xlnm._FilterDatabase";

/// Names the filters' ranges, as Excel does (it expects them).
fn name_filters(workbook: &mut Workbook, filters: &[Option<Arc<AutoFilter>>]) {
    for (i, filter) in filters.iter().enumerate() {
        let (Some(f), Some(ws)) = (filter, workbook.worksheets.get(i)) else {
            continue;
        };
        let a = f.area;
        let name = DefinedName {
            name: FILTER_NAME.to_owned(),
            formula: format!(
                "{}!${}${}:${}${}",
                crate::structure::quote_sheet(&ws.name),
                crate::column_letters(a.left),
                a.top,
                crate::column_letters(a.right),
                a.bottom
            ),
            sheet_id: Some(ws.sheet_id),
        };
        workbook.defined_names.push(name);
    }
}

/// A sheet's tab color as <tabColor>; None without one.
fn tab_color_xml(color: &ironcalc::base::types::Color) -> Option<String> {
    use ironcalc::base::types::Color;
    match color {
        Color::Rgb(rgb) => {
            let hex = rgb.trim_start_matches('#').to_ascii_uppercase();
            let argb = if hex.len() == 6 {
                format!("FF{hex}")
            } else {
                hex
            };
            Some(format!("<tabColor rgb=\"{argb}\"/>"))
        }
        Color::Theme(theme, tint) if *tint == 0.0 => Some(format!("<tabColor theme=\"{theme}\"/>")),
        Color::Theme(theme, tint) => Some(format!("<tabColor theme=\"{theme}\" tint=\"{tint}\"/>")),
        Color::None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_letters() {
        let name = |c| {
            let mut v = Vec::new();
            push_column(&mut v, c);
            String::from_utf8(v).unwrap_or_default()
        };
        for c in [1, 26, 27, 52, 53, 702, 703, 16_384] {
            assert_eq!(Some(name(c)), number_to_column(c));
        }
    }
}
