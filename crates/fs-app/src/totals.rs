//! The selection's Average, Count and Sum in the status bar (M8), leaving
//! out the rows a filter hides, as Excel does. A big selection is added up
//! in slices, a few milliseconds each, so the window never waits for it.

use std::collections::VecDeque;

use fs_calc::{CellArea, Tally};
use fs_core::CellRange;
use fs_core::filter::visible_parts;

use crate::model::{Drag, GridModel};

/// The most cells, and blocks, added up at once.
const SLICE_CELLS: u64 = 50_000;
const SLICE_PARTS: usize = 2_000;
/// Filters over more rows than this are left out of it during a drag.
const DRAG_ROWS: u32 = 100_000;

/// The totals of a selection, as far as they are added up.
#[derive(Debug, Clone)]
pub struct Totals {
    sheet: u32,
    ranges: Vec<CellRange>,
    changes: u64,
    /// What is still to add.
    left: VecDeque<CellArea>,
    tally: Tally,
}

impl GridModel {
    /// Cells changed: forgets the totals, and the charts read again.
    pub(crate) fn recount(&mut self) {
        self.charts.changed();
        self.totals = None;
    }

    /// Adds up a slice of the selection. Whether there is more to add.
    pub fn count_selection(&mut self) -> bool {
        if self.workbook.is_calculating() || self.editor.is_some() {
            return false;
        }
        let ranges = self.selection.ranges();
        let changes = self.history.changes();
        let same = self
            .totals
            .as_ref()
            .is_some_and(|t| t.sheet == self.sheet && t.changes == changes && t.ranges == ranges);
        if !same {
            self.totals = None;
            if matches!(ranges, [one] if one.is_single_cell()) {
                return false;
            }
            let engine = self.workbook.engine();
            if self.drag == Some(Drag::Select)
                && engine
                    .filter(self.sheet)
                    .is_some_and(|f| f.is_active() && f.area.bottom - f.area.top > DRAG_ROWS)
            {
                // When the button comes up.
                return false;
            }
            // Where the cells end costs a walk over the rows after every
            // change: only a big selection needs it.
            let cells: u64 = ranges.iter().map(|r| r.cell_count()).sum();
            let (last_row, last_col) = if cells <= SLICE_CELLS {
                (fs_calc::MAX_ROWS, fs_calc::MAX_COLS)
            } else {
                match self.workbook.used_extent(self.sheet) {
                    Some(extent) => extent,
                    None => return false,
                }
            };
            let used: Vec<CellRange> = ranges
                .iter()
                .filter(|r| r.top <= last_row && r.left <= last_col)
                .map(|r| CellRange {
                    bottom: r.bottom.min(last_row),
                    right: r.right.min(last_col),
                    ..*r
                })
                .collect();
            let left = visible_parts(&self.workbook, self.sheet, &used)
                .iter()
                .map(|r| CellArea {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right,
                })
                .collect();
            self.totals = Some(Totals {
                sheet: self.sheet,
                ranges: ranges.to_vec(),
                changes,
                left,
                tally: Tally::default(),
            });
        }
        let Some(totals) = &mut self.totals else {
            return false;
        };
        let mut room = SLICE_CELLS;
        for _ in 0..SLICE_PARTS {
            let Some(area) = totals.left.pop_front() else {
                break;
            };
            let cols = u64::from(area.right - area.left) + 1;
            let rows = u32::try_from((room / cols).max(1)).unwrap_or(u32::MAX);
            let bottom = area.bottom.min(area.top.saturating_add(rows - 1));
            let slice = CellArea { bottom, ..area };
            if let Err(err) = self
                .workbook
                .engine()
                .tally(totals.sheet, slice, &mut totals.tally)
            {
                log::warn!("could not add up the selection: {err}");
                totals.left.clear();
                break;
            }
            if bottom < area.bottom {
                totals.left.push_front(CellArea {
                    top: bottom + 1,
                    ..area
                });
            }
            room = room.saturating_sub(cols * (u64::from(bottom - area.top) + 1));
            if room == 0 {
                break;
            }
        }
        !totals.left.is_empty()
    }

    /// "Average: 2    Count: 3    Sum: 6", in the active cell's number
    /// format; nothing for less than two filled cells, or until it is all
    /// added up.
    pub fn totals_text(&self) -> String {
        let Some(t) = self.totals.as_ref().filter(|t| t.left.is_empty()) else {
            return String::new();
        };
        if self.workbook.is_calculating() || t.tally.filled < 2 {
            return String::new();
        }
        let count = format!("Count: {}", t.tally.filled);
        if t.tally.numbers == 0 || t.tally.errors > 0 {
            return count;
        }
        let active = self.selection.active();
        let engine = self.workbook.engine();
        let style = engine.style_index(self.sheet, active.row, active.col);
        let shown = |v: f64| engine.format_number(style, v).trim().to_owned();
        format!(
            "Average: {}    {count}    Sum: {}",
            shown(t.tally.sum / t.tally.numbers as f64),
            shown(t.tally.sum)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataAction;
    use crate::editing::Input;
    use crate::filters::FilterAction;
    use fs_calc::Criteria;
    use fs_calc::filter::{Compare, Test};
    use fs_core::{CellRef, Workbook};

    fn select(m: &mut GridModel, a1: &str) {
        let r = CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"));
        let corner = CellRef {
            row: r.top,
            col: r.left,
        };
        m.selection.select_range(r, corner);
        while m.count_selection() {}
    }

    #[test]
    fn totals_leave_out_filtered_rows() {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (row, text) in (1..).zip(["Qty", "1", "2", "3", "6"]) {
            assert_eq!(wb.set_input(0, row, 1, text), Ok(()));
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, |_, t| t.len() as f64);
        m.resize(800.0, 600.0);
        select(&mut m, "A2");
        assert_eq!(m.totals_text(), "");
        select(&mut m, "A1:A1048576");
        assert_eq!(m.totals_text(), "Average: 3    Count: 5    Sum: 12");
        select(&mut m, "A1:B1");
        assert_eq!(m.totals_text(), "");
        for action in [
            FilterAction::Toggle,
            FilterAction::Set(
                1,
                Some(Criteria::Custom {
                    and: false,
                    tests: vec![Test {
                        compare: Compare::Greater,
                        value: "2".to_owned(),
                    }],
                }),
            ),
        ] {
            m.input(Input::Data(DataAction::Filter(action)));
        }
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
        select(&mut m, "A2:A5");
        assert_eq!(m.totals_text(), "Average: 4.5    Count: 2    Sum: 9");
    }
}
