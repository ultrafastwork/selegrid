//! Which rows and columns a grid view shows, where, and what is under a point.
//!
//! The view has a header band on top (column letters) and on the left (row
//! numbers). Frozen rows and columns stay put below and right of the
//! headers; the rest scrolls by `scroll_x` / `scroll_y` points.

use crate::axis::Axis;

/// How far from a header boundary (in points) the pointer grabs it to
/// resize.
pub const RESIZE_GRIP: f64 = 3.0;

/// The rows and columns of a sheet and its frozen panes.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetLayout {
    pub rows: Axis,
    pub cols: Axis,
    /// Rows `1..=frozen_rows` stay on screen while scrolling.
    pub frozen_rows: u32,
    /// Columns `1..=frozen_cols` stay on screen while scrolling.
    pub frozen_cols: u32,
    /// Pixels of the widest digit of the workbook's default font, which
    /// column widths are counted in ([`crate::units`]).
    pub digit: f64,
    /// How many times as wide as they are the columns show: 2 while the
    /// sheet shows its formulas, as in Excel.
    pub stretch: f64,
}

/// A grid view on screen and how far it scrolled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// The whole view, headers included, in points.
    pub width: f64,
    pub height: f64,
    /// Width of the row-number band on the left.
    pub header_width: f64,
    /// Height of the column-letter band on top (0: the sheet shows no
    /// headings, the row numbers neither).
    pub header_height: f64,
    /// How far the unfrozen columns scrolled, in points (0: the first
    /// unfrozen column touches the frozen ones).
    pub scroll_x: f64,
    /// How far the unfrozen rows scrolled, in points.
    pub scroll_y: f64,
    /// A point of the screen, in points of the sheet: 0.5 at 200% zoom.
    /// What the pointer grabs stays as large on screen at every zoom.
    pub unit: f64,
    /// How thick the thinnest line is, in points of the sheet: a whole
    /// number of the screen's pixels.
    pub hair: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            header_width: 0.0,
            header_height: 0.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            unit: 1.0,
            hair: 1.0,
        }
    }
}

/// A row or column on screen: `pos` is where it starts in the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub index: u32,
    pub pos: f64,
    pub size: f64,
}

impl Line {
    /// Where it ends in the view.
    pub fn end(&self) -> f64 {
        self.pos + self.size
    }
}

/// The rows (or columns) a view shows along one axis.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    /// The frozen lines, in order.
    pub frozen: Vec<Line>,
    /// The scrolled lines on screen, in order; the first and last may be cut.
    pub scrolled: Vec<Line>,
    /// Where cells start (the header's end).
    pub body_start: f64,
    /// Where the scrolled lines start (the frozen lines' end).
    pub scroll_start: f64,
    /// The view's length along this axis.
    pub end: f64,
}

impl Span {
    /// Every line on screen, frozen first.
    pub fn lines(&self) -> impl Iterator<Item = &Line> {
        self.frozen.iter().chain(&self.scrolled)
    }

    /// The scrolled lines shown whole.
    pub fn whole_scrolled(&self) -> impl Iterator<Item = &Line> {
        self.scrolled
            .iter()
            .filter(|l| l.pos >= self.scroll_start - 0.5 && l.end() <= self.end + 0.5)
    }
}

/// What is at a point of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The top-left corner: select all.
    Corner,
    /// A column letter.
    ColumnHeader { col: u32 },
    /// A row number.
    RowHeader { row: u32 },
    /// Near the right edge of a column's header: drag to resize `col`.
    ColumnEdge { col: u32 },
    /// Near the bottom edge of a row's header: drag to resize `row`.
    RowEdge { row: u32 },
    /// A cell.
    Cell { row: u32, col: u32 },
    /// Past the last row or column, or outside the view.
    Nothing,
}

/// One axis of a layout and a view, so rows and columns share the math.
struct AxisView<'a> {
    axis: &'a Axis,
    frozen: u32,
    header: f64,
    len: f64,
    scroll: f64,
    grip: f64,
}

impl AxisView<'_> {
    /// Where the scrolled lines start in the view.
    fn scroll_start(&self) -> f64 {
        (self.header + self.axis.start(self.frozen + 1)).min(self.len.max(self.header))
    }

    /// Where the first unfrozen line starts on the axis.
    fn scroll_origin(&self) -> f64 {
        self.axis.start(self.frozen + 1)
    }

    fn span(&self) -> Span {
        let scroll_start = self.scroll_start();
        let mut frozen = Vec::new();
        for index in 1..=self.frozen.min(self.axis.count()) {
            let pos = self.header + self.axis.start(index);
            if pos >= self.len {
                break;
            }
            let size = self.axis.size(index);
            if size > 0.0 {
                frozen.push(Line { index, pos, size });
            }
        }
        let mut scrolled = Vec::new();
        if self.frozen < self.axis.count() && scroll_start < self.len {
            let origin = self.scroll_origin() + self.scroll;
            if let Some(first) = self.axis.index_at(origin) {
                let mut next = self.axis.next_shown(first.max(self.frozen + 1));
                while let Some(index) = next {
                    let pos = scroll_start + self.axis.start(index) - origin;
                    if pos >= self.len {
                        break;
                    }
                    let size = self.axis.size(index);
                    scrolled.push(Line { index, pos, size });
                    next = self.axis.next_shown(index + 1);
                }
            }
        }
        Span {
            frozen,
            scrolled,
            body_start: self.header,
            scroll_start,
            end: self.len,
        }
    }

    /// The line at view position `pos` (past the header), or `None` past
    /// the last line.
    fn line_at(&self, pos: f64) -> Option<u32> {
        let scroll_start = self.scroll_start();
        let offset = if pos < scroll_start {
            pos - self.header
        } else {
            self.scroll_origin() + self.scroll + (pos - scroll_start)
        };
        if offset >= self.axis.total() {
            return None;
        }
        let index = self.axis.index_at(offset)?;
        // In the frozen band only frozen lines show.
        if pos < scroll_start {
            Some(index.min(self.frozen.max(1)))
        } else {
            Some(index.max(self.frozen + 1).min(self.axis.count()))
        }
    }

    /// Where line `index` starts in the view (it may be off screen or under
    /// the frozen lines).
    fn pos_of(&self, index: u32) -> f64 {
        if index <= self.frozen {
            self.header + self.axis.start(index)
        } else {
            self.scroll_start() + self.axis.start(index) - self.scroll_origin() - self.scroll
        }
    }

    /// The line whose end is within the grip of `pos`, if any.
    fn edge_near(&self, pos: f64) -> Option<u32> {
        let span = self.span();
        span.lines()
            .filter(|l| (l.end() - pos).abs() <= self.grip)
            .min_by(|a, b| (a.end() - pos).abs().total_cmp(&(b.end() - pos).abs()))
            .map(|l| l.index)
    }

    fn max_scroll(&self) -> f64 {
        let scrolled_total = self.axis.total() - self.scroll_origin();
        let room = self.len - self.scroll_start();
        (scrolled_total - room).max(0.0)
    }

    /// The scroll that shows line `index` whole (or its start, when it is
    /// larger than the room), moving as little as possible.
    fn reveal(&self, index: u32) -> f64 {
        if index <= self.frozen || index == 0 || index > self.axis.count() {
            return self.scroll;
        }
        let room = self.len - self.scroll_start();
        let start = self.axis.start(index) - self.scroll_origin();
        let end = start + self.axis.size(index);
        if start < self.scroll {
            start
        } else if end > self.scroll + room {
            (end - room).min(start).max(0.0)
        } else {
            self.scroll
        }
    }
}

impl SheetLayout {
    /// A sheet of `rows` × `cols` default-sized lines, nothing frozen.
    pub fn new(rows: u32, cols: u32, row_height: f64, col_width: f64) -> Self {
        Self {
            rows: Axis::new(rows, row_height),
            cols: Axis::new(cols, col_width),
            frozen_rows: 0,
            frozen_cols: 0,
            digit: crate::units::MAX_DIGIT_WIDTH,
            stretch: 1.0,
        }
    }

    /// The width, in characters, of a column that shows `points` wide.
    pub fn chars_of(&self, points: f64) -> f64 {
        crate::units::column_points_to_chars(points / self.stretch, self.digit)
    }

    /// How wide a column of `chars` characters shows.
    pub fn points_of(&self, chars: f64) -> f64 {
        crate::units::column_chars_to_points(chars, self.digit) * self.stretch
    }

    fn row_view(&self, vp: &Viewport) -> AxisView<'_> {
        AxisView {
            axis: &self.rows,
            frozen: self.frozen_rows,
            header: vp.header_height,
            len: vp.height,
            scroll: vp.scroll_y,
            grip: RESIZE_GRIP * vp.unit,
        }
    }

    fn col_view(&self, vp: &Viewport) -> AxisView<'_> {
        AxisView {
            axis: &self.cols,
            frozen: self.frozen_cols,
            header: vp.header_width,
            len: vp.width,
            scroll: vp.scroll_x,
            grip: RESIZE_GRIP * vp.unit,
        }
    }

    /// The rows on screen.
    pub fn visible_rows(&self, vp: &Viewport) -> Span {
        self.row_view(vp).span()
    }

    /// The columns on screen.
    pub fn visible_cols(&self, vp: &Viewport) -> Span {
        self.col_view(vp).span()
    }

    /// Where row `row` starts in the view (may be off screen).
    pub fn row_pos(&self, vp: &Viewport, row: u32) -> f64 {
        self.row_view(vp).pos_of(row)
    }

    /// Where column `col` starts in the view (may be off screen).
    pub fn col_pos(&self, vp: &Viewport, col: u32) -> f64 {
        self.col_view(vp).pos_of(col)
    }

    /// The farthest `scroll_x` and `scroll_y` go: the last column and row
    /// touch the view's right and bottom edges.
    pub fn max_scroll(&self, vp: &Viewport) -> (f64, f64) {
        (
            self.col_view(vp).max_scroll(),
            self.row_view(vp).max_scroll(),
        )
    }

    /// `vp` with its scroll kept within `0..=max_scroll`.
    pub fn clamp_scroll(&self, vp: Viewport) -> Viewport {
        let (max_x, max_y) = self.max_scroll(&vp);
        Viewport {
            scroll_x: clamp0(vp.scroll_x, max_x),
            scroll_y: clamp0(vp.scroll_y, max_y),
            ..vp
        }
    }

    /// `vp` scrolled as little as possible to show cell (`row`, `col`).
    pub fn reveal(&self, vp: Viewport, row: u32, col: u32) -> Viewport {
        let scroll_x = self.col_view(&vp).reveal(col);
        let scroll_y = self.row_view(&vp).reveal(row);
        self.clamp_scroll(Viewport {
            scroll_x,
            scroll_y,
            ..vp
        })
    }

    /// `vp` scrolled so row `row` is the first unfrozen row shown (clamped).
    pub fn scroll_to_row(&self, vp: Viewport, row: u32) -> Viewport {
        let scroll_y = self.rows.start(row) - self.rows.start(self.frozen_rows + 1);
        self.clamp_scroll(Viewport { scroll_y, ..vp })
    }

    /// `vp` scrolled so column `col` is the first unfrozen column shown.
    pub fn scroll_to_col(&self, vp: Viewport, col: u32) -> Viewport {
        let scroll_x = self.cols.start(col) - self.cols.start(self.frozen_cols + 1);
        self.clamp_scroll(Viewport { scroll_x, ..vp })
    }

    /// The first unfrozen row and column on screen (the top-left scrolled
    /// cell), or the first unfrozen ones when none shows.
    pub fn top_left(&self, vp: &Viewport) -> (u32, u32) {
        let first = |span: Span, frozen: u32, count: u32| {
            span.scrolled
                .iter()
                .find(|l| l.pos >= span.scroll_start - 0.5)
                .or(span.scrolled.first())
                .map_or((frozen + 1).min(count), |l| l.index)
        };
        (
            first(self.visible_rows(vp), self.frozen_rows, self.rows.count()),
            first(self.visible_cols(vp), self.frozen_cols, self.cols.count()),
        )
    }

    /// What is at (`x`, `y`) in the view.
    pub fn hit(&self, vp: &Viewport, x: f64, y: f64) -> Hit {
        if x < 0.0 || y < 0.0 || x >= vp.width || y >= vp.height {
            return Hit::Nothing;
        }
        let (rows, cols) = (self.row_view(vp), self.col_view(vp));
        let in_col_header = y < vp.header_height;
        let in_row_header = x < vp.header_width;
        match (in_row_header, in_col_header) {
            (true, true) => Hit::Corner,
            (false, true) => match cols.edge_near(x) {
                Some(col) => Hit::ColumnEdge { col },
                None => cols
                    .line_at(x)
                    .map_or(Hit::Nothing, |col| Hit::ColumnHeader { col }),
            },
            (true, false) => match rows.edge_near(y) {
                Some(row) => Hit::RowEdge { row },
                None => rows
                    .line_at(y)
                    .map_or(Hit::Nothing, |row| Hit::RowHeader { row }),
            },
            (false, false) => match (rows.line_at(y), cols.line_at(x)) {
                (Some(row), Some(col)) => Hit::Cell { row, col },
                _ => Hit::Nothing,
            },
        }
    }

    /// The point of the sheet at (`x`, `y`) of the view, past the cells on
    /// screen too (a drag may leave them).
    pub fn sheet_point(&self, vp: &Viewport, x: f64, y: f64) -> (f64, f64) {
        let at = |view: AxisView<'_>, pos: f64| {
            let scroll_start = view.scroll_start();
            if view.frozen > 0 && pos < scroll_start {
                pos - view.header
            } else {
                view.scroll_origin() + view.scroll + pos - scroll_start
            }
        };
        (at(self.col_view(vp), x), at(self.row_view(vp), y))
    }

    /// The parts of the sheet the panes show, as [`Self::sheet_point`]s:
    /// (from, to) along the columns, and along the rows.
    pub fn shown_parts(&self, vp: &Viewport) -> [Vec<(f64, f64)>; 2] {
        let parts = |view: AxisView<'_>| {
            let start = view.scroll_start();
            let origin = view.scroll_origin() + view.scroll;
            let mut parts = vec![(origin, origin + (view.len - start).max(0.0))];
            if view.frozen > 0 {
                parts.push((0.0, start - view.header));
            }
            parts
        };
        [parts(self.col_view(vp)), parts(self.row_view(vp))]
    }

    /// The cell nearest to (`x`, `y`), for drags that leave the cells:
    /// positions above or left of the cells give the first row or column
    /// shown, below or right the last.
    pub fn cell_near(&self, vp: &Viewport, x: f64, y: f64) -> (u32, u32) {
        fn near(view: &AxisView<'_>, pos: f64) -> u32 {
            let span = view.span();
            let mut lines = span.lines();
            let first = lines.next().map_or(1, |l| l.index);
            let last = span.lines().last().map_or(first, |l| l.index);
            if pos < view.header {
                return first;
            }
            view.line_at(pos.min(view.len - 0.01)).unwrap_or(last)
        }
        (near(&self.row_view(vp), y), near(&self.col_view(vp), x))
    }
}

fn clamp0(value: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, max.max(0.0))
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: u32 = 1_048_576;
    const COLS: u32 = 16_384;

    fn sheet() -> SheetLayout {
        SheetLayout::new(ROWS, COLS, 20.0, 64.0)
    }

    fn view() -> Viewport {
        Viewport {
            width: 40.0 + 64.0 * 10.0,
            height: 20.0 + 20.0 * 10.0,
            header_width: 40.0,
            header_height: 20.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            ..Viewport::default()
        }
    }

    fn indexes(lines: &[Line]) -> Vec<u32> {
        lines.iter().map(|l| l.index).collect()
    }

    #[test]
    fn shows_the_top_left_cells() {
        let s = sheet();
        let rows = s.visible_rows(&view());
        assert_eq!(indexes(&rows.scrolled), (1..=10).collect::<Vec<_>>());
        assert_eq!(rows.scrolled[0].pos, 20.0);
        assert!(rows.frozen.is_empty());
        let cols = s.visible_cols(&view());
        assert_eq!(indexes(&cols.scrolled), (1..=10).collect::<Vec<_>>());
        assert_eq!(cols.scrolled[0].pos, 40.0);
    }

    #[test]
    fn scrolling_cuts_the_first_line() {
        let s = sheet();
        let vp = Viewport {
            scroll_y: 30.0,
            ..view()
        };
        let rows = s.visible_rows(&vp);
        assert_eq!(rows.scrolled[0].index, 2);
        assert_eq!(rows.scrolled[0].pos, 10.0);
        assert_eq!(rows.scrolled.last().map(|l| l.index), Some(12));
        assert_eq!(rows.whole_scrolled().count(), 9);
        assert_eq!(s.top_left(&vp), (3, 1));
    }

    #[test]
    fn frozen_panes_stay() {
        let mut s = sheet();
        s.frozen_rows = 2;
        s.frozen_cols = 1;
        let vp = Viewport {
            scroll_y: 200.0,
            scroll_x: 64.0,
            ..view()
        };
        let rows = s.visible_rows(&vp);
        assert_eq!(indexes(&rows.frozen), vec![1, 2]);
        assert_eq!(rows.scroll_start, 60.0);
        assert_eq!(rows.scrolled[0].index, 13);
        assert_eq!(rows.scrolled[0].pos, 60.0);
        let cols = s.visible_cols(&vp);
        assert_eq!(indexes(&cols.frozen), vec![1]);
        assert_eq!(cols.scrolled[0].index, 3);
        assert_eq!(s.hit(&vp, 50.0, 30.0), Hit::Cell { row: 1, col: 1 });
        assert_eq!(s.hit(&vp, 110.0, 65.0), Hit::Cell { row: 13, col: 3 });
        assert_eq!(s.row_pos(&vp, 2), 40.0);
        assert_eq!(s.row_pos(&vp, 14), 80.0);
        // Points of the sheet, over the frozen part and past it.
        assert_eq!(s.sheet_point(&vp, 50.0, 30.0), (10.0, 10.0));
        assert_eq!(s.sheet_point(&vp, 110.0, 65.0), (134.0, 245.0));
        let [cols, rows] = s.shown_parts(&vp);
        assert_eq!(cols, vec![(128.0, 704.0), (0.0, 64.0)]);
        assert_eq!(rows, vec![(240.0, 400.0), (0.0, 40.0)]);
        // Left of the headers of a sheet with nothing frozen.
        assert_eq!(sheet().sheet_point(&view(), 30.0, 25.0), (-10.0, 5.0));
    }

    #[test]
    fn hits() {
        let s = sheet();
        let vp = view();
        assert_eq!(s.hit(&vp, 5.0, 5.0), Hit::Corner);
        assert_eq!(s.hit(&vp, 70.0, 10.0), Hit::ColumnHeader { col: 1 });
        assert_eq!(s.hit(&vp, 103.0, 10.0), Hit::ColumnEdge { col: 1 });
        assert_eq!(s.hit(&vp, 108.0, 10.0), Hit::ColumnHeader { col: 2 });
        assert_eq!(s.hit(&vp, 10.0, 30.0), Hit::RowHeader { row: 1 });
        assert_eq!(s.hit(&vp, 10.0, 41.0), Hit::RowEdge { row: 1 });
        assert_eq!(s.hit(&vp, 105.0, 45.0), Hit::Cell { row: 2, col: 2 });
        assert_eq!(s.hit(&vp, -1.0, 45.0), Hit::Nothing);
        assert_eq!(s.hit(&vp, 2000.0, 45.0), Hit::Nothing);
    }

    #[test]
    fn nothing_past_the_last_line() {
        let s = SheetLayout::new(3, 2, 20.0, 64.0);
        let vp = view();
        assert_eq!(s.hit(&vp, 50.0, 70.0), Hit::Cell { row: 3, col: 1 });
        assert_eq!(s.hit(&vp, 50.0, 85.0), Hit::Nothing);
        assert_eq!(s.hit(&vp, 200.0, 30.0), Hit::Nothing);
        assert_eq!(s.cell_near(&vp, 500.0, 500.0), (3, 2));
        assert_eq!(s.cell_near(&vp, -10.0, -10.0), (1, 1));
        assert_eq!(s.max_scroll(&vp), (0.0, 0.0));
    }

    #[test]
    fn scroll_limits_reach_the_last_cell() {
        let s = sheet();
        let vp = view();
        let (max_x, max_y) = s.max_scroll(&vp);
        assert_eq!(max_y, 20.0 * f64::from(ROWS) - 200.0);
        assert_eq!(max_x, 64.0 * f64::from(COLS) - 640.0);
        let end = s.clamp_scroll(Viewport {
            scroll_x: 1e12,
            scroll_y: 1e12,
            ..vp
        });
        let rows = s.visible_rows(&end);
        assert_eq!(rows.scrolled.last().map(|l| l.index), Some(ROWS));
        assert_eq!(rows.scrolled.last().map(|l| l.end()), Some(vp.height));
        let cols = s.visible_cols(&end);
        assert_eq!(cols.scrolled.last().map(|l| l.index), Some(COLS));
        let back = s.clamp_scroll(Viewport {
            scroll_x: -5.0,
            scroll_y: f64::NAN,
            ..vp
        });
        assert_eq!((back.scroll_x, back.scroll_y), (0.0, 0.0));
    }

    #[test]
    fn reveal_moves_as_little_as_possible() {
        let s = sheet();
        let vp = view();
        // Already visible: no move.
        assert_eq!(s.reveal(vp, 5, 5), vp);
        // Below: the row ends at the bottom edge.
        let down = s.reveal(vp, 15, 1);
        assert_eq!(down.scroll_y, 15.0 * 20.0 - 200.0);
        assert_eq!(
            s.visible_rows(&down).scrolled.last().map(|l| l.index),
            Some(15)
        );
        // Above again: the row starts at the top.
        let up = s.reveal(down, 3, 1);
        assert_eq!(up.scroll_y, 40.0);
        // Right.
        let right = s.reveal(vp, 1, 12);
        assert_eq!(right.scroll_x, 12.0 * 64.0 - 640.0);
        // The last cell of the sheet.
        let last = s.reveal(vp, ROWS, COLS);
        assert_eq!(
            last,
            s.clamp_scroll(Viewport {
                scroll_x: 1e12,
                scroll_y: 1e12,
                ..vp
            })
        );
    }

    #[test]
    fn scroll_to_row_puts_it_on_top() {
        let s = sheet();
        let vp = s.scroll_to_row(view(), 500_001);
        assert_eq!(s.top_left(&vp), (500_001, 1));
        let vp = s.scroll_to_col(vp, 100);
        assert_eq!(s.top_left(&vp), (500_001, 100));
    }

    #[test]
    fn hidden_and_resized_lines() {
        let mut s = sheet();
        s.rows.set_size(2, 0.0);
        s.cols.set_size(1, 100.0);
        let vp = view();
        let rows = s.visible_rows(&vp);
        assert_eq!(&indexes(&rows.scrolled)[..3], &[1, 3, 4]);
        assert_eq!(s.hit(&vp, 139.0, 45.0), Hit::Cell { row: 3, col: 1 });
        assert_eq!(s.hit(&vp, 139.0, 5.0), Hit::ColumnEdge { col: 1 });
    }

    #[test]
    fn a_window_smaller_than_the_headers_shows_nothing() {
        let s = sheet();
        let vp = Viewport {
            width: 30.0,
            height: 10.0,
            ..view()
        };
        assert!(s.visible_rows(&vp).scrolled.is_empty());
        assert!(s.visible_cols(&vp).scrolled.is_empty());
    }
}
