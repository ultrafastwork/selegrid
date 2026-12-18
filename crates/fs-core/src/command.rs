//! Undoable edits. Every change the user makes is a [`Command`] run
//! through a [`History`], which keeps them for undo and redo.

use std::fmt;

use fs_calc::CalcError;

use crate::workbook::Workbook;

/// An edit that can apply itself and take itself back.
pub trait Command: fmt::Debug {
    /// What the edit is, for "Undo …" (Excel's names).
    fn label(&self) -> &'static str;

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
        }
    }

    /// Applies `command` and keeps it for undo. A command that fails is
    /// not kept (it is expected to leave the workbook as it found it).
    pub fn run(
        &mut self,
        wb: &mut Workbook,
        mut command: Box<dyn Command>,
    ) -> Result<(), CalcError> {
        command.apply(wb)?;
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
                self.undo.push(command);
                Ok(true)
            }
            Err(err) => {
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
