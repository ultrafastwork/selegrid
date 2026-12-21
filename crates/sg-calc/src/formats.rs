//! The engine's side of cell formatting: our [`StyleBook`] next to
//! IronCalc's model, the mirror IronCalc calculates with, formatted values,
//! row and column formats, and merged cells.
//!
//! IronCalc keeps one `CellXfs` per entry of [`StyleBook::cell_xfs`], at the
//! same index, carrying only the number format and quote prefix (what its
//! input parsing and functions read). When IronCalc changes a cell's format
//! itself (typing `5%`, `$3`, a date, `'012`, or a formula whose result
//! takes its inputs' format), [`IronCalcEngine::sync_input_style`] turns
//! that into our format: the cell's old format with the new number format.

use std::collections::HashMap;
use std::sync::Arc;

use ironcalc::base::types::{Cell, CellXfs, Col, FormulaValue, NumFmt, SpillValue, Worksheet};

use crate::style::StyleBook;
use crate::style::numfmt::{self, Formatted, NumberFormat};
use crate::{CalcError, CellArea, IronCalcEngine, coords, to_u32};

/// A cell's value as its format shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    pub text: String,
    /// The color the number format asks for (0xRRGGBB).
    pub color: Option<u32>,
    /// `*x`: repeat `x` at this byte offset to fill the cell.
    pub fill: Option<(usize, char)>,
    /// The value can't be shown in this format (a negative date): `####`.
    pub hashes: bool,
}

impl Shown {
    pub fn plain(text: String) -> Shown {
        Shown {
            text,
            ..Shown::default()
        }
    }
}

/// One sheet's row and column formats, for quick lookups while drawing.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineStyles {
    rows: HashMap<i32, i32>,
    /// (first, last, style), sorted.
    cols: Vec<(i32, i32, i32)>,
}

impl LineStyles {
    fn of(ws: &Worksheet) -> LineStyles {
        let rows = ws
            .rows
            .iter()
            .filter(|r| r.custom_format)
            .map(|r| (r.r, r.s))
            .collect();
        let mut cols: Vec<(i32, i32, i32)> = ws
            .cols
            .iter()
            .filter_map(|c| c.style.map(|s| (c.min, c.max, s)))
            .collect();
        cols.sort_unstable();
        LineStyles { rows, cols }
    }

    fn style(&self, row: i32, col: i32) -> i32 {
        if let Some(s) = self.rows.get(&row) {
            return *s;
        }
        let at = self.cols.partition_point(|&(first, _, _)| first <= col);
        match at.checked_sub(1).map(|i| self.cols[i]) {
            Some((_, last, s)) if col <= last => s,
            _ => 0,
        }
    }
}

/// Excel's width for a column with a format but no width of its own.
const STYLE_ONLY_COLUMN_WIDTH: f64 = 9.140625;

impl IronCalcEngine {
    /// Rebuilds IronCalc's number formats and cell formats from ours.
    pub(crate) fn mirror_styles(&mut self) {
        let book = &self.styles;
        let styles = &mut self.model.workbook.styles;
        let mut ids: Vec<u32> = book.num_fmts.iter().map(|(id, _)| *id).collect();
        ids.extend(book.cell_xfs.iter().map(|x| x.num_fmt));
        ids.sort_unstable();
        ids.dedup();
        styles.num_fmts = ids
            .into_iter()
            .map(|id| NumFmt {
                num_fmt_id: i32::try_from(id).unwrap_or(0),
                format_code: book.code(id),
            })
            .collect();
        styles.cell_xfs.clear();
        self.mirror_new_styles();
    }

    /// Adds IronCalc's copies of our cell formats it doesn't have yet (and
    /// drops any it made itself).
    pub(crate) fn mirror_new_styles(&mut self) {
        let book = &self.styles;
        let styles = &mut self.model.workbook.styles;
        styles.cell_xfs.truncate(book.cell_xfs.len());
        for xf in &book.cell_xfs[styles.cell_xfs.len()..] {
            let id = i32::try_from(xf.num_fmt).unwrap_or(0);
            if !styles.num_fmts.iter().any(|n| n.num_fmt_id == id) {
                styles.num_fmts.push(NumFmt {
                    num_fmt_id: id,
                    format_code: book.code(xf.num_fmt),
                });
            }
            styles.cell_xfs.push(CellXfs {
                xf_id: 0,
                num_fmt_id: id,
                font_id: 0,
                fill_id: 0,
                border_id: 0,
                apply_number_format: true,
                apply_border: false,
                apply_alignment: false,
                apply_protection: false,
                apply_font: false,
                apply_fill: false,
                quote_prefix: xf.quote_prefix,
                alignment: None,
            });
        }
    }

    pub(crate) fn index_lines(&mut self) {
        self.lines = self
            .model
            .workbook
            .worksheets
            .iter()
            .map(LineStyles::of)
            .collect();
    }

    fn reindex_lines(&mut self, sheet: u32) {
        if let Ok(ws) = self.model.workbook.worksheet(sheet) {
            let lines = LineStyles::of(ws);
            if let Some(slot) = self.lines.get_mut(sheet as usize) {
                *slot = lines;
            }
        }
    }

    /// The number format of a cell, as its code.
    fn number_format_of(&self, sheet: u32, row: i32, col: i32) -> String {
        let styles = &self.model.workbook.styles;
        let index = self.input_style(sheet, row, col);
        usize::try_from(index)
            .ok()
            .and_then(|i| styles.cell_xfs.get(i))
            .map(|x| ironcalc::base::number_format::get_num_fmt(x.num_fmt_id, &styles.num_fmts))
            .unwrap_or_default()
    }

    /// The number a typed time stands for in the cell, with the format the
    /// cell gets for it, as Excel decides it: only a General cell takes it,
    /// and one that shows only dates when a time alone is typed.
    pub(crate) fn time_input(
        &self,
        sheet: u32,
        row: i32,
        col: i32,
        input: &str,
    ) -> Option<(f64, Option<&'static str>)> {
        let (value, format) = crate::filter::typed_moment(input)?;
        let now = self.number_format_of(sheet, row, col).to_lowercase();
        if now == "@" {
            return None;
        }
        let takes =
            now == "general" || (value < 1.0 && is_date_format(&now) && !now.contains(['h', 's']));
        Some((value, (takes && format != "General").then_some(format)))
    }

    /// Gives a cell just typed in a number format.
    pub(crate) fn give_number_format(&mut self, sheet: u32, row: i32, col: i32, code: &str) {
        let index = self.input_style(sheet, row, col);
        let styled = self.styles.with_number_format(to_u32(index), code, false);
        self.mirror_new_styles();
        if let Ok(ws) = self.model.workbook.worksheet_mut(sheet)
            && let Some(cell) = ws.sheet_data.cell_mut(row, col)
        {
            cell.set_style(i32::try_from(styled).unwrap_or(0));
        }
    }

    /// The date or time a number cell holds, in full, when its format shows
    /// dates or times.
    pub(crate) fn moment_content(&self, sheet: u32, row: i32, col: i32) -> Option<String> {
        use ironcalc::base::types::Cell;
        let ws = self.model.workbook.worksheet(sheet).ok()?;
        let value = match ws.cell(row, col).as_deref() {
            Some(Cell::NumberCell { v, .. }) => *v,
            _ => return None,
        };
        is_date_format(&self.number_format_of(sheet, row, col))
            .then(|| crate::filter::moment_text(value))?
    }

    /// The format IronCalc starts from when the user types into a cell.
    pub(crate) fn input_style(&self, sheet: u32, row: i32, col: i32) -> i32 {
        self.model
            .get_cell_style_index(sheet, row, col)
            .unwrap_or(0)
    }

    /// After IronCalc read typed input: if it changed the cell's format,
    /// gives the cell ours (the old one with IronCalc's number format).
    pub(crate) fn sync_input_style(&mut self, sheet: u32, row: i32, col: i32, old: i32) {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return;
        };
        let Some(new) = ws.cell(row, col).map(|c| c.get_style()) else {
            return;
        };
        if new == old && to_u32(new) < self.book_len() {
            return;
        }
        let styles = &self.model.workbook.styles;
        let (code, quote) = match usize::try_from(new)
            .ok()
            .and_then(|i| styles.cell_xfs.get(i))
        {
            Some(x) => (
                ironcalc::base::number_format::get_num_fmt(x.num_fmt_id, &styles.num_fmts),
                x.quote_prefix,
            ),
            None => return,
        };
        let code = if code.eq_ignore_ascii_case("general") {
            "General".to_owned()
        } else if let Some(rest) = code.strip_prefix("#,##").filter(|c| c.ends_with('%')) {
            // Typing `5%` gives Excel's `0%`, not IronCalc's `#,##0%`.
            rest.to_owned()
        } else {
            code
        };
        self.model
            .workbook
            .styles
            .cell_xfs
            .truncate(self.styles.cell_xfs.len());
        let target = self.styles.with_number_format(to_u32(old), &code, quote);
        self.mirror_new_styles();
        if let Ok(ws) = self.model.workbook.worksheet_mut(sheet)
            && let Some(cell) = ws.sheet_data.cell_mut(row, col)
        {
            cell.set_style(i32::try_from(target).unwrap_or(0));
        }
    }

    fn book_len(&self) -> u32 {
        u32::try_from(self.styles.cell_xfs.len()).unwrap_or(u32::MAX)
    }

    /// The cell's format index: its own, else its row's, else its column's.
    pub(crate) fn style_at(&self, sheet: u32, row: i32, col: i32) -> u32 {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return 0;
        };
        if let Some(cell) = ws.sheet_data.cell(row, col) {
            return to_u32(cell.get_style());
        }
        self.lines
            .get(sheet as usize)
            .map_or(0, |l| to_u32(l.style(row, col)))
    }

    /// The cell's value as its format shows it.
    pub(crate) fn shown(&self, sheet: u32, row: i32, col: i32) -> Result<Shown, CalcError> {
        self.shown_as(sheet, row, col, None)
    }

    /// The same in number format `code` (a conditional format's).
    pub(crate) fn shown_as(
        &self,
        sheet: u32,
        row: i32,
        col: i32,
        code: Option<&str>,
    ) -> Result<Shown, CalcError> {
        let ws = self.model.workbook.worksheet(sheet)?;
        let Some(cell) = ws.cell(row, col) else {
            return Ok(Shown::default());
        };
        let fmt = || match code {
            Some(code) => Arc::new(NumberFormat::parse(code)),
            None => {
                let xf = self.styles.xf(to_u32(cell.get_style()));
                self.styles.format(xf.num_fmt)
            }
        };
        let number = |v: f64| self.to_shown(fmt().format_number(v));
        let text = |t: &str| match fmt().format_text(t) {
            Some(f) => self.to_shown(f),
            None => Shown::plain(t.to_owned()),
        };
        if self.is_circ(sheet, row, col) {
            return Ok(number(0.0));
        }
        Ok(match &*cell {
            Cell::EmptyCell { .. } => Shown::default(),
            Cell::NumberCell { v, .. }
            | Cell::SpillCell {
                v: SpillValue::Number(v),
                ..
            }
            | Cell::CellFormula {
                v: FormulaValue::Number(v),
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Number(v),
                ..
            } => number(*v),
            Cell::SharedString { si, .. } => {
                let s = usize::try_from(*si)
                    .ok()
                    .and_then(|i| self.model.workbook.shared_strings.get(i))
                    .map_or("", String::as_str);
                text(s)
            }
            Cell::SpillCell {
                v: SpillValue::Text(t),
                ..
            }
            | Cell::CellFormula {
                v: FormulaValue::Text(t),
                ..
            }
            | Cell::ArrayFormula {
                v: FormulaValue::Text(t),
                ..
            } => text(t),
            _ => Shown::plain(
                self.model
                    .get_formatted_cell_value(sheet, row, col)
                    .map_err(CalcError)?,
            ),
        })
    }

    /// A General number in at most `chars` characters (see
    /// [`numfmt::general_fit`]); `None` for other cells and formats.
    pub(crate) fn general_fit_at(
        &self,
        sheet: u32,
        row: i32,
        col: i32,
        chars: usize,
    ) -> Option<String> {
        let ws = self.model.workbook.worksheet(sheet).ok()?;
        let cell = ws.cell(row, col)?;
        if !self
            .styles
            .format(self.styles.xf(to_u32(cell.get_style())).num_fmt)
            .is_general()
        {
            return None;
        }
        numfmt::general_fit(number_of(&cell)?, chars)
    }

    /// The number a cell holds or its formula made.
    pub(crate) fn number_in(&self, sheet: u32, row: i32, col: i32) -> Option<f64> {
        let ws = self.model.workbook.worksheet(sheet).ok()?;
        number_of(&*ws.cell(row, col)?)
    }

    fn to_shown(&self, f: Formatted) -> Shown {
        Shown {
            text: f.text,
            color: f.color.map(|c| self.styles.format_color(c)),
            fill: f.fill,
            hashes: f.hashes,
        }
    }

    /// Gives a cell format `index`, adding an empty formatted cell if
    /// there is none.
    pub(crate) fn put_style(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        index: u32,
    ) -> Result<(), CalcError> {
        let (row, col) = coords(row, col)?;
        if index >= self.book_len() {
            return Err(CalcError(format!("there is no cell format {index}")));
        }
        let s = i32::try_from(index).unwrap_or(0);
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        match ws.sheet_data.cell_mut(row, col) {
            Some(cell) => cell.set_style(s),
            None => {
                ws.sheet_data.set_cell(row, col, Cell::EmptyCell { s });
            }
        }
        Ok(())
    }

    /// Takes away an empty cell (a format put on a cell that had nothing).
    pub(crate) fn drop_empty(&mut self, sheet: u32, row: u32, col: u32) -> Result<(), CalcError> {
        let (row, col) = coords(row, col)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        if matches!(ws.cell(row, col).as_deref(), Some(Cell::EmptyCell { .. })) {
            ws.sheet_data.remove_cell(row, col);
        }
        Ok(())
    }

    /// The cells that exist in `area` (a value, a formula or a format),
    /// with their format index.
    pub(crate) fn cells_in(
        &self,
        sheet: u32,
        area: CellArea,
    ) -> Result<Vec<(u32, u32, u32)>, CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let mut out = Vec::new();
        for row in crate::clip::rows_between(ws, top, bottom) {
            for (col, cell) in ws.sheet_data.cells_in_row_between(row, left, right) {
                if !matches!(*cell, Cell::SpillCell { .. }) {
                    out.push((to_u32(row), to_u32(col), to_u32(cell.get_style())));
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn row_formats(&self, sheet: u32) -> Vec<(u32, u32)> {
        let mut rows: Vec<(u32, u32)> = self
            .lines
            .get(sheet as usize)
            .map(|l| {
                l.rows
                    .iter()
                    .map(|(r, s)| (to_u32(*r), to_u32(*s)))
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_unstable();
        rows
    }

    pub(crate) fn put_row_format(
        &mut self,
        sheet: u32,
        row: u32,
        style: Option<u32>,
    ) -> Result<(), CalcError> {
        let (row, _) = coords(row, 1)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        match style {
            Some(s) => ws.set_row_style(row, i32::try_from(s).unwrap_or(0))?,
            None => ws.delete_row_style(row)?,
        }
        // IronCalc only marks rows with a format other than 0.
        if style == Some(0)
            && let Some(r) = ws.rows.iter_mut().find(|r| r.r == row)
        {
            r.custom_format = true;
        }
        self.reindex_lines(sheet);
        Ok(())
    }

    pub(crate) fn column_formats(&self, sheet: u32) -> Vec<(u32, u32, u32)> {
        self.lines
            .get(sheet as usize)
            .map(|l| {
                l.cols
                    .iter()
                    .map(|&(a, b, s)| (to_u32(a), to_u32(b), to_u32(s)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Gives columns `first..=last` format `style` (`None`: none).
    pub(crate) fn put_column_format(
        &mut self,
        sheet: u32,
        first: u32,
        last: u32,
        style: Option<u32>,
    ) -> Result<(), CalcError> {
        let (_, first) = coords(1, first)?;
        let (_, last) = coords(1, last.max(1))?;
        if last < first {
            return Ok(());
        }
        let style = style.map(|s| i32::try_from(s).unwrap_or(0));
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        let mut cols: Vec<Col> = Vec::with_capacity(ws.cols.len() + 2);
        let mut covered = first;
        let mut old = std::mem::take(&mut ws.cols);
        old.sort_by_key(|c| c.min);
        for c in old {
            if c.max < first || c.min > last {
                cols.push(c);
                continue;
            }
            // The parts outside the range keep what they had.
            if c.min < first {
                cols.push(Col {
                    max: first - 1,
                    ..c.clone()
                });
            }
            let (a, b) = (c.min.max(first), c.max.min(last));
            if a > covered && style.is_some() {
                cols.push(style_only(covered, a - 1, style));
            }
            if c.custom_width || c.hidden || style.is_some() {
                cols.push(Col {
                    min: a,
                    max: b,
                    style,
                    ..c.clone()
                });
            }
            covered = b + 1;
            if c.max > last {
                cols.push(Col { min: last + 1, ..c });
            }
        }
        if covered <= last && style.is_some() {
            cols.push(style_only(covered, last, style));
        }
        cols.sort_by_key(|c| c.min);
        // Neighbours alike become one.
        let mut merged: Vec<Col> = Vec::with_capacity(cols.len());
        for c in cols {
            if let Some(prev) = merged.last_mut()
                && prev.max + 1 == c.min
                && prev.width == c.width
                && prev.custom_width == c.custom_width
                && prev.hidden == c.hidden
                && prev.style == c.style
            {
                prev.max = c.max;
                continue;
            }
            merged.push(c);
        }
        ws.cols = merged;
        self.reindex_lines(sheet);
        Ok(())
    }

    pub(crate) fn merges(&self, sheet: u32) -> Vec<CellArea> {
        self.model
            .workbook
            .worksheet(sheet)
            .map(|ws| {
                ws.merged_cells
                    .iter()
                    .map(|m| CellArea {
                        top: to_u32(m.row),
                        left: to_u32(m.column),
                        bottom: to_u32(m.last_row()),
                        right: to_u32(m.last_column()),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Merges `area` (one cell or less: nothing). Merged areas it overlaps
    /// are taken apart first; the cells it covers must already be empty.
    pub(crate) fn merge_area(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        ws.merged_cells.retain(|m| {
            m.last_row() < top || m.row > bottom || m.last_column() < left || m.column > right
        });
        if bottom > top || right > left {
            ws.merged_cells.push(ironcalc::base::types::MergedCell {
                row: top,
                column: left,
                width: right - left + 1,
                height: bottom - top + 1,
            });
        }
        Ok(())
    }

    /// Takes apart the merged areas inside `area`.
    pub(crate) fn unmerge_area(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        let (top, left) = coords(area.top, area.left)?;
        let (bottom, right) = coords(area.bottom, area.right)?;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        ws.merged_cells.retain(|m| {
            !(m.row >= top
                && m.last_row() <= bottom
                && m.column >= left
                && m.last_column() <= right)
        });
        Ok(())
    }
}

fn style_only(min: i32, max: i32, style: Option<i32>) -> Col {
    Col {
        min,
        max,
        width: STYLE_ONLY_COLUMN_WIDTH,
        custom_width: false,
        hidden: false,
        style,
    }
}

/// The styles of a workbook read from `zip`: its `styles.xml` and theme.
/// `None` if they can't be read (the engine then builds them from
/// IronCalc's, [`fallback_styles`]).
pub(crate) fn read_styles<R: std::io::Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> Option<StyleBook> {
    let mut part = |path: &str| -> Option<Vec<u8>> {
        let mut file = zip.by_name(path).ok()?;
        let mut bytes = Vec::with_capacity(usize::try_from(file.size()).unwrap_or(0));
        std::io::Read::read_to_end(&mut file, &mut bytes).ok()?;
        Some(bytes)
    };
    let theme = part("xl/theme/theme1.xml");
    let Some(styles) = part("xl/styles.xml") else {
        let mut book = StyleBook::default();
        book.theme_xml = theme.map(std::sync::Arc::new);
        return Some(book);
    };
    match StyleBook::read(&styles, theme) {
        Ok(book) => Some(book),
        Err(why) => {
            log::warn!("the styles couldn't be read ({why}); keeping only number formats");
            None
        }
    }
}

/// Styles for a workbook whose `styles.xml` we couldn't read: as many cell
/// formats as IronCalc read, each with its number format only.
pub(crate) fn fallback_styles(styles: &ironcalc::base::types::Styles) -> StyleBook {
    let mut book = StyleBook::default();
    book.cell_xfs.clear();
    for xf in &styles.cell_xfs {
        let code = ironcalc::base::number_format::get_num_fmt(xf.num_fmt_id, &styles.num_fmts);
        let code = if code.eq_ignore_ascii_case("general") {
            "General".to_owned()
        } else {
            code
        };
        let num_fmt = book.num_fmt_id(&code);
        book.cell_xfs.push(crate::style::Xf {
            num_fmt,
            xf_id: Some(0),
            quote_prefix: xf.quote_prefix,
            ..crate::style::Xf::default()
        });
    }
    if book.cell_xfs.is_empty() {
        book.cell_xfs.push(crate::style::Xf {
            xf_id: Some(0),
            ..crate::style::Xf::default()
        });
    }
    book
}

/// Whether a number format code shows a date (for IronCalc-free callers).
pub fn is_date_format(code: &str) -> bool {
    numfmt::NumberFormat::parse(code).is_date()
}

/// The number in a cell, typed or a formula's.
fn number_of(cell: &Cell) -> Option<f64> {
    match cell {
        Cell::NumberCell { v, .. }
        | Cell::SpillCell {
            v: SpillValue::Number(v),
            ..
        }
        | Cell::CellFormula {
            v: FormulaValue::Number(v),
            ..
        }
        | Cell::ArrayFormula {
            v: FormulaValue::Number(v),
            ..
        } => Some(*v),
        _ => None,
    }
}

/// Today's date or the time now, as Ctrl+; and Ctrl+Shift+; type them
/// (read as typed input: en-US).
pub fn now_text(time: bool) -> String {
    use chrono::{Datelike, Timelike};
    let now = chrono::Local::now();
    if time {
        let hour = now.hour();
        let twelve = if hour.is_multiple_of(12) {
            12
        } else {
            hour % 12
        };
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{twelve}:{:02} {half}", now.minute())
    } else {
        format!("{}/{}/{}", now.month(), now.day(), now.year())
    }
}
