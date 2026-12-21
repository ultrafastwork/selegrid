//! Sorting (M8): which cells a sort takes, whether their first row is a
//! header, and the undoable [`Sort`] command. The order and the moving are
//! the engine's (`sg_calc::sort`).

use sg_calc::{CalcError, CellArea, Engine, SortKey, SortUndo, ValueKind};

use crate::command::Command;
use crate::navigation::{SheetData, current_region};
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{CellRef, MAX_COLS};

/// What Excel says when there is nothing to sort.
pub const NOTHING_TO_SORT: &str = "This can't be done on the selected range. Select a single cell within a range of data and try again.";

/// The cells a sort of the selection takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortScope {
    /// These, at once.
    Range(CellRange),
    /// One column was selected with data next to it: Excel asks whether to
    /// sort `expanded` or only `selected`.
    Ask {
        selected: CellRange,
        expanded: CellRange,
    },
}

/// `range` without the rows and columns past the data.
fn clipped(range: CellRange, extent: (u32, u32)) -> Option<CellRange> {
    let r = CellRange {
        bottom: range.bottom.min(extent.0),
        right: range.right.min(extent.1),
        ..range
    };
    (r.top <= r.bottom && r.left <= r.right).then_some(r)
}

/// What sorting the selected `range` would sort, as Excel decides it: the
/// data around a single cell, or the cells selected. `None` when there is
/// no data there.
pub fn sort_scope(
    wb: &Workbook,
    sheet: u32,
    range: CellRange,
    active: CellRef,
) -> Option<SortScope> {
    let view = wb.sheet(sheet);
    let extent = view.used_extent()?;
    let single = range.is_single_cell() || wb.merges(sheet).contains(&range);
    if single {
        let region = current_region(active, &view);
        let blank = region.is_single_cell() && view.is_blank(active.row, active.col);
        return (!blank).then_some(SortScope::Range(region));
    }
    let selected = clipped(range, extent)?;
    if selected.left != selected.right || selected.top == selected.bottom {
        return Some(SortScope::Range(selected));
    }
    let beside = |col: u32| {
        (1..=MAX_COLS).contains(&col)
            && col <= extent.1
            && (selected.top..=selected.bottom).any(|row| !view.is_blank(row, col))
    };
    if !beside(selected.left - 1) && !beside(selected.right + 1) {
        return Some(SortScope::Range(selected));
    }
    let expanded = if range.is_whole_cols() {
        // All its rows, as wide as the data goes on.
        let mut wide = selected;
        while beside(wide.left - 1) {
            wide.left -= 1;
        }
        while beside(wide.right + 1) {
            wide.right += 1;
        }
        wide
    } else {
        current_region(active, &view)
    };
    Some(SortScope::Ask { selected, expanded })
}

/// Whether the first row of `range` reads as a header, as Excel guesses:
/// it differs from the second row in a column by the kind of value, by
/// being in capitals, or by its format.
pub fn has_header(engine: &dyn Engine, sheet: u32, range: CellRange) -> bool {
    if range.top >= range.bottom {
        return false;
    }
    let capitals =
        |text: &str| text.chars().any(char::is_alphabetic) && !text.chars().any(char::is_lowercase);
    (range.left..=range.right).any(|col| {
        let (a, b) = (range.top, range.top + 1);
        let kind = |row| {
            engine
                .value_kind(sheet, row, col)
                .unwrap_or(ValueKind::Empty)
        };
        let (first, second) = (kind(a), kind(b));
        if first == ValueKind::Empty || second == ValueKind::Empty {
            return false;
        }
        if first != second {
            return true;
        }
        if first == ValueKind::Text {
            let text = |row| engine.display_value(sheet, row, col).unwrap_or_default();
            if capitals(&text(a)) && !capitals(&text(b)) {
                return true;
            }
        }
        let (s, t) = (
            engine.style_index(sheet, a, col),
            engine.style_index(sheet, b, col),
        );
        s != t && {
            let (s, t) = (engine.style_look(s), engine.style_look(t));
            s.font != t.font
                || s.fill != t.fill
                || s.edges != t.edges
                || s.alignment != t.alignment
                || s.number_format_code != t.number_format_code
        }
    })
}

/// `range` without its header row.
pub fn below_header(range: CellRange) -> CellRange {
    CellRange {
        top: (range.top + 1).min(range.bottom),
        ..range
    }
}

/// The rows of a range sorted by some of its columns.
#[derive(Debug)]
pub struct Sort {
    sheet: u32,
    /// Without the header.
    range: CellRange,
    keys: Vec<SortKey>,
    match_case: bool,
    undo: Option<SortUndo>,
}

impl Sort {
    pub fn new(sheet: u32, range: CellRange, keys: Vec<SortKey>, match_case: bool) -> Self {
        Self {
            sheet,
            range,
            keys,
            match_case,
            undo: None,
        }
    }
}

impl Command for Sort {
    fn label(&self) -> &'static str {
        "Sort"
    }

    fn cells(&self) -> u64 {
        self.range.cell_count()
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let area = CellArea {
            top: self.range.top,
            left: self.range.left,
            bottom: self.range.bottom,
            right: self.range.right,
        };
        let engine = wb.engine_mut();
        let rows = engine.sort_order(self.sheet, area, &self.keys, self.match_case)?;
        self.undo = Some(engine.reorder_rows(self.sheet, area, &rows)?);
        wb.mark_dirty();
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let Some(undo) = self.undo.take() else {
            return Ok(());
        };
        wb.mark_dirty();
        wb.engine_mut().unsort(undo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    use sg_calc::SortOn;
    use sg_calc::style::FormatChange;

    fn wb(rows: &[&[&str]]) -> Workbook {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    let set = wb.set_input(0, r as u32 + 1, c as u32 + 1, text);
                    assert_eq!(set, Ok(()));
                }
            }
        }
        wb.recalculate();
        wb
    }

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn scope(wb: &Workbook, a1: &str) -> Option<SortScope> {
        let r = range(a1);
        sort_scope(
            wb,
            0,
            r,
            CellRef {
                row: r.top,
                col: r.left,
            },
        )
    }

    #[test]
    fn a_cell_sorts_its_region_and_a_column_asks() {
        let w = wb(&[
            &["Name", "Qty", "", "x"],
            &["b", "2", "", "y"],
            &["a", "1", "", ""],
        ]);
        assert_eq!(scope(&w, "B2"), Some(SortScope::Range(range("A1:B3"))));
        assert_eq!(scope(&w, "A1:B2"), Some(SortScope::Range(range("A1:B2"))));
        assert_eq!(scope(&w, "D1:D9"), Some(SortScope::Range(range("D1:D3"))));
        assert_eq!(scope(&w, "F9"), None);
        let ask = |selected, expanded| {
            Some(SortScope::Ask {
                selected: range(selected),
                expanded: range(expanded),
            })
        };
        assert_eq!(scope(&w, "B2:B3"), ask("B2:B3", "A1:B3"));
        assert_eq!(scope(&w, "A:A"), ask("A1:A3", "A1:B3"));
    }

    #[test]
    fn headers_are_guessed_as_the_installed_excel_guesses() {
        let guess = |rows: &[&[&str]]| {
            let w = wb(rows);
            let right = rows[0].len() as u32;
            let all = CellRange {
                top: 1,
                left: 1,
                bottom: rows.len() as u32,
                right,
            };
            has_header(w.engine(), 0, all)
        };
        assert!(guess(&[&["Item", "Qty"], &["b", "4"]]));
        assert!(guess(&[&["5", "9"], &["b", "3"], &["a", "1"]]));
        assert!(guess(&[&["NAME", "City"], &["Bob", "Paris"]]));
        assert!(guess(&[&["h", "zz"], &["TRUE", "x"]]));
        assert!(guess(&[&["", "Qty"], &["a", "2"]]));
        assert!(!guess(&[
            &["Name", "City"],
            &["Bob", "Paris"],
            &["Ann", "Oslo"]
        ]));
        assert!(!guess(&[&["h", "zz"], &["", "x"], &["4", "y"]]));
        assert!(!guess(&[&["Item", "2021"], &["b", "5"]]));
        assert!(!guess(&[&["Item", "Qty"], &["b", "n/a"], &["a", "1"]]));
        let mut w = wb(&[&["Name"], &["Bob"], &["Ann"]]);
        let bold = w
            .engine_mut()
            .style_with(0, &FormatChange::Bold(true))
            .unwrap_or(0);
        assert_eq!(w.engine_mut().set_style_index(0, 1, 1, bold), Ok(()));
        assert!(has_header(w.engine(), 0, range("A1:A3")));
    }

    #[test]
    fn sort_is_one_undo_step() {
        let mut w = wb(&[
            &["Qty", "t"],
            &["3", "=A2*2"],
            &["1", "=A3*2"],
            &["2", "=A4*2"],
        ]);
        let mut history = History::new();
        let key = SortKey {
            col: 1,
            descending: false,
            on: SortOn::Values,
        };
        let sort = Sort::new(0, below_header(range("A1:B4")), vec![key], false);
        let column = |w: &Workbook, col| -> Vec<String> {
            (1..=4)
                .map(|r| w.engine().content(0, r, col).unwrap_or_default())
                .collect()
        };
        let before = (column(&w, 1), column(&w, 2));
        assert_eq!(history.run(&mut w, Box::new(sort)), Ok(()));
        assert!(w.needs_recalc());
        let sorted = (column(&w, 1), column(&w, 2));
        assert_eq!(sorted.0, ["Qty", "1", "2", "3"]);
        assert_eq!(sorted.1, ["t", "=A2*2", "=A3*2", "=A4*2"]);
        assert!(history.undo(&mut w).is_ok());
        assert_eq!((column(&w, 1), column(&w, 2)), before);
        assert!(history.redo(&mut w).is_ok());
        assert_eq!((column(&w, 1), column(&w, 2)), sorted);
    }
}
