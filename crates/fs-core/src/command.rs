//! Undoable edits. Every change the user makes is a [`Command`] run
//! through a [`History`], which keeps them for undo and redo.

use std::fmt;

use fs_calc::{CalcError, CellSnapshot};

use crate::workbook::Workbook;

/// An edit that can apply itself and take itself back. `Send`: a big one
/// runs on the recalculation worker (see [`Workbook::start_edit`]).
pub trait Command: fmt::Debug + Send {
    /// What the edit is, for "Undo …" (Excel's names).
    fn label(&self) -> &'static str;

    /// About how many cells it writes: an edit of many runs away from the
    /// UI thread. Most edits are small.
    fn cells(&self) -> u64 {
        0
    }

    /// Makes the edit. Called again for redo, so it must work after
    /// [`Command::revert`].
    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError>;

    /// Takes the edit back.
    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError>;
}

/// The undo and redo stacks.
#[derive(Debug)]
pub struct History {
    undo: Vec<Box<dyn Command>>,
    redo: Vec<Box<dyn Command>>,
    limit: usize,
    /// Bumped by every run, undo and redo: whether the workbook changed
    /// since a moment (a save) is whether this did.
    changes: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    /// Excel keeps 100 undo levels.
    pub const DEFAULT_LIMIT: usize = 100;

    pub fn new() -> Self {
        Self::with_limit(Self::DEFAULT_LIMIT)
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            changes: 0,
        }
    }

    /// How many edits, undos and redos there have been. Compare it with
    /// the count at the last save to know whether there are unsaved
    /// changes (undoing back to the saved state still counts, as in Excel).
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Applies `command` and keeps it for undo. A command that fails is
    /// not kept (it is expected to leave the workbook as it found it).
    pub fn run(
        &mut self,
        wb: &mut Workbook,
        mut command: Box<dyn Command>,
    ) -> Result<(), CalcError> {
        command.apply(wb)?;
        self.changes += 1;
        self.redo.clear();
        self.undo.push(command);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        Ok(())
    }

    /// Takes back the last edit. `Ok(false)` when there is none.
    pub fn undo(&mut self, wb: &mut Workbook) -> Result<bool, CalcError> {
        let Some(mut command) = self.undo.pop() else {
            return Ok(false);
        };
        match command.revert(wb) {
            Ok(()) => {
                self.changes += 1;
                self.redo.push(command);
                Ok(true)
            }
            Err(err) => {
                self.undo.push(command);
                Err(err)
            }
        }
    }

    /// Makes the last undone edit again. `Ok(false)` when there is none.
    pub fn redo(&mut self, wb: &mut Workbook) -> Result<bool, CalcError> {
        let Some(mut command) = self.redo.pop() else {
            return Ok(false);
        };
        match command.apply(wb) {
            Ok(()) => {
                self.changes += 1;
                self.undo.push(command);
                Ok(true)
            }
            Err(err) => {
                self.redo.push(command);
                Err(err)
            }
        }
    }

    /// Applies `command` as part of the last edit (undone with it), such as
    /// the row heights a format change makes fit. With no last edit it is
    /// kept on its own.
    pub fn attach(
        &mut self,
        wb: &mut Workbook,
        mut command: Box<dyn Command>,
    ) -> Result<(), CalcError> {
        command.apply(wb)?;
        let joined: Box<dyn Command> = match self.undo.pop() {
            Some(last) => Box::new(Batch {
                label: last.label(),
                commands: vec![last, command],
            }),
            None => command,
        };
        self.undo.push(joined);
        Ok(())
    }

    /// The last edit, taken off to be undone elsewhere; give it back with
    /// [`History::finish`].
    pub fn take_undo(&mut self) -> Option<Box<dyn Command>> {
        self.undo.pop()
    }

    /// The last undone edit, taken off to be made again elsewhere.
    pub fn take_redo(&mut self) -> Option<Box<dyn Command>> {
        self.redo.pop()
    }

    /// How many cells undo (`redo`: redo) would write.
    pub fn next_cells(&self, redo: bool) -> u64 {
        let stack = if redo { &self.redo } else { &self.undo };
        stack.last().map_or(0, |c| c.cells())
    }

    /// Keeps an edit made elsewhere as [`History::run`], [`History::undo`]
    /// or [`History::redo`] would have: on its stack when it worked, else
    /// where it was (a failed new edit is dropped).
    pub fn finish(&mut self, done: EditDone) -> Result<(), CalcError> {
        let EditDone {
            command,
            kind,
            result,
        } = done;
        match (kind, result) {
            (EditKind::Run, Ok(())) => {
                self.changes += 1;
                self.redo.clear();
                self.undo.push(command);
                if self.undo.len() > self.limit {
                    self.undo.remove(0);
                }
                Ok(())
            }
            (EditKind::Redo, Ok(())) => {
                self.changes += 1;
                self.undo.push(command);
                Ok(())
            }
            (EditKind::Undo, Ok(())) => {
                self.changes += 1;
                self.redo.push(command);
                Ok(())
            }
            (EditKind::Run, Err(err)) => Err(err),
            (EditKind::Undo, Err(err)) => {
                self.undo.push(command);
                Err(err)
            }
            (EditKind::Redo, Err(err)) => {
                self.redo.push(command);
                Err(err)
            }
        }
    }

    /// The label of the edit undo would take back.
    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(|c| c.label())
    }

    /// The label of the edit redo would make again.
    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(|c| c.label())
    }
}

/// What an edit made elsewhere was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// A new edit ([`History::run`]).
    Run,
    Undo,
    Redo,
}

/// An edit to make on the recalculation worker.
#[derive(Debug)]
pub struct Edit {
    pub command: Box<dyn Command>,
    pub kind: EditKind,
}

/// An edit made on the recalculation worker, for [`History::finish`].
#[derive(Debug)]
pub struct EditDone {
    pub command: Box<dyn Command>,
    pub kind: EditKind,
    pub result: Result<(), CalcError>,
}

impl PartialEq for EditDone {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.result == other.result
            && self.command.label() == other.command.label()
    }
}

/// Edits made and undone as one.
#[derive(Debug)]
pub struct Batch {
    label: &'static str,
    commands: Vec<Box<dyn Command>>,
}

impl Batch {
    /// `commands` made and undone as one edit called `label`.
    pub fn new(label: &'static str, commands: Vec<Box<dyn Command>>) -> Self {
        Self { label, commands }
    }
}

impl Command for Batch {
    fn label(&self) -> &'static str {
        self.label
    }

    fn cells(&self) -> u64 {
        self.commands.iter().map(|c| c.cells()).sum()
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for (i, c) in self.commands.iter_mut().enumerate() {
            if let Err(err) = c.apply(wb) {
                for done in self.commands[..i].iter_mut().rev() {
                    if let Err(back) = done.revert(wb) {
                        log::error!("could not take back part of a failed edit: {back}");
                    }
                }
                return Err(err);
            }
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for c in self.commands.iter_mut().rev() {
            c.revert(wb)?;
        }
        Ok(())
    }
}

/// Heights for rows without one of their own, fitting their text (Excel
/// fits such rows after a font or wrap change).
#[derive(Debug, Clone, PartialEq)]
pub struct SetAutoRowHeights {
    sheet: u32,
    new: Vec<(u32, Option<f64>)>,
    old: Vec<(u32, Option<f64>)>,
}

impl SetAutoRowHeights {
    /// Rows and their heights in points (`None`: the default).
    pub fn new(sheet: u32, heights: Vec<(u32, Option<f64>)>) -> Self {
        Self {
            sheet,
            new: heights,
            old: Vec::new(),
        }
    }
}

impl Command for SetAutoRowHeights {
    fn label(&self) -> &'static str {
        "Row Height"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let current = wb.engine().auto_row_heights(self.sheet);
        self.old = self
            .new
            .iter()
            .map(|&(r, _)| {
                let h = current
                    .binary_search_by_key(&r, |&(j, _)| j)
                    .ok()
                    .map(|at| current[at].1);
                (r, h)
            })
            .collect();
        for &(r, h) in &self.new {
            wb.engine_mut().set_auto_row_height(self.sheet, r, h)?;
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for &(r, h) in self.old.iter().rev() {
            wb.engine_mut().set_auto_row_height(self.sheet, r, h)?;
        }
        Ok(())
    }
}

/// Sets cells to what the user typed (typing, Ctrl+Enter, Delete).
#[derive(Debug, Clone, PartialEq)]
pub struct SetCells {
    sheet: u32,
    label: &'static str,
    cells: Vec<(u32, u32)>,
    /// One input per cell, or a single one for all of them.
    inputs: Vec<String>,
    /// The cells as they were, once applied.
    old: Vec<CellSnapshot>,
}

impl SetCells {
    /// Typing `input` into one cell.
    pub fn typing(sheet: u32, row: u32, col: u32, input: String) -> Self {
        Self::same("Typing", sheet, vec![(row, col)], input)
    }

    /// The same input in every cell (Ctrl+Enter).
    pub fn fill(sheet: u32, cells: Vec<(u32, u32)>, input: String) -> Self {
        Self::same("Typing", sheet, cells, input)
    }

    /// Each cell its own input (Ctrl+Enter with a formula, whose relative
    /// references shift from cell to cell). `inputs` has one per cell.
    pub fn each(sheet: u32, cells: Vec<(u32, u32)>, inputs: Vec<String>) -> Self {
        Self {
            sheet,
            label: "Typing",
            cells,
            inputs,
            old: Vec::new(),
        }
    }

    /// Find and Replace's new contents, one per cell.
    pub fn replacing(sheet: u32, cells: Vec<(u32, u32)>, inputs: Vec<String>) -> Self {
        Self {
            label: "Replace",
            ..Self::each(sheet, cells, inputs)
        }
    }

    /// Clears the contents of cells, keeping their format (Delete).
    pub fn clear(sheet: u32, cells: Vec<(u32, u32)>) -> Self {
        Self::same("Clear", sheet, cells, String::new())
    }

    fn same(label: &'static str, sheet: u32, cells: Vec<(u32, u32)>, input: String) -> Self {
        Self {
            sheet,
            label,
            cells,
            inputs: vec![input],
            old: Vec::new(),
        }
    }

    fn input(&self, i: usize) -> &str {
        self.inputs
            .get(i)
            .or_else(|| self.inputs.first())
            .map_or("", String::as_str)
    }

    /// Puts back the first `n` cells, after a failure.
    fn put_back(&self, wb: &mut Workbook, n: usize) {
        for (&(row, col), old) in self.cells.iter().zip(&self.old).take(n).rev() {
            if let Err(err) = wb.restore(self.sheet, row, col, old) {
                log::error!("could not restore R{row}C{col}: {err}");
            }
        }
    }
}

impl Command for SetCells {
    fn label(&self) -> &'static str {
        self.label
    }

    fn cells(&self) -> u64 {
        u64::try_from(self.cells.len()).unwrap_or(u64::MAX)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let mut old = Vec::with_capacity(self.cells.len());
        for &(row, col) in &self.cells {
            old.push(wb.engine().snapshot(self.sheet, row, col)?);
        }
        self.old = old;
        for (i, &(row, col)) in self.cells.iter().enumerate() {
            if let Err(err) = wb.set_input(self.sheet, row, col, self.input(i)) {
                self.put_back(wb, i);
                return Err(err);
            }
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for (&(row, col), old) in self.cells.iter().zip(&self.old).rev() {
            wb.restore(self.sheet, row, col, old)?;
        }
        Ok(())
    }
}

/// Sizes of some rows or columns: new ones, and the old ones once applied.
#[derive(Debug, Clone, PartialEq)]
struct Sizes {
    new: Vec<(u32, f64)>,
    old: Vec<(u32, f64)>,
}

/// Sets the width of columns, in Excel's characters (a drag, a
/// double-click autofit).
#[derive(Debug, Clone, PartialEq)]
pub struct SetColumnWidths {
    sheet: u32,
    sizes: Sizes,
    default: f64,
}

impl SetColumnWidths {
    /// Columns and their new widths. `default` is the width a column has
    /// when it has none of its own (what undo restores).
    pub fn new(sheet: u32, widths: Vec<(u32, f64)>, default: f64) -> Self {
        Self {
            sheet,
            sizes: Sizes {
                new: widths,
                old: Vec::new(),
            },
            default,
        }
    }
}

impl Command for SetColumnWidths {
    fn label(&self) -> &'static str {
        "Column Width"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let current = wb.engine().custom_column_widths(self.sheet)?;
        self.sizes.old = old_sizes(&current, &self.sizes.new, self.default);
        set_all(&self.sizes.new, &self.sizes.old, |col, w| {
            wb.engine_mut().set_column_width(self.sheet, col, w)
        })
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        set_all(&self.sizes.old, &self.sizes.new, |col, w| {
            wb.engine_mut().set_column_width(self.sheet, col, w)
        })
    }
}

/// Sets the height of rows, in points.
#[derive(Debug, Clone, PartialEq)]
pub struct SetRowHeights {
    sheet: u32,
    sizes: Sizes,
    default: f64,
}

impl SetRowHeights {
    /// Rows and their new heights; `default` as for [`SetColumnWidths`].
    pub fn new(sheet: u32, heights: Vec<(u32, f64)>, default: f64) -> Self {
        Self {
            sheet,
            sizes: Sizes {
                new: heights,
                old: Vec::new(),
            },
            default,
        }
    }
}

impl Command for SetRowHeights {
    fn label(&self) -> &'static str {
        "Row Height"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let current = wb.engine().custom_row_heights(self.sheet)?;
        self.sizes.old = old_sizes(&current, &self.sizes.new, self.default);
        set_all(&self.sizes.new, &self.sizes.old, |row, h| {
            wb.engine_mut().set_row_height(self.sheet, row, h)
        })
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        set_all(&self.sizes.old, &self.sizes.new, |row, h| {
            wb.engine_mut().set_row_height(self.sheet, row, h)
        })
    }
}

/// The sizes `lines` have now, from the sorted custom sizes `current`.
fn old_sizes(current: &[(u32, f64)], lines: &[(u32, f64)], default: f64) -> Vec<(u32, f64)> {
    lines
        .iter()
        .map(|&(i, _)| {
            let size = current
                .binary_search_by_key(&i, |&(j, _)| j)
                .map_or(default, |at| current[at].1);
            (i, size)
        })
        .collect()
}

/// Sets every size in `to`; when one fails, puts back the ones already set
/// from `back` and returns the error, so a failed command changes nothing.
fn set_all(
    to: &[(u32, f64)],
    back: &[(u32, f64)],
    mut set: impl FnMut(u32, f64) -> Result<(), CalcError>,
) -> Result<(), CalcError> {
    for (n, &(i, size)) in to.iter().enumerate() {
        if let Err(err) = set(i, size) {
            for &(j, old) in back.iter().take(n) {
                // Best effort: the original error is the one to report.
                if let Err(undo_err) = set(j, old) {
                    log::error!("could not restore the size of line {j}: {undo_err}");
                }
            }
            return Err(err);
        }
    }
    Ok(())
}

/// Freezes the rows above and the columns left of a cell, or unfreezes
/// (0, 0).
#[derive(Debug, Clone, PartialEq)]
pub struct SetFrozenPanes {
    sheet: u32,
    new: (u32, u32),
    old: (u32, u32),
}

impl SetFrozenPanes {
    pub fn new(sheet: u32, rows: u32, cols: u32) -> Self {
        Self {
            sheet,
            new: (rows, cols),
            old: (0, 0),
        }
    }
}

impl Command for SetFrozenPanes {
    fn label(&self) -> &'static str {
        if self.new == (0, 0) {
            "Unfreeze Panes"
        } else {
            "Freeze Panes"
        }
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.old = wb.engine().frozen_panes(self.sheet)?;
        wb.engine_mut()
            .set_frozen_panes(self.sheet, self.new.0, self.new.1)
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        wb.engine_mut()
            .set_frozen_panes(self.sheet, self.old.0, self.old.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_made_on_the_worker_undo_and_redo() {
        let mut wb = wb();
        let mut history = History::new();
        let content = |wb: &Workbook| wb.engine().content(0, 1, 1).unwrap_or_default();
        let round = |wb: &mut Workbook, history: &mut History, edit: Edit| {
            let job = match wb.start_edit(edit) {
                Ok(job) => job,
                Err(_) => panic!("the engine was out"),
            };
            assert!(wb.is_calculating());
            let mut outcome = wb.finish_recalc(job.run());
            let done = outcome.edit.take();
            assert!(done.as_ref().is_some_and(|d| d.result.is_ok()));
            if let Some(done) = done {
                assert_eq!(history.finish(done), Ok(()));
            }
        };
        let typing = Box::new(SetCells::typing(0, 1, 1, "=2*21".to_owned()));
        round(
            &mut wb,
            &mut history,
            Edit {
                command: typing,
                kind: EditKind::Run,
            },
        );
        assert_eq!(content(&wb), "=2*21");
        assert_eq!(
            wb.engine().display_value(0, 1, 1).ok().as_deref(),
            Some("42")
        );
        assert_eq!(history.changes(), 1);
        let Some(command) = history.take_undo() else {
            panic!("nothing to undo")
        };
        round(
            &mut wb,
            &mut history,
            Edit {
                command,
                kind: EditKind::Undo,
            },
        );
        assert_eq!(content(&wb), "");
        let Some(command) = history.take_redo() else {
            panic!("nothing to redo")
        };
        round(
            &mut wb,
            &mut history,
            Edit {
                command,
                kind: EditKind::Redo,
            },
        );
        assert_eq!(content(&wb), "=2*21");
        assert_eq!(history.undo_label(), Some("Typing"));
        assert_eq!(history.changes(), 3);
    }

    fn wb() -> Workbook {
        match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        }
    }

    fn widths(wb: &Workbook) -> Vec<(u32, f64)> {
        wb.engine().custom_column_widths(0).unwrap_or_default()
    }

    #[test]
    fn resize_undo_redo() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(
            h.run(
                &mut wb,
                Box::new(SetColumnWidths::new(
                    0,
                    vec![(2, 20.0), (3, 20.0)],
                    9.140625
                ))
            ),
            Ok(())
        );
        assert_eq!(widths(&wb), vec![(2, 20.0), (3, 20.0)]);
        assert_eq!(h.undo_label(), Some("Column Width"));
        assert_eq!(
            h.run(
                &mut wb,
                Box::new(SetColumnWidths::new(0, vec![(2, 5.0)], 9.140625))
            ),
            Ok(())
        );
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(widths(&wb), vec![(2, 20.0), (3, 20.0)]);
        assert_eq!(h.undo(&mut wb), Ok(true));
        // Back to the default width (IronCalc keeps it as a custom one).
        assert_eq!(widths(&wb), vec![(2, 9.140625), (3, 9.140625)]);
        assert_eq!(h.undo(&mut wb), Ok(false));
        assert_eq!(h.redo(&mut wb), Ok(true));
        assert_eq!(widths(&wb), vec![(2, 20.0), (3, 20.0)]);
        assert_eq!(h.redo_label(), Some("Column Width"));
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(
            h.run(
                &mut wb,
                Box::new(SetRowHeights::new(0, vec![(1, 30.0)], 15.0))
            ),
            Ok(())
        );
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(
            h.run(
                &mut wb,
                Box::new(SetRowHeights::new(0, vec![(2, 40.0)], 15.0))
            ),
            Ok(())
        );
        assert_eq!(h.redo(&mut wb), Ok(false));
        assert_eq!(
            wb.engine().custom_row_heights(0),
            Ok(vec![(1, 15.0), (2, 40.0)])
        );
    }

    #[test]
    fn failed_commands_change_nothing() {
        let mut wb = wb();
        let mut h = History::new();
        let bad = SetRowHeights::new(0, vec![(1, 30.0), (0, 30.0)], 15.0);
        assert!(h.run(&mut wb, Box::new(bad)).is_err());
        assert_eq!(wb.engine().custom_row_heights(0), Ok(vec![(1, 15.0)]));
        assert_eq!(h.undo_label(), None);
    }

    #[test]
    fn freeze_and_unfreeze() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(
            h.run(&mut wb, Box::new(SetFrozenPanes::new(0, 1, 2))),
            Ok(())
        );
        assert_eq!(wb.engine().frozen_panes(0), Ok((1, 2)));
        assert_eq!(
            h.run(&mut wb, Box::new(SetFrozenPanes::new(0, 0, 0))),
            Ok(())
        );
        assert_eq!(h.undo_label(), Some("Unfreeze Panes"));
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(wb.engine().frozen_panes(0), Ok((1, 2)));
    }

    fn shown(wb: &mut Workbook, row: u32, col: u32) -> String {
        wb.recalculate();
        wb.engine().display_value(0, row, col).unwrap_or_default()
    }

    #[test]
    fn typing_undo_redo() {
        let mut wb = wb();
        let mut h = History::new();
        let typed = |h: &mut History, wb: &mut Workbook, row, col, s: &str| {
            h.run(wb, Box::new(SetCells::typing(0, row, col, s.to_owned())))
        };
        assert_eq!(typed(&mut h, &mut wb, 1, 1, "2"), Ok(()));
        assert_eq!(typed(&mut h, &mut wb, 1, 2, "=A1*10"), Ok(()));
        assert_eq!(shown(&mut wb, 1, 2), "20");
        assert_eq!(typed(&mut h, &mut wb, 1, 1, "3"), Ok(()));
        assert_eq!(shown(&mut wb, 1, 2), "30");
        assert_eq!(h.undo_label(), Some("Typing"));
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(shown(&mut wb, 1, 2), "20");
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(shown(&mut wb, 1, 2), "");
        assert_eq!(h.redo(&mut wb), Ok(true));
        assert_eq!(shown(&mut wb, 1, 2), "20");
        assert_eq!(wb.engine().content(0, 1, 2), Ok("=A1*10".to_owned()));
    }

    #[test]
    fn fill_and_clear() {
        let mut wb = wb();
        let mut h = History::new();
        let cells = vec![(1, 1), (2, 1), (3, 1)];
        assert_eq!(
            h.run(&mut wb, Box::new(SetCells::fill(0, cells, "x".to_owned()))),
            Ok(())
        );
        assert_eq!(shown(&mut wb, 3, 1), "x");
        let filled = wb.engine().filled_cells(
            0,
            fs_calc::CellArea {
                top: 1,
                left: 1,
                bottom: 2,
                right: 1,
            },
        );
        let filled = filled.unwrap_or_default();
        assert_eq!(filled, vec![(1, 1), (2, 1)]);
        assert_eq!(h.run(&mut wb, Box::new(SetCells::clear(0, filled))), Ok(()));
        assert_eq!(h.undo_label(), Some("Clear"));
        assert_eq!(shown(&mut wb, 1, 1), "");
        assert_eq!(shown(&mut wb, 3, 1), "x");
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(shown(&mut wb, 2, 1), "x");
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(wb.used_extent(0), None);
    }

    #[test]
    fn a_failed_typing_changes_nothing() {
        let mut wb = wb();
        let mut h = History::new();
        let bad = SetCells::fill(0, vec![(1, 1), (0, 1)], "x".to_owned());
        assert!(h.run(&mut wb, Box::new(bad)).is_err());
        assert_eq!(wb.used_extent(0), None);
        assert_eq!(h.undo_label(), None);
    }

    #[test]
    fn history_is_bounded() {
        let mut wb = wb();
        let mut h = History::with_limit(2);
        for i in 1..=3 {
            assert_eq!(
                h.run(
                    &mut wb,
                    Box::new(SetRowHeights::new(0, vec![(i, 30.0)], 15.0))
                ),
                Ok(())
            );
        }
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(h.undo(&mut wb), Ok(true));
        assert_eq!(h.undo(&mut wb), Ok(false));
    }
}
