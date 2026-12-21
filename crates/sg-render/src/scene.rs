//! What a grid view draws, as a plain list: rectangles, gridlines and
//! texts, each with a color role. `sg-app` turns the list into canvas
//! operations and the roles into theme colors, so what is drawn (and where)
//! is tested here without a window.
//!
//! Drawing order: per pane, the background, gridlines, cell fills, merged
//! areas (hiding their inner gridlines), cell texts (with the gridlines
//! they overflow hidden), cell borders, the selection's tint and borders,
//! pictures; then the headers, the corner and the frozen-pane lines. Panes are drawn
//! scrolled first, frozen last, each frozen one clipped to its area.

use std::sync::Arc;

use crate::axis::Axis;
use crate::pictures::PictureView;
use crate::viewport::{Line, SheetLayout, Span, Viewport};

/// The width of the widest digit, in points, for header sizing and the
/// quick "surely fits" text test.
const DIGIT: f64 = 7.0;
/// Space between a cell's border and its text.
pub const CELL_PADDING: f64 = 3.0;
/// The extra room of the row-number band besides its digits.
const ROW_HEADER_PADDING: f64 = 12.0;

/// A color role; `sg-app` picks the theme's color for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// The cells' background.
    Background,
    /// Lines between cells.
    Gridline,
    /// Text in cells.
    CellText,
    /// Header background.
    Header,
    /// Header background of rows and columns the selection touches.
    HeaderSelected,
    /// Header background of rows and columns selected whole.
    HeaderFull,
    /// Lines between headers.
    HeaderLine,
    /// Header text.
    HeaderText,
    /// Header text of rows and columns the selection touches.
    HeaderTextSelected,
    /// Row numbers a filter lets through (Excel's blue).
    HeaderTextFiltered,
    /// A filter button's face, frame and arrow.
    Button,
    ButtonFrame,
    ButtonMark,
    /// The outline and handles of a selected picture.
    PictureFrame,
    /// The accent line on selected headers' inner edge.
    HeaderAccent,
    /// The tint over selected cells.
    SelectionTint,
    /// The border around the selection and the active cell.
    SelectionBorder,
    /// The line between frozen and scrolled panes.
    FrozenLine,
    /// The line where someone made a page end.
    PageBreak,
    /// The guide line while resizing a row or column.
    ResizeGuide,
    /// The outline of a reference in the formula being edited: one of a
    /// few colors, by its order in the formula.
    Reference(u8),
    /// A color of the workbook's own (0xRRGGBB): fills, font and border
    /// colors. The same in light and dark appearance.
    Rgb(u32),
    /// A font color of the workbook's own (0xRRGGBB) on a cell without a
    /// fill: lightened in dark appearance, as far as it takes to read it.
    FontRgb(u32),
    /// A color of a chart, 0xRRGGBB, with its opacity (255: solid). `turns`:
    /// a gray of the page, dark on light paper, that turns with dark
    /// appearance; colors someone chose don't.
    Ink {
        rgb: u32,
        turns: bool,
        alpha: u8,
    },
}

/// How a text sits horizontally on its `x`; for a cell, Excel's
/// horizontal alignment (`Fill` repeats the text across the cell).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Fill,
}

/// A cell's vertical alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

/// The default cell font's size: 11 pt in view points.
pub const DEFAULT_FONT_SIZE: f64 = 11.0 * 4.0 / 3.0;

/// A line's height for a font size: Excel's 15 pt rows for 11 pt text.
pub fn line_height(font_size: f64) -> f64 {
    (font_size * 20.0 / DEFAULT_FONT_SIZE).round()
}

/// How a cell's text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextLook {
    /// The [`CellSource`]'s key for the font (family, bold, italic).
    pub font: u32,
    /// The font size in view points.
    pub size: f64,
    /// 0xRRGGBB; `None` is automatic.
    pub color: Option<u32>,
    /// The cell has a fill: its color stays as it is in dark appearance.
    pub on_fill: bool,
    /// 0 none, 1 single, 2 double.
    pub underline: u8,
    pub strike: bool,
    pub v_align: VAlign,
    pub wrap: bool,
    /// Space before the text (Excel's indent), in view points.
    pub indent: f64,
    /// Degrees counterclockwise, -90..=90; 255 is Excel's stacked text.
    pub rotation: i32,
    pub shrink: bool,
}

impl Default for TextLook {
    fn default() -> Self {
        Self {
            font: 0,
            size: DEFAULT_FONT_SIZE,
            color: None,
            on_fill: false,
            underline: 0,
            strike: false,
            v_align: VAlign::Bottom,
            wrap: false,
            indent: 0.0,
            rotation: 0,
            shrink: false,
        }
    }
}

/// A border line's style: Excel's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Thin,
    Medium,
    Thick,
    Double,
    Hair,
    Dotted,
    Dashed,
    DashDot,
    DashDotDot,
    MediumDashed,
    MediumDashDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl LineKind {
    /// The pen width, in view points.
    pub fn width(self) -> f64 {
        match self {
            LineKind::Medium
            | LineKind::MediumDashed
            | LineKind::MediumDashDot
            | LineKind::MediumDashDotDot
            | LineKind::SlantDashDot => 2.0,
            LineKind::Thick => 3.0,
            _ => 1.0,
        }
    }

    /// The dash pattern (empty: solid).
    pub fn dash(self) -> &'static [f64] {
        match self {
            LineKind::Hair => &[1.0, 1.0],
            LineKind::Dotted => &[2.0, 2.0],
            LineKind::Dashed => &[3.0, 1.0],
            LineKind::MediumDashed => &[9.0, 3.0],
            LineKind::DashDot | LineKind::MediumDashDot | LineKind::SlantDashDot => {
                &[9.0, 3.0, 3.0, 3.0]
            }
            LineKind::DashDotDot | LineKind::MediumDashDotDot => &[9.0, 3.0, 3.0, 3.0, 3.0, 3.0],
            _ => &[],
        }
    }
}

/// One side of a cell's border.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stroke {
    pub kind: LineKind,
    /// 0xRRGGBB; `None` is automatic.
    pub rgb: Option<u32>,
}

/// A cell's fill and borders.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Decor {
    /// 0xRRGGBB.
    pub fill: Option<u32>,
    /// Left, top, right, bottom.
    pub edges: [Option<Stroke>; 4],
    /// The diagonal, going up (bottom-left to top-right) and/or down.
    pub diagonal: Option<(Stroke, bool, bool)>,
}

impl Decor {
    pub fn is_plain(&self) -> bool {
        self.fill.is_none() && self.edges.iter().all(Option::is_none) && self.diagonal.is_none()
    }
}

/// A data bar in a cell (conditional formatting); places are shares of
/// the cell's width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub from: f64,
    pub to: f64,
    /// 0xRRGGBB.
    pub color: u32,
    /// It fades away from its start.
    pub gradient: bool,
    /// It starts at its right end.
    pub leftward: bool,
    pub border: Option<u32>,
    /// Where negative and positive values part, and its color.
    pub axis: Option<(f64, u32)>,
}

/// A rectangle in view points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// The overlap with `other`, if any.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// A piece of an [`Item::Path`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    /// A Bezier curve: two control points and its end.
    Curve([f32; 6]),
    /// Along a circle from one angle to another, radians clockwise from the
    /// right; backwards when `to` is less than `from`. A line leads to its
    /// start.
    Arc {
        x: f32,
        y: f32,
        r: f32,
        from: f32,
        to: f32,
    },
    /// Left, top, width, height.
    Rect([f32; 4]),
    Close,
}

/// How the line of an [`Item::Path`] is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Pen {
    pub role: Role,
    pub width: f64,
    /// Dashes and gaps; empty: solid.
    pub dash: Vec<f64>,
    /// Round ends and corners.
    pub round: bool,
}

/// One thing to draw.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A filled rectangle.
    Fill {
        rect: Rect,
        role: Role,
    },
    /// A rectangle whose color fades out to the right (`leftward`: to the
    /// left).
    Fade {
        rect: Rect,
        role: Role,
        leftward: bool,
    },
    /// Straight lines, one path stroked once: `(x0, y0, x1, y1)` each.
    Lines {
        role: Role,
        width: f64,
        segments: Vec<[f64; 4]>,
    },
    /// A rectangle's outline, `width` wide, drawn inside `rect`.
    Outline {
        rect: Rect,
        role: Role,
        width: f64,
    },
    /// Lines with a dash pattern (borders).
    Strokes {
        role: Role,
        width: f64,
        dash: &'static [f64],
        segments: Vec<[f64; 4]>,
    },
    /// A line of text; `y` is the bottom of its em box. `font` is a cell
    /// font ([`TextLook::font`]) and its size; `None` the grid's own font.
    Text {
        text: String,
        x: f64,
        y: f64,
        align: Align,
        role: Role,
        font: Option<(u32, f64)>,
    },
    /// The copied cells' outline: dashes that march (the painter moves
    /// them).
    Ants {
        rect: Rect,
    },
    /// Clips what follows to `rect`, until the matching [`Item::PopClip`].
    PushClip(Rect),
    /// Rotates what follows by `degrees` counterclockwise around (`x`,
    /// `y`), until the matching [`Item::PopClip`].
    PushRotate {
        x: f64,
        y: f64,
        degrees: f64,
    },
    /// Mirrors what follows around (`x`, `y`), left to right (`h`) or top to
    /// bottom (`v`), until the matching [`Item::PopClip`].
    PushFlip {
        x: f64,
        y: f64,
        h: bool,
        v: bool,
    },
    PopClip,
    /// A shape of lines and curves, filled and/or stroked.
    Path {
        path: Arc<[Seg]>,
        fill: Option<Role>,
        line: Option<Pen>,
    },
    /// Things drawn as if their (0, 0) were at (`x`, `y`), `sx` and `sy`
    /// times as large: a chart, worked out once and drawn many times.
    Group {
        x: f64,
        y: f64,
        sx: f64,
        sy: f64,
        items: Arc<[Item]>,
    },
    /// An image, over all of `rect`.
    Image {
        uri: Arc<str>,
        rect: Rect,
    },
    /// A round handle around (`x`, `y`).
    Handle {
        x: f64,
        y: f64,
        radius: f64,
    },
}

/// What a cell shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CellText {
    pub text: String,
    pub align: Align,
    pub look: TextLook,
    /// A number: `####` when it doesn't fit.
    pub number: bool,
    /// A format's `*x`: `x` repeated at this byte offset to fill the cell.
    pub fill: Option<(usize, char)>,
}

impl CellText {
    /// Text in the default look.
    pub fn plain(text: impl Into<String>, align: Align) -> Self {
        Self {
            text: text.into(),
            align,
            look: TextLook::default(),
            number: false,
            fill: None,
        }
    }
}

/// The room around a cell's text, and between its lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellRoom {
    /// From the cell's edges to the text.
    pub left: f64,
    pub right: f64,
    /// What wrapped text and numbers leave free in all.
    pub free: f64,
    /// Times [`line_height`].
    pub line: f64,
}

impl CellRoom {
    /// On screen, where the gridline takes the cell's last pixel.
    pub const SCREEN: CellRoom = CellRoom {
        left: CELL_PADDING,
        right: CELL_PADDING + 1.0,
        free: 2.0 * CELL_PADDING,
        line: 1.0,
    };
}

/// Where the grid gets cell text, formats and text widths.
pub trait CellSource {
    /// What cell (`row`, `col`) shows, or `None` when it is blank.
    fn cell(&self, row: u32, col: u32) -> Option<CellText>;

    /// Whether the cell is blank (text overflows into blank cells).
    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.cell(row, col).is_none()
    }

    /// The width of `text` in `look`'s font and size, in points.
    fn text_width(&mut self, text: &str, look: &TextLook) -> f64;

    fn room(&self) -> CellRoom {
        CellRoom::SCREEN
    }

    /// The cell's fill and borders.
    fn decor(&self, _row: u32, _col: u32) -> Decor {
        Decor::default()
    }

    /// The merged areas.
    fn merges(&self) -> Vec<Block> {
        Vec::new()
    }

    /// Whether [`Self::bar`] may have any.
    fn has_bars(&self) -> bool {
        false
    }

    /// The cell's data bar.
    fn bar(&self, _row: u32, _col: u32) -> Option<Bar> {
        None
    }

    /// A number shown in General that doesn't fit: the same number in at
    /// most `chars` characters (fewer decimals, scientific), as Excel
    /// shows it; `None` when it can't be (`####`) or isn't General.
    fn fit_number(&mut self, _row: u32, _col: u32, _chars: usize) -> Option<String> {
        None
    }
}

/// A selected block of cells, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

impl Block {
    pub fn contains(&self, row: u32, col: u32) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&col)
    }
}

/// The selection as the grid draws it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectionView {
    pub blocks: Vec<Block>,
    pub active: (u32, u32),
    /// The references of the formula being edited, outlined in color.
    pub refs: Vec<RefOutline>,
    /// The cells copied or cut (the marching ants).
    pub copied: Option<Block>,
    /// Draw the fill handle at the selection's bottom-right corner.
    pub fill_handle: bool,
    /// Where a fill-handle drag would fill (source and target together).
    pub fill_preview: Option<Block>,
    /// The filter's buttons.
    pub buttons: Vec<FilterButton>,
    /// The button of the active cell's list, where it is in the view.
    pub list_button: Option<Rect>,
    /// The rows a working filter judges (first, last): their numbers are
    /// blue.
    pub filtered: Option<(u32, u32)>,
    /// The pictures over the cells, the lowest first.
    pub pictures: Vec<PictureView>,
    /// The sheet shows no gridlines.
    pub hide_gridlines: bool,
    /// The rows and columns someone made pages start with: sorted.
    pub breaks: [Arc<[u32]>; 2],
}

/// Dashes of the line where a page ends.
const BREAK_DASH: [f64; 2] = [6.0, 3.0];

/// Marks where someone made pages end.
fn draw_breaks(
    items: &mut Vec<Item>,
    pane: &Pane<'_>,
    [rows, cols]: &[Arc<[u32]>; 2],
    [right, bottom]: [f64; 2],
) {
    if rows.is_empty() && cols.is_empty() {
        return;
    }
    let half = pane.hair / 2.0;
    let starts = |lines: &[Line], breaks: &[u32]| -> Vec<f64> {
        let cut = |l: &&Line| breaks.binary_search(&l.index).is_ok();
        lines.iter().filter(cut).map(|l| l.pos - half).collect()
    };
    let mut segments: Vec<[f64; 4]> = Vec::new();
    for y in starts(pane.rows, rows) {
        segments.push([pane.area.x, y, right, y]);
    }
    for x in starts(pane.cols, cols) {
        segments.push([x, pane.area.y, x, bottom]);
    }
    if !segments.is_empty() {
        items.push(Item::Strokes {
            role: Role::PageBreak,
            width: pane.hair,
            dash: &BREAK_DASH,
            segments,
        });
    }
}

/// A button in a filter's header cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterButton {
    pub row: u32,
    pub col: u32,
    /// Its column filters (a funnel instead of the arrow).
    pub active: bool,
    /// The rows were sorted by it: from the highest (`true`) or lowest.
    pub sorted: Option<bool>,
}

/// A filter button's side, in view points.
pub const FILTER_BUTTON: f64 = 17.0;

/// Where a filter button is in its cell: at the bottom right, as in Excel,
/// smaller in a cell smaller than it.
pub fn filter_button_rect(cell: Rect) -> Rect {
    let w = FILTER_BUTTON.min(cell.w - 1.0).max(0.0);
    let h = FILTER_BUTTON.min(cell.h - 1.0).max(0.0);
    Rect::new(cell.right() - 1.0 - w, cell.bottom() - 1.0 - h, w, h)
}

/// The fill handle's size, in view points.
pub const FILL_HANDLE: f64 = 6.0;

/// A reference of the formula being edited, as the grid outlines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefOutline {
    pub block: Block,
    /// Its color, by its order in the formula.
    pub color: u8,
    /// The one being pointed at (drawn thicker).
    pub pointed: bool,
}

/// A row or column being resized: where its far edge is now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResizeGuide {
    Column { x: f64 },
    Row { y: f64 },
}

/// What the grid view draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    pub items: Vec<Item>,
    /// The row-number band's width this frame (it grows with the numbers).
    pub header_width: f64,
}

/// The width the row-number band needs to show `last_row`.
pub fn row_header_width(last_row: u32) -> f64 {
    let digits = last_row.max(1).ilog10() + 1;
    f64::from(digits.max(3)) * DIGIT + ROW_HEADER_PADDING
}

/// How much wider than the default font any other face may be (Verdana,
/// bold Arial and Courier New are within it).
const OTHER_FACE_FACTOR: f64 = 1.5;

/// An upper bound of `text`'s width in `look`'s font: the default font's
/// bound, scaled by size, with room for wider faces.
pub fn width_bound(text: &str, look: &TextLook) -> f64 {
    let face = if look.font == 0 {
        1.0
    } else {
        OTHER_FACE_FACTOR
    };
    width_upper_bound(text) * look.size / DEFAULT_FONT_SIZE * face
}

/// An upper bound of `text`'s width in the default 11 pt font: digits and
/// common narrow characters are at most a digit wide, others at most two.
/// Most cells are measured by this alone.
pub fn width_upper_bound(text: &str) -> f64 {
    text.chars()
        .map(|c| {
            if c.is_ascii_digit() || " .,-+:/()$%'!|ijlrtf".contains(c) {
                DIGIT
            } else if c.is_ascii_lowercase() {
                DIGIT + 2.0
            } else {
                2.0 * DIGIT
            }
        })
        .sum()
}

/// One pane: the rows and columns it shows and its area.
pub(crate) struct Pane<'a> {
    pub rows: &'a [Line],
    pub cols: &'a [Line],
    pub area: Rect,
    pub clip: bool,
    /// [`Viewport::hair`] and [`Viewport::unit`].
    pub hair: f64,
    pub unit: f64,
    /// How much of the area lies around the cells (on paper: borders).
    pub edge: f64,
}

/// Builds what the view shows. `viewport.header_width` is replaced by what
/// the rows shown need (see [`Scene::header_width`]).
pub fn build(
    layout: &SheetLayout,
    viewport: &Viewport,
    cells: &mut dyn CellSource,
    selection: &SelectionView,
    guide: Option<ResizeGuide>,
) -> Scene {
    let rows = layout.visible_rows(viewport);
    let last_row = rows.lines().map(|l| l.index).max().unwrap_or(1);
    let header_width = if viewport.header_height > 0.0 {
        row_header_width(last_row)
    } else {
        0.0
    };
    let (hair, unit) = (viewport.hair, viewport.unit);
    let vp = Viewport {
        header_width,
        ..*viewport
    };
    let cols = layout.visible_cols(&vp);
    let mut items = Vec::with_capacity(64 + rows.scrolled.len() * cols.scrolled.len());

    let body = Rect::new(
        header_width,
        vp.header_height,
        (vp.width - header_width).max(0.0),
        (vp.height - vp.header_height).max(0.0),
    );
    let (sx, sy) = (cols.scroll_start, rows.scroll_start);
    let panes = [
        Pane {
            rows: &rows.scrolled,
            cols: &cols.scrolled,
            area: Rect::new(sx, sy, vp.width - sx, vp.height - sy),
            clip: false,
            hair,
            unit,
            edge: 0.0,
        },
        Pane {
            rows: &rows.frozen,
            cols: &cols.scrolled,
            area: Rect::new(sx, body.y, vp.width - sx, sy - body.y),
            clip: true,
            hair,
            unit,
            edge: 0.0,
        },
        Pane {
            rows: &rows.scrolled,
            cols: &cols.frozen,
            area: Rect::new(body.x, sy, sx - body.x, vp.height - sy),
            clip: true,
            hair,
            unit,
            edge: 0.0,
        },
        Pane {
            rows: &rows.frozen,
            cols: &cols.frozen,
            area: Rect::new(body.x, body.y, sx - body.x, sy - body.y),
            clip: true,
            hair,
            unit,
            edge: 0.0,
        },
    ];
    let merges = cells.merges();
    for pane in &panes {
        if pane.area.w <= 0.0 || pane.area.h <= 0.0 || pane.rows.is_empty() || pane.cols.is_empty()
        {
            continue;
        }
        draw_pane(&mut items, pane, cells, selection, layout, &merges);
    }

    if let Some(r) = selection.list_button {
        draw_button_face(&mut items, r);
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for (i, half) in ARROW.into_iter().enumerate() {
            draw_mark(&mut items, x, y - 1.0 + i as f64, half);
        }
    }
    if vp.header_height > 0.0 {
        draw_headers(&mut items, &vp, &rows, &cols, selection, layout);
    }

    // Frozen-pane lines.
    let mut frozen = Vec::new();
    if layout.frozen_rows > 0 && sy > body.y {
        frozen.push([0.0, sy - hair / 2.0, vp.width, sy - hair / 2.0]);
    }
    if layout.frozen_cols > 0 && sx > body.x {
        frozen.push([sx - hair / 2.0, 0.0, sx - hair / 2.0, vp.height]);
    }
    if !frozen.is_empty() {
        items.push(Item::Lines {
            role: Role::FrozenLine,
            width: hair,
            segments: frozen,
        });
    }

    match guide {
        Some(ResizeGuide::Column { x }) => items.push(Item::Lines {
            role: Role::ResizeGuide,
            width: hair,
            segments: vec![[x - hair / 2.0, 0.0, x - hair / 2.0, vp.height]],
        }),
        Some(ResizeGuide::Row { y }) => items.push(Item::Lines {
            role: Role::ResizeGuide,
            width: hair,
            segments: vec![[0.0, y - hair / 2.0, vp.width, y - hair / 2.0]],
        }),
        None => {}
    }

    Scene {
        items,
        header_width,
    }
}

/// Where line `index` starts in a pane (it may be outside the pane: a
/// merged area reaching past it).
fn line_pos(lines: &[Line], axis: &Axis, index: u32) -> f64 {
    match lines.first() {
        Some(first) => first.pos + axis.start(index) - axis.start(first.index),
        None => 0.0,
    }
}

pub(crate) fn draw_pane(
    items: &mut Vec<Item>,
    pane: &Pane<'_>,
    cells: &mut dyn CellSource,
    selection: &SelectionView,
    layout: &SheetLayout,
    merges: &[Block],
) {
    let area = pane.area;
    let hair = pane.hair;
    if pane.clip {
        items.push(Item::PushClip(area));
    }
    items.push(Item::Fill {
        rect: area,
        role: Role::Background,
    });

    // Gridlines: one line at the end of each row and column.
    let mut grid = Vec::with_capacity(pane.rows.len() + pane.cols.len());
    let (x0, x1) = (
        area.x,
        pane.cols.last().map_or(area.x, Line::end).min(area.right()),
    );
    let (y0, y1) = (
        area.y,
        pane.rows
            .last()
            .map_or(area.y, Line::end)
            .min(area.bottom()),
    );
    if !selection.hide_gridlines {
        for row in pane.rows {
            let y = row.end() - hair / 2.0;
            grid.push([x0, y, x1, y]);
        }
        for col in pane.cols {
            let x = col.end() - hair / 2.0;
            grid.push([x, y0, x, y1]);
        }
        items.push(Item::Lines {
            role: Role::Gridline,
            width: hair,
            segments: grid,
        });
    }

    // The merged areas this pane shows, and where.
    let (Some(r0), Some(r1), Some(c0), Some(c1)) = (
        pane.rows.first(),
        pane.rows.last(),
        pane.cols.first(),
        pane.cols.last(),
    ) else {
        return;
    };
    let shown: Vec<(Block, Rect)> = merges
        .iter()
        .filter(|m| {
            m.bottom >= r0.index && m.top <= r1.index && m.right >= c0.index && m.left <= c1.index
        })
        .map(|m| {
            let x0 = line_pos(pane.cols, &layout.cols, m.left);
            let x1 = line_pos(pane.cols, &layout.cols, m.right) + layout.cols.size(m.right);
            let y0 = line_pos(pane.rows, &layout.rows, m.top);
            let y1 = line_pos(pane.rows, &layout.rows, m.bottom) + layout.rows.size(m.bottom);
            (*m, Rect::new(x0, y0, x1 - x0, y1 - y0))
        })
        .collect();
    let merged = |row: u32, col: u32| shown.iter().any(|(m, _)| m.contains(row, col));

    // Each cell's fill and borders, row by row (none for merged cells).
    let ncols = pane.cols.len();
    let mut decor = Vec::with_capacity(pane.rows.len() * ncols);
    let mut any_decor = false;
    for row in pane.rows {
        for col in pane.cols {
            let d = if merged(row.index, col.index) {
                Decor::default()
            } else {
                cells.decor(row.index, col.index)
            };
            any_decor |= !d.is_plain();
            decor.push(d);
        }
    }
    let decor_at = |ri: usize, ci: usize| decor.get(ri * ncols + ci).copied().unwrap_or_default();

    // Fills, over the gridlines.
    if any_decor {
        for (ri, row) in pane.rows.iter().enumerate() {
            for (ci, col) in pane.cols.iter().enumerate() {
                if let Some(rgb) = decor_at(ri, ci).fill {
                    items.push(Item::Fill {
                        rect: Rect::new(col.pos, row.pos, col.size, row.size),
                        role: Role::Rgb(rgb),
                    });
                }
            }
        }
    }
    // Merged areas: one fill (or the background) over their inner lines.
    let mut merged_decor = Vec::with_capacity(shown.len());
    for (m, rect) in &shown {
        let d = cells.decor(m.top, m.left);
        match d.fill {
            Some(rgb) => items.push(Item::Fill {
                rect: *rect,
                role: Role::Rgb(rgb),
            }),
            None => items.push(Item::Fill {
                rect: Rect::new(rect.x, rect.y, rect.w - hair, rect.h - hair),
                role: Role::Background,
            }),
        }
        merged_decor.push(d);
    }

    if cells.has_bars() {
        for row in pane.rows {
            for col in pane.cols {
                if !merged(row.index, col.index)
                    && let Some(bar) = cells.bar(row.index, col.index)
                {
                    let rect = Rect::new(col.pos, row.pos, col.size, row.size);
                    draw_bar(items, &bar, rect);
                }
            }
        }
        for (m, rect) in &shown {
            if let Some(bar) = cells.bar(m.top, m.left) {
                draw_bar(items, &bar, *rect);
            }
        }
    }

    // Texts. One-line texts too wide run on over blank neighbours (right
    // of left-aligned text, left of right-aligned, both sides of centered).
    let mut texts = Vec::new();
    // Texts cut sideways, by clip: (left, right, top, bottom, items).
    let mut cut: Vec<(f64, f64, f64, f64, Vec<Item>)> = Vec::new();
    let last_col_end = c1.end();
    for (ri, row) in pane.rows.iter().enumerate() {
        for (ci, col) in pane.cols.iter().enumerate() {
            if !shown.is_empty() && merged(row.index, col.index) {
                continue;
            }
            let Some(cell) = cells.cell(row.index, col.index) else {
                continue;
            };
            let rect = Rect::new(col.pos, row.pos, col.size, row.size);
            let placed = lay_out_text(cells, row.index, col.index, cell, rect);
            if pane.edge > 0.0
                && (placed.right <= area.x + pane.edge || placed.left >= area.right() - pane.edge)
            {
                // A neighbour of the page that doesn't reach into it.
                continue;
            }
            let mut clip_start = rect.x;
            let mut clip_end = rect.right() - 1.0;
            let inside = |start: f64, end: f64| placed.left >= start && placed.right <= end;
            if !placed.clip && inside(clip_start, clip_end) {
                texts.extend(placed.items);
                continue;
            }
            if placed.spill {
                let blank = |c: u32| cells.is_blank(row.index, c) && !merged(row.index, c);
                let mut crossed = Vec::new();
                let mut i = ci;
                while placed.right > clip_end && i + 1 < ncols {
                    let next = pane.cols[i + 1];
                    if !blank(next.index) {
                        break;
                    }
                    crossed.push(i);
                    clip_end = next.end() - 1.0;
                    i += 1;
                }
                if placed.right > clip_end && i + 1 == ncols {
                    clip_end = last_col_end.max(area.right());
                }
                let mut i = ci;
                while placed.left < clip_start && i > 0 {
                    let prev = pane.cols[i - 1];
                    if !blank(prev.index) {
                        break;
                    }
                    crossed.push(i - 1);
                    clip_start = prev.pos;
                    i -= 1;
                }
                // Hide the gridlines the text runs over.
                for c in crossed {
                    let line = pane.cols[c];
                    texts.push(Item::Fill {
                        rect: Rect::new(line.end() - hair, row.pos, hair, row.size - hair),
                        role: decor_at(ri, c).fill.map_or(Role::Background, Role::Rgb),
                    });
                }
            }
            if !placed.clip && inside(clip_start, clip_end) {
                // The blank neighbours hold all of it.
                texts.extend(placed.items);
                continue;
            }
            if placed.clip {
                // Taller than its row: a clip of its own.
                let clip = Rect::new(clip_start, row.pos, clip_end - clip_start, row.size - 1.0);
                texts.push(Item::PushClip(clip));
                texts.extend(placed.items);
                texts.push(Item::PopClip);
                continue;
            }
            // Cut only sideways: texts cut at the same left and right (a
            // column) share one tall clip, as each clip is a Direct2D layer.
            let bottom = row.pos + row.size - 1.0;
            match cut
                .iter_mut()
                .find(|g| g.0 == clip_start && g.1 == clip_end)
            {
                Some(g) => {
                    g.2 = g.2.min(row.pos);
                    g.3 = g.3.max(bottom);
                    g.4.extend(placed.items);
                }
                None => cut.push((clip_start, clip_end, row.pos, bottom, placed.items)),
            }
        }
    }
    for (x0, x1, y0, y1, items) in cut {
        texts.push(Item::PushClip(Rect::new(x0, y0, x1 - x0, y1 - y0)));
        texts.extend(items);
        texts.push(Item::PopClip);
    }
    for (m, rect) in &shown {
        let Some(cell) = cells.cell(m.top, m.left) else {
            continue;
        };
        let placed = lay_out_text(cells, m.top, m.left, cell, *rect);
        texts.push(Item::PushClip(Rect::new(
            rect.x,
            rect.y,
            rect.w - 1.0,
            rect.h - 1.0,
        )));
        texts.extend(placed.items);
        texts.push(Item::PopClip);
    }
    items.append(&mut texts);

    // Borders, over texts.
    let mut borders = Borders::default();
    if any_decor {
        for (ri, row) in pane.rows.iter().enumerate() {
            for (ci, col) in pane.cols.iter().enumerate() {
                let d = decor_at(ri, ci);
                let rect = Rect::new(col.pos, row.pos, col.size, row.size);
                borders.add(&d, rect);
            }
        }
    }
    for (d, (_, rect)) in merged_decor.iter().zip(&shown) {
        borders.add(d, *rect);
    }
    borders.push_into(items);

    draw_breaks(items, pane, &selection.breaks, [x1, y1]);
    draw_buttons(items, pane, selection);
    draw_selection(items, pane, selection);
    if !selection.pictures.is_empty() {
        let by = (
            c0.pos - layout.cols.start(c0.index),
            r0.pos - layout.rows.start(r0.index),
        );
        crate::pictures::draw(items, &selection.pictures, &area, by, (hair, pane.unit));
    }

    if pane.clip {
        items.push(Item::PopClip);
    }
}

/// A button's arrow down: half the width of each 1-point line of it.
const ARROW: [f64; 4] = [3.5, 2.5, 1.5, 0.5];

fn draw_button_face(items: &mut Vec<Item>, r: Rect) {
    items.push(Item::Fill {
        rect: r,
        role: Role::Button,
    });
    items.push(Item::Outline {
        rect: r,
        role: Role::ButtonFrame,
        width: 1.0,
    });
}

/// A 1-point line of a button's mark, `half` wide on both sides of `x`:
/// triangles and funnels are made of them.
fn draw_mark(items: &mut Vec<Item>, x: f64, y: f64, half: f64) {
    items.push(Item::Fill {
        rect: Rect::new(x - half, y, 2.0 * half, 1.0),
        role: Role::ButtonMark,
    });
}

/// The filter buttons in this pane.
fn draw_buttons(items: &mut Vec<Item>, pane: &Pane<'_>, selection: &SelectionView) {
    for b in &selection.buttons {
        let line = |lines: &[Line], index| lines.iter().find(|l| l.index == index).copied();
        let (Some(row), Some(col)) = (line(pane.rows, b.row), line(pane.cols, b.col)) else {
            continue;
        };
        let r = filter_button_rect(Rect::new(col.pos, row.pos, col.size, row.size));
        if r.w < 6.0 || r.h < 6.0 {
            continue;
        }
        draw_button_face(items, r);
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let mut bar = |x: f64, y: f64, half: f64| draw_mark(items, x, y, half);
        if b.active {
            let x = if b.sorted.is_some() { cx + 2.0 } else { cx };
            for (i, half) in [4.5, 3.5, 2.5, 1.0, 1.0, 1.0, 1.0].into_iter().enumerate() {
                bar(x, cy - 3.0 + i as f64, half);
            }
        } else {
            let x = if b.sorted.is_some() { cx + 2.0 } else { cx };
            for (i, half) in ARROW.into_iter().enumerate() {
                bar(x, cy - 1.0 + i as f64, half);
            }
        }
        if let Some(descending) = b.sorted {
            // A small arrow at the left: up from the lowest, down from the
            // highest.
            let x = cx - 5.0;
            for i in 0..7 {
                bar(x, cy - 3.0 + f64::from(i), 0.5);
            }
            let (tip, wide) = if descending { (3.0, 2.0) } else { (-3.0, -2.0) };
            bar(x, cy + tip, 0.5);
            bar(x, cy + wide, 1.5);
        }
    }
}

/// `segments` with the horizontal and vertical ones on the same line that
/// touch or overlap joined into one: neighbouring cells' borders become a
/// single line, cheaper to draw and with unbroken dashes. Others (the
/// diagonals) stay as they are.
fn join_segments(mut segments: Vec<[f64; 4]>) -> Vec<[f64; 4]> {
    const EPS: f64 = 0.01;
    // (axis: 0 horizontal, 1 vertical, other; the fixed coordinate; start).
    let key = |s: &[f64; 4]| {
        if (s[1] - s[3]).abs() < EPS {
            (0, s[1], s[0].min(s[2]))
        } else if (s[0] - s[2]).abs() < EPS {
            (1, s[0], s[1].min(s[3]))
        } else {
            (2, s[0], s[1])
        }
    };
    segments.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0)
            .then(ka.1.total_cmp(&kb.1))
            .then(ka.2.total_cmp(&kb.2))
    });
    let mut out: Vec<[f64; 4]> = Vec::with_capacity(segments.len());
    for s in segments {
        let (axis, at, start) = key(&s);
        let end = match axis {
            0 => s[0].max(s[2]),
            1 => s[1].max(s[3]),
            _ => {
                out.push(s);
                continue;
            }
        };
        if let Some(last) = out.last_mut() {
            let (last_axis, last_at, _) = key(last);
            let last_end = if axis == 0 { last[2] } else { last[3] };
            if last_axis == axis && (last_at - at).abs() < EPS && start <= last_end + EPS {
                if axis == 0 {
                    last[2] = last_end.max(end);
                } else {
                    last[3] = last_end.max(end);
                }
                continue;
            }
        }
        out.push(if axis == 0 {
            [start, at, end, at]
        } else {
            [at, start, at, end]
        });
    }
    out
}

/// A data bar in the cell at `rect`, a little inside its edges as in
/// Excel.
fn draw_bar(items: &mut Vec<Item>, bar: &Bar, rect: Rect) {
    let room = Rect::new(rect.x + 1.0, rect.y + 1.0, rect.w - 4.0, rect.h - 4.0);
    if room.w <= 0.0 || room.h <= 0.0 {
        return;
    }
    let at = |share: f64| room.x + share * room.w;
    let body = Rect::new(at(bar.from), room.y, at(bar.to) - at(bar.from), room.h);
    if body.w >= 0.5 {
        let role = Role::Rgb(bar.color);
        items.push(if bar.gradient {
            Item::Fade {
                rect: body,
                role,
                leftward: bar.leftward,
            }
        } else {
            Item::Fill { rect: body, role }
        });
        if let Some(rgb) = bar.border {
            items.push(Item::Outline {
                rect: body,
                role: Role::Rgb(rgb),
                width: 1.0,
            });
        }
    }
    if let Some((share, rgb)) = bar.axis {
        let x = at(share).round() - 0.5;
        items.push(Item::Strokes {
            // Black follows the appearance, as borders do.
            role: if rgb == 0 {
                Role::CellText
            } else {
                Role::Rgb(rgb)
            },
            width: 1.0,
            dash: &[3.0, 1.0],
            segments: vec![[x, rect.y, x, rect.bottom() - 1.0]],
        });
    }
}

/// Border lines grouped by style and color, each group stroked once.
#[derive(Default)]
struct Borders {
    groups: Vec<(BorderKey, Vec<[f64; 4]>)>,
}

/// A border group: its line style and color (`None`: automatic).
type BorderKey = (LineKind, Option<u32>);

impl Borders {
    fn line(&mut self, kind: LineKind, rgb: Option<u32>, seg: [f64; 4]) {
        match self.groups.iter_mut().find(|(k, _)| *k == (kind, rgb)) {
            Some((_, segs)) => segs.push(seg),
            None => self.groups.push(((kind, rgb), vec![seg])),
        }
    }

    /// The sides of a cell (or merged area) at `rect`, on the gridlines.
    fn add(&mut self, d: &Decor, rect: Rect) {
        let (l, t) = (rect.x - 0.5, rect.y - 0.5);
        let (r, b) = (rect.right() - 0.5, rect.bottom() - 0.5);
        let sides = [
            [l, rect.y - 1.0, l, rect.bottom()],
            [rect.x - 1.0, t, rect.right(), t],
            [r, rect.y - 1.0, r, rect.bottom()],
            [rect.x - 1.0, b, rect.right(), b],
        ];
        for (i, edge) in d.edges.iter().enumerate() {
            let Some(s) = edge else { continue };
            let seg = sides[i];
            if s.kind == LineKind::Double {
                // Two thin lines, one each side of the gridline.
                let vertical = i % 2 == 0;
                for off in [-1.0, 1.0] {
                    let moved = if vertical {
                        [seg[0] + off, seg[1], seg[2] + off, seg[3]]
                    } else {
                        [seg[0], seg[1] + off, seg[2], seg[3] + off]
                    };
                    self.line(LineKind::Thin, s.rgb, moved);
                }
            } else {
                self.line(s.kind, s.rgb, seg);
            }
        }
        if let Some((s, up, down)) = d.diagonal {
            let kind = if s.kind == LineKind::Double {
                LineKind::Thin
            } else {
                s.kind
            };
            if up {
                self.line(kind, s.rgb, [rect.x, rect.bottom(), rect.right(), rect.y]);
            }
            if down {
                self.line(kind, s.rgb, [rect.x, rect.y, rect.right(), rect.bottom()]);
            }
        }
    }

    fn push_into(self, items: &mut Vec<Item>) {
        for ((kind, rgb), segments) in self.groups {
            items.push(Item::Strokes {
                role: rgb.map_or(Role::CellText, Role::Rgb),
                width: kind.width(),
                dash: kind.dash(),
                segments: join_segments(segments),
            });
        }
    }
}

/// A cell's text laid out in its rectangle.
struct Placed {
    items: Vec<Item>,
    /// Where the text's ink starts and ends (one-line texts).
    left: f64,
    right: f64,
    /// It needs clipping.
    clip: bool,
    /// It may run on over blank neighbours.
    spill: bool,
}

/// The bottom of line `i`'s em box, of `n` lines aligned `v` in `rect`.
fn em_bottom(rect: Rect, v: VAlign, n: usize, i: usize, (size, line): (f64, f64)) -> f64 {
    let lh = line_height(size) * line;
    let total = lh * n as f64;
    let top = match v {
        VAlign::Top => rect.y,
        VAlign::Center => rect.y + (rect.h - 1.0 - total) / 2.0,
        VAlign::Bottom => rect.bottom() - 1.0 - total,
    };
    top + lh * (i + 1) as f64 - size / DEFAULT_FONT_SIZE
}

/// `text` broken into lines no wider than `room`: at spaces, and inside
/// words longer than a line; line breaks kept.
pub fn wrap_lines(text: &str, room: f64, width: &mut dyn FnMut(&str) -> f64) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches('\r');
        let mut line = String::new();
        for word in para.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if width(&candidate) <= room || line.is_empty() && word.is_empty() {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A word wider than the line is cut where it must be.
            let mut rest = word;
            while !rest.is_empty() && width(rest) > room {
                let mut cut = rest.len();
                for (i, _) in rest.char_indices().rev() {
                    if i > 0 && width(&rest[..i]) <= room {
                        cut = i;
                        break;
                    }
                }
                if cut == rest.len() {
                    // Not even one character fits: one per line.
                    cut = rest.chars().next().map_or(rest.len(), char::len_utf8);
                }
                lines.push(rest[..cut].to_owned());
                rest = &rest[cut..];
            }
            line = rest.to_owned();
        }
        lines.push(line);
    }
    lines
}

/// Whether Excel still shows a number `w` wide, with digits `digit` wide, in
/// `room` view points (the column less the indent) instead of `####`: it
/// counts digits in whole pixels and keeps `2 * ceil(digit / 4) + 1` free
/// (asked of Excel for 8 fonts and sizes, 2 to 7 digits).
fn number_fits(w: f64, digit: f64, room: f64) -> bool {
    if digit <= 0.0 {
        return w <= room;
    }
    let whole = digit.round().max(1.0);
    w * whole / digit + 2.0 * (whole / 4.0).ceil() + 1.0 <= room
}

/// Lays out `cell`'s text in `rect` (a cell or a merged area).
fn lay_out_text(
    cells: &mut dyn CellSource,
    row: u32,
    col: u32,
    cell: CellText,
    rect: Rect,
) -> Placed {
    let look = cell.look;
    let role = match look.color {
        None => Role::CellText,
        Some(rgb) if look.on_fill => Role::Rgb(rgb),
        Some(rgb) => Role::FontRgb(rgb),
    };
    let around = cells.room();
    let room = (rect.w - around.free - look.indent).max(0.0);
    let mut out = Vec::new();

    if look.rotation != 0 {
        rotated_text(&mut out, cells, &cell, rect, role);
        return Placed {
            items: out,
            left: rect.x,
            right: rect.right(),
            clip: true,
            spill: false,
        };
    }

    let mut size = look.size;
    let plain_font = look.font == 0 && (look.size - DEFAULT_FONT_SIZE).abs() < 0.01;
    let width = |cells: &mut dyn CellSource, t: &str| cells.text_width(t, &look);

    if look.wrap && !cell.number {
        let lines = wrap_lines(&cell.text, room, &mut |t| width(cells, t));
        let n = lines.len();
        for (i, line) in lines.into_iter().enumerate() {
            let w = width(cells, &line);
            let (x, align) = anchor(rect, cell.align, look.indent, &around);
            let y = em_bottom(rect, look.v_align, n, i, (size, around.line));
            decorate(&mut out, &look, size, role, text_left(x, align, w), w, y);
            out.push(Item::Text {
                text: line,
                x,
                y,
                align,
                role,
                font: Some((look.font, size)),
            });
        }
        return Placed {
            items: out,
            left: rect.x,
            right: rect.right(),
            clip: true,
            spill: false,
        };
    }

    let mut text = cell.text.replace(['\n', '\r'], "");
    let mut align = cell.align;
    let mut too_wide = false;
    let mut w;
    if let Some((at, ch)) = cell.fill.filter(|(at, _)| text.is_char_boundary(*at)) {
        // A `*x` fill: as many `x` as the cell has room for.
        w = width(cells, &text);
        let one = width(cells, &ch.to_string()).max(0.5);
        if w <= room {
            let n = ((room - w) / one).floor() as usize;
            text.insert_str(at, &ch.to_string().repeat(n));
            w += one * n as f64;
            align = Align::Left;
        } else {
            too_wide = true;
        }
    } else if align == Align::Fill {
        let one = width(cells, &text);
        let n = if one > 0.0 {
            (room / one).floor().max(1.0) as usize
        } else {
            1
        };
        text = text.repeat(n);
        w = one * n as f64;
        align = Align::Left;
    } else {
        // Most texts are short enough to need no measuring.
        let surely = width_bound(&text, &look) <= room;
        w = if surely { 0.0 } else { width(cells, &text) };
        too_wide = !surely && w > room;
        if too_wide && cell.number {
            let digit = width(cells, "0");
            too_wide = !number_fits(w, digit, rect.w - look.indent);
        }
    }

    let mut spill = false;
    if too_wide {
        if cell.number {
            // A General number takes fewer digits; any other is ####.
            let mut fitted = None;
            let mut chars = text.chars().count();
            let digit = width(cells, "0");
            while chars > 1 {
                chars -= 1;
                let Some(shorter) = cells.fit_number(row, col, chars) else {
                    break;
                };
                let sw = width(cells, &shorter);
                if number_fits(sw, digit, rect.w - look.indent) {
                    fitted = Some((shorter, sw));
                    break;
                }
            }
            match fitted {
                Some((t, sw)) => {
                    text = t;
                    w = sw;
                }
                None => {
                    let one = width(cells, "#").max(0.5);
                    let n = (room / one).floor().max(1.0) as usize;
                    text = "#".repeat(n);
                    w = one * n as f64;
                }
            }
        } else if look.shrink && w > 0.0 {
            size = (size * room / w).max(1.0);
            w = room;
        } else {
            spill = true;
        }
    }
    let (mut x, align) = anchor(rect, align, look.indent, &around);
    if cell.number && w > room && align != Align::Center {
        // It just fits: what is left is shared between its sides.
        let free = ((rect.w - 1.0 - look.indent - w) / 2.0).max(0.0);
        x = match align {
            Align::Right => rect.right() - 1.0 - look.indent - free,
            _ => rect.x + look.indent + free,
        };
    }
    let y = em_bottom(rect, look.v_align, 1, 0, (size, around.line));
    let left = text_left(x, align, w);
    decorate(&mut out, &look, size, role, left, w, y);
    out.push(Item::Text {
        text,
        x,
        y,
        align,
        role,
        font: (!plain_font || size != look.size).then_some((look.font, size)),
    });
    Placed {
        items: out,
        left,
        right: left + w,
        // Sideways overflow is judged from `left`/`right` by the caller (a
        // clip is a Direct2D layer: only where text really runs past).
        clip: size > rect.h,
        spill,
    }
}

/// Where a text is drawn from, and how it hangs on that point.
fn anchor(rect: Rect, align: Align, indent: f64, around: &CellRoom) -> (f64, Align) {
    match align {
        Align::Left | Align::Fill => (rect.x + around.left + indent, Align::Left),
        Align::Right => (rect.right() - around.right - indent, Align::Right),
        Align::Center => (
            rect.x + around.left + (rect.w - around.free) / 2.0,
            Align::Center,
        ),
    }
}

fn text_left(x: f64, align: Align, w: f64) -> f64 {
    match align {
        Align::Left | Align::Fill => x,
        Align::Center => x - w / 2.0,
        Align::Right => x - w,
    }
}

/// Underline and strikethrough under (through) a text from `left`, `w`
/// wide, whose em box ends at `y`.
fn decorate(
    out: &mut Vec<Item>,
    look: &TextLook,
    size: f64,
    role: Role,
    left: f64,
    w: f64,
    y: f64,
) {
    if w <= 0.0 || look.underline == 0 && !look.strike {
        return;
    }
    let baseline = y - 0.22 * size;
    let mut segments = Vec::new();
    if look.underline > 0 {
        let u = (baseline + 1.0).round() + 0.5;
        segments.push([left, u, left + w, u]);
        if look.underline > 1 {
            segments.push([left, u + 2.0, left + w, u + 2.0]);
        }
    }
    if look.strike {
        let s = (baseline - 0.3 * size).round() + 0.5;
        segments.push([left, s, left + w, s]);
    }
    out.push(Item::Lines {
        role,
        width: 1.0,
        segments,
    });
}

/// Rotated text: turned around the cell's middle; stacked text (255) one
/// character per line.
fn rotated_text(
    out: &mut Vec<Item>,
    cells: &mut dyn CellSource,
    cell: &CellText,
    rect: Rect,
    role: Role,
) {
    let look = cell.look;
    let size = look.size;
    let text = cell.text.replace(['\n', '\r'], "");
    let cx = rect.x + rect.w / 2.0;
    if look.rotation == 255 {
        let chars: Vec<String> = text.chars().map(String::from).collect();
        let n = chars.len();
        for (i, ch) in chars.into_iter().enumerate() {
            out.push(Item::Text {
                text: ch,
                x: cx,
                y: em_bottom(rect, look.v_align, n, i, (size, 1.0)),
                align: Align::Center,
                role,
                font: Some((look.font, size)),
            });
        }
        return;
    }
    let cy = rect.y + rect.h / 2.0;
    let w = cells.text_width(&text, &look);
    out.push(Item::PushRotate {
        x: cx,
        y: cy,
        degrees: f64::from(look.rotation),
    });
    decorate(out, &look, size, role, cx - w / 2.0, w, cy + size / 2.0);
    out.push(Item::Text {
        text,
        x: cx,
        y: cy + size / 2.0,
        align: Align::Center,
        role,
        font: Some((look.font, size)),
    });
    out.push(Item::PopClip);
}

/// The pane rectangle of `block`, or `None` when the pane shows none of it.
fn block_rect(block: &Block, pane: &Pane<'_>) -> Option<Rect> {
    let span = |lines: &[Line], first: u32, last: u32| {
        let shown: Vec<&Line> = lines
            .iter()
            .filter(|l| l.index >= first && l.index <= last)
            .collect();
        let start = shown.first()?;
        let end = shown.last()?;
        Some((start.pos, end.end()))
    };
    // Blocks reaching past the pane's first or last line extend past it.
    let (rows_first, rows_last) = (pane.rows.first()?.index, pane.rows.last()?.index);
    let (cols_first, cols_last) = (pane.cols.first()?.index, pane.cols.last()?.index);
    if block.bottom < rows_first
        || block.top > rows_last
        || block.right < cols_first
        || block.left > cols_last
    {
        return None;
    }
    let (y0, y1) = span(pane.rows, block.top, block.bottom)?;
    let (x0, x1) = span(pane.cols, block.left, block.right)?;
    let y0 = if block.top < rows_first {
        pane.area.y - 4.0
    } else {
        y0
    };
    let x0 = if block.left < cols_first {
        pane.area.x - 4.0
    } else {
        x0
    };
    let y1 = if block.bottom > rows_last {
        pane.area.bottom() + 4.0
    } else {
        y1
    };
    let x1 = if block.right > cols_last {
        pane.area.right() + 4.0
    } else {
        x1
    };
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

fn draw_selection(items: &mut Vec<Item>, pane: &Pane<'_>, selection: &SelectionView) {
    let (ar, ac) = selection.active;
    let hair = pane.hair;
    // Just outside the cells, over the gridlines before them.
    let around = |r: &Rect| Rect::new(r.x - hair, r.y - hair, r.w + hair, r.h + hair);
    let active_line = |lines: &[Line], index: u32| lines.iter().find(|l| l.index == index).copied();
    let active = match (active_line(pane.rows, ar), active_line(pane.cols, ac)) {
        (Some(r), Some(c)) => Some(Rect::new(c.pos, r.pos, c.size, r.size)),
        _ => None,
    };
    let single_cell = selection.blocks.len() == 1
        && selection.blocks[0]
            == Block {
                top: ar,
                left: ac,
                bottom: ar,
                right: ac,
            };
    for block in &selection.blocks {
        let Some(rect) = block_rect(block, pane) else {
            continue;
        };
        if single_cell {
            continue;
        }
        // Tint the block, leaving the active cell clear.
        match active.filter(|_| block.contains(ar, ac)) {
            Some(hole) => {
                let parts = [
                    Rect::new(rect.x, rect.y, rect.w, hole.y - rect.y),
                    Rect::new(rect.x, hole.bottom(), rect.w, rect.bottom() - hole.bottom()),
                    Rect::new(rect.x, hole.y, hole.x - rect.x, hole.h),
                    Rect::new(hole.right(), hole.y, rect.right() - hole.right(), hole.h),
                ];
                for part in parts.into_iter().filter(|p| p.w > 0.0 && p.h > 0.0) {
                    items.push(Item::Fill {
                        rect: part,
                        role: Role::SelectionTint,
                    });
                }
            }
            None => items.push(Item::Fill {
                rect,
                role: Role::SelectionTint,
            }),
        }
    }
    if selection.blocks.len() == 1 {
        // One block: a thick border around it, and the fill handle at its
        // bottom-right corner when that is in this pane.
        let block = &selection.blocks[0];
        if let Some(rect) = block_rect(block, pane) {
            items.push(Item::Outline {
                rect: around(&rect),
                role: Role::SelectionBorder,
                width: 2.0 * hair,
            });
            let corner_shown = pane.rows.last().is_some_and(|l| l.index >= block.bottom)
                && pane.cols.last().is_some_and(|l| l.index >= block.right);
            if selection.fill_handle && corner_shown {
                let (x, y) = (rect.right(), rect.bottom());
                let (h, edge) = (FILL_HANDLE * pane.unit, pane.unit);
                items.push(Item::Fill {
                    rect: Rect::new(
                        x - h / 2.0 - edge,
                        y - h / 2.0 - edge,
                        h + 2.0 * edge,
                        h + 2.0 * edge,
                    ),
                    role: Role::Background,
                });
                items.push(Item::Fill {
                    rect: Rect::new(x - h / 2.0, y - h / 2.0, h, h),
                    role: Role::SelectionBorder,
                });
            }
        }
    } else if let Some(cell) = active.filter(|_| !selection.blocks.is_empty()) {
        // Several blocks: a thin border around the active cell.
        items.push(Item::Outline {
            rect: around(&cell),
            role: Role::SelectionBorder,
            width: hair,
        });
    }
    for r in &selection.refs {
        if let Some(rect) = block_rect(&r.block, pane) {
            items.push(Item::Outline {
                rect: around(&rect),
                role: Role::Reference(r.color),
                width: if r.pointed { 2.0 * hair } else { hair },
            });
        }
    }
    if let Some(rect) = selection.fill_preview.and_then(|b| block_rect(&b, pane)) {
        let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right() - 1.0, rect.bottom() - 1.0);
        items.push(Item::Strokes {
            role: Role::FrozenLine,
            width: 1.0,
            dash: &[3.0, 3.0],
            segments: vec![
                [x0, y0, x1, y0],
                [x1, y0, x1, y1],
                [x1, y1, x0, y1],
                [x0, y1, x0, y0],
            ],
        });
    }
    if let Some(rect) = selection.copied.and_then(|b| block_rect(&b, pane)) {
        items.push(Item::Ants {
            rect: around(&rect),
        });
    }
}

/// How a header line relates to the selection.
fn header_state(selection: &SelectionView, index: u32, is_col: bool, layout: &SheetLayout) -> Role {
    let mut touched = false;
    for b in &selection.blocks {
        let (first, last, whole) = if is_col {
            (
                b.left,
                b.right,
                b.top == 1 && b.bottom == layout.rows.count(),
            )
        } else {
            (
                b.top,
                b.bottom,
                b.left == 1 && b.right == layout.cols.count(),
            )
        };
        if (first..=last).contains(&index) {
            if whole {
                return Role::HeaderFull;
            }
            touched = true;
        }
    }
    if touched {
        Role::HeaderSelected
    } else {
        Role::Header
    }
}

fn draw_headers(
    items: &mut Vec<Item>,
    vp: &Viewport,
    rows: &Span,
    cols: &Span,
    selection: &SelectionView,
    layout: &SheetLayout,
) {
    let (hw, hh) = (vp.header_width, vp.header_height);
    let half = vp.hair / 2.0;
    // Column letters: scrolled first, frozen over them.
    let mut lines = Vec::new();
    let col_parts = [
        (
            &cols.scrolled,
            Rect::new(cols.scroll_start, 0.0, vp.width - cols.scroll_start, hh),
        ),
        (&cols.frozen, Rect::new(hw, 0.0, cols.scroll_start - hw, hh)),
    ];
    for (part, area) in col_parts {
        if area.w <= 0.0 || area.h <= 0.0 {
            continue;
        }
        items.push(Item::PushClip(area));
        items.push(Item::Fill {
            rect: area,
            role: Role::Header,
        });
        for col in part.iter() {
            let role = header_state(selection, col.index, true, layout);
            let rect = Rect::new(col.pos, 0.0, col.size, hh);
            if role != Role::Header {
                items.push(Item::Fill { rect, role });
                items.push(Item::Fill {
                    rect: Rect::new(col.pos, hh - 2.0, col.size, 2.0),
                    role: Role::HeaderAccent,
                });
            }
            lines.push([col.end() - half, 0.0, col.end() - half, hh]);
            items.push(Item::Text {
                text: column_letters(col.index),
                x: col.pos + col.size / 2.0,
                y: hh - 2.0,
                align: Align::Center,
                role: header_text_role(role),
                font: None,
            });
        }
        items.push(Item::PopClip);
    }
    // Row numbers.
    let row_parts = [
        (
            &rows.scrolled,
            Rect::new(0.0, rows.scroll_start, hw, vp.height - rows.scroll_start),
        ),
        (&rows.frozen, Rect::new(0.0, hh, hw, rows.scroll_start - hh)),
    ];
    for (part, area) in row_parts {
        if area.w <= 0.0 || area.h <= 0.0 {
            continue;
        }
        items.push(Item::PushClip(area));
        items.push(Item::Fill {
            rect: area,
            role: Role::Header,
        });
        for row in part.iter() {
            let role = header_state(selection, row.index, false, layout);
            let rect = Rect::new(0.0, row.pos, hw, row.size);
            if role != Role::Header {
                items.push(Item::Fill { rect, role });
                items.push(Item::Fill {
                    rect: Rect::new(hw - 2.0, row.pos, 2.0, row.size),
                    role: Role::HeaderAccent,
                });
            }
            lines.push([0.0, row.end() - half, hw, row.end() - half]);
            items.push(Item::Text {
                text: row.index.to_string(),
                x: hw / 2.0,
                y: row.end() - 2.0,
                align: Align::Center,
                role: match selection.filtered {
                    Some((a, b)) if (a..=b).contains(&row.index) => Role::HeaderTextFiltered,
                    _ => header_text_role(role),
                },
                font: None,
            });
        }
        items.push(Item::PopClip);
    }
    // Corner, and the lines closing the bands.
    items.push(Item::Fill {
        rect: Rect::new(0.0, 0.0, hw, hh),
        role: Role::Header,
    });
    lines.push([0.0, hh - half, vp.width, hh - half]);
    lines.push([hw - half, 0.0, hw - half, vp.height]);
    items.push(Item::Lines {
        role: Role::HeaderLine,
        width: vp.hair,
        segments: lines,
    });
}

fn header_text_role(role: Role) -> Role {
    if role == Role::Header {
        Role::HeaderText
    } else {
        Role::HeaderTextSelected
    }
}

/// Column letters (1 → `A`); a copy of `sg_core::address::column_name`,
/// which this crate can't depend on.
fn column_letters(mut col: u32) -> String {
    let mut letters = [0u8; 4];
    let mut n = 0;
    while col > 0 && n < letters.len() {
        // < 26, so the cast is exact.
        letters[n] = b'A' + ((col - 1) % 26) as u8;
        col = (col - 1) / 26;
        n += 1;
    }
    letters[..n].reverse();
    String::from_utf8_lossy(&letters[..n]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn touching_border_segments_join() {
        let joined = join_segments(vec![
            [0.0, 9.5, 21.0, 9.5],
            [20.0, 9.5, 41.0, 9.5],
            [50.0, 9.5, 60.0, 9.5],
            [5.5, 0.0, 5.5, 20.0],
            [5.5, 19.0, 5.5, 40.0],
            [0.0, 0.0, 10.0, 10.0],
        ]);
        assert_eq!(
            joined,
            vec![
                [0.0, 9.5, 41.0, 9.5],
                [50.0, 9.5, 60.0, 9.5],
                [5.5, 0.0, 5.5, 40.0],
                [0.0, 0.0, 10.0, 10.0],
            ]
        );
    }

    struct Cells {
        map: HashMap<(u32, u32), CellText>,
        decor: HashMap<(u32, u32), Decor>,
        merges: Vec<Block>,
        measured: usize,
    }

    impl Cells {
        fn new(cells: &[(u32, u32, &str, Align)]) -> Self {
            Self {
                map: cells
                    .iter()
                    .map(|&(r, c, t, align)| ((r, c), CellText::plain(t, align)))
                    .collect(),
                decor: HashMap::new(),
                merges: Vec::new(),
                measured: 0,
            }
        }
    }

    impl CellSource for Cells {
        fn cell(&self, row: u32, col: u32) -> Option<CellText> {
            self.map.get(&(row, col)).cloned()
        }

        fn text_width(&mut self, text: &str, look: &TextLook) -> f64 {
            self.measured += 1;
            text.chars().count() as f64 * 6.0 * look.size / DEFAULT_FONT_SIZE
        }

        fn decor(&self, row: u32, col: u32) -> Decor {
            self.decor.get(&(row, col)).copied().unwrap_or_default()
        }

        fn merges(&self) -> Vec<Block> {
            self.merges.clone()
        }

        fn fit_number(&mut self, _row: u32, _col: u32, chars: usize) -> Option<String> {
            (chars >= 3).then(|| "1.5E+10".chars().take(chars).collect())
        }
    }

    fn layout() -> SheetLayout {
        SheetLayout::new(1_048_576, 16_384, 20.0, 64.0)
    }

    fn vp() -> Viewport {
        Viewport {
            width: 400.0,
            height: 200.0,
            header_width: 0.0,
            header_height: 20.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            ..Viewport::default()
        }
    }

    fn one_cell(row: u32, col: u32) -> SelectionView {
        SelectionView {
            blocks: vec![Block {
                top: row,
                left: col,
                bottom: row,
                right: col,
            }],
            active: (row, col),
            refs: Vec::new(),
            ..SelectionView::default()
        }
    }

    fn texts(scene: &Scene) -> Vec<(&str, f64, f64)> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text {
                    text,
                    x,
                    y,
                    role: Role::CellText,
                    ..
                } => Some((text.as_str(), *x, *y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn row_header_grows_with_the_numbers() {
        assert_eq!(row_header_width(1), 3.0 * 7.0 + 12.0);
        assert_eq!(row_header_width(999), 3.0 * 7.0 + 12.0);
        assert_eq!(row_header_width(1000), 4.0 * 7.0 + 12.0);
        assert_eq!(row_header_width(1_048_576), 7.0 * 7.0 + 12.0);
    }

    #[test]
    fn column_letters_match_excel() {
        assert_eq!(column_letters(1), "A");
        assert_eq!(column_letters(28), "AB");
        assert_eq!(column_letters(16_384), "XFD");
    }

    #[test]
    fn places_cell_texts_by_alignment() {
        let mut cells = Cells::new(&[(1, 1, "abc", Align::Left), (2, 1, "42", Align::Right)]);
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(1, 1), None);
        let hw = scene.header_width;
        assert_eq!(
            texts(&scene),
            vec![
                ("abc", hw + CELL_PADDING, 38.0),
                ("42", hw + 63.0 - CELL_PADDING, 58.0)
            ]
        );
        // Short texts are never measured.
        assert_eq!(cells.measured, 0);
    }

    #[test]
    fn long_text_runs_over_blank_cells_and_stops_at_the_next_value() {
        // 38 characters (228 wide) don't fit in A to C (191).
        let long = "a long piece of text running on and on";
        let mut cells = Cells::new(&[(1, 1, long, Align::Left), (1, 4, "x", Align::Left)]);
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(5, 5), None);
        let hw = scene.header_width;
        // Clipped where column C ends (column D holds a value).
        let clip = scene.items.iter().find_map(|i| match i {
            Item::PushClip(r) if r.y == 20.0 && r.x == hw => Some(*r),
            _ => None,
        });
        assert_eq!(clip.map(|r| r.right()), Some(hw + 3.0 * 64.0 - 1.0));
    }

    #[test]
    fn texts_cut_in_one_column_share_a_clip() {
        // Three long texts in A, each stopped by a value in B.
        let long = "a long piece of text cut short";
        let mut cells = Cells::new(&[
            (1, 1, long, Align::Left),
            (1, 2, "x", Align::Left),
            (2, 1, long, Align::Left),
            (2, 2, "x", Align::Left),
            (3, 1, long, Align::Left),
            (3, 2, "x", Align::Left),
        ]);
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(5, 5), None);
        let hw = scene.header_width;
        let clips: Vec<Rect> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::PushClip(r) if r.x == hw && r.y >= 20.0 && r.h < 100.0 => Some(*r),
                _ => None,
            })
            .collect();
        assert_eq!(clips, vec![Rect::new(hw, 20.0, 63.0, 59.0)]);
        assert_eq!(texts(&scene).iter().filter(|t| t.0 == long).count(), 3);
    }

    #[test]
    fn the_active_cell_is_not_tinted() {
        let mut cells = Cells::new(&[]);
        let sel = SelectionView {
            blocks: vec![Block {
                top: 1,
                left: 1,
                bottom: 3,
                right: 3,
            }],
            active: (2, 2),
            refs: Vec::new(),
            ..SelectionView::default()
        };
        let scene = build(&layout(), &vp(), &mut cells, &sel, None);
        let tints: Vec<Rect> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Fill {
                    rect,
                    role: Role::SelectionTint,
                } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(tints.len(), 4);
        let hw = scene.header_width;
        let active_center = (hw + 64.0 + 32.0, 20.0 + 20.0 + 10.0);
        assert!(
            tints
                .iter()
                .all(|r| !r.contains(active_center.0, active_center.1))
        );
        let area: f64 = tints.iter().map(|r| r.w * r.h).sum();
        assert_eq!(area, 3.0 * 64.0 * 3.0 * 20.0 - 64.0 * 20.0);
        assert!(
            scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Outline { width, .. } if *width == 2.0))
        );
    }

    #[test]
    fn without_a_block_no_cell_is_outlined() {
        // While a picture is selected.
        let sel = SelectionView {
            active: (2, 2),
            ..SelectionView::default()
        };
        let scene = build(&layout(), &vp(), &mut Cells::new(&[]), &sel, None);
        assert!(
            !scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Outline { .. }))
        );
    }

    #[test]
    fn the_list_button_is_drawn_under_the_headers() {
        let mut cells = Cells::new(&[]);
        let button = Rect::new(100.0, 40.0, 17.0, 17.0);
        let sel = SelectionView {
            active: (1, 1),
            list_button: Some(button),
            ..SelectionView::default()
        };
        let with = build(&layout(), &vp(), &mut cells, &sel, None).items;
        let plain = SelectionView {
            list_button: None,
            ..sel
        };
        let without = build(&layout(), &vp(), &mut cells, &plain, None).items;
        assert!(with.len() > without.len());
        let face = with
            .iter()
            .position(|i| matches!(i, Item::Fill { rect, .. } if rect.x >= 99.0 && rect.w <= 17.5 && rect.y >= 39.0 && rect.h <= 17.5));
        let header = with
            .iter()
            .position(|i| matches!(i, Item::Text { text, .. } if text == "A"));
        assert!(face.is_some() && face < header, "{face:?} {header:?}");
    }

    #[test]
    fn selected_headers_are_highlighted() {
        let mut cells = Cells::new(&[]);
        let sel = SelectionView {
            blocks: vec![Block {
                top: 1,
                left: 2,
                bottom: 1_048_576,
                right: 2,
            }],
            active: (1, 2),
            refs: Vec::new(),
            ..SelectionView::default()
        };
        let scene = build(&layout(), &vp(), &mut cells, &sel, None);
        let header_text = |label: &str| {
            scene.items.iter().find_map(|i| match i {
                Item::Text { text, role, .. } if text == label => Some(*role),
                _ => None,
            })
        };
        assert_eq!(header_text("B"), Some(Role::HeaderTextSelected));
        assert_eq!(header_text("A"), Some(Role::HeaderText));
        assert_eq!(header_text("1"), Some(Role::HeaderTextSelected));
        assert!(scene.items.iter().any(|i| matches!(
            i,
            Item::Fill {
                role: Role::HeaderFull,
                ..
            }
        )));
    }

    #[test]
    fn frozen_panes_are_clipped_and_lined() {
        let mut l = layout();
        l.frozen_rows = 1;
        l.frozen_cols = 1;
        let mut cells = Cells::new(&[(1, 1, "corner", Align::Left), (30, 30, "far", Align::Left)]);
        let view = Viewport {
            scroll_y: 560.0,
            scroll_x: 64.0 * 27.0,
            ..vp()
        };
        let scene = build(&l, &view, &mut cells, &one_cell(30, 30), None);
        let shown: Vec<&str> = texts(&scene).iter().map(|t| t.0).collect();
        assert!(shown.contains(&"corner"));
        assert!(shown.contains(&"far"));
        let frozen_lines = scene.items.iter().find_map(|i| match i {
            Item::Lines {
                role: Role::FrozenLine,
                segments,
                ..
            } => Some(segments.len()),
            _ => None,
        });
        assert_eq!(frozen_lines, Some(2));
        let clips = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::PushClip(_)))
            .count();
        let pops = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::PopClip))
            .count();
        assert_eq!(clips, pops);
    }

    #[test]
    fn formula_references_are_outlined() {
        let mut cells = Cells::new(&[]);
        let mut sel = one_cell(1, 1);
        let block = Block {
            top: 2,
            left: 2,
            bottom: 3,
            right: 3,
        };
        sel.refs = vec![
            RefOutline {
                block,
                color: 0,
                pointed: false,
            },
            RefOutline {
                block: Block {
                    top: 5_000,
                    left: 1,
                    bottom: 5_000,
                    right: 1,
                },
                color: 1,
                pointed: true,
            },
        ];
        let scene = build(&layout(), &vp(), &mut cells, &sel, None);
        let outlines: Vec<(Role, f64)> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Outline {
                    role: role @ Role::Reference(_),
                    width,
                    ..
                } => Some((*role, *width)),
                _ => None,
            })
            .collect();
        // The second is off screen.
        assert_eq!(outlines, vec![(Role::Reference(0), 1.0)]);
    }

    #[test]
    fn resize_guide_is_drawn() {
        let mut cells = Cells::new(&[]);
        let scene = build(
            &layout(),
            &vp(),
            &mut cells,
            &one_cell(1, 1),
            Some(ResizeGuide::Column { x: 150.0 }),
        );
        assert!(scene.items.iter().any(|i| matches!(
            i,
            Item::Lines {
                role: Role::ResizeGuide,
                ..
            }
        )));
    }

    #[test]
    fn a_screen_of_cells_is_cheap_to_build() {
        // Every cell filled: the frame the M1 scroll target is about.
        struct Full;
        impl CellSource for Full {
            fn cell(&self, row: u32, col: u32) -> Option<CellText> {
                Some(CellText::plain((row * 7 + col).to_string(), Align::Right))
            }
            fn text_width(&mut self, text: &str, _look: &TextLook) -> f64 {
                text.len() as f64 * 7.0
            }
        }
        let view = Viewport {
            width: 2560.0,
            height: 1440.0,
            scroll_y: 20.0 * 500_000.0,
            ..vp()
        };
        let scene = build(&layout(), &view, &mut Full, &one_cell(500_001, 3), None);
        let shown = texts(&scene).len();
        assert!(shown > 2500, "{shown} cells");
    }

    fn thin(rgb: Option<u32>) -> Option<Stroke> {
        Some(Stroke {
            kind: LineKind::Thin,
            rgb,
        })
    }

    #[test]
    fn fills_and_borders_are_drawn_after_gridlines() {
        let mut cells = Cells::new(&[(1, 1, "x", Align::Left)]);
        cells.decor.insert(
            (1, 1),
            Decor {
                fill: Some(0xFFFF00),
                edges: [None, None, None, thin(Some(0xFF0000))],
                diagonal: None,
            },
        );
        cells.decor.insert(
            (2, 2),
            Decor {
                edges: [
                    None,
                    None,
                    None,
                    Some(Stroke {
                        kind: LineKind::Double,
                        rgb: None,
                    }),
                ],
                ..Decor::default()
            },
        );
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(5, 5), None);
        let at = |pred: &dyn Fn(&Item) -> bool| scene.items.iter().position(pred);
        let grid = at(&|i| {
            matches!(
                i,
                Item::Lines {
                    role: Role::Gridline,
                    ..
                }
            )
        });
        let fill = at(&|i| {
            matches!(
                i,
                Item::Fill {
                    role: Role::Rgb(0xFFFF00),
                    ..
                }
            )
        });
        let text = at(&|i| matches!(i, Item::Text { text, .. } if text == "x"));
        let red = at(&|i| {
            matches!(
                i,
                Item::Strokes {
                    role: Role::Rgb(0xFF0000),
                    ..
                }
            )
        });
        assert!(
            grid < fill && fill < text && text < red,
            "{grid:?} {fill:?} {text:?} {red:?}"
        );
        // The double bottom: two thin lines either side of the gridline.
        let double = scene.items.iter().find_map(|i| match i {
            Item::Strokes {
                role: Role::CellText,
                segments,
                ..
            } => Some(segments.clone()),
            _ => None,
        });
        let y = 20.0 + 40.0 - 0.5;
        assert_eq!(
            double.map(|s| s.iter().map(|g| g[1]).collect::<Vec<_>>()),
            Some(vec![y - 1.0, y + 1.0])
        );
    }

    #[test]
    fn data_bars_lie_under_the_text() {
        struct Bars;
        impl CellSource for Bars {
            fn cell(&self, row: u32, col: u32) -> Option<CellText> {
                (row == 1 && col <= 2).then(|| CellText::plain("5", Align::Right))
            }
            fn text_width(&mut self, text: &str, _: &TextLook) -> f64 {
                text.len() as f64 * 7.0
            }
            fn has_bars(&self) -> bool {
                true
            }
            fn bar(&self, row: u32, col: u32) -> Option<Bar> {
                (row == 1 && col <= 2).then_some(Bar {
                    from: 0.5,
                    to: 1.0,
                    color: 0x63_8EC6,
                    gradient: col == 1,
                    leftward: false,
                    border: None,
                    axis: Some((0.5, 0)),
                })
            }
        }
        let scene = build(&layout(), &vp(), &mut Bars, &one_cell(5, 5), None);
        let at = |f: &dyn Fn(&Item) -> bool| {
            let found = scene.items.iter().position(f);
            found.unwrap_or_else(|| panic!("not drawn"))
        };
        let blue = Role::Rgb(0x63_8EC6);
        let fade = at(&|i| matches!(i, Item::Fade { role, .. } if *role == blue));
        let solid = at(&|i| matches!(i, Item::Fill { role, .. } if *role == blue));
        let text = at(&|i| matches!(i, Item::Text { text, .. } if text == "5"));
        assert!(fade < text && solid < text);
        let (Item::Fade { rect: a, .. }, Item::Fill { rect: b, .. }) =
            (&scene.items[fade], &scene.items[solid])
        else {
            panic!("no bars");
        };
        // The right half of each cell, inside its edges.
        assert_eq!((a.w, a.h), (b.w, b.h));
        assert!(a.right() < b.x && a.w > 20.0 && a.w < 40.0, "{a:?}");
    }

    #[test]
    fn merged_areas_show_their_top_left_text_across() {
        let mut cells = Cells::new(&[
            (1, 1, "Title", Align::Center),
            (1, 2, "hidden", Align::Left),
        ]);
        cells.merges = vec![Block {
            top: 1,
            left: 1,
            bottom: 2,
            right: 3,
        }];
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(5, 5), None);
        let hw = scene.header_width;
        let shown = texts(&scene);
        assert_eq!(shown.len(), 1, "covered cells show nothing");
        assert_eq!(shown[0].1, hw + 3.0 * 64.0 / 2.0, "centered across");
        // Their inner gridlines are covered.
        assert!(scene.items.iter().any(|i| matches!(
            i,
            Item::Fill { rect, role: Role::Background } if rect.w == 3.0 * 64.0 - 1.0 && rect.h == 39.0
        )));
    }

    #[test]
    fn numbers_too_wide_shorten_or_show_hashes() {
        let mut number = CellText::plain("15000000000.25", Align::Right);
        number.number = true;
        let mut cells = Cells::new(&[]);
        cells.map.insert((1, 1), number.clone());
        let mut l = layout();
        l.cols.set_size(1, 40.0);
        let scene = build(&l, &vp(), &mut cells, &one_cell(5, 5), None);
        assert_eq!(
            texts(&scene)[0].0,
            "1.5E+",
            "General takes fewer characters"
        );
        l.cols.set_size(1, 15.0);
        let scene = build(&l, &vp(), &mut cells, &one_cell(5, 5), None);
        assert_eq!(texts(&scene)[0].0, "#");
    }

    #[test]
    fn numbers_fit_where_excel_still_shows_them() {
        // Digit width, digits, the narrowest column (px) in which Excel
        // shows the number: Arial 9, 10, 11, 16, Times New Roman 12.
        for (digit, n, column) in [
            (6.67, 2, 19.0),
            (6.67, 5, 40.0),
            (7.41, 4, 34.0),
            (7.41, 5, 40.0),
            (7.41, 7, 54.0),
            (8.16, 4, 37.0),
            (8.16, 7, 61.0),
            (11.86, 2, 31.0),
            (11.86, 7, 91.0),
            (8.0, 5, 45.0),
        ] {
            let w = digit * f64::from(n);
            assert!(number_fits(w, digit, column), "{digit} x {n} in {column}");
            assert!(!number_fits(w, digit, column - 2.0), "{digit} x {n}");
        }
    }

    #[test]
    fn a_number_that_just_fits_stays_inside_its_cell() {
        struct Arial10;
        impl CellSource for Arial10 {
            fn cell(&self, row: u32, col: u32) -> Option<CellText> {
                let mut number = CellText::plain("1194", Align::Right);
                number.number = true;
                (row == 1 && col == 1).then_some(number)
            }
            fn text_width(&mut self, text: &str, _: &TextLook) -> f64 {
                text.len() as f64 * 7.41
            }
        }
        let mut l = layout();
        l.cols.set_size(1, 35.0);
        let scene = build(&l, &vp(), &mut Arial10, &one_cell(5, 5), None);
        let shown = texts(&scene);
        assert_eq!(shown[0].0, "1194");
        let (right, hw) = (shown[0].1, scene.header_width);
        assert!(right <= hw + 34.0 && right - 4.0 * 7.41 >= hw, "{right}");
    }

    #[test]
    fn wrapped_text_takes_several_lines() {
        let mut cells = Cells::new(&[]);
        let mut cell = CellText::plain("one two three four", Align::Left);
        cell.look.wrap = true;
        cell.look.v_align = VAlign::Top;
        cells.map.insert((1, 1), cell);
        let mut l = layout();
        l.rows.set_size(1, 80.0);
        let scene = build(&l, &vp(), &mut cells, &one_cell(5, 5), None);
        let lines: Vec<&str> = texts(&scene).iter().map(|t| t.0).collect();
        assert_eq!(lines, vec!["one two", "three", "four"]);
    }

    #[test]
    fn centered_text_runs_on_both_sides() {
        let mut cells = Cells::new(&[(1, 3, "a centered long text", Align::Center)]);
        let scene = build(&layout(), &vp(), &mut cells, &one_cell(5, 5), None);
        let hw = scene.header_width;
        let clip = scene.items.iter().find_map(|i| match i {
            Item::PushClip(r) if r.y == 20.0 && r.x >= hw && r.h < 30.0 => Some(*r),
            _ => None,
        });
        // 120 wide in a 64-wide C: into B and D, which hold all of it, so
        // nothing is clipped; the gridlines it crosses are hidden.
        assert_eq!(clip, None);
        let hidden = |x: f64| {
            scene.items.iter().any(|i| {
                matches!(i, Item::Fill { rect, role: Role::Background }
                    if rect.x == x && rect.y == 20.0 && rect.w == 1.0)
            })
        };
        assert!(hidden(hw + 2.0 * 64.0 - 1.0) && hidden(hw + 3.0 * 64.0 - 1.0));
    }
}
