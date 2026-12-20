//! The selection: one or more blocks of cells and the active cell, with
//! Excel's rules for clicks, drags, Shift and Ctrl, headers and select-all.

use crate::address::column_number;
use crate::{CellRef, MAX_COLS, MAX_ROWS, ParseAddressError};

/// A block of cells, inclusive, always with `top <= bottom` and
/// `left <= right`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellRange {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

impl CellRange {
    /// The block with corners `a` and `b`, in any order.
    pub fn from_corners(a: CellRef, b: CellRef) -> Self {
        Self {
            top: a.row.min(b.row),
            left: a.col.min(b.col),
            bottom: a.row.max(b.row),
            right: a.col.max(b.col),
        }
    }

    /// One cell.
    pub fn cell(c: CellRef) -> Self {
        Self::from_corners(c, c)
    }

    /// Whole rows `a..=b` (any order).
    pub fn rows(a: u32, b: u32) -> Self {
        Self {
            top: a.min(b),
            left: 1,
            bottom: a.max(b),
            right: MAX_COLS,
        }
    }

    /// Whole columns `a..=b` (any order).
    pub fn cols(a: u32, b: u32) -> Self {
        Self {
            top: 1,
            left: a.min(b),
            bottom: MAX_ROWS,
            right: a.max(b),
        }
    }

    /// The whole sheet.
    pub fn all() -> Self {
        Self {
            top: 1,
            left: 1,
            bottom: MAX_ROWS,
            right: MAX_COLS,
        }
    }

    pub fn contains(&self, c: CellRef) -> bool {
        (self.top..=self.bottom).contains(&c.row) && (self.left..=self.right).contains(&c.col)
    }

    /// Spans every column.
    pub fn is_whole_rows(&self) -> bool {
        self.left == 1 && self.right == MAX_COLS
    }

    /// Spans every row.
    pub fn is_whole_cols(&self) -> bool {
        self.top == 1 && self.bottom == MAX_ROWS
    }

    pub fn is_single_cell(&self) -> bool {
        self.top == self.bottom && self.left == self.right
    }

    /// Rows times columns.
    pub fn cell_count(&self) -> u64 {
        u64::from(self.bottom - self.top + 1) * u64::from(self.right - self.left + 1)
    }

    /// Parses what the name box takes: `B7`, `A1:C5`, whole columns `B:D`
    /// or whole rows `2:5` (case and `$` ignored).
    pub fn parse(s: &str) -> Result<Self, ParseAddressError> {
        let err = || ParseAddressError::new(s);
        let s = s.trim();
        let Some((a, b)) = s.split_once(':') else {
            return s.parse::<CellRef>().map(Self::cell);
        };
        if let (Ok(a), Ok(b)) = (a.parse::<CellRef>(), b.parse::<CellRef>()) {
            return Ok(Self::from_corners(a, b));
        }
        let bare = |p: &str| p.trim().trim_start_matches('$').to_owned();
        let (a, b) = (bare(a), bare(b));
        if let (Some(x), Some(y)) = (column_number(&a), column_number(&b)) {
            return Ok(Self::cols(x, y));
        }
        let row = |p: &str| {
            p.parse::<u32>()
                .ok()
                .filter(|r| (1..=MAX_ROWS).contains(r) && p.bytes().all(|b| b.is_ascii_digit()))
        };
        match (row(&a), row(&b)) {
            (Some(x), Some(y)) => Ok(Self::rows(x, y)),
            _ => Err(err()),
        }
    }
}

/// How the last block extends (Shift+click, drag, Shift+arrows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extend {
    /// From the anchor cell to the focus cell.
    Cells,
    /// Whole rows from the anchor's row to the focus's.
    Rows,
    /// Whole columns from the anchor's column to the focus's.
    Cols,
}

/// Where Enter (Down), Shift+Enter (Up), Tab (Right) and Shift+Tab (Left)
/// move the active cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    Down,
    Up,
    Right,
    Left,
}

/// The selected blocks and the active cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Never empty; the last one is the one being extended.
    ranges: Vec<CellRange>,
    /// The cell that takes typing (inside the last block).
    active: CellRef,
    /// The fixed corner of the last block.
    anchor: CellRef,
    /// The moving corner of the last block.
    focus: CellRef,
    extend: Extend,
}

impl Default for Selection {
    fn default() -> Self {
        Self::new(CellRef { row: 1, col: 1 })
    }
}

impl Selection {
    /// Just `cell`.
    pub fn new(cell: CellRef) -> Self {
        Self {
            ranges: vec![CellRange::cell(cell)],
            active: cell,
            anchor: cell,
            focus: cell,
            extend: Extend::Cells,
        }
    }

    /// The blocks `ranges` with `active` in one of them, which becomes the
    /// block that is extended (as a file keeps a selection).
    pub fn of(mut ranges: Vec<CellRange>, active: CellRef) -> Self {
        let Some(i) = ranges.iter().position(|r| r.contains(active)) else {
            return Self::new(active);
        };
        let last = ranges.remove(i);
        ranges.push(last);
        // The corner that stays is the active cell's when it is one.
        let far = |at: u32, first: u32, end: u32| if at == first { end } else { first };
        let corner = active.row == last.top || active.row == last.bottom;
        let corner = corner && (active.col == last.left || active.col == last.right);
        let (anchor, focus) = if corner {
            let focus = CellRef {
                row: far(active.row, last.top, last.bottom),
                col: far(active.col, last.left, last.right),
            };
            (active, focus)
        } else {
            (
                CellRef {
                    row: last.top,
                    col: last.left,
                },
                CellRef {
                    row: last.bottom,
                    col: last.right,
                },
            )
        };
        let extend = if last.is_whole_rows() && !last.is_whole_cols() {
            Extend::Rows
        } else if last.is_whole_cols() && !last.is_whole_rows() {
            Extend::Cols
        } else {
            Extend::Cells
        };
        Self {
            ranges,
            active,
            anchor,
            focus,
            extend,
        }
    }

    pub fn active(&self) -> CellRef {
        self.active
    }

    /// The moving corner of the last block (where Shift+arrows move from).
    pub fn focus(&self) -> CellRef {
        self.focus
    }

    pub fn ranges(&self) -> &[CellRange] {
        &self.ranges
    }

    /// The block being extended.
    pub fn last(&self) -> CellRange {
        // `ranges` is never empty (every constructor and method keeps one).
        self.ranges[self.ranges.len() - 1]
    }

    pub fn extend_mode(&self) -> Extend {
        self.extend
    }

    fn set_last(&mut self, range: CellRange) {
        let n = self.ranges.len();
        self.ranges[n - 1] = range;
    }

    /// A click: just `cell`.
    pub fn select_cell(&mut self, cell: CellRef) {
        *self = Self::new(cell);
    }

    /// A Ctrl+click: `cell` as a new block, keeping the others.
    pub fn add_cell(&mut self, cell: CellRef) {
        self.ranges.push(CellRange::cell(cell));
        self.active = cell;
        self.anchor = cell;
        self.focus = cell;
        self.extend = Extend::Cells;
    }

    /// A Shift+click or a drag: the last block now reaches `cell` (whole
    /// rows or columns when it was started on a header). The active cell
    /// stays.
    pub fn extend_to(&mut self, cell: CellRef) {
        self.focus = cell;
        let range = match self.extend {
            Extend::Cells => CellRange::from_corners(self.anchor, cell),
            Extend::Rows => CellRange::rows(self.anchor.row, cell.row),
            Extend::Cols => CellRange::cols(self.anchor.col, cell.col),
        };
        self.set_last(range);
    }

    /// A Shift+click on a cell: extends as cells, from the active cell.
    pub fn extend_cells_to(&mut self, cell: CellRef) {
        self.extend = Extend::Cells;
        self.anchor = self.active;
        self.extend_to(cell);
    }

    /// A click on row header `row` (Ctrl: `add`, keeping the other blocks).
    /// The active cell goes to `active_col` of that row: Excel uses the
    /// leftmost column shown.
    pub fn select_rows(&mut self, row: u32, active_col: u32, add: bool) {
        let cell = CellRef {
            row,
            col: active_col,
        };
        if add {
            self.ranges.push(CellRange::rows(row, row));
        } else {
            self.ranges = vec![CellRange::rows(row, row)];
        }
        self.active = cell;
        self.anchor = cell;
        self.focus = cell;
        self.extend = Extend::Rows;
    }

    /// A click on column header `col`; the active cell goes to `active_row`
    /// (the top row shown).
    pub fn select_cols(&mut self, col: u32, active_row: u32, add: bool) {
        let cell = CellRef {
            row: active_row,
            col,
        };
        if add {
            self.ranges.push(CellRange::cols(col, col));
        } else {
            self.ranges = vec![CellRange::cols(col, col)];
        }
        self.active = cell;
        self.anchor = cell;
        self.focus = cell;
        self.extend = Extend::Cols;
    }

    /// A Shift+click on row header `row`: whole rows from the active row.
    pub fn extend_rows_to(&mut self, row: u32) {
        self.extend = Extend::Rows;
        self.anchor = self.active;
        let col = self.focus.col;
        self.extend_to(CellRef { row, col });
    }

    /// A Shift+click on column header `col`: whole columns from the active
    /// column.
    pub fn extend_cols_to(&mut self, col: u32) {
        self.extend = Extend::Cols;
        self.anchor = self.active;
        let row = self.focus.row;
        self.extend_to(CellRef { row, col });
    }

    /// Select all (the corner, Ctrl+A): the active cell stays.
    pub fn select_all(&mut self) {
        let active = self.active;
        self.ranges = vec![CellRange::all()];
        self.anchor = active;
        self.focus = CellRef {
            row: MAX_ROWS,
            col: MAX_COLS,
        };
        self.extend = Extend::Cells;
    }

    /// Selects `range` with the active cell at `active` (clamped into it).
    pub fn select_range(&mut self, range: CellRange, active: CellRef) {
        let active = CellRef {
            row: active.row.clamp(range.top, range.bottom),
            col: active.col.clamp(range.left, range.right),
        };
        let focus = CellRef {
            row: if active.row == range.top {
                range.bottom
            } else {
                range.top
            },
            col: if active.col == range.left {
                range.right
            } else {
                range.left
            },
        };
        self.ranges = vec![range];
        self.active = active;
        self.anchor = active;
        self.focus = focus;
        self.extend = Extend::Cells;
    }

    /// Shift+Space: the last block becomes whole rows.
    pub fn to_whole_rows(&mut self) {
        let last = self.last();
        self.set_last(CellRange::rows(last.top, last.bottom));
        self.anchor = CellRef {
            row: self.active.row,
            col: self.active.col,
        };
        self.focus = CellRef {
            row: if self.active.row == last.top {
                last.bottom
            } else {
                last.top
            },
            col: self.active.col,
        };
        self.extend = Extend::Rows;
    }

    /// Ctrl+Space: the last block becomes whole columns.
    pub fn to_whole_cols(&mut self) {
        let last = self.last();
        self.set_last(CellRange::cols(last.left, last.right));
        self.anchor = self.active;
        self.focus = CellRef {
            row: self.active.row,
            col: if self.active.col == last.left {
                last.right
            } else {
                last.left
            },
        };
        self.extend = Extend::Cols;
    }

    /// Moves the active cell by (`rows`, `cols`), clamped to the sheet,
    /// leaving just it selected (an arrow key).
    pub fn move_by(&mut self, rows: i64, cols: i64) {
        let to = offset(self.active, rows, cols);
        self.select_cell(to);
    }

    /// Enter, Shift+Enter, Tab and Shift+Tab after typing: with one cell
    /// selected, moves to the next cell; with more, moves the active cell
    /// inside the selection without changing it, wrapping at the edges of
    /// a block and on to the next block.
    pub fn advance(&mut self, step: Advance) {
        if self.ranges.len() == 1 && self.last().is_single_cell() {
            let (rows, cols) = match step {
                Advance::Down => (1, 0),
                Advance::Up => (-1, 0),
                Advance::Right => (0, 1),
                Advance::Left => (0, -1),
            };
            self.move_by(rows, cols);
            return;
        }
        let r = self.last();
        let CellRef { row, col } = self.active;
        // The next cell inside `r`, or None past its end.
        let inside = match step {
            Advance::Down if row < r.bottom => Some((row + 1, col)),
            Advance::Down if col < r.right => Some((r.top, col + 1)),
            Advance::Up if row > r.top => Some((row - 1, col)),
            Advance::Up if col > r.left => Some((r.bottom, col - 1)),
            Advance::Right if col < r.right => Some((row, col + 1)),
            Advance::Right if row < r.bottom => Some((row + 1, r.left)),
            Advance::Left if col > r.left => Some((row, col - 1)),
            Advance::Left if row > r.top => Some((row - 1, r.right)),
            _ => None,
        };
        let forward = matches!(step, Advance::Down | Advance::Right);
        let (row, col) = match inside {
            Some(cell) => cell,
            None => {
                // On to the next block (the first when this is the last),
                // which becomes the last one: rotate the list.
                if forward {
                    self.ranges.rotate_left(1);
                } else {
                    self.ranges.rotate_right(1);
                }
                let next = self.last();
                if forward {
                    (next.top, next.left)
                } else {
                    (next.bottom, next.right)
                }
            }
        };
        let last = self.last();
        self.active = CellRef { row, col };
        self.anchor = self.active;
        self.focus = CellRef {
            row: if row == last.top {
                last.bottom
            } else {
                last.top
            },
            col: if col == last.left {
                last.right
            } else {
                last.left
            },
        };
    }

    /// Moves the focus by (`rows`, `cols`) and extends to it (Shift+arrow).
    /// A block of whole rows only grows or shrinks by rows, columns by
    /// columns.
    pub fn extend_by(&mut self, rows: i64, cols: i64) {
        let (rows, cols) = match self.extend {
            Extend::Cells => (rows, cols),
            Extend::Rows => (rows, 0),
            Extend::Cols => (0, cols),
        };
        let to = offset(self.focus, rows, cols);
        self.extend_to(to);
    }
}

/// The merged area holding `cell`.
pub fn merge_at(merges: &[CellRange], cell: CellRef) -> Option<CellRange> {
    merges.iter().find(|m| m.contains(cell)).copied()
}

/// `range` grown until no merged area sticks out of it.
pub fn grow_over_merges(mut range: CellRange, merges: &[CellRange]) -> CellRange {
    loop {
        let mut grown = range;
        for m in merges {
            let overlaps = m.top <= grown.bottom
                && grown.top <= m.bottom
                && m.left <= grown.right
                && grown.left <= m.right;
            if overlaps {
                grown.top = grown.top.min(m.top);
                grown.left = grown.left.min(m.left);
                grown.bottom = grown.bottom.max(m.bottom);
                grown.right = grown.right.max(m.right);
            }
        }
        if grown == range {
            return range;
        }
        range = grown;
    }
}

/// One step from `cell`; from inside a merged area, from its far side.
fn step_from(cell: CellRef, rows: i64, cols: i64, merges: &[CellRange]) -> CellRef {
    let base = match merge_at(merges, cell) {
        Some(m) => CellRef {
            row: if rows > 0 {
                m.bottom
            } else if rows < 0 {
                m.top
            } else {
                cell.row
            },
            col: if cols > 0 {
                m.right
            } else if cols < 0 {
                m.left
            } else {
                cell.col
            },
        },
        None => cell,
    };
    offset(base, rows, cols)
}

impl Selection {
    /// After a click, a jump or an extension: merged areas are selected
    /// whole, and a merged area alone is selected from its top-left cell
    /// (Excel's).
    pub fn fit_merges(&mut self, merges: &[CellRange]) {
        if merges.is_empty() {
            return;
        }
        let last = self.last();
        let grown = match self.extend {
            Extend::Cells => grow_over_merges(last, merges),
            // Whole rows (columns) only grow by rows (columns).
            Extend::Rows => {
                let g = grow_over_merges(last, merges);
                CellRange::rows(g.top, g.bottom)
            }
            Extend::Cols => {
                let g = grow_over_merges(last, merges);
                CellRange::cols(g.left, g.right)
            }
        };
        self.set_last(grown);
        if let Some(m) = merge_at(merges, self.active)
            && (last.is_single_cell() || grown == m)
        {
            let corner = CellRef {
                row: m.top,
                col: m.left,
            };
            self.active = corner;
            self.anchor = corner;
            self.focus = corner;
        }
    }

    /// An arrow key with merged areas: steps out of the active cell's area
    /// and selects the whole area it lands in.
    pub fn move_by_in(&mut self, rows: i64, cols: i64, merges: &[CellRange]) {
        self.go_to(self.arrow_target(rows, cols, false, merges), false, merges);
    }

    /// A Shift+arrow with merged areas.
    pub fn extend_by_in(&mut self, rows: i64, cols: i64, merges: &[CellRange]) {
        self.go_to(self.arrow_target(rows, cols, true, merges), true, merges);
    }

    /// Where an arrow key goes (`extend`: a Shift+arrow).
    pub fn arrow_target(
        &self,
        rows: i64,
        cols: i64,
        extend: bool,
        merges: &[CellRange],
    ) -> CellRef {
        if !extend {
            return step_from(self.active, rows, cols, merges);
        }
        let (rows, cols) = match self.extend {
            Extend::Cells => (rows, cols),
            Extend::Rows => (rows, 0),
            Extend::Cols => (0, cols),
        };
        step_from(self.focus, rows, cols, merges)
    }

    /// Selects `to`, or extends the selection to it; merged areas whole.
    pub fn go_to(&mut self, to: CellRef, extend: bool, merges: &[CellRange]) {
        if extend {
            self.extend_to(to);
        } else {
            self.select_cell(to);
        }
        self.fit_merges(merges);
    }

    /// [`Selection::advance`] with merged areas: a merged area alone moves
    /// on like one cell, and the cells it hides are skipped.
    pub fn advance_in(&mut self, step: Advance, merges: &[CellRange]) {
        if self.ranges.len() == 1 && merge_at(merges, self.active) == Some(self.last()) {
            let (rows, cols) = match step {
                Advance::Down => (1, 0),
                Advance::Up => (-1, 0),
                Advance::Right => (0, 1),
                Advance::Left => (0, -1),
            };
            self.move_by_in(rows, cols, merges);
            return;
        }
        let single = self.ranges.len() == 1 && self.last().is_single_cell();
        self.advance(step);
        if single {
            self.fit_merges(merges);
            return;
        }
        // Hidden cells are skipped (bounded: a block of hidden cells only).
        for _ in 0..100_000 {
            let hidden = merge_at(merges, self.active)
                .is_some_and(|m| (m.top, m.left) != (self.active.row, self.active.col));
            if !hidden {
                break;
            }
            self.advance(step);
        }
    }
}

/// `cell` moved by (`rows`, `cols`), kept on the sheet.
pub fn offset(cell: CellRef, rows: i64, cols: i64) -> CellRef {
    let clamp = |v: u32, d: i64, max: u32| {
        // Within 1..=max, which fits a u32.
        (i64::from(v) + d).clamp(1, i64::from(max)) as u32
    };
    CellRef {
        row: clamp(cell.row, rows, MAX_ROWS),
        col: clamp(cell.col, cols, MAX_COLS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    #[test]
    fn click_and_shift_click() {
        let mut s = Selection::default();
        s.select_cell(c(2, 2));
        s.extend_cells_to(c(5, 4));
        assert_eq!(s.ranges(), &[CellRange::from_corners(c(2, 2), c(5, 4))]);
        assert_eq!(s.active(), c(2, 2));
        // Shift+click above-left flips the block around the active cell.
        s.extend_cells_to(c(1, 1));
        assert_eq!(s.last(), CellRange::from_corners(c(1, 1), c(2, 2)));
        assert_eq!(s.active(), c(2, 2));
    }

    #[test]
    fn drag_extends_from_the_pressed_cell() {
        let mut s = Selection::default();
        s.select_cell(c(3, 3));
        s.extend_to(c(4, 5));
        s.extend_to(c(6, 2));
        assert_eq!(s.last(), CellRange::from_corners(c(3, 2), c(6, 3)));
        assert_eq!(s.active(), c(3, 3));
    }

    #[test]
    fn ctrl_click_adds_blocks() {
        let mut s = Selection::default();
        s.select_cell(c(1, 1));
        s.extend_to(c(2, 2));
        s.add_cell(c(5, 5));
        s.extend_to(c(6, 6));
        assert_eq!(s.ranges().len(), 2);
        assert_eq!(s.ranges()[0], CellRange::from_corners(c(1, 1), c(2, 2)));
        assert_eq!(s.ranges()[1], CellRange::from_corners(c(5, 5), c(6, 6)));
        assert_eq!(s.active(), c(5, 5));
        // A plain click starts over.
        s.select_cell(c(9, 9));
        assert_eq!(s.ranges().len(), 1);
    }

    #[test]
    fn row_and_column_headers() {
        let mut s = Selection::default();
        s.select_rows(4, 3, false);
        assert_eq!(s.last(), CellRange::rows(4, 4));
        assert!(s.last().is_whole_rows());
        assert_eq!(s.active(), c(4, 3));
        // Dragging over row headers (or Shift+arrows) keeps whole rows.
        s.extend_to(c(7, 9));
        assert_eq!(s.last(), CellRange::rows(4, 7));
        s.extend_by(1, 5);
        assert_eq!(s.last(), CellRange::rows(4, 8));
        s.extend_rows_to(2);
        assert_eq!(s.last(), CellRange::rows(2, 4));

        s.select_cols(2, 10, false);
        assert_eq!(s.last(), CellRange::cols(2, 2));
        assert_eq!(s.active(), c(10, 2));
        s.select_cols(5, 10, true);
        assert_eq!(s.ranges().len(), 2);
        s.extend_cols_to(7);
        assert_eq!(s.last(), CellRange::cols(5, 7));
    }

    #[test]
    fn select_all_keeps_the_active_cell() {
        let mut s = Selection::new(c(8, 3));
        s.select_all();
        assert_eq!(s.last(), CellRange::all());
        assert_eq!(s.active(), c(8, 3));
        assert!(s.last().is_whole_rows() && s.last().is_whole_cols());
    }

    #[test]
    fn arrows_move_and_extend_within_the_sheet() {
        let mut s = Selection::new(c(1, 1));
        s.move_by(-1, -1);
        assert_eq!(s.active(), c(1, 1));
        s.move_by(2, 3);
        assert_eq!(s.active(), c(3, 4));
        s.extend_by(2, 1);
        assert_eq!(s.last(), CellRange::from_corners(c(3, 4), c(5, 5)));
        s.extend_by(-3, 0);
        assert_eq!(s.last(), CellRange::from_corners(c(2, 4), c(3, 5)));
        assert_eq!(s.active(), c(3, 4));
        let mut end = Selection::new(c(MAX_ROWS, MAX_COLS));
        end.move_by(1, 1);
        assert_eq!(end.active(), c(MAX_ROWS, MAX_COLS));
    }

    #[test]
    fn shift_and_ctrl_space() {
        let mut s = Selection::new(c(3, 2));
        s.extend_to(c(5, 4));
        s.to_whole_rows();
        assert_eq!(s.last(), CellRange::rows(3, 5));
        assert_eq!(s.active(), c(3, 2));
        s.extend_by(1, 0);
        assert_eq!(s.last(), CellRange::rows(3, 6));
        let mut s = Selection::new(c(3, 2));
        s.extend_to(c(5, 4));
        s.to_whole_cols();
        assert_eq!(s.last(), CellRange::cols(2, 4));
        s.extend_by(0, 1);
        assert_eq!(s.last(), CellRange::cols(2, 5));
    }

    #[test]
    fn enter_and_tab_move_inside_the_selection() {
        let mut s = Selection::new(c(1, 1));
        s.advance(Advance::Up);
        assert_eq!(s.active(), c(1, 1));
        s.advance(Advance::Down);
        s.advance(Advance::Right);
        assert_eq!(s.ranges(), &[CellRange::cell(c(2, 2))]);

        let block = CellRange::from_corners(c(2, 2), c(3, 3));
        s.select_range(block, c(2, 2));
        let mut seen = Vec::new();
        for _ in 0..5 {
            s.advance(Advance::Down);
            seen.push(s.active());
        }
        assert_eq!(seen, vec![c(3, 2), c(2, 3), c(3, 3), c(2, 2), c(3, 2)]);
        assert_eq!(s.ranges(), &[block], "the selection stays");
        s.advance(Advance::Up);
        s.advance(Advance::Up);
        assert_eq!(s.active(), c(3, 3), "wraps backwards");
        s.advance(Advance::Right);
        assert_eq!(s.active(), c(2, 2));
        s.advance(Advance::Left);
        assert_eq!(s.active(), c(3, 3));

        // Two blocks: on to the next one, and back to the first.
        let mut s = Selection::new(c(1, 1));
        s.extend_to(c(2, 1));
        s.add_cell(c(5, 5));
        s.advance(Advance::Down);
        assert_eq!(s.active(), c(1, 1));
        assert_eq!(s.last(), CellRange::from_corners(c(1, 1), c(2, 1)));
        s.advance(Advance::Down);
        s.advance(Advance::Down);
        assert_eq!(s.active(), c(5, 5));
        assert_eq!(s.ranges().len(), 2);
        s.advance(Advance::Up);
        assert_eq!(s.active(), c(2, 1));
    }

    #[test]
    fn parses_name_box_ranges() {
        assert_eq!(CellRange::parse("b7"), Ok(CellRange::cell(c(7, 2))));
        assert_eq!(
            CellRange::parse(" $C$5:a1 "),
            Ok(CellRange::from_corners(c(1, 1), c(5, 3)))
        );
        assert_eq!(CellRange::parse("D:b"), Ok(CellRange::cols(2, 4)));
        assert_eq!(CellRange::parse("$3:5"), Ok(CellRange::rows(3, 5)));
        for bad in [
            "",
            "A",
            "A1:",
            ":B2",
            "0:3",
            "A:3",
            "XFE:XFE",
            "1:1048577",
            "hello",
        ] {
            assert!(CellRange::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn select_range_clamps_the_active_cell() {
        let mut s = Selection::default();
        let range = CellRange::from_corners(c(2, 2), c(4, 4));
        s.select_range(range, c(9, 1));
        assert_eq!(s.active(), c(4, 2));
        assert_eq!(s.last(), range);
        assert_eq!(range.cell_count(), 9);
    }

    #[test]
    fn merged_areas_move_and_select_whole() {
        // B2:C3 merged.
        let m = vec![CellRange::from_corners(c(2, 2), c(3, 3))];
        let mut s = Selection::new(c(1, 2));
        s.move_by_in(1, 0, &m);
        assert_eq!((s.active(), s.last()), (c(2, 2), m[0]), "lands on the area");
        s.move_by_in(1, 0, &m);
        assert_eq!(s.active(), c(4, 2), "steps out of its far side");
        s.select_cell(c(3, 3));
        s.fit_merges(&m);
        assert_eq!((s.active(), s.last()), (c(2, 2), m[0]), "a click inside");
        s.move_by_in(0, 1, &m);
        assert_eq!(s.active(), c(2, 4));
        s.select_cell(c(1, 1));
        s.extend_by_in(1, 1, &m);
        assert_eq!(s.last(), CellRange::from_corners(c(1, 1), c(3, 3)));
        s.extend_by_in(1, 0, &m);
        assert_eq!(s.last(), CellRange::from_corners(c(1, 1), c(4, 3)));
        // Enter inside a selection skips the hidden cells.
        s.select_range(CellRange::from_corners(c(1, 2), c(4, 2)), c(1, 2));
        s.advance_in(Advance::Down, &m);
        assert_eq!(s.active(), c(2, 2));
        s.advance_in(Advance::Down, &m);
        assert_eq!(s.active(), c(4, 2));
    }
}
