//! Filtering (M8): the cells an AutoFilter covers, the undoable
//! [`SetFilter`] command, and what other commands do on a filtered sheet:
//! as in Excel they change only the rows that show. Matching rows is the
//! engine's work (`fs_calc::filter`).

use std::sync::Arc;

use fs_calc::{AutoFilter, CalcError, CellArea, FilterUndo};

use crate::CellRef;
use crate::clipboard::PasteCells;
use crate::command::{Batch, Command};
use crate::fill::{FillCells, FillDirection, FillKind};
use crate::navigation::{SheetData, current_region};
use crate::selection::CellRange;
use crate::workbook::Workbook;

/// The cells Data > Filter covers for the selected `range`, their first
/// row being the header: the data around one cell, or the cells selected
/// (one row: that row and the data under it). `None` without data there.
pub fn filter_range(
    wb: &Workbook,
    sheet: u32,
    range: CellRange,
    active: CellRef,
) -> Option<CellRange> {
    let view = wb.sheet(sheet);
    let extent = view.used_extent()?;
    let region = || current_region(active, &view);
    if range.is_single_cell() || wb.merges(sheet).contains(&range) {
        let region = region();
        let blank = region.is_single_cell() && view.is_blank(active.row, active.col);
        return (!blank).then_some(region);
    }
    let mut selected = CellRange {
        bottom: range.bottom.min(extent.0),
        right: range.right.min(extent.1),
        ..range
    };
    if selected.top > selected.bottom || selected.left > selected.right {
        return None;
    }
    if selected.top == selected.bottom {
        selected.bottom = region().bottom.max(selected.bottom);
    }
    Some(selected)
}

/// The parts of `ranges` whose rows no filter hides (all of them while
/// nothing is filtered).
pub fn visible_parts(wb: &Workbook, sheet: u32, ranges: &[CellRange]) -> Vec<CellRange> {
    let hidden = wb.engine().filtered_rows(sheet);
    if hidden.is_empty() {
        return ranges.to_vec();
    }
    let mut out = Vec::new();
    for r in ranges {
        let mut top = r.top;
        let from = hidden.partition_point(|h| h.1 < r.top);
        for &(first, last) in hidden[from..].iter().take_while(|h| h.0 <= r.bottom) {
            if first > top {
                out.push(CellRange {
                    top,
                    bottom: first - 1,
                    ..*r
                });
            }
            top = last + 1;
        }
        if top <= r.bottom {
            out.push(CellRange { top, ..*r });
        }
    }
    out
}

/// Whether a filter hides a row of `range`.
pub fn hides_rows_of(wb: &Workbook, sheet: u32, range: &CellRange) -> bool {
    wb.engine()
        .filtered_rows(sheet)
        .iter()
        .any(|&(first, last)| first <= range.bottom && last >= range.top)
}

/// Rows were hidden or shown: formulas that look at that recalculate.
pub(crate) fn rows_changed(wb: &mut Workbook) {
    if wb.engine().reads_hidden_rows() {
        wb.mark_dirty();
    }
}

/// Gives a sheet a filter, changes what it asks, or takes it off.
#[derive(Debug)]
pub struct SetFilter {
    sheet: u32,
    filter: Option<AutoFilter>,
    cells: u64,
    undo: Option<FilterUndo>,
}

impl SetFilter {
    pub fn new(wb: &Workbook, sheet: u32, filter: Option<AutoFilter>) -> Self {
        // The cells read: each filtering column's, now and before.
        let read = |f: &AutoFilter| {
            let columns = f.columns.values().filter(|c| c.criteria.is_some()).count();
            columns as u64 * u64::from(f.area.bottom - f.area.top)
        };
        let before = wb.engine().filter(sheet);
        Self {
            sheet,
            cells: filter.as_ref().map_or(0, read) + before.as_deref().map_or(0, read),
            filter,
            undo: None,
        }
    }
}

impl Command for SetFilter {
    fn label(&self) -> &'static str {
        "Filter"
    }

    fn cells(&self) -> u64 {
        self.cells
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let undo = wb
            .engine_mut()
            .set_filter(self.sheet, self.filter.clone())?;
        self.undo = Some(undo);
        rows_changed(wb);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        if let Some(undo) = self.undo.take() {
            wb.engine_mut().undo_filter(undo)?;
            rows_changed(wb);
        }
        Ok(())
    }
}

fn area(r: &CellRange) -> CellArea {
    CellArea {
        top: r.top,
        left: r.left,
        bottom: r.bottom,
        right: r.right,
    }
}

/// A fill over rows a filter hides some of: the rows that show get copies
/// of the source rows that show, as in Excel (no series). `None` when no
/// row of it is hidden: then it is an ordinary [`FillCells`].
pub fn fill_visible(
    wb: &Workbook,
    sheet: u32,
    source: CellRange,
    target: CellRange,
    direction: FillDirection,
    kind: FillKind,
) -> Result<Option<Box<dyn Command>>, CalcError> {
    if !hides_rows_of(wb, sheet, &source) && !hides_rows_of(wb, sheet, &target) {
        return Ok(None);
    }
    let parts = visible_parts(wb, sheet, &[target]);
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if matches!(direction, FillDirection::Left | FillDirection::Right) {
        for part in parts {
            let source = CellRange {
                top: part.top,
                bottom: part.bottom,
                ..source
            };
            commands.push(Box::new(FillCells::new(
                sheet, source, part, direction, kind,
            )));
        }
        return Ok(Some(Box::new(Batch::new("Fill", commands))));
    }
    let rows =
        |parts: &[CellRange]| -> Vec<u32> { parts.iter().flat_map(|p| p.top..=p.bottom).collect() };
    let mut from = rows(&visible_parts(wb, sheet, &[source]));
    if from.is_empty() {
        // The selection starts on hidden rows.
        from.push(source.bottom);
    }
    let mut blocks = Vec::with_capacity(from.len());
    for &row in &from {
        let line = CellArea {
            top: row,
            bottom: row,
            ..area(&source)
        };
        blocks.push(Arc::new(wb.engine().copy_block(sheet, line, false)?));
    }
    let mut paste = |part: CellRange, block: &Arc<fs_calc::Block>| {
        let at = (part.top, part.left);
        let command = PasteCells::repeat(sheet, block.clone(), area(&part), at, "Fill");
        commands.push(Box::new(command));
    };
    if let [block] = blocks.as_slice() {
        for part in parts {
            paste(part, block);
        }
    } else {
        let mut to = rows(&parts);
        if direction == FillDirection::Up {
            to.reverse();
            blocks.reverse();
        }
        for (row, block) in to.into_iter().zip(blocks.iter().cycle()) {
            let line = CellRange {
                top: row,
                bottom: row,
                ..target
            };
            paste(line, block);
        }
    }
    Ok(Some(Box::new(Batch::new("Fill", commands))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    use fs_calc::Criteria;
    use fs_calc::filter::{Compare, Test};

    fn wb(rows: &[&[&str]]) -> Workbook {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in (1..).zip(rows) {
            for (c, text) in (1..).zip(*row) {
                if !text.is_empty() {
                    assert_eq!(wb.set_input(0, r, c, text), Ok(()));
                }
            }
        }
        wb.recalculate();
        wb
    }

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn only(a1: &str, col: u32, value: &str) -> AutoFilter {
        let tests = vec![Test {
            compare: Compare::Equal,
            value: value.to_owned(),
        }];
        AutoFilter::new(area(&range(a1)))
            .with_criteria(col, Some(Criteria::Custom { and: false, tests }))
    }

    fn column(wb: &Workbook, col: u32, rows: u32) -> Vec<String> {
        (1..=rows)
            .map(|r| wb.engine().content(0, r, col).unwrap_or_default())
            .collect()
    }

    const TABLE: &[&[&str]] = &[
        &["Name", "Qty"],
        &["a", "1"],
        &["b", "2"],
        &["a", "3"],
        &["b", "4"],
        &["a", "5"],
    ];

    #[test]
    fn what_a_filter_covers() {
        let wb = wb(TABLE);
        let covers = |a1: &str| {
            let r = range(a1);
            let active = CellRef {
                row: r.top,
                col: r.left,
            };
            filter_range(&wb, 0, r, active)
        };
        assert_eq!(covers("B3"), Some(range("A1:B6")));
        assert_eq!(covers("A1:B1"), Some(range("A1:B6")));
        assert_eq!(covers("A2:A4"), Some(range("A2:A4")));
        assert_eq!(covers("A1:A1048576"), Some(range("A1:A6")));
        assert_eq!(covers("D9"), None);
    }

    #[test]
    fn filtering_is_one_undo_step_and_totals_follow() {
        let mut wb = wb(TABLE);
        assert_eq!(wb.set_input(0, 8, 2, "=SUBTOTAL(9,B2:B6)"), Ok(()));
        wb.recalculate();
        let mut history = History::new();
        let shown = |wb: &mut Workbook| {
            if wb.needs_recalc() {
                wb.recalculate();
            }
            wb.engine().display_value(0, 8, 2).unwrap_or_default()
        };
        assert_eq!(shown(&mut wb), "15");
        let set = SetFilter::new(&wb, 0, Some(only("A1:B6", 1, "a")));
        assert_eq!(set.cells(), 5);
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        assert_eq!(wb.engine().filtered_rows(0), [(3, 3), (5, 5)]);
        assert_eq!(shown(&mut wb), "9");
        assert_eq!(
            visible_parts(&wb, 0, &[range("A2:B8"), range("D5:D5")]),
            [range("A2:B2"), range("A4:B4"), range("A6:B8")]
        );
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert!(wb.engine().filter(0).is_none());
        assert_eq!(shown(&mut wb), "15");
        assert_eq!(history.redo(&mut wb), Ok(true));
        assert_eq!(shown(&mut wb), "9");
    }

    #[test]
    fn formats_and_copies_take_only_the_rows_that_show() {
        use crate::format::{FormatCells, Formatting};
        use fs_calc::style::FormatChange;
        let mut wb = wb(TABLE);
        assert_eq!(wb.set_input(0, 2, 3, "=B2*2"), Ok(()));
        wb.recalculate();
        let mut history = History::new();
        let set = SetFilter::new(&wb, 0, Some(only("A1:C6", 1, "a")));
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        let bold = |wb: &Workbook, col: u32| -> Vec<u32> {
            (1..=7)
                .filter(|&r| {
                    let style = wb.engine().style_index(0, r, col);
                    wb.engine().style_look(style).font.bold
                })
                .collect()
        };
        for a1 in ["B2:B6", "A1:A1048576"] {
            let change = Formatting::Change(FormatChange::Bold(true));
            let command = FormatCells::new(0, vec![range(a1)], change);
            assert_eq!(history.run(&mut wb, Box::new(command)), Ok(()));
        }
        assert_eq!(bold(&wb, 2), [2, 4, 6]);
        assert_eq!(bold(&wb, 1), [1, 2, 4, 6, 7]);
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert!(bold(&wb, 1).is_empty() && bold(&wb, 2).is_empty());

        let rows = wb.engine().filtered_rows(0);
        let copied = wb.engine().copy_visible(0, area(&range("A1:C6")), &rows);
        let Ok(block) = copied else {
            panic!("{copied:?}");
        };
        assert_eq!((block.rows(), block.cols()), (4, 3));
        let paste = PasteCells::new(
            0,
            Arc::new(block),
            range("E1:G4"),
            fs_calc::PasteOptions::default(),
        );
        assert_eq!(history.run(&mut wb, Box::new(paste)), Ok(()));
        assert_eq!(column(&wb, 6, 5), ["Qty", "1", "3", "5", ""]);
        assert_eq!(column(&wb, 7, 3), ["", "2", ""], "the formula's value");
        let mut tally = fs_calc::Tally::default();
        assert_eq!(
            wb.engine().tally(0, area(&range("A1:B4")), &mut tally),
            Ok(())
        );
        assert_eq!((tally.filled, tally.numbers, tally.sum), (8, 3, 6.0));
    }

    #[test]
    fn fills_reach_only_the_rows_that_show() {
        let mut wb = wb(TABLE);
        let mut history = History::new();
        let set = SetFilter::new(&wb, 0, Some(only("A1:B6", 1, "a")));
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        assert_eq!(wb.set_input(0, 2, 3, "=B2*2"), Ok(()));
        let fill = |wb: &Workbook, source: &str, target: &str, direction| {
            fill_visible(
                wb,
                0,
                range(source),
                range(target),
                direction,
                FillKind::Auto,
            )
            .unwrap_or_else(|e| panic!("{e}"))
        };
        let Some(command) = fill(&wb, "C2", "C3:C6", FillDirection::Down) else {
            panic!("rows are hidden there");
        };
        assert_eq!(history.run(&mut wb, command), Ok(()));
        assert_eq!(column(&wb, 3, 6), ["", "=B2*2", "", "=B4*2", "", "=B6*2"]);
        let Some(command) = fill(&wb, "B2:B6", "D2:D6", FillDirection::Right) else {
            panic!("rows are hidden there");
        };
        assert_eq!(history.run(&mut wb, command), Ok(()));
        assert_eq!(column(&wb, 4, 6), ["", "1", "", "3", "", "5"]);
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(column(&wb, 3, 6), ["", "=B2*2", "", "", "", ""]);
        assert!(fill(&wb, "F8", "F9:F12", FillDirection::Down).is_none());
    }
}
