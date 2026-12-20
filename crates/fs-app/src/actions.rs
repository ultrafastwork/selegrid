//! The ribbon commands that no shortcut or menu had before: AutoSum,
//! inserting functions and names, growing fonts, filling up and left,
//! clearing everything, row and column sizes by number, and the Freeze
//! Panes choices; and what the ribbon's buttons show ([`RibbonState`]).
//! Plain Rust, tested without a window.

use std::collections::BTreeSet;

use fs_calc::Axis;
use fs_calc::ValueKind;
use fs_calc::style::{FormatChange, HAlign, Underline, VAlign};
use fs_core::command::{Batch, Command, SetCells, SetColumnWidths, SetFrozenPanes, SetRowHeights};
use fs_core::fill::FillDirection;
use fs_core::format::{FormatCells, Formatting, codes};
use fs_core::rules::SetValidations;
use fs_core::{CellEditor, CellRange, CellRef, MAX_COLS, MAX_ROWS};
use fs_render::units::{MAX_COLUMN_WIDTH_CHARS, MAX_ROW_HEIGHT_PT, row_points_to_pt};

use crate::chart_edit::ChartState;
use crate::model::{GridModel, MAX_LINES_PER_RESIZE};
use crate::printing::setup::PageState;
use crate::sheets::LineAction;

/// Excel's font size list.
pub const SIZES: [f64; 16] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0,
];

/// Excel's font size limits.
const MIN_FONT: f64 = 1.0;
const MAX_FONT: f64 = 409.0;

/// What Freeze Panes freezes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freeze {
    /// Above and left of the active cell, or unfreezes.
    Panes,
    TopRow,
    FirstColumn,
}

/// A ribbon command.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// AutoSum (Alt+=) with `SUM`, `AVERAGE`, `COUNT`, `MAX` or `MIN`.
    AutoSum(&'static str),
    /// Starts (or goes on with) a formula calling a function.
    Function(String),
    /// Puts a defined name into the formula.
    Name(String),
    /// Increase (true) or Decrease Font Size.
    GrowFont(bool),
    Fill(FillDirection),
    /// Contents and formats.
    ClearAll,
    /// Points; 0 hides, as in Excel.
    RowHeight(f64),
    /// Characters of the default font; 0 hides.
    ColumnWidth(f64),
    AutofitRows,
    AutofitColumns,
    Freeze(Freeze),
}

/// What the ribbon shows of the model. Compared before it is sent to the
/// buttons, so scrolling and typing redraw none of them.
#[derive(Debug, Clone, PartialEq)]
pub struct RibbonState {
    pub font: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    pub horizontal: HAlign,
    pub vertical: VAlign,
    pub wrap: bool,
    pub rotation: u32,
    /// The number format's code, and its name in the menu.
    pub number_code: String,
    pub number_name: &'static str,
    pub merged: bool,
    pub painting: bool,
    pub frozen: bool,
    /// The sheet has filter buttons, and a column filters.
    pub filter: bool,
    pub filtering: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub editing: bool,
    /// How the sheet is shown.
    pub gridlines: bool,
    pub headings: bool,
    pub zeros: bool,
    pub formulas: bool,
    pub zoom: u32,
    /// The selected chart, if one is that can be edited.
    pub chart: Option<ChartState>,
    /// How the sheet prints.
    pub page: PageState,
}

impl Default for RibbonState {
    fn default() -> Self {
        Self {
            font: "Calibri".to_owned(),
            size: 11.0,
            bold: false,
            italic: false,
            underline: Underline::None,
            strike: false,
            horizontal: HAlign::General,
            vertical: VAlign::Bottom,
            wrap: false,
            rotation: 0,
            number_code: codes::GENERAL.to_owned(),
            number_name: "General",
            merged: false,
            painting: false,
            frozen: false,
            filter: false,
            filtering: false,
            can_undo: false,
            can_redo: false,
            editing: false,
            gridlines: true,
            headings: true,
            zeros: true,
            formulas: false,
            zoom: 100,
            chart: None,
            page: PageState::default(),
        }
    }
}

/// What [`RibbonState`] depends on: while it is the same, so is the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonKey {
    workbook: u64,
    sheet: u32,
    active: CellRef,
    changes: u64,
    undo: (bool, bool),
    painting: bool,
    frozen: bool,
    editing: bool,
    /// Gridlines, headings, zeros, formulas, and the zoom.
    view: ([bool; 4], u32),
    /// The selected chart and its version.
    chart: Option<(u64, u64)>,
}

/// The next size up or down from `size`, as Increase/Decrease Font Size
/// step: through the size list, by 10 past it and by 1 below it.
pub fn step_font_size(size: f64, grow: bool) -> f64 {
    let (first, last) = (SIZES[0], SIZES[SIZES.len() - 1]);
    let next = if grow {
        if size < first {
            (size + 1.0).floor()
        } else {
            SIZES
                .iter()
                .copied()
                .find(|&s| s > size + 0.01)
                .unwrap_or(((size / 10.0 + 0.001).floor() + 1.0) * 10.0)
        }
    } else if size <= first {
        (size - 1.0).ceil()
    } else if size > last {
        (((size / 10.0 - 0.001).ceil() - 1.0) * 10.0).max(last)
    } else {
        SIZES
            .iter()
            .rev()
            .copied()
            .find(|&s| s < size - 0.01)
            .unwrap_or(first)
    };
    next.clamp(MIN_FONT, MAX_FONT)
}

/// The name of a number format code in the menu ("Custom" when it isn't
/// one of them).
pub fn number_format_name(code: &str) -> &'static str {
    codes::MENU
        .iter()
        .find(|(_, c)| *c == code)
        .map_or("Custom", |(n, _)| n)
}

impl GridModel {
    /// What [`Self::ribbon_state`] depends on; `None` while the engine is
    /// out (the ribbon keeps what it shows).
    pub fn ribbon_key(&self) -> Option<RibbonKey> {
        if self.workbook.is_calculating() {
            return None;
        }
        Some(RibbonKey {
            workbook: self.generation,
            sheet: self.sheet,
            active: self.selection.active(),
            changes: self.history.changes(),
            undo: (
                self.history.undo_label().is_some(),
                self.history.redo_label().is_some(),
            ),
            painting: self.painting(),
            frozen: self.is_frozen(),
            editing: self.editor.is_some(),
            view: {
                let v = self.sheet_view();
                ([v.gridlines, v.headings, v.zeros, v.formulas], v.zoom)
            },
            chart: self.picked_chart().map(|(id, c)| (id, c.version)),
        })
    }

    pub fn ribbon_state(&self) -> RibbonState {
        let look = self.active_look();
        let active = self.selection.active();
        let filter = self.workbook.engine().filter(self.sheet);
        RibbonState {
            filter: filter.is_some(),
            filtering: filter.is_some_and(|f| f.is_active()),
            size: look.font.size,
            bold: look.font.bold,
            italic: look.font.italic,
            underline: look.font.underline,
            strike: look.font.strike,
            font: look.font.name,
            horizontal: look.alignment.horizontal,
            vertical: look.alignment.vertical,
            wrap: look.alignment.wrap,
            rotation: look.alignment.rotation,
            number_name: number_format_name(&look.number_format_code),
            number_code: look.number_format_code,
            merged: self
                .workbook
                .merges(self.sheet)
                .iter()
                .any(|m| m.contains(active)),
            painting: self.painting(),
            frozen: self.is_frozen(),
            can_undo: self.history.undo_label().is_some(),
            can_redo: self.history.redo_label().is_some(),
            editing: self.editor.is_some(),
            gridlines: self.sheet_view().gridlines,
            headings: self.sheet_view().headings,
            zeros: self.sheet_view().zeros,
            formulas: self.sheet_view().formulas,
            zoom: self.sheet_view().zoom,
            chart: self.chart_state(),
            page: self.page_state(),
        }
    }

    /// Runs a ribbon command. While a cell is edited only functions and
    /// names do anything, as in Excel.
    pub(crate) fn action(&mut self, action: Action) {
        match action {
            Action::Function(name) => return self.type_in_formula(&format!("{name}(")),
            Action::Name(name) => return self.type_in_formula(&name),
            _ if self.editor.is_some() => return,
            _ => {}
        }
        match action {
            Action::Function(_) | Action::Name(_) => {}
            Action::AutoSum(function) => self.auto_sum(function),
            Action::GrowFont(grow) => {
                let size = self.active_look().font.size;
                let next = step_font_size(size, grow);
                if (next - size).abs() > 0.001 {
                    self.format(Formatting::Change(FormatChange::FontSize(next)));
                }
            }
            Action::Fill(direction) => self.fill_from(direction),
            Action::ClearAll => self.clear_all(),
            Action::RowHeight(pt) => self.set_sizes(Axis::Rows, pt),
            Action::ColumnWidth(chars) => self.set_sizes(Axis::Cols, chars),
            Action::AutofitRows => self.autofit_selected(Axis::Rows),
            Action::AutofitColumns => self.autofit_selected(Axis::Cols),
            Action::Freeze(Freeze::Panes) => self.toggle_freeze(),
            Action::Freeze(Freeze::TopRow) => {
                self.run(Box::new(SetFrozenPanes::new(self.sheet, 1, 0)));
            }
            Action::Freeze(Freeze::FirstColumn) => {
                self.run(Box::new(SetFrozenPanes::new(self.sheet, 0, 1)));
            }
        }
    }

    // ----- Formulas --------------------------------------------------------

    /// Types `text` into the formula being edited, or starts one with it.
    fn type_in_formula(&mut self, text: &str) {
        match &self.editor {
            Some(editor) if editor.is_formula() => self.type_text(text),
            Some(editor) if editor.text().is_empty() => self.type_text(&format!("={text}")),
            Some(_) => {}
            None => self.type_text(&format!("={text}")),
        }
    }

    fn kind(&self, row: u32, col: u32) -> ValueKind {
        self.workbook
            .engine()
            .value_kind(self.sheet, row, col)
            .unwrap_or(ValueKind::Empty)
    }

    /// Whether the cell holds a total already, which a guess stops at.
    fn is_total(&self, row: u32, col: u32) -> bool {
        self.workbook
            .engine()
            .content(self.sheet, row, col)
            .is_ok_and(|c| c.to_ascii_uppercase().starts_with("=SUM("))
    }

    /// The numbers AutoSum takes for `cell`: those right above it, else
    /// right to its left, else the nearest ones above, then left (with the
    /// blanks between, as Excel does).
    pub fn auto_sum_guess(&self, cell: CellRef) -> Option<CellRange> {
        let above = self.numbers_before(cell, Axis::Rows);
        let left = self.numbers_before(cell, Axis::Cols);
        let touches = |r: &CellRange, axis: Axis| match axis {
            Axis::Rows => self.kind(r.bottom, cell.col) == ValueKind::Number,
            Axis::Cols => self.kind(cell.row, r.right) == ValueKind::Number,
        };
        match (above, left) {
            (Some(a), Some(l)) if !touches(&a, Axis::Rows) && touches(&l, Axis::Cols) => Some(l),
            (Some(a), _) => Some(a),
            (None, l) => l,
        }
    }

    /// The run of numbers before `cell` along `axis`, up to the cell.
    fn numbers_before(&self, cell: CellRef, axis: Axis) -> Option<CellRange> {
        let (last_row, last_col) = self.workbook.used_extent(self.sheet)?;
        let (at, used) = match axis {
            Axis::Rows => (cell.row, last_row),
            Axis::Cols => (cell.col, last_col),
        };
        let cell_at = |i: u32| match axis {
            Axis::Rows => (i, cell.col),
            Axis::Cols => (cell.row, i),
        };
        let kind = |i: u32| {
            let (r, c) = cell_at(i);
            self.kind(r, c)
        };
        // The last filled cell before this one must be a number.
        let last = (1..=used.min(at.saturating_sub(1)))
            .rev()
            .find(|&i| kind(i) != ValueKind::Empty)?;
        if kind(last) != ValueKind::Number {
            return None;
        }
        let mut first = last;
        while first > 1 && kind(first - 1) == ValueKind::Number {
            let (r, c) = cell_at(first - 1);
            if self.is_total(r, c) {
                break;
            }
            first -= 1;
        }
        let (top, left) = cell_at(first);
        let (bottom, right) = cell_at(at - 1);
        Some(CellRange {
            top,
            left,
            bottom,
            right,
        })
    }

    /// AutoSum: one cell selected opens the editor with the guessed range,
    /// ready to be pointed elsewhere; a selected block gets its totals at
    /// once, under it or at its right.
    fn auto_sum(&mut self, function: &str) {
        let range = self.selection.last();
        let merged = self.workbook.merges(self.sheet).contains(&range);
        if !range.is_single_cell() && !merged && self.total_block(function, range) {
            return;
        }
        let cell = self.selection.active();
        let guess = self.auto_sum_guess(cell);
        self.message = None;
        self.copied = None;
        let start = format!("={function}(");
        let caret = start.chars().count();
        let mut editor = CellEditor::typing(cell, &format!("{start})"));
        editor.selection_changed(caret, caret);
        if let Some(r) = guess {
            editor.point_to(
                CellRef {
                    row: r.top,
                    col: r.left,
                },
                CellRef {
                    row: r.bottom,
                    col: r.right,
                },
            );
        }
        self.editor = Some(editor);
        self.reveal(cell);
        self.push += 1;
    }

    /// Totals of a selected block: each column's under it (in its last row
    /// when that is empty); one row's at its right. Whether there were
    /// numbers to total.
    fn total_block(&mut self, function: &str, range: CellRange) -> bool {
        let Some((last_row, last_col)) = self.workbook.used_extent(self.sheet) else {
            return false;
        };
        // Whole columns and rows: what is in use, and the line after it.
        let mut r = range;
        if r.is_whole_cols() {
            r.bottom = last_row;
        }
        if r.is_whole_rows() {
            r.right = last_col;
        }
        r.bottom = r.bottom.min(last_row + 1).max(r.top);
        r.right = r.right.min(last_col + 1).max(r.left);
        let by_row = r.top == r.bottom;
        let line_is_empty = |fixed: u32, axis: Axis| match axis {
            Axis::Rows => (r.left..=r.right).all(|c| self.kind(fixed, c) == ValueKind::Empty),
            Axis::Cols => (r.top..=r.bottom).all(|w| self.kind(w, fixed) == ValueKind::Empty),
        };
        let name = |row, col| CellRef { row, col }.to_string();
        let mut cells = Vec::new();
        let mut inputs = Vec::new();
        if by_row {
            let (right, total) = if line_is_empty(r.right, Axis::Cols) && r.right > r.left {
                (r.right - 1, r.right)
            } else {
                (r.right, r.right + 1)
            };
            let any = (r.left..=right).any(|c| self.kind(r.top, c) == ValueKind::Number);
            if any && total <= MAX_COLS {
                cells.push((r.top, total));
                inputs.push(format!(
                    "={function}({}:{})",
                    name(r.top, r.left),
                    name(r.top, right)
                ));
            }
        } else {
            let (bottom, total) = if line_is_empty(r.bottom, Axis::Rows) {
                (r.bottom - 1, r.bottom)
            } else {
                (r.bottom, r.bottom + 1)
            };
            for col in r.left..=r.right {
                let any = (r.top..=bottom).any(|w| self.kind(w, col) == ValueKind::Number);
                if any && total <= MAX_ROWS {
                    cells.push((total, col));
                    inputs.push(format!(
                        "={function}({}:{})",
                        name(r.top, col),
                        name(bottom, col)
                    ));
                }
            }
            // An empty last column takes each row's total too.
            if r.right > r.left && line_is_empty(r.right, Axis::Cols) {
                for row in r.top..=bottom {
                    if (r.left..r.right).any(|c| self.kind(row, c) == ValueKind::Number) {
                        cells.push((row, r.right));
                        inputs.push(format!(
                            "={function}({}:{})",
                            name(row, r.left),
                            name(row, r.right - 1)
                        ));
                    }
                }
            }
        }
        if cells.is_empty() {
            return false;
        }
        // Excel never writes a total over something.
        if cells
            .iter()
            .any(|&(w, c)| self.kind(w, c) != ValueKind::Empty)
        {
            self.message =
                Some("AutoSum needs empty cells under or right of the selection.".to_owned());
            return true;
        }
        self.run(Box::new(SetCells::each(self.sheet, cells, inputs)));
        true
    }

    // ----- Cells -------------------------------------------------------------

    /// Clear All: contents, formats and validation, one undo.
    fn clear_all(&mut self) {
        let ranges = self.selection.ranges().to_vec();
        let mut cells = BTreeSet::new();
        for r in &fs_core::filter::visible_parts(&self.workbook, self.sheet, &ranges) {
            let area = fs_calc::CellArea {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            };
            match self.workbook.engine().filled_cells(self.sheet, area) {
                Ok(found) => cells.extend(found),
                Err(err) => {
                    self.message = Some(format!("Clear All failed: {err}"));
                    return;
                }
            }
        }
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        if !cells.is_empty() {
            commands.push(Box::new(SetCells::clear(
                self.sheet,
                cells.into_iter().collect(),
            )));
        }
        commands.push(Box::new(FormatCells::new(
            self.sheet,
            ranges,
            Formatting::Change(FormatChange::Clear),
        )));
        let (valids, areas) = (self.sheet_validations(), self.selected_areas());
        if !valids.touching(&areas).is_empty() {
            commands.push(Box::new(SetValidations::new(
                self.sheet,
                "Clear All",
                valids.without(&areas),
            )));
        }
        self.run(Box::new(Batch::new("Clear All", commands)));
    }

    /// The selected rows or columns, or `None` (with a message) when they
    /// are too many to size one by one.
    fn selected_lines(&mut self, axis: Axis) -> Option<Vec<u32>> {
        let blocks: Vec<(u32, u32)> = self
            .selection
            .ranges()
            .iter()
            .map(|r| match axis {
                Axis::Rows => (r.top, r.bottom),
                Axis::Cols => (r.left, r.right),
            })
            .collect();
        let total: u64 = blocks.iter().map(|&(a, b)| u64::from(b - a) + 1).sum();
        if total > MAX_LINES_PER_RESIZE {
            let what = match axis {
                Axis::Rows => "rows",
                Axis::Cols => "columns",
            };
            self.message = Some(format!(
                "Sizes can be set for at most {MAX_LINES_PER_RESIZE} {what} at once."
            ));
            return None;
        }
        let set: BTreeSet<u32> = blocks.iter().flat_map(|&(a, b)| a..=b).collect();
        Some(set.into_iter().collect())
    }

    fn set_sizes(&mut self, axis: Axis, size: f64) {
        let (most, what) = match axis {
            Axis::Rows => (MAX_ROW_HEIGHT_PT, "Row height"),
            Axis::Cols => (MAX_COLUMN_WIDTH_CHARS, "Column width"),
        };
        if !(0.0..=most).contains(&size) {
            self.alerts
                .push_back(crate::editing::Alert::Refused(format!(
                    "{what} must be between 0 and {most}."
                )));
            return;
        }
        if size == 0.0 {
            self.line_action(LineAction::Hide(axis));
            return;
        }
        let Some(lines) = self.selected_lines(axis) else {
            return;
        };
        let sizes = lines.into_iter().map(|l| (l, size)).collect();
        self.run_sizes(axis, sizes);
    }

    fn run_sizes(&mut self, axis: Axis, sizes: Vec<(u32, f64)>) {
        self.run(match axis {
            Axis::Rows => Box::new(SetRowHeights::new(self.sheet, sizes, self.default_height())),
            Axis::Cols => Box::new(SetColumnWidths::new(
                self.sheet,
                sizes,
                self.default_width(),
            )),
        });
    }

    /// AutoFit Row Height / Column Width of the selected lines in use.
    fn autofit_selected(&mut self, axis: Axis) {
        let Some((last_row, last_col)) = self.workbook.used_extent(self.sheet) else {
            return;
        };
        let used = match axis {
            Axis::Rows => last_row,
            Axis::Cols => last_col,
        };
        let lines: BTreeSet<u32> = self
            .selection
            .ranges()
            .iter()
            .flat_map(|r| {
                let (a, b) = match axis {
                    Axis::Rows => (r.top, r.bottom),
                    Axis::Cols => (r.left, r.right),
                };
                // An empty range when the block starts past what is used.
                a..=b.min(used)
            })
            .take(MAX_LINES_PER_RESIZE as usize + 1)
            .collect();
        if lines.len() as u64 > MAX_LINES_PER_RESIZE {
            self.message = Some(format!(
                "AutoFit can fit at most {MAX_LINES_PER_RESIZE} lines at once."
            ));
            return;
        }
        let sizes: Vec<(u32, f64)> = lines
            .into_iter()
            .filter_map(|l| match axis {
                Axis::Rows => Some((l, row_points_to_pt(self.fit_height(l)))),
                Axis::Cols => {
                    let points = self.fit_width(l)?;
                    Some((l, self.layout.chars_of(points).min(MAX_COLUMN_WIDTH_CHARS)))
                }
            })
            .collect();
        if !sizes.is_empty() {
            self.run_sizes(axis, sizes);
        }
    }

    /// The active row's height (points) or column's width (characters), for
    /// the size prompts.
    pub fn active_size(&self, axis: Axis) -> f64 {
        let a = self.selection.active();
        let size = match axis {
            Axis::Rows => row_points_to_pt(self.layout.rows.size(a.row)),
            Axis::Cols => self.layout.chars_of(self.layout.cols.size(a.col)),
        };
        (size * 100.0).round() / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::{EditKey, Input};
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::Workbook;

    fn model(inputs: &[(u32, u32, &str)]) -> GridModel {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        engine.evaluate();
        let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, |_, t| {
            t.chars().count() as f64 * 7.0
        });
        m.resize(1000.0, 600.0);
        m
    }

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn act(m: &mut GridModel, action: Action) {
        send(m, Input::Action(action));
    }

    fn content(m: &GridModel, row: u32, col: u32) -> String {
        m.workbook.engine().content(0, row, col).unwrap_or_default()
    }

    fn text(m: &GridModel) -> &str {
        m.editor.as_ref().map_or("", |e| e.text())
    }

    #[test]
    fn font_sizes_step_through_excels_list() {
        assert_eq!(step_font_size(11.0, true), 12.0);
        assert_eq!(step_font_size(10.5, true), 11.0);
        assert_eq!(step_font_size(72.0, true), 80.0);
        assert_eq!(step_font_size(80.0, true), 90.0);
        assert_eq!(step_font_size(80.0, false), 72.0);
        assert_eq!(step_font_size(100.0, false), 90.0);
        assert_eq!(step_font_size(11.0, false), 10.0);
        assert_eq!(step_font_size(8.0, false), 7.0);
        assert_eq!(step_font_size(7.0, true), 8.0);
        assert_eq!(step_font_size(1.0, false), 1.0);
        assert_eq!(step_font_size(409.0, true), 409.0);
    }

    #[test]
    fn autosum_guesses_the_numbers_above_then_left() {
        let mut m = model(&[
            (1, 1, "Name"),
            (2, 1, "1"),
            (3, 1, "2"),
            (2, 2, "5"),
            (5, 3, "7"),
        ]);
        m.selection.select_cell(c(4, 1));
        act(&mut m, Action::AutoSum("SUM"));
        assert_eq!(text(&m), "=SUM(A2:A3)");
        send(&mut m, Input::EditKey(EditKey::Accept));
        assert_eq!(content(&m, 4, 1), "=SUM(A2:A3)");
        // The numbers beside the cell win over ones above a gap.
        let range = |r: Option<CellRange>| r.map(|r| (r.top, r.left, r.bottom, r.right));
        m.selection.select_cell(c(2, 3));
        assert_eq!(range(m.auto_sum_guess(c(2, 3))), Some((2, 1, 2, 2)));
        // A gap is bridged.
        assert_eq!(range(m.auto_sum_guess(c(8, 3))), Some((5, 3, 7, 3)));
        // Text right above: nothing to sum there.
        assert_eq!(m.auto_sum_guess(c(1, 2)), None);
    }

    #[test]
    fn autosum_stops_at_the_last_total() {
        let mut m = model(&[
            (1, 1, "1"),
            (2, 1, "2"),
            (3, 1, "=SUM(A1:A2)"),
            (4, 1, "4"),
            (5, 1, "5"),
        ]);
        m.selection.select_cell(c(6, 1));
        act(&mut m, Action::AutoSum("AVERAGE"));
        assert_eq!(text(&m), "=AVERAGE(A4:A5)");
    }

    #[test]
    fn autosum_with_nothing_to_sum_waits_for_a_range() {
        let mut m = model(&[]);
        act(&mut m, Action::AutoSum("SUM"));
        assert_eq!(text(&m), "=SUM()");
        assert!(m.editor.as_ref().is_some_and(CellEditor::can_point));
    }

    #[test]
    fn autosum_totals_a_selected_block_at_once() {
        let mut m = model(&[(1, 1, "1"), (2, 1, "2"), (1, 2, "3"), (2, 2, "4")]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(2, 2));
        act(&mut m, Action::AutoSum("SUM"));
        assert!(m.editor.is_none());
        assert_eq!(content(&m, 3, 1), "=SUM(A1:A2)");
        assert_eq!(content(&m, 3, 2), "=SUM(B1:B2)");
        // With an empty row and column selected, both get totals.
        m.undo();
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(3, 3));
        act(&mut m, Action::AutoSum("SUM"));
        assert_eq!(content(&m, 3, 1), "=SUM(A1:A2)");
        assert_eq!(content(&m, 1, 3), "=SUM(A1:B1)");
        m.undo();
        assert_eq!(content(&m, 1, 3), "");
        // A row of numbers: the total at its right.
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(1, 2));
        act(&mut m, Action::AutoSum("MAX"));
        assert_eq!(content(&m, 1, 3), "=MAX(A1:B1)");
    }

    #[test]
    fn functions_start_or_join_a_formula() {
        let mut m = model(&[]);
        act(&mut m, Action::Function("IF".to_owned()));
        assert_eq!(text(&m), "=IF(");
        act(&mut m, Action::Function("SUM".to_owned()));
        act(&mut m, Action::Name("Rate".to_owned()));
        assert_eq!(text(&m), "=IF(SUM(Rate");
        // Nothing else runs while editing.
        act(&mut m, Action::ClearAll);
        assert_eq!(text(&m), "=IF(SUM(Rate");
        // Text being typed is no formula: left alone.
        let mut m = model(&[]);
        send(&mut m, Input::Type("abc".to_owned()));
        act(&mut m, Action::Function("IF".to_owned()));
        assert_eq!(text(&m), "abc");
    }

    #[test]
    fn fills_up_and_left() {
        let mut m = model(&[(3, 1, "x"), (3, 3, "9")]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(3, 1));
        act(&mut m, Action::Fill(FillDirection::Up));
        assert_eq!(content(&m, 1, 1), "x");
        m.selection.select_cell(c(3, 2));
        m.selection.extend_to(c(3, 3));
        act(&mut m, Action::Fill(FillDirection::Left));
        assert_eq!(content(&m, 3, 2), "9");
        // One cell fills from its neighbour.
        m.selection.select_cell(c(2, 3));
        act(&mut m, Action::Fill(FillDirection::Up));
        assert_eq!(content(&m, 2, 3), "9");
    }

    #[test]
    fn clear_all_is_one_undo() {
        let mut m = model(&[(1, 1, "x")]);
        m.format(Formatting::Change(FormatChange::Bold(true)));
        act(&mut m, Action::ClearAll);
        assert_eq!(content(&m, 1, 1), "");
        assert!(!m.active_look().font.bold);
        m.undo();
        assert_eq!(content(&m, 1, 1), "x");
        assert!(m.active_look().font.bold);
    }

    #[test]
    fn sizes_by_number() {
        let mut m = model(&[(1, 1, "a long text here")]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(2, 2));
        act(&mut m, Action::RowHeight(30.0));
        assert_eq!(m.active_size(Axis::Rows), 30.0);
        m.selection.select_cell(c(2, 2));
        act(&mut m, Action::ColumnWidth(20.0));
        assert_eq!(m.active_size(Axis::Cols), 20.0);
        m.selection.select_cell(c(1, 1));
        let before = m.layout.cols.size(1);
        act(&mut m, Action::AutofitColumns);
        assert!(m.layout.cols.size(1) > before);
        act(&mut m, Action::RowHeight(1000.0));
        assert_eq!(m.alerts.len(), 1);
        act(&mut m, Action::ColumnWidth(0.0));
        assert_eq!(m.layout.cols.size(1), 0.0, "0 hides");
        // AutoFit of a block past what is used does nothing.
        let changes = m.history.changes();
        m.selection.select_cell(c(50, 50));
        act(&mut m, Action::AutofitColumns);
        assert_eq!(m.history.changes(), changes);
    }

    #[test]
    fn freezes_the_top_row_or_first_column() {
        let mut m = model(&[]);
        act(&mut m, Action::Freeze(Freeze::TopRow));
        assert_eq!((m.layout.frozen_rows, m.layout.frozen_cols), (1, 0));
        act(&mut m, Action::Freeze(Freeze::FirstColumn));
        assert_eq!((m.layout.frozen_rows, m.layout.frozen_cols), (0, 1));
        act(&mut m, Action::Freeze(Freeze::Panes));
        assert!(!m.is_frozen());
    }

    #[test]
    fn the_ribbon_state_changes_only_with_what_it_shows() {
        let mut m = model(&[(1, 1, "1.5")]);
        let key = m.ribbon_key();
        m.scroll_by(0.0, 500.0);
        assert_eq!(m.ribbon_key(), key, "scrolling changes nothing");
        m.format(Formatting::Change(FormatChange::NumberFormat(
            codes::PERCENT.to_owned(),
        )));
        assert_ne!(m.ribbon_key(), key);
        let state = m.ribbon_state();
        assert_eq!(state.number_name, "Custom");
        assert!(state.can_undo && !state.can_redo);
        // Another workbook, same cell: not the same state.
        let key = model(&[]).ribbon_key();
        assert_ne!(model(&[]).ribbon_key(), key);
    }
}
