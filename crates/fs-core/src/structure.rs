//! Structure edits (M6), each one undoable [`Command`]: inserting,
//! deleting and hiding rows and columns, and adding, deleting, renaming,
//! moving, coloring and hiding sheets.
//!
//! The engine does the work (`fs_calc::structure`); these keep what takes
//! it back. Big ones ([`Command::cells`] past the app's limit) run on the
//! recalculation worker like any other big edit.

use fs_calc::{Axis, CalcError, LineShift, LinesUndo, SheetColor, SheetUndo};

use crate::clipboard::area;
use crate::command::Command;
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{MAX_COLS, MAX_ROWS};

/// About how many cells the workbook holds: what moving lines or
/// reparsing the workbook costs grows with it.
fn workbook_cells(wb: &Workbook) -> u64 {
    let sheets = u32::try_from(wb.engine().sheet_names().len()).unwrap_or(0);
    (0..sheets).map(|s| wb.engine().cell_count(s)).sum()
}

/// Rows or columns inserted (Ctrl+Plus) or deleted (Ctrl+Minus).
#[derive(Debug)]
pub struct ShiftLines {
    sheet: u32,
    shift: LineShift,
    cells: u64,
    undo: Option<LinesUndo>,
}

impl ShiftLines {
    /// `count` lines inserted before line `at` of `sheet`.
    pub fn insert(wb: &Workbook, sheet: u32, axis: Axis, at: u32, count: u32) -> Self {
        Self::new(wb, sheet, LineShift::insert(axis, at, count))
    }

    /// Lines `at` to `at + count - 1` of `sheet` deleted.
    pub fn delete(wb: &Workbook, sheet: u32, axis: Axis, at: u32, count: u32) -> Self {
        Self::new(wb, sheet, LineShift::delete(axis, at, count))
    }

    /// The rows of every block (first, last) of `sheet` deleted.
    pub fn delete_rows(wb: &Workbook, sheet: u32, blocks: Vec<(u32, u32)>) -> Self {
        Self::new(wb, sheet, LineShift::delete_rows(blocks))
    }

    /// The cells of `range` inserted (those there go down for rows, right
    /// for columns) or deleted (those after them come up or left).
    pub fn cells(wb: &Workbook, sheet: u32, axis: Axis, range: &CellRange, insert: bool) -> Self {
        Self::new(wb, sheet, LineShift::cells(axis, area(range), insert))
    }

    fn new(wb: &Workbook, sheet: u32, shift: LineShift) -> Self {
        Self {
            sheet,
            shift,
            cells: workbook_cells(wb),
            undo: None,
        }
    }

    pub fn shift(&self) -> &LineShift {
        &self.shift
    }

    pub fn sheet(&self) -> u32 {
        self.sheet
    }
}

impl Command for ShiftLines {
    fn label(&self) -> &'static str {
        match (self.shift.insert, self.shift.axis) {
            (true, _) if self.shift.is_cells() => "Insert Cells",
            (false, _) if self.shift.is_cells() => "Delete Cells",
            (true, Axis::Rows) => "Insert Rows",
            (true, Axis::Cols) => "Insert Columns",
            (false, Axis::Rows) => "Delete Rows",
            (false, Axis::Cols) => "Delete Columns",
        }
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let undo = wb
            .engine_mut()
            .shift_lines(self.sheet, self.shift.clone())?;
        wb.mark_dirty();
        self.undo = Some(undo);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let Some(undo) = self.undo.take() else {
            return Ok(());
        };
        wb.mark_dirty();
        wb.engine_mut().unshift_lines(undo)
    }
}

/// Rows or columns hidden (Ctrl+9, Ctrl+0) or shown again.
#[derive(Debug)]
pub struct HideLines {
    sheet: u32,
    axis: Axis,
    lines: Vec<(u32, u32)>,
    hidden: bool,
    changed: Vec<(u32, u32)>,
}

impl HideLines {
    pub fn new(sheet: u32, axis: Axis, lines: Vec<(u32, u32)>, hidden: bool) -> Self {
        Self {
            sheet,
            axis,
            lines,
            hidden,
            changed: Vec::new(),
        }
    }
}

impl Command for HideLines {
    fn label(&self) -> &'static str {
        match (self.hidden, self.axis) {
            (true, Axis::Rows) => "Hide Rows",
            (true, Axis::Cols) => "Hide Columns",
            (false, Axis::Rows) => "Unhide Rows",
            (false, Axis::Cols) => "Unhide Columns",
        }
    }

    fn cells(&self) -> u64 {
        // Hiding a whole sheet's rows writes a record per row.
        let max = u64::from(match self.axis {
            Axis::Rows => MAX_ROWS,
            Axis::Cols => MAX_COLS,
        });
        let lines: u64 = self
            .lines
            .iter()
            .map(|(a, b)| u64::from(b.saturating_sub(*a)) + 1)
            .sum();
        lines.min(max)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.changed =
            wb.engine_mut()
                .set_lines_hidden(self.sheet, self.axis, &self.lines, self.hidden)?;
        crate::filter::rows_changed(wb);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let changed = std::mem::take(&mut self.changed);
        wb.engine_mut()
            .set_lines_hidden(self.sheet, self.axis, &changed, !self.hidden)?;
        crate::filter::rows_changed(wb);
        Ok(())
    }
}

/// A new sheet (Shift+F11, the + after the tabs).
#[derive(Debug)]
pub struct AddSheet {
    index: u32,
    name: String,
    cells: u64,
}

impl AddSheet {
    /// A sheet named as Excel names a new one, at place `index`.
    pub fn new(wb: &Workbook, index: u32) -> Self {
        Self {
            index,
            name: wb.engine().new_sheet_name(),
            cells: workbook_cells(wb),
        }
    }

    pub fn index(&self) -> u32 {
        self.index
    }
}

impl Command for AddSheet {
    fn label(&self) -> &'static str {
        "Insert Sheet"
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.index = wb.engine_mut().add_sheet(self.index, &self.name)?;
        wb.mark_dirty();
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().remove_sheet(self.index)?;
        wb.mark_dirty();
        Ok(())
    }
}

/// A sheet deleted; formulas pointing at it read `#REF!`.
#[derive(Debug)]
pub struct DeleteSheet {
    index: u32,
    cells: u64,
    undo: Option<SheetUndo>,
}

impl DeleteSheet {
    pub fn new(wb: &Workbook, index: u32) -> Self {
        Self {
            index,
            cells: workbook_cells(wb),
            undo: None,
        }
    }

    pub fn index(&self) -> u32 {
        self.index
    }
}

impl Command for DeleteSheet {
    fn label(&self) -> &'static str {
        "Delete Sheet"
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.undo = Some(wb.engine_mut().remove_sheet(self.index)?);
        wb.mark_dirty();
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let Some(undo) = self.undo.take() else {
            return Ok(());
        };
        wb.engine_mut().restore_sheet(undo)?;
        wb.mark_dirty();
        Ok(())
    }
}

/// A sheet renamed; formulas naming it follow.
#[derive(Debug)]
pub struct RenameSheet {
    index: u32,
    name: String,
    old: String,
    cells: u64,
}

impl RenameSheet {
    pub fn new(wb: &Workbook, index: u32, name: String) -> Self {
        let old = wb
            .engine()
            .sheet_names()
            .get(index as usize)
            .cloned()
            .unwrap_or_default();
        Self {
            index,
            name,
            old,
            cells: workbook_cells(wb),
        }
    }
}

impl Command for RenameSheet {
    fn label(&self) -> &'static str {
        "Rename Sheet"
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().rename_sheet(self.index, &self.name)
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().rename_sheet(self.index, &self.old)
    }
}

/// A sheet moved to another place among the tabs.
#[derive(Debug)]
pub struct MoveSheet {
    from: u32,
    to: u32,
    cells: u64,
}

impl MoveSheet {
    pub fn new(wb: &Workbook, from: u32, to: u32) -> Self {
        Self {
            from,
            to,
            cells: workbook_cells(wb),
        }
    }
}

impl Command for MoveSheet {
    fn label(&self) -> &'static str {
        "Move Sheet"
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().move_sheet(self.from, self.to)?;
        wb.mark_dirty();
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().move_sheet(self.to, self.from)?;
        wb.mark_dirty();
        Ok(())
    }
}

/// A tab's color.
#[derive(Debug)]
pub struct SetTabColor {
    index: u32,
    color: Option<SheetColor>,
    old: Option<SheetColor>,
}

impl SetTabColor {
    pub fn new(wb: &Workbook, index: u32, color: Option<SheetColor>) -> Self {
        Self {
            index,
            color,
            old: wb.engine().sheet_color(index),
        }
    }
}

impl Command for SetTabColor {
    fn label(&self) -> &'static str {
        "Tab Color"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut()
            .set_sheet_color(self.index, self.color.clone())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut()
            .set_sheet_color(self.index, self.old.clone())
    }
}

/// A sheet hidden or shown again.
#[derive(Debug)]
pub struct HideSheet {
    index: u32,
    hidden: bool,
}

impl HideSheet {
    pub fn new(index: u32, hidden: bool) -> Self {
        Self { index, hidden }
    }
}

impl Command for HideSheet {
    fn label(&self) -> &'static str {
        if self.hidden {
            "Hide Sheet"
        } else {
            "Unhide Sheet"
        }
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().set_sheet_hidden(self.index, self.hidden)
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut().set_sheet_hidden(self.index, !self.hidden)
    }
}

/// The sheet to show after sheet `index` was deleted or hidden: the next
/// visible one, else the one before (Excel's choice).
pub fn sheet_after_leaving(wb: &Workbook, index: u32) -> u32 {
    let count = u32::try_from(wb.engine().sheet_names().len()).unwrap_or(0);
    let visible = |i: u32| i != index && !wb.engine().sheet_hidden(i);
    (index + 1..count)
        .find(|&i| visible(i))
        .or_else(|| (0..index).rev().find(|&i| visible(i)))
        .unwrap_or(0)
}

/// The visible sheet `step` tabs away from `index` (Ctrl+Page Down: 1,
/// Ctrl+Page Up: -1), without wrapping, as in Excel.
pub fn next_visible_sheet(wb: &Workbook, index: u32, step: i32) -> u32 {
    let count = i64::try_from(wb.engine().sheet_names().len()).unwrap_or(0);
    let mut at = i64::from(index);
    loop {
        at += i64::from(step.signum());
        if at < 0 || at >= count {
            return index;
        }
        let i = u32::try_from(at).unwrap_or(index);
        if !wb.engine().sheet_hidden(i) {
            return i;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;

    fn wb() -> Workbook {
        Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"))
    }

    fn ok<T>(r: Result<T, CalcError>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn content(wb: &Workbook, sheet: u32, row: u32, col: u32) -> String {
        wb.engine().content(sheet, row, col).unwrap_or_default()
    }

    #[test]
    fn insert_and_delete_rows_undo_and_redo() {
        let mut wb = wb();
        let mut h = History::new();
        ok(wb.set_input(0, 1, 1, "1"));
        ok(wb.set_input(0, 2, 1, "2"));
        ok(wb.set_input(0, 3, 1, "=A1+A2"));
        let cmd = ShiftLines::insert(&wb, 0, Axis::Rows, 2, 1);
        ok(h.run(&mut wb, Box::new(cmd)));
        assert_eq!(h.undo_label(), Some("Insert Rows"));
        assert_eq!(content(&wb, 0, 4, 1), "=A1+A3");
        ok(h.undo(&mut wb));
        assert_eq!(content(&wb, 0, 3, 1), "=A1+A2");
        ok(h.redo(&mut wb));
        assert_eq!(content(&wb, 0, 4, 1), "=A1+A3");
        let cmd = ShiftLines::delete(&wb, 0, Axis::Cols, 1, 1);
        ok(h.run(&mut wb, Box::new(cmd)));
        assert_eq!(content(&wb, 0, 4, 1), "");
        ok(h.undo(&mut wb));
        assert_eq!(content(&wb, 0, 4, 1), "=A1+A3");
        assert!(wb.needs_recalc());
    }

    #[test]
    fn sheets_add_rename_move_color_hide_and_delete() {
        let mut wb = wb();
        let mut h = History::new();
        let c = AddSheet::new(&wb, 1);
        ok(h.run(&mut wb, Box::new(c)));
        assert_eq!(wb.engine().sheet_names(), ["Sheet1", "Sheet2"]);
        ok(wb.set_input(1, 1, 1, "=Sheet1!A1"));
        let c = RenameSheet::new(&wb, 0, "Main".to_owned());
        ok(h.run(&mut wb, Box::new(c)));
        assert_eq!(content(&wb, 1, 1, 1), "=Main!A1");
        let c = MoveSheet::new(&wb, 1, 0);
        ok(h.run(&mut wb, Box::new(c)));
        assert_eq!(wb.engine().sheet_names(), ["Sheet2", "Main"]);
        let red = Some(SheetColor::Rgb("#FF0000".to_owned()));
        let c = SetTabColor::new(&wb, 1, red.clone());
        ok(h.run(&mut wb, Box::new(c)));
        assert_eq!(wb.engine().sheet_color(1), red);
        ok(h.run(&mut wb, Box::new(HideSheet::new(1, true))));
        assert!(wb.engine().sheet_hidden(1));
        assert!(
            h.run(&mut wb, Box::new(HideSheet::new(0, true))).is_err(),
            "one sheet stays visible"
        );
        assert_eq!(next_visible_sheet(&wb, 0, 1), 0);
        ok(h.undo(&mut wb));
        assert_eq!(next_visible_sheet(&wb, 0, 1), 1);
        let c = DeleteSheet::new(&wb, 1);
        ok(h.run(&mut wb, Box::new(c)));
        assert_eq!(content(&wb, 0, 1, 1), "=#REF!");
        ok(h.undo(&mut wb));
        assert_eq!(content(&wb, 0, 1, 1), "=Main!A1");
        // All the way back.
        while ok(h.undo(&mut wb)) {}
        assert_eq!(wb.engine().sheet_names(), ["Sheet1"]);
        assert_eq!(wb.engine().sheet_color(0), None);
    }

    #[test]
    fn cut_and_paste_between_sheets() {
        use crate::clipboard::MoveCells;
        use crate::{CellRange, CellRef};
        let mut wb = wb();
        let mut h = History::new();
        let add = AddSheet::new(&wb, 1);
        ok(h.run(&mut wb, Box::new(add)));
        ok(wb.set_input(0, 1, 1, "5"));
        ok(wb.set_input(0, 2, 1, "=A1*2"));
        ok(wb.set_input(0, 1, 2, "=A1+1"));
        ok(wb.set_input(0, 3, 1, "=SUM(A1:A2)"));
        ok(wb.set_input(1, 9, 9, "=Sheet1!A2"));
        let from = CellRange::from_corners(CellRef { row: 1, col: 1 }, CellRef { row: 2, col: 1 });
        ok(h.run(&mut wb, Box::new(MoveCells::between(0, from, 1, (3, 3)))));
        wb.recalculate();
        assert_eq!(content(&wb, 0, 1, 1), "");
        assert_eq!(content(&wb, 1, 3, 3), "5");
        assert_eq!(content(&wb, 1, 4, 3), "=C3*2");
        assert_eq!(content(&wb, 0, 1, 2), "=Sheet2!C3+1");
        assert_eq!(content(&wb, 0, 3, 1), "=SUM(Sheet2!C3:C4)");
        assert_eq!(content(&wb, 1, 9, 9), "=C4");
        assert_eq!(wb.engine().display_value(0, 1, 2), Ok("6".to_owned()));
        ok(h.undo(&mut wb));
        assert_eq!(content(&wb, 0, 1, 1), "5");
        assert_eq!(content(&wb, 0, 2, 1), "=A1*2");
        assert_eq!(content(&wb, 0, 1, 2), "=A1+1");
        assert_eq!(content(&wb, 1, 3, 3), "");
        assert_eq!(content(&wb, 1, 9, 9), "=Sheet1!A2");
    }

    #[test]
    fn hiding_rows_undoes() {
        let mut wb = wb();
        let mut h = History::new();
        ok(h.run(
            &mut wb,
            Box::new(HideLines::new(0, Axis::Rows, vec![(2, 3)], true)),
        ));
        assert_eq!(wb.engine().hidden_lines(0, Axis::Rows), vec![2, 3]);
        ok(h.run(
            &mut wb,
            Box::new(HideLines::new(0, Axis::Rows, vec![(1, 5)], false)),
        ));
        assert!(wb.engine().hidden_lines(0, Axis::Rows).is_empty());
        ok(h.undo(&mut wb));
        assert_eq!(wb.engine().hidden_lines(0, Axis::Rows), vec![2, 3]);
        ok(h.undo(&mut wb));
        assert!(wb.engine().hidden_lines(0, Axis::Rows).is_empty());
    }
}
