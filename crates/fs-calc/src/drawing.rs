//! What lies over a sheet's cells: pictures, and the charts and shapes the
//! file has (kept, not shown yet), by sheet id in the engine, next to its
//! filters and rules. They go to the worker and back with it, and undo puts
//! back the list as it was.
//!
//! Lengths are EMU, the file's unit: 9,525 to a pixel (at 96 dpi), 12,700
//! to a point. How each kind of anchor follows inserted, deleted, hidden,
//! sorted, copied and cut cells was asked of the installed Excel.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ironcalc::base::types::{Row, Worksheet};

use crate::chart::Chart;
use crate::structure::{Axis, LineShift};
use crate::{CalcError, CellArea, IronCalcEngine, MAX_COLS, MAX_ROWS, to_u32};

/// EMU in a pixel at 96 dpi, and in a point.
pub const EMU_PER_PX: i64 = 9_525;
pub const EMU_PER_PT: i64 = 12_700;

/// Excel's default row height, in points, and column width, in characters.
pub const DEFAULT_SIZES: (f64, f64) = (crate::DEFAULT_ROW_PT, 9.140625);

/// A place in a cell: how far from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellPoint {
    pub row: u32,
    pub col: u32,
    pub dx: i64,
    pub dy: i64,
}

impl CellPoint {
    fn line(&self, axis: Axis) -> (u32, i64) {
        match axis {
            Axis::Rows => (self.row, self.dy),
            Axis::Cols => (self.col, self.dx),
        }
    }

    fn set_line(&mut self, axis: Axis, (line, offset): (u32, i64)) {
        match axis {
            Axis::Rows => (self.row, self.dy) = (line, offset),
            Axis::Cols => (self.col, self.dx) = (line, offset),
        }
    }
}

/// Excel's three choices under Format Picture › Properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    MoveAndSize,
    Move,
    Free,
}

/// A rectangle on the sheet, from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Frame {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

impl Frame {
    /// The same, with width and height swapped around its middle: what a
    /// picture turned sideways is anchored by.
    pub fn swapped(self) -> Frame {
        let by = (self.w - self.h) / 2;
        Frame {
            x: self.x + by,
            y: self.y - by,
            w: self.h,
            h: self.w,
        }
    }
}

/// Where an object lies, by what it does when cells move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// Moves and sizes with cells.
    TwoCell { from: CellPoint, to: CellPoint },
    /// Moves but doesn't size with cells.
    OneCell { from: CellPoint, w: i64, h: i64 },
    /// Neither.
    Absolute(Frame),
}

/// The rows and columns of a sheet, in EMU. Hidden ones have no size.
pub trait Grid {
    /// Where line `line` starts.
    fn start(&self, axis: Axis, line: u32) -> i64;
    fn size(&self, axis: Axis, line: u32) -> i64;
    /// The shown line at `at` (the last one past the end).
    fn line_at(&self, axis: Axis, at: i64) -> u32;
}

impl Anchor {
    /// `frame` anchored as `placement` says.
    pub fn new(placement: Placement, frame: Frame, grid: &dyn Grid) -> Anchor {
        let frame = Frame {
            x: frame.x.max(0),
            y: frame.y.max(0),
            ..frame
        };
        let from = point_at(grid, frame.x, frame.y);
        match placement {
            Placement::MoveAndSize => Anchor::TwoCell {
                from,
                to: point_at(grid, frame.x + frame.w, frame.y + frame.h),
            },
            Placement::Move => Anchor::OneCell {
                from,
                w: frame.w,
                h: frame.h,
            },
            Placement::Free => Anchor::Absolute(frame),
        }
    }

    pub fn placement(&self) -> Placement {
        match self {
            Anchor::TwoCell { .. } => Placement::MoveAndSize,
            Anchor::OneCell { .. } => Placement::Move,
            Anchor::Absolute(_) => Placement::Free,
        }
    }

    /// The box it anchors.
    pub fn frame(&self, grid: &dyn Grid) -> Frame {
        match *self {
            Anchor::TwoCell { from, to } => {
                let (x, y) = position(grid, from);
                let (right, bottom) = position(grid, to);
                Frame {
                    x,
                    y,
                    w: (right - x).max(0),
                    h: (bottom - y).max(0),
                }
            }
            Anchor::OneCell { from, w, h } => {
                let (x, y) = position(grid, from);
                Frame { x, y, w, h }
            }
            Anchor::Absolute(frame) => frame,
        }
    }

    /// Where it starts and ends.
    fn ends(&self, grid: &dyn Grid) -> (CellPoint, CellPoint) {
        match *self {
            Anchor::TwoCell { from, to } => (from, to),
            _ => {
                let f = self.frame(grid);
                let from = match self {
                    Anchor::OneCell { from, .. } => *from,
                    _ => point_at(grid, f.x, f.y),
                };
                (from, point_at(grid, f.x + f.w, f.y + f.h))
            }
        }
    }

    /// After lines were inserted or deleted; `None` when every line it was
    /// on went and it sizes with them.
    pub fn shifted(&self, shift: &LineShift) -> Option<Anchor> {
        let axis = shift.axis;
        let moved = |(line, offset): (u32, i64)| match shift.line(line) {
            Some(to) => (to, offset),
            // Pushed off the sheet's end, or deleted.
            None if shift.insert => (axis.max(), offset),
            None => (shift.closed_at(line), 0),
        };
        match *self {
            Anchor::TwoCell { mut from, mut to } => {
                let (first, (last, end)) = (from.line(axis), to.line(axis));
                // An edge between two lines belongs to the one before it.
                let between = end == 0 && last > first.0;
                let last_on = if between { last - 1 } else { last };
                if !shift.insert && shift.span(first.0, last_on).is_none() {
                    return None;
                }
                from.set_line(axis, moved(first));
                let end = if between {
                    match shift.line(last - 1) {
                        Some(l) => (l.saturating_add(1).min(axis.max()), 0),
                        None if shift.insert => (axis.max(), 0),
                        None => (shift.closed_at(last - 1), 0),
                    }
                } else {
                    moved((last, end))
                };
                to.set_line(axis, end);
                Some(Anchor::TwoCell { from, to })
            }
            Anchor::OneCell { mut from, w, h } => {
                from.set_line(axis, moved(from.line(axis)));
                Some(Anchor::OneCell { from, w, h })
            }
            Anchor::Absolute(_) => Some(*self),
        }
    }

    /// The row a sort of the columns `left..=right` takes it with: the one
    /// it lies inside of, whatever its placement (touching the next row is
    /// being in it).
    pub fn sorted_row(&self, left: u32, right: u32, grid: &dyn Grid) -> Option<u32> {
        let (from, to) = self.ends(grid);
        let inside = from.row == to.row && from.col >= left && to.col <= right;
        inside.then_some(from.row)
    }

    /// The same place in row `to` instead of `from`.
    fn in_row(&self, from: u32, to: u32, grid: &dyn Grid) -> Anchor {
        match *self {
            Anchor::TwoCell { from: a, to: b } => Anchor::TwoCell {
                from: CellPoint { row: to, ..a },
                to: CellPoint { row: to, ..b },
            },
            Anchor::OneCell { from: a, w, h } => Anchor::OneCell {
                from: CellPoint { row: to, ..a },
                w,
                h,
            },
            Anchor::Absolute(f) => Anchor::Absolute(Frame {
                y: f.y - grid.start(Axis::Rows, from) + grid.start(Axis::Rows, to),
                ..f
            }),
        }
    }

    /// Whether copying or cutting the cells of `area` takes it along: it is
    /// on them, sticks out by at most about a line on each side, and moves
    /// with cells.
    pub fn taken_with(&self, area: &CellArea, grid: &dyn Grid) -> bool {
        if matches!(self, Anchor::Absolute(_)) {
            return false;
        }
        let (from, to) = self.ends(grid);
        let along = |axis: Axis, first: u32, last: u32| {
            let (start, _) = from.line(axis);
            let (end, offset) = to.line(axis);
            let between = offset == 0 && end > start;
            let last_on = end - u32::from(between);
            start <= last
                && last_on >= first
                && start.saturating_add(1) >= first
                && end <= last.saturating_add(1 + u32::from(between))
        };
        along(Axis::Rows, area.top, area.bottom) && along(Axis::Cols, area.left, area.right)
    }

    /// The same anchor `rows` and `cols` further on; what would be off the
    /// sheet stays at its edge.
    pub fn moved_by(&self, rows: i64, cols: i64) -> Anchor {
        let by = |p: CellPoint| CellPoint {
            row: line_by(p.row, rows, MAX_ROWS),
            col: line_by(p.col, cols, MAX_COLS),
            ..p
        };
        match *self {
            Anchor::TwoCell { from, to } => Anchor::TwoCell {
                from: by(from),
                to: by(to),
            },
            Anchor::OneCell { from, w, h } => Anchor::OneCell {
                from: by(from),
                w,
                h,
            },
            Anchor::Absolute(_) => *self,
        }
    }
}

fn line_by(line: u32, by: i64, max: u32) -> u32 {
    let to = (i64::from(line) + by).clamp(1, i64::from(max));
    u32::try_from(to).unwrap_or(1)
}

/// Where `p` is on the sheet. An offset past its cell ends at the cell's
/// edge, so a cell made smaller (or hidden) takes the picture's edge along.
fn position(grid: &dyn Grid, p: CellPoint) -> (i64, i64) {
    let along = |axis: Axis, (line, offset): (u32, i64)| {
        grid.start(axis, line) + offset.clamp(0, grid.size(axis, line).max(0))
    };
    (
        along(Axis::Cols, (p.col, p.dx)),
        along(Axis::Rows, (p.row, p.dy)),
    )
}

/// The cell at (`x`, `y`), and where in it.
pub fn point_at(grid: &dyn Grid, x: i64, y: i64) -> CellPoint {
    let along = |axis: Axis, at: i64| {
        let at = at.max(0);
        let line = grid.line_at(axis, at);
        let offset = at - grid.start(axis, line);
        (line, offset.clamp(0, grid.size(axis, line).max(0)))
    };
    let ((col, dx), (row, dy)) = (along(Axis::Cols, x), along(Axis::Rows, y));
    CellPoint { row, col, dx, dy }
}

// ----- What is drawn -------------------------------------------------------

/// Where an image's bytes are.
#[derive(Debug, Clone)]
pub enum Media {
    /// A part of the file the workbook was opened from.
    Part(Arc<str>),
    /// Inserted since, held here until the workbook closes.
    New(Arc<NewImage>),
}

impl PartialEq for Media {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Media::Part(a), Media::Part(b)) => a == b,
            (Media::New(a), Media::New(b)) => a.id == b.id,
            _ => false,
        }
    }
}

/// An inserted image, in a format Excel stores.
#[derive(Debug)]
pub struct NewImage {
    pub id: u64,
    /// Its extension in the file: `png`, `jpg`, `gif`, `svg`.
    pub ext: &'static str,
    pub bytes: Vec<u8>,
}

impl NewImage {
    pub fn new(ext: &'static str, bytes: Vec<u8>) -> Arc<NewImage> {
        Arc::new(NewImage {
            id: next_id(),
            ext,
            bytes,
        })
    }
}

/// How a picture is turned: clockwise degrees, after mirroring.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Turn {
    pub degrees: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Turn {
    /// Nearer to lying on its side than to standing.
    pub fn sideways(&self) -> bool {
        let d = self.degrees.rem_euclid(180.0);
        (45.0..135.0).contains(&d)
    }
}

/// One image of an object: a picture has one, a group several.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub image: Media,
    /// The drawing the image was made from, which Excel shows instead.
    pub svg: Option<Media>,
    /// Its place in the object: left, top, width, height, as shares of it.
    pub frame: [f64; 4],
    /// The shares cut off: left, top, right, bottom.
    pub crop: [f64; 4],
    /// How it is turned inside the object.
    pub turn: Turn,
}

impl Piece {
    /// The whole of `image`, over the whole object.
    pub fn whole(image: Media, svg: Option<Media>) -> Piece {
        Piece {
            image,
            svg,
            frame: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            turn: Turn::default(),
        }
    }
}

/// Where an object stands in the file the workbook was opened from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The drawing part, and the object's place in it.
    pub part: Arc<str>,
    pub index: u32,
    /// This one is a copy of it.
    pub copy: bool,
}

/// An object over the cells. Cheap to copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    /// Its own in this run of the app.
    pub id: u64,
    pub name: Arc<str>,
    pub anchor: Anchor,
    pub turn: Turn,
    /// What is shown of it; empty for charts and shapes.
    pub pieces: Arc<[Piece]>,
    /// `None`: inserted since the file was opened.
    pub origin: Option<Origin>,
    /// Whether it can be copied (it needs nothing but images and charts we
    /// hold).
    pub copies: bool,
    /// The chart it shows.
    pub chart: Option<Arc<Chart>>,
}

impl Drawn {
    /// A picture inserted now.
    pub fn picture(name: &str, anchor: Anchor, turn: Turn, piece: Piece) -> Drawn {
        Drawn {
            id: next_id(),
            name: name.into(),
            anchor,
            turn,
            pieces: Arc::new([piece]),
            origin: None,
            copies: true,
            chart: None,
        }
    }

    /// A chart inserted now.
    pub fn chart(name: &str, anchor: Anchor, chart: Arc<Chart>) -> Drawn {
        Drawn {
            id: next_id(),
            name: name.into(),
            anchor,
            turn: Turn::default(),
            pieces: Arc::new([]),
            origin: None,
            copies: true,
            chart: Some(chart),
        }
    }

    /// Another one like it at `anchor`.
    pub fn copy_at(&self, anchor: Anchor) -> Drawn {
        Drawn {
            id: next_id(),
            anchor,
            origin: self.origin.clone().map(|o| Origin { copy: true, ..o }),
            ..self.clone()
        }
    }

    /// Something of it is shown.
    pub fn is_shown(&self) -> bool {
        !self.pieces.is_empty() || self.chart.is_some()
    }

    /// Its box before it is turned.
    pub fn frame(&self, grid: &dyn Grid) -> Frame {
        let f = self.anchor.frame(grid);
        if self.turn.sideways() { f.swapped() } else { f }
    }

    /// Anchored so that it fills `frame` (before it is turned).
    pub fn at_frame(&self, frame: Frame, placement: Placement, grid: &dyn Grid) -> Drawn {
        let f = if self.turn.sideways() {
            frame.swapped()
        } else {
            frame
        };
        Drawn {
            anchor: Anchor::new(placement, f, grid),
            ..self.clone()
        }
    }
}

/// A number no other object or image has in this run of the app.
pub fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// `Picture 7`: the first name after every `Picture n` (or `Graphic n`)
/// there, as Excel counts them.
pub fn free_name(drawn: &[Drawn], kind: &str) -> String {
    let last = drawn
        .iter()
        .filter_map(|d| d.name.rsplit(' ').next()?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!(
        "{kind} {}",
        last.max(to_u32_len(drawn.len())).saturating_add(1)
    )
}

fn to_u32_len(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX - 1)
}

// ----- Sizes ---------------------------------------------------------------

/// Lines of one size in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    first: u32,
    last: u32,
    size: i64,
    /// Where the first starts.
    start: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Lines {
    default: i64,
    max: u32,
    runs: Vec<Run>,
}

impl Lines {
    /// From (first, last, size), in any order; the first one wins.
    fn new(default: i64, max: u32, mut sizes: Vec<(u32, u32, i64)>) -> Lines {
        sizes.sort_by_key(|s| s.0);
        let mut lines = Lines {
            default,
            max,
            runs: Vec::new(),
        };
        for (first, last, size) in sizes {
            let after = lines.runs.last().map_or(0, |r| r.last);
            let (first, last) = (first.max(1).max(after + 1), last.min(max));
            if first > last || size == default {
                continue;
            }
            let start = lines.start(first);
            match lines.runs.last_mut() {
                Some(r) if r.size == size && r.last + 1 == first => r.last = last,
                _ => lines.runs.push(Run {
                    first,
                    last,
                    size,
                    start,
                }),
            }
        }
        lines
    }

    fn run(&self, line: u32) -> Option<&Run> {
        self.runs[..self.runs.partition_point(|r| r.first <= line)].last()
    }

    fn start(&self, line: u32) -> i64 {
        let line = line.clamp(1, self.max + 1);
        match self.run(line) {
            None => i64::from(line - 1) * self.default,
            Some(r) if line <= r.last + 1 => r.start + i64::from(line - r.first) * r.size,
            Some(r) => {
                r.start
                    + i64::from(r.last - r.first + 1) * r.size
                    + i64::from(line - r.last - 1) * self.default
            }
        }
    }

    fn size(&self, line: u32) -> i64 {
        match self.run(line) {
            Some(r) if line <= r.last => r.size,
            _ if (1..=self.max).contains(&line) => self.default,
            _ => 0,
        }
    }

    fn line_at(&self, at: i64) -> u32 {
        // The last line starting by `at`: of hidden ones and the shown one
        // after them, that is the shown one.
        let (mut lo, mut hi) = (1, self.max);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.start(mid) <= at {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    }
}

/// The sizes of a sheet's rows and columns, as the grid draws them: whole
/// pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sizes {
    rows: Lines,
    cols: Lines,
}

impl Sizes {
    /// A sheet's, with the default height (points) and width (characters)
    /// its file gives, and the pixels of a digit of the workbook's font.
    pub(crate) fn of(ws: &Worksheet, defaults: (f64, f64), digit: f64) -> Sizes {
        Sizes::with(&ws.rows, ws, defaults, digit)
    }

    /// The same, the rows' records being elsewhere.
    pub(crate) fn with(rows: &[Row], ws: &Worksheet, defaults: (f64, f64), digit: f64) -> Sizes {
        let rows = rows
            .iter()
            .filter(|r| r.r >= 1 && (r.hidden || !crate::no_height(r)))
            .map(|r| {
                let size = if r.hidden { 0 } else { row_size(r.height) };
                (to_u32(r.r), to_u32(r.r), size)
            })
            .collect();
        let cols = ws
            .cols
            .iter()
            .filter(|c| c.custom_width || c.hidden)
            .map(|c| {
                let size = if c.hidden {
                    0
                } else {
                    col_size(c.width, digit)
                };
                (to_u32(c.min), to_u32(c.max), size)
            })
            .collect();
        Sizes {
            rows: Lines::new(row_size(defaults.0), MAX_ROWS, rows),
            cols: Lines::new(col_size(defaults.1, digit), MAX_COLS, cols),
        }
    }

    fn lines(&self, axis: Axis) -> &Lines {
        match axis {
            Axis::Rows => &self.rows,
            Axis::Cols => &self.cols,
        }
    }
}

impl Grid for Sizes {
    fn start(&self, axis: Axis, line: u32) -> i64 {
        self.lines(axis).start(line)
    }

    fn size(&self, axis: Axis, line: u32) -> i64 {
        self.lines(axis).size(line)
    }

    fn line_at(&self, axis: Axis, at: i64) -> u32 {
        self.lines(axis).line_at(at)
    }
}

/// EMU of a row `pt` high: whole pixels, rounded as Excel does (down, unless
/// it is within a twentieth of a point of the next).
fn row_size(pt: f64) -> i64 {
    px((pt * 20.0 + 1.0) / 15.0 + 1e-9)
}

/// EMU of a column `chars` wide, for digits of `digit` pixels.
fn col_size(chars: f64, digit: f64) -> i64 {
    px(crate::widths::pixels(chars, digit))
}

fn px(n: f64) -> i64 {
    if n.is_finite() && n > 0.0 {
        n.min(1e6).trunc() as i64 * EMU_PER_PX
    } else {
        0
    }
}

// ----- In the engine -------------------------------------------------------

/// A sheet's objects, the lowest first.
pub type Drawings = Arc<Vec<Drawn>>;

impl IronCalcEngine {
    pub(crate) fn default_sizes_of(&self, sheet: u32) -> (f64, f64) {
        let sizes = self.sheet_key(sheet).and_then(|id| self.defaults.get(&id));
        sizes.copied().unwrap_or_else(|| {
            let digit = self.digit();
            (DEFAULT_SIZES.0, crate::widths::default_width(8.0, digit))
        })
    }

    /// Pixels of the widest digit of the workbook's default font.
    pub(crate) fn digit(&self) -> f64 {
        crate::widths::digit_width(self.styles.default_font())
    }

    pub(crate) fn sizes_of(&self, sheet: u32) -> Result<Sizes, CalcError> {
        let ws = self.model.workbook.worksheet(sheet)?;
        Ok(Sizes::of(ws, self.default_sizes_of(sheet), self.digit()))
    }

    pub(crate) fn drawings_of(&self, sheet: u32) -> Option<Drawings> {
        self.drawings.get(&self.sheet_key(sheet)?).cloned()
    }

    pub(crate) fn put_drawings(&mut self, sheet: u32, drawn: Option<Drawings>) {
        let Some(id) = self.sheet_key(sheet) else {
            return;
        };
        match drawn.filter(|d| !d.is_empty()) {
            Some(drawn) => self.drawings.insert(id, drawn),
            None => self.drawings.remove(&id),
        };
    }

    /// The sheet's objects follow inserted or deleted lines.
    pub(crate) fn shift_drawings(&mut self, sheet: u32, shift: &LineShift) {
        let Some(old) = self.drawings_of(sheet) else {
            return;
        };
        let sizes = if shift.is_cells() {
            self.sizes_of(sheet).ok()
        } else {
            None
        };
        // One that reaches past the cells that shift stays, as in Excel.
        let goes = |d: &Drawn| {
            let Some(sizes) = &sizes else {
                return !shift.is_cells();
            };
            let (from, to) = d.anchor.ends(sizes);
            match shift.axis {
                Axis::Rows => shift.covers(from.col, to.col),
                Axis::Cols => shift.covers(from.row, to.row),
            }
        };
        let new: Vec<Drawn> = old
            .iter()
            .filter_map(|d| {
                if !goes(d) {
                    return Some(d.clone());
                }
                let anchor = d.anchor.shifted(shift)?;
                Some(Drawn {
                    anchor,
                    ..d.clone()
                })
            })
            .collect();
        if new != *old {
            self.put_drawings(sheet, Some(Arc::new(new)));
        }
    }

    /// The sheet's objects go with the sorted rows they lie on: `moves` are
    /// (to, from). What the sheet had, when any moved.
    pub(crate) fn sort_drawings(
        &mut self,
        sheet: u32,
        (left, right): (u32, u32),
        moves: &[(i32, i32)],
    ) -> Result<Option<Drawings>, CalcError> {
        let Some(old) = self.drawings_of(sheet) else {
            return Ok(None);
        };
        let sizes = self.sizes_of(sheet)?;
        let mut by_from: Vec<(u32, u32)> = moves
            .iter()
            .map(|&(to, from)| (to_u32(from), to_u32(to)))
            .collect();
        by_from.sort_unstable();
        let mut new = (*old).clone();
        let mut moved = false;
        for d in &mut new {
            if let Some(from) = d.anchor.sorted_row(left, right, &sizes)
                && let Ok(at) = by_from.binary_search_by_key(&from, |m| m.0)
            {
                d.anchor = d.anchor.in_row(from, by_from[at].1, &sizes);
                moved = true;
            }
        }
        if !moved {
            return Ok(None);
        }
        self.put_drawings(sheet, Some(Arc::new(new)));
        Ok(Some(old))
    }

    /// What copying `area` takes along, as it lies on the sheet.
    pub(crate) fn drawings_on(&self, sheet: u32, area: &CellArea) -> Vec<Drawn> {
        let Some(all) = self.drawings_of(sheet) else {
            return Vec::new();
        };
        let Ok(sizes) = self.sizes_of(sheet) else {
            return Vec::new();
        };
        all.iter()
            .filter(|d| d.copies && d.anchor.taken_with(area, &sizes))
            .cloned()
            .collect()
    }

    /// Adds copies of `drawn` `by` (rows, columns) further on.
    pub(crate) fn paste_drawings(&mut self, sheet: u32, drawn: &[Drawn], by: (i64, i64)) {
        if drawn.is_empty() {
            return;
        }
        let mut all = self.drawings_of(sheet).unwrap_or_default();
        Arc::make_mut(&mut all).extend(
            drawn
                .iter()
                .map(|d| d.copy_at(d.anchor.moved_by(by.0, by.1))),
        );
        self.put_drawings(sheet, Some(all));
    }

    /// Cut cells take their pictures (charts and shapes too) along.
    pub(crate) fn move_drawings(
        &mut self,
        sheet: u32,
        area: &CellArea,
        to_sheet: u32,
        by: (i64, i64),
    ) -> Result<(), CalcError> {
        let Some(old) = self.drawings_of(sheet) else {
            return Ok(());
        };
        let sizes = self.sizes_of(sheet)?;
        let goes = |d: &Drawn| {
            // Another sheet's drawing can only take what it can copy.
            (sheet == to_sheet || d.copies) && d.anchor.taken_with(area, &sizes)
        };
        if !old.iter().any(goes) {
            return Ok(());
        }
        let moved = |d: &Drawn| Drawn {
            anchor: d.anchor.moved_by(by.0, by.1),
            ..d.clone()
        };
        if sheet == to_sheet {
            let new = old
                .iter()
                .map(|d| if goes(d) { moved(d) } else { d.clone() });
            self.put_drawings(sheet, Some(Arc::new(new.collect())));
            return Ok(());
        }
        let (gone, stay): (Vec<Drawn>, Vec<Drawn>) = old.iter().cloned().partition(goes);
        let mut there = self.drawings_of(to_sheet).unwrap_or_default();
        Arc::make_mut(&mut there).extend(gone.iter().map(moved));
        self.put_drawings(sheet, Some(Arc::new(stay)));
        self.put_drawings(to_sheet, Some(there));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    fn pt(n: f64) -> i64 {
        (n * EMU_PER_PT as f64) as i64
    }

    fn at(row: u32, dy: f64, col: u32, dx: f64) -> CellPoint {
        CellPoint {
            row,
            col,
            dx: pt(dx),
            dy: pt(dy),
        }
    }

    fn two(from: CellPoint, to: CellPoint) -> Anchor {
        Anchor::TwoCell { from, to }
    }

    fn picture(anchor: Anchor) -> Drawn {
        let image = Media::Part("xl/media/image1.png".into());
        Drawn::picture(
            "Picture 1",
            anchor,
            Turn::default(),
            Piece::whole(image, None),
        )
    }

    /// A sheet whose rows are 30 pt high.
    fn engine(anchors: &[Anchor]) -> IronCalcEngine {
        let mut e = ok(IronCalcEngine::new_empty());
        for row in 1..=40 {
            ok(e.set_row_height(0, row, 30.0));
        }
        let drawn = anchors.iter().map(|&a| picture(a)).collect();
        ok(e.set_drawings(0, Some(Arc::new(drawn))));
        e
    }

    fn anchors(e: &IronCalcEngine, sheet: u32) -> Vec<Anchor> {
        e.drawings(sheet)
            .map(|d| d.iter().map(|d| d.anchor).collect())
            .unwrap_or_default()
    }

    #[test]
    fn lines_add_up_whatever_their_sizes() {
        let lines = Lines::new(
            10,
            100,
            vec![(5, 7, 0), (2, 2, 25), (3, 3, 25), (50, 100, 4)],
        );
        assert_eq!(lines.start(1), 0);
        assert_eq!(lines.start(2), 10);
        assert_eq!((lines.start(3), lines.start(4)), (35, 60));
        assert_eq!((lines.start(5), lines.start(8)), (70, 70));
        assert_eq!(lines.start(50), 70 + 42 * 10);
        assert_eq!(lines.start(101), 70 + 420 + 51 * 4);
        assert_eq!((lines.size(6), lines.size(8), lines.size(60)), (0, 10, 4));
        // Hidden lines are passed over.
        assert_eq!((lines.line_at(69), lines.line_at(70)), (4, 8));
        assert_eq!(lines.line_at(1 << 40), 100);
    }

    #[test]
    fn a_frame_anchors_back_to_itself() {
        let e = engine(&[]);
        let sizes = ok(e.sizes_of(0));
        let frame = Frame {
            x: 70 * EMU_PER_PX + 3,
            y: pt(95.0),
            w: pt(150.0),
            h: pt(90.0),
        };
        for placement in [Placement::MoveAndSize, Placement::Move, Placement::Free] {
            let anchor = Anchor::new(placement, frame, &sizes);
            assert_eq!(anchor.placement(), placement);
            assert_eq!(anchor.frame(&sizes), frame, "{placement:?}");
        }
        assert_eq!(
            point_at(&sizes, 64 * EMU_PER_PX, pt(30.0)),
            at(2, 0.0, 2, 0.0)
        );
    }

    /// As the installed Excel moved them (placements 1, 2 and 3).
    #[test]
    fn anchors_follow_inserted_and_deleted_rows_like_excel() {
        let exact = two(at(5, 0.0, 2, 6.0), at(7, 0.0, 2, 46.0));
        let rows = |a: Option<Anchor>| match a {
            Some(Anchor::TwoCell { from, to }) => {
                Some((from.row, from.dy / EMU_PER_PT, to.row, to.dy / EMU_PER_PT))
            }
            Some(Anchor::OneCell { from, .. }) => Some((from.row, from.dy / EMU_PER_PT, 0, 0)),
            _ => None,
        };
        let insert = |at| LineShift::insert(Axis::Rows, at, 1);
        assert_eq!(rows(exact.shifted(&insert(5))), Some((6, 0, 8, 0)));
        assert_eq!(rows(exact.shifted(&insert(6))), Some((5, 0, 8, 0)));
        assert_eq!(rows(exact.shifted(&insert(7))), Some((5, 0, 7, 0)));
        let offsets = two(at(5, 5.0, 2, 0.0), at(9, 10.0, 2, 0.0));
        let delete = |at, n| LineShift::delete(Axis::Rows, at, n);
        assert_eq!(rows(offsets.shifted(&delete(5, 1))), Some((5, 0, 8, 10)));
        assert_eq!(rows(offsets.shifted(&delete(8, 4))), Some((5, 5, 8, 0)));
        assert_eq!(rows(offsets.shifted(&delete(4, 8))), None);
        assert_eq!(rows(exact.shifted(&delete(5, 2))), None);
        let one = Anchor::OneCell {
            from: at(5, 5.0, 2, 0.0),
            w: 1,
            h: 1,
        };
        assert_eq!(rows(one.shifted(&delete(4, 8))), Some((4, 0, 0, 0)));
        assert_eq!(rows(one.shifted(&insert(2))), Some((6, 5, 0, 0)));
        let free = Anchor::Absolute(Frame::default());
        assert_eq!(free.shifted(&delete(1, 9)), Some(free));
        // Columns leave the rows alone.
        let wide = two(at(5, 5.0, 2, 1.0), at(9, 10.0, 4, 3.0));
        assert_eq!(
            wide.shifted(&LineShift::insert(Axis::Cols, 3, 2)),
            Some(two(at(5, 5.0, 2, 1.0), at(9, 10.0, 6, 3.0)))
        );
    }

    #[test]
    fn hidden_and_resized_rows_show_in_the_box() {
        let mut e = engine(&[]);
        let sizes = two(at(2, 10.0, 1, 0.0), at(4, 20.0, 2, 0.0));
        let fixed = Anchor::OneCell {
            from: at(3, 10.0, 1, 0.0),
            w: pt(50.0),
            h: pt(60.0),
        };
        let boxes = |e: &IronCalcEngine| {
            let s = ok(e.sizes_of(0));
            let f = |a: Anchor| (a.frame(&s).y / EMU_PER_PT, a.frame(&s).h / EMU_PER_PT);
            (f(sizes), f(fixed))
        };
        assert_eq!(boxes(&e), ((40, 70), (70, 60)));
        ok(e.set_lines_hidden(0, Axis::Rows, &[(3, 3)], true));
        assert_eq!(boxes(&e), ((40, 40), (60, 60)));
        ok(e.set_lines_hidden(0, Axis::Rows, &[(3, 3)], false));
        assert_eq!(boxes(&e), ((40, 70), (70, 60)));
        // Its edge stays inside a row made smaller.
        ok(e.set_row_height(0, 4, 12.0));
        assert_eq!(boxes(&e).0, (40, 62));
    }

    /// Which copied ranges took a picture in the installed Excel.
    #[test]
    fn copied_cells_take_the_pictures_excel_takes() {
        let e = engine(&[]);
        let sizes = ok(e.sizes_of(0));
        let taken = |a: Anchor, cells: (u32, u32, u32, u32)| {
            let (top, left, bottom, right) = cells;
            a.taken_with(
                &CellArea {
                    top,
                    left,
                    bottom,
                    right,
                },
                &sizes,
            )
        };
        let inside = two(at(5, 5.0, 2, 5.0), at(5, 20.0, 2, 25.0));
        for (cells, expected) in [
            ((5, 2, 5, 2), true),
            ((4, 2, 4, 2), false),
            ((6, 2, 6, 2), false),
            ((5, 1, 5, 1), false),
            ((5, 3, 5, 3), false),
            ((1, 1, 9, 3), true),
            ((4, 2, 6, 2), true),
        ] {
            assert_eq!(taken(inside, cells), expected, "B5 by {cells:?}");
        }
        let over = two(at(5, 5.0, 2, 5.0), at(6, 15.0, 3, 20.0));
        for (cells, expected) in [
            ((5, 2, 5, 2), true),
            ((6, 2, 6, 2), true),
            ((6, 3, 6, 3), true),
            ((5, 3, 5, 3), true),
            ((4, 2, 4, 2), false),
            ((7, 2, 7, 2), false),
            ((5, 4, 5, 4), false),
        ] {
            assert_eq!(taken(over, cells), expected, "B5:C6 by {cells:?}");
        }
        let exact = two(at(5, 0.0, 2, 5.0), at(6, 0.0, 2, 25.0));
        assert!(taken(exact, (5, 2, 5, 2)));
        assert!(!taken(exact, (4, 2, 4, 2)) && !taken(exact, (6, 2, 6, 2)));
        let big = two(at(11, 0.0, 3, 0.0), at(21, 0.0, 7, 0.0));
        for (cells, expected) in [
            ((11, 3, 19, 7), true),
            ((11, 3, 18, 7), false),
            ((12, 3, 21, 7), true),
            ((13, 3, 21, 7), false),
            ((11, 3, 21, 5), true),
            ((11, 3, 21, 4), false),
            ((11, 4, 21, 7), true),
            ((11, 5, 21, 7), false),
        ] {
            assert_eq!(taken(big, cells), expected, "C11:G20 by {cells:?}");
        }
        let free = Anchor::Absolute(inside.frame(&sizes));
        assert!(!taken(free, (1, 1, 9, 9)));
    }

    #[test]
    fn rows_take_their_pictures_when_sorted_and_undone() {
        let sizes = ok(engine(&[]).sizes_of(0));
        let cell = |row| Frame {
            x: 70 * EMU_PER_PX,
            y: i64::from(row - 1) * pt(30.0) + pt(4.0),
            w: pt(20.0),
            h: pt(15.0),
        };
        let two_rows = Frame {
            h: pt(45.0),
            ..cell(4)
        };
        let mut e = engine(&[
            Anchor::new(Placement::MoveAndSize, cell(1), &sizes),
            Anchor::new(Placement::Move, cell(2), &sizes),
            Anchor::new(Placement::Free, cell(3), &sizes),
            Anchor::new(Placement::MoveAndSize, two_rows, &sizes),
        ]);
        let before = anchors(&e, 0);
        let area = CellArea {
            top: 1,
            left: 1,
            bottom: 6,
            right: 2,
        };
        for row in 1..=6 {
            ok(e.set_input(0, row, 1, &(10 - row).to_string()));
        }
        let undo = ok(e.reorder_rows(0, area, &[6, 5, 4, 3, 2, 1]));
        let frames: Vec<Frame> = anchors(&e, 0).iter().map(|a| a.frame(&sizes)).collect();
        assert_eq!(frames, [cell(6), cell(5), cell(4), two_rows]);
        ok(e.unsort(undo));
        assert_eq!(anchors(&e, 0), before);
    }

    #[test]
    fn lines_and_sheets_give_the_pictures_back() {
        let a = two(at(5, 5.0, 2, 5.0), at(5, 20.0, 2, 25.0));
        let mut e = engine(&[a]);
        let undo = ok(e.shift_lines(0, LineShift::delete(Axis::Rows, 5, 1)));
        assert!(anchors(&e, 0).is_empty());
        ok(e.unshift_lines(undo));
        assert_eq!(anchors(&e, 0), [a]);
        ok(e.add_sheet(1, "Other"));
        let undo = ok(e.remove_sheet(0));
        assert!(anchors(&e, 0).is_empty());
        ok(e.restore_sheet(undo));
        assert_eq!(anchors(&e, 0), [a]);
    }

    #[test]
    fn sideways_pictures_are_anchored_by_the_swapped_box() {
        let turn = |degrees| Turn {
            degrees,
            ..Turn::default()
        };
        for (degrees, sideways) in [
            (0.0, false),
            (44.9, false),
            (45.0, true),
            (90.0, true),
            (135.0, false),
            (225.0, true),
            (270.0, true),
            (315.0, false),
        ] {
            assert_eq!(turn(degrees).sideways(), sideways, "{degrees}");
        }
        let frame = Frame {
            x: 100,
            y: 100,
            w: 60,
            h: 20,
        };
        assert_eq!(
            frame.swapped(),
            Frame {
                x: 120,
                y: 80,
                w: 20,
                h: 60
            }
        );
        assert_eq!(frame.swapped().swapped(), frame);
    }
}
