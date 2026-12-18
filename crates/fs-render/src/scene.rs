//! What a grid view draws, as a plain list: rectangles, gridlines and
//! texts, each with a color role. `fs-app` turns the list into canvas
//! operations and the roles into theme colors, so what is drawn (and where)
//! is tested here without a window.
//!
//! Drawing order: per pane, the background, gridlines, cell texts (with
//! the gridlines they overflow hidden), the selection's tint and borders;
//! then the headers, the corner and the frozen-pane lines. Panes are drawn
//! scrolled first, frozen last, each frozen one clipped to its area.

use crate::viewport::{Line, SheetLayout, Span, Viewport};

/// The width of the widest digit, in points, for header sizing and the
/// quick "surely fits" text test.
const DIGIT: f64 = 7.0;
/// Space between a cell's border and its text.
pub const CELL_PADDING: f64 = 3.0;
/// The extra room of the row-number band besides its digits.
const ROW_HEADER_PADDING: f64 = 12.0;

/// A color role; `fs-app` picks the theme's color for each.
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
    /// The accent line on selected headers' inner edge.
    HeaderAccent,
    /// The tint over selected cells.
    SelectionTint,
    /// The border around the selection and the active cell.
    SelectionBorder,
    /// The line between frozen and scrolled panes.
    FrozenLine,
    /// The guide line while resizing a row or column.
    ResizeGuide,
    /// The outline of a reference in the formula being edited: one of a
    /// few colors, by its order in the formula.
    Reference(u8),
}

/// How a text sits horizontally on its `x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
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

/// One thing to draw.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A filled rectangle.
    Fill {
        rect: Rect,
        role: Role,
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
    /// A line of text; `y` is the bottom of its em box.
    Text {
        text: String,
        x: f64,
        y: f64,
        align: Align,
        role: Role,
    },
    /// Clips what follows to `rect`, until the matching [`Item::PopClip`].
    PushClip(Rect),
    PopClip,
}

/// What a cell shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CellText {
    pub text: String,
    pub align: Align,
}

/// Where the grid gets cell text and text widths.
pub trait CellSource {
    /// What cell (`row`, `col`) shows, or `None` when it is blank.
    fn cell(&self, row: u32, col: u32) -> Option<CellText>;

    /// Whether the cell is blank (text overflows into blank cells).
    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.cell(row, col).is_none()
    }

    /// The width of `text` in the cell font, in points.
    fn text_width(&mut self, text: &str) -> f64;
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
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionView {
    pub blocks: Vec<Block>,
    pub active: (u32, u32),
    /// The references of the formula being edited, outlined in color.
    pub refs: Vec<RefOutline>,
}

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
struct Pane<'a> {
    rows: &'a [Line],
    cols: &'a [Line],
    area: Rect,
    clip: bool,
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
    let header_width = row_header_width(last_row);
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
        },
        Pane {
            rows: &rows.frozen,
            cols: &cols.scrolled,
            area: Rect::new(sx, body.y, vp.width - sx, sy - body.y),
            clip: true,
        },
        Pane {
            rows: &rows.scrolled,
            cols: &cols.frozen,
            area: Rect::new(body.x, sy, sx - body.x, vp.height - sy),
            clip: true,
        },
        Pane {
            rows: &rows.frozen,
            cols: &cols.frozen,
            area: Rect::new(body.x, body.y, sx - body.x, sy - body.y),
            clip: true,
        },
    ];
    for pane in &panes {
        if pane.area.w <= 0.0 || pane.area.h <= 0.0 || pane.rows.is_empty() || pane.cols.is_empty()
        {
            continue;
        }
        draw_pane(&mut items, pane, cells, selection);
    }

    draw_headers(&mut items, &vp, &rows, &cols, selection, layout);

    // Frozen-pane lines.
    let mut frozen = Vec::new();
    if layout.frozen_rows > 0 && sy > body.y {
        frozen.push([0.0, sy - 0.5, vp.width, sy - 0.5]);
    }
    if layout.frozen_cols > 0 && sx > body.x {
        frozen.push([sx - 0.5, 0.0, sx - 0.5, vp.height]);
    }
    if !frozen.is_empty() {
        items.push(Item::Lines {
            role: Role::FrozenLine,
            width: 1.0,
            segments: frozen,
        });
    }

    match guide {
        Some(ResizeGuide::Column { x }) => items.push(Item::Lines {
            role: Role::ResizeGuide,
            width: 1.0,
            segments: vec![[x - 0.5, 0.0, x - 0.5, vp.height]],
        }),
        Some(ResizeGuide::Row { y }) => items.push(Item::Lines {
            role: Role::ResizeGuide,
            width: 1.0,
            segments: vec![[0.0, y - 0.5, vp.width, y - 0.5]],
        }),
        None => {}
    }

    Scene {
        items,
        header_width,
    }
}

fn draw_pane(
    items: &mut Vec<Item>,
    pane: &Pane<'_>,
    cells: &mut dyn CellSource,
    selection: &SelectionView,
) {
    let area = pane.area;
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
    for row in pane.rows {
        let y = row.end() - 0.5;
        grid.push([x0, y, x1, y]);
    }
    for col in pane.cols {
        let x = col.end() - 0.5;
        grid.push([x, y0, x, y1]);
    }
    items.push(Item::Lines {
        role: Role::Gridline,
        width: 1.0,
        segments: grid,
    });

    // Texts, overflowing into blank cells on their right when left-aligned.
    let mut texts = Vec::new();
    let last_col_end = pane.cols.last().map_or(area.x, Line::end);
    for row in pane.rows {
        let baseline = row.end() - 2.0;
        for (ci, col) in pane.cols.iter().enumerate() {
            let Some(cell) = cells.cell(row.index, col.index) else {
                continue;
            };
            let room = col.size - 2.0 * CELL_PADDING;
            let fits =
                width_upper_bound(&cell.text) <= room || cells.text_width(&cell.text) <= room;
            let x = match cell.align {
                Align::Left => col.pos + CELL_PADDING,
                Align::Center => col.pos + col.size / 2.0,
                Align::Right => col.end() - 1.0 - CELL_PADDING,
            };
            if fits {
                texts.push(Item::Text {
                    text: cell.text,
                    x,
                    y: baseline,
                    align: cell.align,
                    role: Role::CellText,
                });
                continue;
            }
            // Too wide: left-aligned text runs on over blank neighbours;
            // anything else is cut at its cell (numbers get Excel's ####
            // in M4).
            let mut clip_end = col.end() - 1.0;
            if cell.align == Align::Left {
                let need = col.pos + CELL_PADDING + cells.text_width(&cell.text);
                for next in &pane.cols[ci + 1..] {
                    if clip_end >= need || !cells.is_blank(row.index, next.index) {
                        break;
                    }
                    clip_end = next.end() - 1.0;
                }
                if clip_end < need && pane.cols.last().is_some_and(|l| l.index == col.index) {
                    clip_end = last_col_end;
                }
                if clip_end > col.end() - 1.0 {
                    // Hide the gridlines the text runs over.
                    items_hide(
                        &mut texts,
                        Rect::new(
                            col.end() - 1.0,
                            row.pos,
                            clip_end - col.end() + 1.0,
                            row.size - 1.0,
                        ),
                    );
                }
            }
            let clip = Rect::new(col.pos, row.pos, clip_end - col.pos, row.size - 1.0);
            texts.push(Item::PushClip(clip));
            texts.push(Item::Text {
                text: cell.text,
                x,
                y: baseline,
                align: cell.align,
                role: Role::CellText,
            });
            texts.push(Item::PopClip);
        }
    }
    items.append(&mut texts);

    draw_selection(items, pane, selection);

    if pane.clip {
        items.push(Item::PopClip);
    }
}

fn items_hide(items: &mut Vec<Item>, rect: Rect) {
    items.push(Item::Fill {
        rect,
        role: Role::Background,
    });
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
        // One block: a thick border around it.
        if let Some(rect) = block_rect(&selection.blocks[0], pane) {
            items.push(Item::Outline {
                rect: Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, rect.h + 1.0),
                role: Role::SelectionBorder,
                width: 2.0,
            });
        }
    } else if let Some(cell) = active {
        // Several blocks: a thin border around the active cell.
        items.push(Item::Outline {
            rect: Rect::new(cell.x - 1.0, cell.y - 1.0, cell.w + 1.0, cell.h + 1.0),
            role: Role::SelectionBorder,
            width: 1.0,
        });
    }
    for r in &selection.refs {
        if let Some(rect) = block_rect(&r.block, pane) {
            items.push(Item::Outline {
                rect: Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, rect.h + 1.0),
                role: Role::Reference(r.color),
                width: if r.pointed { 2.0 } else { 1.0 },
            });
        }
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
            lines.push([col.end() - 0.5, 0.0, col.end() - 0.5, hh]);
            items.push(Item::Text {
                text: column_letters(col.index),
                x: col.pos + col.size / 2.0,
                y: hh - 2.0,
                align: Align::Center,
                role: header_text_role(role),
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
            lines.push([0.0, row.end() - 0.5, hw, row.end() - 0.5]);
            items.push(Item::Text {
                text: row.index.to_string(),
                x: hw / 2.0,
                y: row.end() - 2.0,
                align: Align::Center,
                role: header_text_role(role),
            });
        }
        items.push(Item::PopClip);
    }
    // Corner, and the lines closing the bands.
    items.push(Item::Fill {
        rect: Rect::new(0.0, 0.0, hw, hh),
        role: Role::Header,
    });
    lines.push([0.0, hh - 0.5, vp.width, hh - 0.5]);
    lines.push([hw - 0.5, 0.0, hw - 0.5, vp.height]);
    items.push(Item::Lines {
        role: Role::HeaderLine,
        width: 1.0,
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

/// Column letters (1 → `A`); a copy of `fs_core::address::column_name`,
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

    struct Cells {
        map: HashMap<(u32, u32), CellText>,
        measured: usize,
    }

    impl Cells {
        fn new(cells: &[(u32, u32, &str, Align)]) -> Self {
            Self {
                map: cells
                    .iter()
                    .map(|&(r, c, t, align)| {
                        (
                            (r, c),
                            CellText {
                                text: t.to_owned(),
                                align,
                            },
                        )
                    })
                    .collect(),
                measured: 0,
            }
        }
    }

    impl CellSource for Cells {
        fn cell(&self, row: u32, col: u32) -> Option<CellText> {
            self.map.get(&(row, col)).cloned()
        }

        fn text_width(&mut self, text: &str) -> f64 {
            self.measured += 1;
            text.chars().count() as f64 * 6.0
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
        let long = "a long piece of text running on";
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
                Some(CellText {
                    text: (row * 7 + col).to_string(),
                    align: Align::Right,
                })
            }
            fn text_width(&mut self, text: &str) -> f64 {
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
}
