//! Keyboard navigation with Excel's rules: arrows, Ctrl+arrows (to the
//! edge of the data), Page Up/Down, Home, End mode, Ctrl+Home, Ctrl+End,
//! with Shift to extend, and Ctrl+A's current region. Keys go as if hidden
//! rows and columns weren't there.

use crate::selection::{Advance, CellRange, Selection, merge_at};
use crate::{CellRef, MAX_COLS, MAX_ROWS};

/// What navigation needs to know about a sheet's cells.
pub trait SheetData {
    /// Whether the cell holds nothing.
    fn is_blank(&self, row: u32, col: u32) -> bool;

    /// The last row and column holding anything, or `None` when empty.
    /// Cells past it are blank, which bounds every scan.
    fn used_extent(&self) -> Option<(u32, u32)>;

    /// The merged areas.
    fn merges(&self) -> Vec<CellRange> {
        Vec::new()
    }

    /// The first cell from `cell` (itself included) on in `dir` whose row,
    /// or column for left and right, isn't hidden.
    fn shown(&self, cell: CellRef, _dir: Direction) -> Option<CellRef> {
        Some(cell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// The (rows, columns) step.
    pub fn step(self) -> (i64, i64) {
        match self {
            Direction::Up => (-1, 0),
            Direction::Down => (1, 0),
            Direction::Left => (0, -1),
            Direction::Right => (0, 1),
        }
    }

    fn back(self) -> Self {
        match self {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
            Direction::Left => Direction::Right,
            Direction::Right => Direction::Left,
        }
    }
}

/// The next cell in `dir`, or `None` at the sheet's edge.
fn next(cell: CellRef, dir: Direction) -> Option<CellRef> {
    let CellRef { row, col } = cell;
    match dir {
        Direction::Up => (row > 1).then(|| CellRef { row: row - 1, col }),
        Direction::Down => (row < MAX_ROWS).then(|| CellRef { row: row + 1, col }),
        Direction::Left => (col > 1).then(|| CellRef { row, col: col - 1 }),
        Direction::Right => (col < MAX_COLS).then(|| CellRef { row, col: col + 1 }),
    }
}

/// The sheet's last cell in `dir` from `cell`.
fn sheet_edge(cell: CellRef, dir: Direction) -> CellRef {
    match dir {
        Direction::Up => CellRef { row: 1, ..cell },
        Direction::Down => CellRef {
            row: MAX_ROWS,
            ..cell
        },
        Direction::Left => CellRef { col: 1, ..cell },
        Direction::Right => CellRef {
            col: MAX_COLS,
            ..cell
        },
    }
}

/// Whether `cell` is past the used extent (so blank).
fn outside(cell: CellRef, extent: Option<(u32, u32)>) -> bool {
    extent.is_none_or(|(max_row, max_col)| cell.row > max_row || cell.col > max_col)
}

/// Whether every cell from `cell` on in `dir` is blank because the walk
/// never enters the used extent.
fn nothing_ahead(cell: CellRef, dir: Direction, extent: Option<(u32, u32)>) -> bool {
    let Some((max_row, max_col)) = extent else {
        return true;
    };
    match dir {
        Direction::Down | Direction::Right => cell.row > max_row || cell.col > max_col,
        Direction::Up => cell.col > max_col,
        Direction::Left => cell.row > max_row,
    }
}

/// Where Ctrl+arrow goes from `from`: through a run of values to its last
/// one, or across blanks to the next value, or to the sheet's edge.
pub fn data_edge(from: CellRef, dir: Direction, data: &dyn SheetData) -> CellRef {
    let extent = data.used_extent();
    let next = |cell, dir| next(cell, dir).and_then(|c| data.shown(c, dir));
    let Some(first) = next(from, dir) else {
        return from;
    };
    let blank = |c: CellRef| outside(c, extent) || data.is_blank(c.row, c.col);
    if !blank(from) && !blank(first) {
        // Along a run of values: stop at its last one.
        let mut at = first;
        while let Some(n) = next(at, dir) {
            if blank(n) {
                break;
            }
            at = n;
        }
        return at;
    }
    // Across blanks to the next value, or to the edge.
    let mut at = first;
    loop {
        if nothing_ahead(at, dir, extent) {
            return data
                .shown(sheet_edge(from, dir), dir.back())
                .unwrap_or(from);
        }
        // Walking up or left from past the extent: skip to its edge.
        if let Some((max_row, max_col)) = extent {
            let inside = match dir {
                Direction::Up if at.row > max_row => CellRef { row: max_row, ..at },
                Direction::Left if at.col > max_col => CellRef { col: max_col, ..at },
                _ => at,
            };
            match data.shown(inside, dir) {
                Some(shown) => at = shown,
                // All of it is hidden: the last shown cell before it.
                None => return data.shown(inside, dir.back()).unwrap_or(at),
            }
        }
        if !blank(at) {
            return at;
        }
        match next(at, dir) {
            Some(n) => at = n,
            None => return at,
        }
    }
}

/// The cell `count` shown lines from `from` on in `dir`, or the last one.
pub fn page(from: CellRef, dir: Direction, count: u32, data: &dyn SheetData) -> CellRef {
    let mut at = from;
    for _ in 0..count {
        match next(at, dir).and_then(|c| data.shown(c, dir)) {
            Some(c) => at = c,
            None => break,
        }
    }
    at
}

/// An arrow key (`extend`: with Shift): the next shown cell; with none, the
/// selection stays.
pub fn arrow(sel: &mut Selection, dir: Direction, extend: bool, data: &dyn SheetData) {
    let merges = data.merges();
    let (rows, cols) = dir.step();
    if let Some(to) = data.shown(sel.arrow_target(rows, cols, extend, &merges), dir) {
        sel.go_to(to, extend, &merges);
    }
}

/// Enter, Tab and their Shift twins: the next shown cell, inside the
/// selection when more than one is selected.
pub fn advance(sel: &mut Selection, step: Advance, data: &dyn SheetData) {
    let merges = data.merges();
    let last = sel.last();
    if sel.ranges().len() == 1
        && (last.is_single_cell() || merge_at(&merges, sel.active()) == Some(last))
    {
        let dir = match step {
            Advance::Down => Direction::Down,
            Advance::Up => Direction::Up,
            Advance::Right => Direction::Right,
            Advance::Left => Direction::Left,
        };
        arrow(sel, dir, false, data);
        return;
    }
    let start = sel.active();
    // Bounded: everything selected may be hidden.
    for _ in 0..2 * MAX_ROWS {
        sel.advance_in(step, &merges);
        let at = sel.active();
        let shows = |dir| data.shown(at, dir) == Some(at);
        if at == start || (shows(Direction::Down) && shows(Direction::Right)) {
            break;
        }
    }
}

/// The block of values around `cell` bordered by blank rows and columns
/// (Excel's current region, which Ctrl+A selects). A blank cell with no
/// values around it is its own region.
pub fn current_region(cell: CellRef, data: &dyn SheetData) -> CellRange {
    let Some((max_row, max_col)) = data.used_extent() else {
        return CellRange::cell(cell);
    };
    let mut r = CellRange::cell(cell);
    let any_in_row = |row: u32, left: u32, right: u32| {
        row >= 1
            && row <= max_row
            && (left.max(1)..=right.min(max_col)).any(|col| !data.is_blank(row, col))
    };
    let any_in_col = |col: u32, top: u32, bottom: u32| {
        col >= 1
            && col <= max_col
            && (top.max(1)..=bottom.min(max_row)).any(|row| !data.is_blank(row, col))
    };
    // What is known blank beside the block (above, below, left, right), so
    // a block growing by a line at a time reads each cell once.
    let mut blank: [Option<(u32, u32)>; 4] = [None; 4];
    let found = |known: &mut Option<(u32, u32)>, from, to, any: &dyn Fn(u32, u32) -> bool| {
        let hit = match *known {
            Some((a, b)) => (from < a && any(from, a - 1)) || (to > b && any(b + 1, to)),
            None => any(from, to),
        };
        *known = (!hit).then_some((from, to));
        hit
    };
    loop {
        let mut grew = false;
        // The ring around the block, corners included.
        let (left, right) = (r.left.saturating_sub(1), r.right.saturating_add(1));
        while r.top > 1
            && found(&mut blank[0], left, right, &|a, b| {
                any_in_row(r.top - 1, a, b)
            })
        {
            r.top -= 1;
            grew = true;
        }
        while r.bottom < MAX_ROWS
            && found(&mut blank[1], left, right, &|a, b| {
                any_in_row(r.bottom + 1, a, b)
            })
        {
            r.bottom += 1;
            grew = true;
        }
        let (top, bottom) = (r.top.saturating_sub(1), r.bottom.saturating_add(1));
        while r.left > 1
            && found(&mut blank[2], top, bottom, &|a, b| {
                any_in_col(r.left - 1, a, b)
            })
        {
            r.left -= 1;
            grew = true;
        }
        while r.right < MAX_COLS
            && found(&mut blank[3], top, bottom, &|a, b| {
                any_in_col(r.right + 1, a, b)
            })
        {
            r.right += 1;
            grew = true;
        }
        if !grew {
            return r;
        }
    }
}
/// Ctrl+A: the current region first; select all when there is none or it
/// is already selected.
pub fn select_all_or_region(sel: &mut Selection, data: &dyn SheetData) {
    let active = sel.active();
    let region = current_region(active, data);
    let lone_blank = region.is_single_cell() && data.is_blank(active.row, active.col);
    if lone_blank || (sel.ranges().len() == 1 && sel.last() == region) {
        sel.select_all();
    } else {
        sel.select_range(region, active);
    }
}

/// A navigation key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKey {
    Arrow(Direction),
    PageUp,
    PageDown,
    Home,
    End,
}

/// Modifier keys held with a navigation key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NavMods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// What the view tells navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavContext {
    /// Rows a page moves (the rows shown whole).
    pub page_rows: u32,
    /// Columns Alt+Page moves.
    pub page_cols: u32,
    /// The first unfrozen cell: where Home and Ctrl+Home go.
    pub home: CellRef,
}

/// Navigation state kept between keys: Excel's End mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Navigator {
    /// End was pressed: the next arrow goes to the data's edge.
    pub end_mode: bool,
}

impl Navigator {
    /// Applies `key` to `sel`.
    pub fn key(
        &mut self,
        sel: &mut Selection,
        key: NavKey,
        mods: NavMods,
        ctx: &NavContext,
        data: &dyn SheetData,
    ) {
        let end_mode = std::mem::take(&mut self.end_mode);
        let merges = data.merges();
        let go = |sel: &mut Selection, to: CellRef| {
            if mods.shift {
                sel.extend_to(to);
            } else {
                sel.select_cell(to);
            }
            sel.fit_merges(&merges);
        };
        let from = if mods.shift {
            sel.focus()
        } else {
            sel.active()
        };
        match key {
            NavKey::End if !mods.ctrl => {
                self.end_mode = !end_mode;
            }
            NavKey::End => {
                // Ctrl+End: the last used cell.
                let (row, col) = data.used_extent().unwrap_or((1, 1));
                go(sel, CellRef { row, col });
            }
            NavKey::Home if mods.ctrl => go(sel, ctx.home),
            NavKey::Home if end_mode => {
                let (row, col) = data.used_extent().unwrap_or((1, 1));
                go(sel, CellRef { row, col });
            }
            NavKey::Home => go(
                sel,
                CellRef {
                    row: from.row,
                    col: ctx.home.col,
                },
            ),
            NavKey::Arrow(dir) if mods.ctrl || end_mode => go(sel, data_edge(from, dir, data)),
            NavKey::Arrow(dir) => arrow(sel, dir, mods.shift, data),
            NavKey::PageUp | NavKey::PageDown => {
                let (dir, count) = match (key == NavKey::PageDown, mods.alt) {
                    (true, false) => (Direction::Down, ctx.page_rows),
                    (false, false) => (Direction::Up, ctx.page_rows),
                    (true, true) => (Direction::Right, ctx.page_cols),
                    (false, true) => (Direction::Left, ctx.page_cols),
                };
                let to = page(from, dir, count.max(1), data);
                let rows = i64::from(to.row) - i64::from(from.row);
                let cols = i64::from(to.col) - i64::from(from.col);
                if mods.shift {
                    sel.extend_by(rows, cols);
                } else {
                    sel.move_by(rows, cols);
                }
                sel.fit_merges(&merges);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Data(HashSet<(u32, u32)>, Vec<u32>, Vec<u32>);

    impl Data {
        fn new(cells: &[(u32, u32)]) -> Self {
            Self(cells.iter().copied().collect(), Vec::new(), Vec::new())
        }

        fn hiding(mut self, rows: &[u32], cols: &[u32]) -> Self {
            (self.1, self.2) = (rows.to_vec(), cols.to_vec());
            self
        }
    }

    impl SheetData for Data {
        fn is_blank(&self, row: u32, col: u32) -> bool {
            !self.0.contains(&(row, col))
        }
        fn used_extent(&self) -> Option<(u32, u32)> {
            let row = self.0.iter().map(|c| c.0).max()?;
            let col = self.0.iter().map(|c| c.1).max()?;
            Some((row, col))
        }
        fn shown(&self, cell: CellRef, dir: Direction) -> Option<CellRef> {
            let mut at = cell;
            let vertical = matches!(dir, Direction::Up | Direction::Down);
            while if vertical {
                self.1.contains(&at.row)
            } else {
                self.2.contains(&at.col)
            } {
                at = next(at, dir)?;
            }
            Some(at)
        }
    }

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    /// A1:A5 filled, A8:A9 filled, C3 alone.
    fn sample() -> Data {
        Data::new(&[
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 1),
            (5, 1),
            (8, 1),
            (9, 1),
            (3, 3),
        ])
    }

    #[test]
    fn ctrl_down_follows_excel() {
        let d = sample();
        // Inside a run: to its end.
        assert_eq!(data_edge(c(1, 1), Direction::Down, &d), c(5, 1));
        // At a run's end: across the blanks to the next value.
        assert_eq!(data_edge(c(5, 1), Direction::Down, &d), c(8, 1));
        assert_eq!(data_edge(c(8, 1), Direction::Down, &d), c(9, 1));
        // After the last value: the sheet's last row.
        assert_eq!(data_edge(c(9, 1), Direction::Down, &d), c(MAX_ROWS, 1));
        // From a blank: to the next value.
        assert_eq!(data_edge(c(6, 1), Direction::Down, &d), c(8, 1));
        // A blank column: straight to the edge.
        assert_eq!(data_edge(c(1, 2), Direction::Down, &d), c(MAX_ROWS, 2));
        // At the edge: stays.
        assert_eq!(
            data_edge(c(MAX_ROWS, 1), Direction::Down, &d),
            c(MAX_ROWS, 1)
        );
    }

    #[test]
    fn ctrl_up_left_right() {
        let d = sample();
        assert_eq!(data_edge(c(9, 1), Direction::Up, &d), c(8, 1));
        assert_eq!(data_edge(c(7, 1), Direction::Up, &d), c(5, 1));
        assert_eq!(data_edge(c(3, 1), Direction::Up, &d), c(1, 1));
        assert_eq!(data_edge(c(3, 1), Direction::Right, &d), c(3, 3));
        assert_eq!(data_edge(c(3, 3), Direction::Right, &d), c(3, MAX_COLS));
        assert_eq!(data_edge(c(3, 3), Direction::Left, &d), c(3, 1));
        assert_eq!(data_edge(c(3, 2), Direction::Left, &d), c(3, 1));
        assert_eq!(data_edge(c(20, 20), Direction::Up, &d), c(1, 20));
    }

    /// Excel's answers (`Range.End`), A1:A10 and A14:A18 filled.
    #[test]
    fn ctrl_arrows_go_as_if_hidden_lines_were_gone() {
        let down_up = |hidden: &[u32]| {
            let cells: Vec<_> = (1..=10).chain(14..=18).map(|r| (r, 1)).collect();
            let d = Data::new(&cells).hiding(hidden, &[]);
            let down = [1, 5, 12].map(|r| data_edge(c(r, 1), Direction::Down, &d).row);
            let up = [18, 12, 30].map(|r| data_edge(c(r, 1), Direction::Up, &d).row);
            (down, up)
        };
        assert_eq!(down_up(&[]), ([10, 10, 14], [14, 10, 18]));
        assert_eq!(down_up(&[7, 8, 9, 10]), ([6, 6, 14], [14, 6, 18]));
        assert_eq!(down_up(&[7, 8, 9, 10, 14, 15]), ([6, 6, 16], [16, 6, 18]));
        assert_eq!(
            down_up(&[7, 8, 9, 10, 14, 15, 16, 17, 18]),
            ([6, 6, MAX_ROWS], [6, 6, 6])
        );
        assert_eq!(down_up(&[11, 12, 13]), ([18, 18, 14], [1, 10, 18]));
        let d = Data::new(&[(1, 1), (1, 3), (1, 4), (1, 5), (1, 8)]).hiding(&[MAX_ROWS], &[4, 5]);
        assert_eq!(data_edge(c(1, 3), Direction::Right, &d), c(1, 8));
        assert_eq!(data_edge(c(1, 8), Direction::Left, &d), c(1, 3));
        assert_eq!(data_edge(c(1, 1), Direction::Down, &d), c(MAX_ROWS - 1, 1));
    }

    #[test]
    fn enter_and_page_keys_step_over_hidden_lines() {
        let d = sample().hiding(&[3, 4, 6], &[2]);
        let mut sel = Selection::new(c(2, 1));
        advance(&mut sel, Advance::Down, &d);
        assert_eq!(sel.active(), c(5, 1));
        advance(&mut sel, Advance::Up, &d);
        assert_eq!(sel.active(), c(2, 1));
        advance(&mut sel, Advance::Right, &d);
        assert_eq!(sel.active(), c(2, 3));
        assert_eq!(page(c(2, 1), Direction::Down, 3, &d), c(8, 1));
        assert_eq!(page(c(8, 1), Direction::Up, 99, &d), c(1, 1));
        // Inside a selection.
        sel.select_range(CellRange::from_corners(c(2, 1), c(7, 3)), c(2, 1));
        let mut seen = vec![sel.active()];
        for _ in 0..5 {
            advance(&mut sel, Advance::Down, &d);
            seen.push(sel.active());
        }
        assert_eq!(seen, [c(2, 1), c(5, 1), c(7, 1), c(2, 3), c(5, 3), c(7, 3)]);
        // Nothing left below: the arrow stays.
        let d = sample().hiding(&[MAX_ROWS], &[]);
        let mut sel = Selection::new(c(MAX_ROWS - 1, 1));
        arrow(&mut sel, Direction::Down, false, &d);
        assert_eq!(sel.active(), c(MAX_ROWS - 1, 1));
    }

    #[test]
    fn empty_sheet_goes_to_edges() {
        let d = Data::new(&[]);
        assert_eq!(data_edge(c(5, 5), Direction::Down, &d), c(MAX_ROWS, 5));
        assert_eq!(data_edge(c(5, 5), Direction::Up, &d), c(1, 5));
        assert_eq!(data_edge(c(5, 5), Direction::Right, &d), c(5, MAX_COLS));
        assert_eq!(data_edge(c(5, 5), Direction::Left, &d), c(5, 1));
    }

    #[test]
    fn current_region_grows_through_neighbours() {
        // B2:C3 block with a diagonal neighbour D4.
        let d = Data::new(&[(2, 2), (2, 3), (3, 2), (3, 3), (4, 4), (10, 10)]);
        assert_eq!(
            current_region(c(2, 2), &d),
            CellRange::from_corners(c(2, 2), c(4, 4))
        );
        assert_eq!(current_region(c(10, 10), &d), CellRange::cell(c(10, 10)));
        // A blank next to data joins it.
        assert_eq!(
            current_region(c(1, 1), &d),
            CellRange::from_corners(c(1, 1), c(4, 4))
        );
        assert_eq!(current_region(c(7, 7), &d), CellRange::cell(c(7, 7)));
    }

    #[test]
    fn ctrl_a_selects_region_then_all() {
        let d = Data::new(&[(2, 2), (2, 3), (3, 2)]);
        let mut sel = Selection::new(c(2, 2));
        select_all_or_region(&mut sel, &d);
        assert_eq!(sel.last(), CellRange::from_corners(c(2, 2), c(3, 3)));
        select_all_or_region(&mut sel, &d);
        assert_eq!(sel.last(), CellRange::all());
        let mut blank = Selection::new(c(20, 20));
        select_all_or_region(&mut blank, &d);
        assert_eq!(blank.last(), CellRange::all());
        assert_eq!(blank.active(), c(20, 20));
    }

    fn ctx() -> NavContext {
        NavContext {
            page_rows: 30,
            page_cols: 10,
            home: c(1, 1),
        }
    }

    fn press(nav: &mut Navigator, sel: &mut Selection, key: NavKey, mods: NavMods, d: &Data) {
        nav.key(sel, key, mods, &ctx(), d);
    }

    const NONE: NavMods = NavMods {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const CTRL: NavMods = NavMods {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const SHIFT: NavMods = NavMods {
        ctrl: false,
        shift: true,
        alt: false,
    };
    const CTRL_SHIFT: NavMods = NavMods {
        ctrl: true,
        shift: true,
        alt: false,
    };

    #[test]
    fn keys() {
        let d = sample();
        let mut nav = Navigator::default();
        let mut sel = Selection::new(c(1, 1));
        press(&mut nav, &mut sel, NavKey::Arrow(Direction::Down), NONE, &d);
        assert_eq!(sel.active(), c(2, 1));
        press(&mut nav, &mut sel, NavKey::Arrow(Direction::Down), CTRL, &d);
        assert_eq!(sel.active(), c(5, 1));
        press(&mut nav, &mut sel, NavKey::PageDown, NONE, &d);
        assert_eq!(sel.active(), c(35, 1));
        press(&mut nav, &mut sel, NavKey::PageUp, SHIFT, &d);
        assert_eq!(sel.last(), CellRange::from_corners(c(5, 1), c(35, 1)));
        assert_eq!(sel.active(), c(35, 1));
        press(
            &mut nav,
            &mut sel,
            NavKey::PageDown,
            NavMods { alt: true, ..NONE },
            &d,
        );
        assert_eq!(sel.active(), c(35, 11));
        press(&mut nav, &mut sel, NavKey::Home, NONE, &d);
        assert_eq!(sel.active(), c(35, 1));
        press(&mut nav, &mut sel, NavKey::End, CTRL, &d);
        assert_eq!(sel.active(), c(9, 3));
        press(&mut nav, &mut sel, NavKey::Home, CTRL, &d);
        assert_eq!(sel.active(), c(1, 1));
        press(
            &mut nav,
            &mut sel,
            NavKey::Arrow(Direction::Down),
            CTRL_SHIFT,
            &d,
        );
        assert_eq!(sel.last(), CellRange::from_corners(c(1, 1), c(5, 1)));
        // Ctrl+Shift+Down again extends from the focus.
        press(
            &mut nav,
            &mut sel,
            NavKey::Arrow(Direction::Down),
            CTRL_SHIFT,
            &d,
        );
        assert_eq!(sel.last(), CellRange::from_corners(c(1, 1), c(8, 1)));
    }

    #[test]
    fn end_mode() {
        let d = sample();
        let mut nav = Navigator::default();
        let mut sel = Selection::new(c(1, 1));
        press(&mut nav, &mut sel, NavKey::End, NONE, &d);
        assert!(nav.end_mode);
        press(&mut nav, &mut sel, NavKey::Arrow(Direction::Down), NONE, &d);
        assert_eq!(sel.active(), c(5, 1));
        assert!(!nav.end_mode);
        // End twice cancels it.
        press(&mut nav, &mut sel, NavKey::End, NONE, &d);
        press(&mut nav, &mut sel, NavKey::End, NONE, &d);
        press(&mut nav, &mut sel, NavKey::Arrow(Direction::Down), NONE, &d);
        assert_eq!(sel.active(), c(6, 1));
        // End, Home: the last used cell.
        press(&mut nav, &mut sel, NavKey::End, NONE, &d);
        press(&mut nav, &mut sel, NavKey::Home, NONE, &d);
        assert_eq!(sel.active(), c(9, 3));
    }

    #[test]
    fn home_goes_to_the_first_unfrozen_column() {
        let d = sample();
        let mut nav = Navigator::default();
        let mut sel = Selection::new(c(10, 10));
        let frozen = NavContext {
            home: c(3, 2),
            ..ctx()
        };
        nav.key(&mut sel, NavKey::Home, NONE, &frozen, &d);
        assert_eq!(sel.active(), c(10, 2));
        nav.key(&mut sel, NavKey::Home, CTRL, &frozen, &d);
        assert_eq!(sel.active(), c(3, 2));
    }
}
