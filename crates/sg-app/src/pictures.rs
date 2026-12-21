//! Pictures over the cells, on top of [`GridModel`] (M9), as Excel does
//! them: a press selects one (Shift or Ctrl adds), a drag moves it or
//! resizes it by a handle, the arrows nudge it, Delete, copy, cut and paste
//! work on it, and it is undone like any edit. Plain Rust, tested without a
//! window; reading, decoding and the clipboard are the view's, on workers.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sg_calc::Axis;
use sg_calc::chart::Chart;
use sg_calc::drawing::{Anchor, Drawn, EMU_PER_PT, EMU_PER_PX, Frame, Grid, Placement, free_name};
use sg_core::navigation::{Direction, NavKey};
use sg_core::pictures::{SetDrawings, changed, moved, ordered, placed, scaled, without};
use sg_core::{Advance, CellRef};
use sg_io::picture::{EXTENSIONS, Insert, insert};
use sg_io::{Kept, Source};
use sg_render::pictures::{
    Handle, PictureView, PieceView, Turn, handle_at, handle_direction, is_on, resized, stretched,
};
use sg_render::scene::Rect;
use sg_render::{Hit, SheetLayout, Viewport};

use crate::charts::ChartItems;
use crate::clipboard::ClipTask;
use crate::document::{Handoff, display_name};
use crate::editing::Alert;
use crate::model::{Drag, GridKey, GridModel, Mods, PointerShape};
use crate::shelf::{Shelf, draw_svg};

/// EMU in a point of the grid, which is a pixel at 96 dpi.
const EMU: f64 = EMU_PER_PX as f64;

/// How far the pointer moves before a press becomes a drag.
const DRAG_STARTS: f64 = 3.0;

/// How far a copy lands from its original, across and down, as in Excel.
const COPY_OFFSET: i64 = 12 * EMU_PER_PT;

/// What the right-click menu and the keys do to the selected pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureAction {
    BringToFront,
    SendToBack,
    Place(Placement),
}

/// Image files or bitmaps made ready to insert (by a worker), or why they
/// can't be.
pub struct Inserts {
    /// The workbook they were asked for ([`GridModel::generation`]).
    pub generation: u64,
    /// Where they were dropped (view points); `None`: at the active cell.
    pub at: Option<(f64, f64)>,
    pub ready: Vec<Insert>,
    pub failed: Vec<String>,
}

/// Image files made ready to insert, and why the others can't be. On a
/// worker.
pub fn load(paths: &[PathBuf]) -> (Vec<Insert>, Vec<String>) {
    let (mut ready, mut failed) = (Vec::new(), Vec::new());
    for path in paths {
        let read = std::fs::read(path)
            .map_err(|e| sg_io::io_message(path, &e))
            .and_then(|bytes| {
                insert(bytes, &draw_svg)
                    .map_err(|why| format!("{} can't be inserted: {why}.", display_name(path)))
            });
        match read {
            Ok(i) => ready.push(i),
            Err(why) => failed.push(why),
        }
    }
    (ready, failed)
}

/// Whether a file's name is one of an image we insert.
pub fn is_image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// A picture of the sheet, where it lies.
#[derive(Debug, Clone, PartialEq)]
struct Placed {
    /// Its place in the sheet's list.
    index: usize,
    id: u64,
    /// Before it is turned.
    rect: Rect,
    turn: Turn,
    chart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    Move,
    Resize { index: usize, handle: Handle },
}

/// A picture in view; a chart with its number.
type Seen = (PictureView, Option<(u64, Arc<Chart>)>);

/// A press on a picture or a handle, and where it has been dragged to.
#[derive(Debug, Clone)]
struct PictureDrag {
    what: What,
    /// Where it started, in the view and on the sheet.
    start: (f64, f64),
    from: (f64, f64),
    /// The handle's middle from there.
    grab: (f64, f64),
    /// It went far enough to be a drag.
    far: bool,
    /// Released without a drag, the press takes this one out of the
    /// selection.
    toggle_off: Option<u64>,
    /// The selected pictures now.
    now: Vec<(u64, Rect)>,
}

/// Pictures copied or cut here.
#[derive(Debug, Clone)]
struct PictureCopy {
    id: u64,
    /// The clipboard's sequence number once ours is on it.
    seq: Option<u32>,
    sheet: u32,
    /// Each with its frame when copied; the lowest first.
    drawn: Arc<[(Drawn, Frame)]>,
    cut: bool,
}

/// What a worker draws for the clipboard.
pub struct PictureWrite {
    pub drawn: Arc<[(Drawn, Frame)]>,
    /// What the charts among them show, by number.
    pub charts: Vec<(u64, ChartItems)>,
    pub kept: Arc<Kept>,
    pub source: Option<Arc<Source>>,
}

impl std::fmt::Debug for PictureWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PictureWrite({})", self.drawn.len())
    }
}

/// The grid's side of pictures.
pub(crate) struct Pictures {
    shelf: Option<Arc<Shelf>>,
    placed: Vec<Placed>,
    /// The selected ones.
    picked: Vec<u64>,
    drag: Option<PictureDrag>,
    copied: Option<PictureCopy>,
    /// The modifier keys as last seen while dragging.
    mods: Mods,
    /// Device pixels to a point.
    ratio: f64,
    /// Drawn at all (off: for measuring what they cost).
    pub(crate) shown: bool,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            shelf: None,
            placed: Vec::new(),
            picked: Vec::new(),
            drag: None,
            copied: None,
            mods: Mods::default(),
            ratio: 1.0,
            shown: true,
        }
    }
}

/// The lines of the sheet on screen, in EMU.
pub(crate) struct LayoutGrid<'a>(pub &'a SheetLayout);

pub(crate) fn to_emu(points: f64) -> i64 {
    (points * EMU).round() as i64
}

impl Grid for LayoutGrid<'_> {
    fn start(&self, axis: Axis, line: u32) -> i64 {
        to_emu(match axis {
            Axis::Rows => self.0.rows.start(line),
            Axis::Cols => self.0.cols.start(line),
        })
    }

    fn size(&self, axis: Axis, line: u32) -> i64 {
        to_emu(match axis {
            Axis::Rows => self.0.rows.size(line),
            Axis::Cols => self.0.cols.size(line),
        })
    }

    fn line_at(&self, axis: Axis, at: i64) -> u32 {
        let lines = match axis {
            Axis::Rows => &self.0.rows,
            Axis::Cols => &self.0.cols,
        };
        let last = || lines.prev_shown(lines.count()).unwrap_or(1);
        lines.index_at(at.max(0) as f64 / EMU).unwrap_or_else(last)
    }
}

pub(crate) fn rect_of(f: &Frame) -> Rect {
    Rect::new(
        f.x as f64 / EMU,
        f.y as f64 / EMU,
        f.w as f64 / EMU,
        f.h as f64 / EMU,
    )
}

fn frame_of(r: &Rect) -> Frame {
    Frame {
        x: to_emu(r.x),
        y: to_emu(r.y),
        w: to_emu(r.w).max(1),
        h: to_emu(r.h).max(1),
    }
}

pub(crate) fn turn_of(t: &sg_calc::drawing::Turn) -> Turn {
    Turn {
        degrees: t.degrees,
        flip_h: t.flip_h,
        flip_v: t.flip_v,
    }
}

/// The rectangle a picture is anchored by: swapped when it lies sideways.
fn anchored(r: &Rect, turn: &Turn) -> Rect {
    let d = turn.degrees.rem_euclid(180.0);
    if (45.0..135.0).contains(&d) {
        Rect::new(r.x + (r.w - r.h) / 2.0, r.y + (r.h - r.w) / 2.0, r.h, r.w)
    } else {
        *r
    }
}

/// `to`, made smaller where it passes the sheet's top or left edge (an
/// unturned picture's resize), its proportions kept if it is to `keep`
/// them.
fn on_sheet(was: &Rect, to: Rect, handle: Handle, keep: bool) -> Rect {
    if to.x >= 0.0 && to.y >= 0.0 {
        return to;
    }
    let corner = keep && handle.0 != 0 && handle.1 != 0;
    let share = |edge: f64, side: f64| (edge / side.max(1e-9)).min(1.0);
    let mut across = if to.x < 0.0 {
        share(to.right(), to.w)
    } else {
        1.0
    };
    let mut down = if to.y < 0.0 {
        share(to.bottom(), to.h)
    } else {
        1.0
    };
    if corner {
        across = across.min(down);
        down = across;
    }
    let (w, h) = ((to.w * across).max(1.0), (to.h * down).max(1.0));
    let x = if handle.0 < 0 {
        was.right() - w
    } else {
        to.x.max(0.0)
    };
    let y = if handle.1 < 0 {
        was.bottom() - h
    } else {
        to.y.max(0.0)
    };
    Rect::new(x, y, w, h)
}

impl Pictures {
    /// Device pixels to a point of the sheet, for how large a copy of an
    /// image is needed.
    pub(crate) fn set_ratio(&mut self, ratio: f64) {
        self.ratio = ratio;
    }
}

impl GridModel {
    /// The sheet's objects, the lowest first (charts and shapes too).
    fn drawn(&self) -> Arc<Vec<Drawn>> {
        self.workbook
            .engine()
            .drawings(self.sheet)
            .unwrap_or_default()
    }

    /// Where every picture lies now; after any change of the sheet or its
    /// lines.
    pub(crate) fn place_pictures(&mut self) {
        let drawn = self.drawn();
        let grid = LayoutGrid(&self.layout);
        self.pictures.placed = drawn
            .iter()
            .enumerate()
            .filter(|(_, d)| d.is_shown())
            .map(|(index, d)| Placed {
                index,
                id: d.id,
                rect: rect_of(&d.frame(&grid)),
                turn: turn_of(&d.turn),
                chart: d.chart.is_some(),
            })
            .collect();
        let Pictures { picked, placed, .. } = &mut self.pictures;
        picked.retain(|id| placed.iter().any(|p| p.id == *id));
    }

    /// Where the picture or chart `id` lies on the sheet.
    pub(crate) fn picture_rect(&self, id: u64) -> Option<Rect> {
        let placed = self.pictures.placed.iter().find(|p| p.id == id);
        placed.map(|p| p.rect)
    }

    /// Another sheet shows: none is selected or dragged there.
    pub(crate) fn leave_pictures(&mut self) {
        self.pictures.picked.clear();
        self.pictures.drag = None;
        self.place_pictures();
    }

    pub fn show_pictures(&mut self, shown: bool) {
        self.pictures.shown = shown;
    }

    /// The modifier keys held while something is dragged.
    pub fn set_pointer_mods(&mut self, mods: Mods) {
        self.pictures.mods = mods;
    }

    pub fn has_picked_pictures(&self) -> bool {
        !self.pictures.picked.is_empty()
    }

    pub(crate) fn unpick_pictures(&mut self) {
        self.pictures.picked.clear();
    }

    /// The selected ones in the sheet's order.
    fn picked(&self) -> impl Iterator<Item = &Placed> {
        let picked = &self.pictures.picked;
        self.pictures
            .placed
            .iter()
            .filter(move |p| picked.contains(&p.id))
    }

    /// The name box's text while pictures are selected.
    pub(crate) fn picked_name(&self) -> Option<String> {
        let last = *self.pictures.picked.last()?;
        let drawn = self.drawn();
        let d = drawn.iter().find(|d| d.id == last)?;
        Some(d.name.to_string())
    }

    /// Nothing but charts are selected.
    fn picked_charts(&self) -> bool {
        self.picked().all(|p| p.chart)
    }

    /// What an edit of the selected ones is called.
    fn named(&self, picture: &'static str, chart: &'static str) -> &'static str {
        if self.picked_charts() { chart } else { picture }
    }

    /// The selected chart, when it is all that is selected.
    pub fn picked_chart(&self) -> Option<(u64, Arc<Chart>)> {
        let [id] = self.pictures.picked[..] else {
            return None;
        };
        let drawn = self.drawn();
        let d = drawn.iter().find(|d| d.id == id)?;
        Some((id, d.chart.clone()?))
    }

    /// The placement all selected pictures have.
    pub fn picked_placement(&self) -> Option<Placement> {
        let drawn = self.drawn();
        let mut all = self
            .picked()
            .filter_map(|p| drawn.get(p.index))
            .map(|d| d.anchor.placement());
        let first = all.next()?;
        all.all(|p| p == first).then_some(first)
    }

    // ----- Drawing -------------------------------------------------------

    /// The pictures in view, for the scene; asks for the images they need.
    pub(crate) fn picture_views(&mut self, vp: &Viewport) -> Vec<PictureView> {
        if self.pictures.placed.is_empty() || !self.pictures.shown {
            return Vec::new();
        }
        let shelf = match &self.pictures.shelf {
            Some(shelf) => shelf.clone(),
            None => {
                let shelf = Shelf::new(self.doc.kept.clone(), self.doc.source.clone());
                self.pictures.shelf = Some(shelf.clone());
                shelf
            }
        };
        shelf.begin();
        let drawn = self.drawn();
        let [cols, rows] = self.layout.shown_parts(vp);
        let in_view = |r: &Rect, turn: &Turn| {
            let b = sg_render::pictures::turned_bounds(r, turn.degrees);
            cols.iter().any(|&(a, z)| b.x < z && b.right() > a)
                && rows.iter().any(|&(a, z)| b.y < z && b.bottom() > a)
        };
        let drag = self.pictures.drag.as_ref().filter(|d| d.far);
        let resizing = drag.is_some_and(|d| d.what != What::Move);
        // Ctrl leaves the originals where they are and drags copies.
        let copying = drag.is_some_and(|d| d.what == What::Move) && self.pictures.mods.ctrl;
        let dragged = |id: u64| {
            let now = &drag?.now;
            now.iter().find(|(i, _)| *i == id).map(|(_, r)| *r)
        };
        let ratio = self.pictures.ratio;
        let view = |p: &Placed, r: Rect, selected: bool| -> Option<Seen> {
            if !in_view(&r, &p.turn) {
                return None;
            }
            let object = drawn.get(p.index)?;
            let pieces = object.pieces.iter();
            let view = PictureView {
                rect: r,
                turn: p.turn,
                pieces: pieces
                    .map(|piece| {
                        let [left, top, w, h] = piece.frame;
                        let rect = Rect::new(r.x + left * r.w, r.y + top * r.h, w * r.w, h * r.h);
                        let hold = resizing && selected;
                        let shown = shelf.show(piece, rect.w.max(rect.h) * ratio, hold);
                        PieceView {
                            rect,
                            turn: turn_of(&piece.turn),
                            images: shown.uris,
                            missing: shown.missing,
                        }
                    })
                    .collect(),
                chart: None,
                selected,
            };
            Some((view, object.chart.clone().map(|c| (p.id, c))))
        };
        // From the top down, so the images on top are asked for first: in a
        // filtered list those of the hidden rows pile up under them.
        let mut views: Vec<Seen> = Vec::new();
        if copying {
            let picked: Vec<&Placed> = self.picked().collect();
            for p in picked.into_iter().rev() {
                if let Some(to) = dragged(p.id) {
                    views.extend(view(p, to, true));
                }
            }
        }
        for p in self.pictures.placed.iter().rev() {
            let selected = self.pictures.picked.contains(&p.id);
            let to = if copying { None } else { dragged(p.id) };
            views.extend(view(p, to.unwrap_or(p.rect), selected && !copying));
        }
        views.reverse();
        if views.iter().any(|(_, chart)| chart.is_some()) {
            self.draw_charts(views.iter_mut().filter_map(|(view, chart)| {
                let (id, chart) = chart.take()?;
                Some((id, chart, view.rect, &mut view.chart))
            }));
        }
        views.into_iter().map(|(view, _)| view).collect()
    }

    // ----- The pointer ---------------------------------------------------

    /// The point of the sheet at (`x`, `y`), if cells show there.
    fn on_cells(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let vp = self.fitted_viewport();
        matches!(self.layout.hit(&vp, x, y), Hit::Cell { .. })
            .then(|| self.layout.sheet_point(&vp, x, y))
    }

    /// The handle of a selected picture at a point of the sheet.
    fn handle_under(&self, (x, y): (f64, f64)) -> Option<(&Placed, Handle)> {
        // The top-most one's.
        self.picked()
            .filter_map(|p| {
                Some((
                    p,
                    handle_at(&p.rect, p.turn.degrees, x, y, self.viewport.unit)?,
                ))
            })
            .last()
    }

    /// The top-most picture at a point of the sheet.
    fn picture_under(&self, (x, y): (f64, f64)) -> Option<&Placed> {
        self.pictures
            .placed
            .iter()
            .rev()
            .find(|p| is_on(&p.rect, p.turn.degrees, x, y))
    }

    /// The pointer's shape over a picture or a handle.
    pub(crate) fn picture_pointer(&self, x: f64, y: f64) -> Option<PointerShape> {
        if self.pictures.placed.is_empty() || self.is_pointing() {
            return None;
        }
        let at = self.on_cells(x, y)?;
        if let Some((p, handle)) = self.handle_under(at) {
            return Some(PointerShape::Handle(handle_direction(
                handle,
                p.turn.degrees,
            )));
        }
        self.picture_under(at).map(|_| PointerShape::Move)
    }

    /// The pointer's shape while one is dragged.
    pub(crate) fn picture_drag_pointer(&self) -> PointerShape {
        let Some(drag) = &self.pictures.drag else {
            return PointerShape::Normal;
        };
        match drag.what {
            What::Move => PointerShape::Move,
            What::Resize { index, handle } => {
                let placed = self.pictures.placed.iter().find(|p| p.index == index);
                let degrees = placed.map_or(0.0, |p| p.turn.degrees);
                PointerShape::Handle(handle_direction(handle, degrees))
            }
        }
    }

    /// A formula being edited takes the cells under pictures.
    fn is_pointing(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.can_point())
    }

    /// Whether (`x`, `y`) is on a picture or a handle of one.
    pub(crate) fn is_on_picture(&self, x: f64, y: f64) -> bool {
        self.picture_pointer(x, y).is_some()
    }

    /// A press at (`x`, `y`): selects the picture there and starts to drag
    /// it, or lets go of the selected ones. Whether one was hit.
    pub(crate) fn press_picture(&mut self, x: f64, y: f64, mods: Mods) -> bool {
        self.pictures.mods = mods;
        if self.pictures.placed.is_empty() {
            return false;
        }
        let Some(at) = self.on_cells(x, y) else {
            self.unpick_pictures();
            return false;
        };
        let mut drag = PictureDrag {
            what: What::Move,
            start: (x, y),
            from: at,
            grab: (0.0, 0.0),
            far: false,
            toggle_off: None,
            now: Vec::new(),
        };
        if let Some((p, handle)) = self.handle_under(at) {
            drag.what = What::Resize {
                index: p.index,
                handle,
            };
            // Where the handle is: the drag moves it by as much as the
            // pointer.
            let r = &p.rect;
            let (dx, dy) = (
                f64::from(handle.0) * r.w / 2.0,
                f64::from(handle.1) * r.h / 2.0,
            );
            let (sin, cos) = p.turn.degrees.to_radians().sin_cos();
            let hx = r.x + r.w / 2.0 + dx * cos - dy * sin;
            let hy = r.y + r.h / 2.0 + dx * sin + dy * cos;
            drag.grab = (hx - at.0, hy - at.1);
        } else if let Some(id) = self.picture_under(at).map(|p| p.id) {
            let picked = &mut self.pictures.picked;
            let was = picked.contains(&id);
            if mods.shift || mods.ctrl {
                if was {
                    drag.toggle_off = Some(id);
                } else {
                    picked.push(id);
                }
            } else if !was {
                *picked = vec![id];
            }
        } else {
            self.unpick_pictures();
            return false;
        }
        self.pictures.drag = Some(drag);
        self.drag = Some(Drag::Picture);
        true
    }

    /// A right-click on a picture selects it, unless it is already.
    pub(crate) fn context_press_picture(&mut self, x: f64, y: f64) {
        let Some(at) = self.on_cells(x, y) else {
            return;
        };
        if let Some(id) = self.picture_under(at).map(|p| p.id)
            && !self.pictures.picked.contains(&id)
        {
            self.pictures.picked = vec![id];
        }
    }

    /// The pointer moved with a picture held (or the view scrolled).
    pub(crate) fn picture_to_pointer(&mut self) {
        let Some(mut drag) = self.pictures.drag.take() else {
            return;
        };
        let (x, y) = self.pointer;
        let (sx, sy) = drag.start;
        drag.far |= (x - sx).hypot(y - sy) >= DRAG_STARTS * self.viewport.unit;
        if drag.far {
            let at = self.layout.sheet_point(&self.fitted_viewport(), x, y);
            drag.now = match drag.what {
                What::Move => self.moved_by((at.0 - drag.from.0, at.1 - drag.from.1)),
                What::Resize { index, handle } => {
                    let to = (at.0 + drag.grab.0, at.1 + drag.grab.1);
                    self.resized_to(index, handle, to)
                }
            };
        }
        self.pictures.drag = Some(drag);
    }

    /// The selected pictures moved by (`dx`, `dy`): Shift keeps to one
    /// direction, Alt to the cells' edges.
    fn moved_by(&self, (mut dx, mut dy): (f64, f64)) -> Vec<(u64, Rect)> {
        let mods = self.pictures.mods;
        if mods.shift {
            if dx.abs() >= dy.abs() {
                dy = 0.0;
            } else {
                dx = 0.0;
            }
        }
        let boxes: Vec<Rect> = self.picked().map(|p| anchored(&p.rect, &p.turn)).collect();
        let left = boxes.iter().map(|r| r.x).fold(f64::MAX, f64::min);
        let top = boxes.iter().map(|r| r.y).fold(f64::MAX, f64::min);
        dx = dx.max(-left);
        dy = dy.max(-top);
        if mods.alt {
            if !mods.shift || dx != 0.0 {
                dx = self.edge_near(Axis::Cols, left + dx) - left;
            }
            if !mods.shift || dy != 0.0 {
                dy = self.edge_near(Axis::Rows, top + dy) - top;
            }
        }
        self.picked()
            .map(|p| {
                let r = p.rect;
                (p.id, Rect::new(r.x + dx, r.y + dy, r.w, r.h))
            })
            .collect()
    }

    /// The edge of a row or column nearest to `at`.
    fn edge_near(&self, axis: Axis, at: f64) -> f64 {
        let lines = match axis {
            Axis::Rows => &self.layout.rows,
            Axis::Cols => &self.layout.cols,
        };
        let Some(line) = lines.index_at(at.max(0.0)) else {
            return at;
        };
        let (start, end) = (lines.start(line), lines.end(line));
        if at - start <= end - at { start } else { end }
    }

    /// The selected pictures once the handle of one is at `to`: the others
    /// stretch as much.
    fn resized_to(&self, index: usize, handle: Handle, to: (f64, f64)) -> Vec<(u64, Rect)> {
        let mods = self.pictures.mods;
        let Some(held) = self.pictures.placed.iter().find(|p| p.index == index) else {
            return Vec::new();
        };
        let degrees = held.turn.degrees;
        let to = if mods.alt && degrees == 0.0 {
            (
                self.edge_near(Axis::Cols, to.0),
                self.edge_near(Axis::Rows, to.1),
            )
        } else {
            to
        };
        // A chart's corners go anywhere, unless Shift is held.
        let keep = !held.chart || mods.shift;
        let mut r = resized(&held.rect, degrees, handle, to, mods.ctrl, keep);
        if degrees == 0.0 && !mods.ctrl {
            r = on_sheet(&held.rect, r, handle, keep);
        }
        let share = (r.w / held.rect.w.max(1e-9), r.h / held.rect.h.max(1e-9));
        self.picked()
            .map(|p| {
                let to = if p.id == held.id {
                    r
                } else {
                    stretched(&p.rect, p.turn.degrees, handle, share)
                };
                (p.id, to)
            })
            .collect()
    }

    /// The button came up: the drag becomes an edit.
    pub(crate) fn finish_picture_drag(&mut self) {
        let Some(drag) = self.pictures.drag.take() else {
            return;
        };
        if !drag.far {
            if let Some(id) = drag.toggle_off {
                self.pictures.picked.retain(|p| *p != id);
            }
            return;
        }
        let drawn = self.drawn();
        let grid = LayoutGrid(&self.layout);
        let now = |id: u64| drag.now.iter().find(|(i, _)| *i == id).map(|(_, r)| *r);
        let was = |id: u64| self.pictures.placed.iter().find(|p| p.id == id);
        let by = |d: &Drawn| -> (i64, i64) {
            match (now(d.id), was(d.id)) {
                (Some(to), Some(p)) => (to_emu(to.x - p.rect.x), to_emu(to.y - p.rect.y)),
                _ => (0, 0),
            }
        };
        let ids = &self.pictures.picked;
        match drag.what {
            What::Move if self.pictures.mods.ctrl => {
                let copies: Vec<Drawn> = drawn
                    .iter()
                    .filter(|d| ids.contains(&d.id))
                    .map(|d| {
                        let (dx, dy) = by(d);
                        moved(d, dx, dy, &grid)
                    })
                    .collect();
                let label = self.named("Copy Picture", "Copy Chart");
                self.add_pictures(label, copies);
            }
            What::Move => {
                let new = changed(&drawn, ids, |d| {
                    let (dx, dy) = by(d);
                    moved(d, dx, dy, &grid)
                });
                self.set_pictures(self.named("Move Picture", "Move Chart"), new);
            }
            What::Resize { .. } => {
                let new = changed(&drawn, ids, |d| match now(d.id) {
                    Some(to) => d.at_frame(frame_of(&to), d.anchor.placement(), &grid),
                    None => d.clone(),
                });
                self.set_pictures(self.named("Size Picture", "Size Chart"), new);
            }
        }
    }

    /// Gives the chart `id` other contents.
    pub(crate) fn set_chart(&mut self, label: &'static str, id: u64, chart: Chart) {
        let chart = Arc::new(chart);
        let new = changed(&self.drawn(), &[id], |d| Drawn {
            chart: Some(chart.clone()),
            ..d.clone()
        });
        self.set_pictures(label, new);
    }

    /// What is dragged stays where it was.
    pub(crate) fn give_up_picture_drag(&mut self) {
        self.pictures.drag = None;
        self.drag = None;
    }

    /// Runs a change of the sheet's pictures, if it is one.
    fn set_pictures(&mut self, label: &'static str, new: Option<Vec<Drawn>>) {
        if let Some(new) = new {
            self.run(Box::new(SetDrawings::new(self.sheet, label, new)));
        }
    }

    /// Puts copies of `new` on top, each with a number and a name of its
    /// own, and selects them.
    pub(crate) fn add_pictures(&mut self, label: &'static str, new: Vec<Drawn>) {
        if new.is_empty() {
            return;
        }
        let mut all = self.drawn().to_vec();
        let mut ids = Vec::new();
        for d in new {
            let mut copy = d.copy_at(d.anchor);
            // A chart someone named keeps its name, as in Excel.
            let numbered = d
                .name
                .rsplit_once(' ')
                .filter(|(_, n)| d.chart.is_none() || n.parse::<u32>().is_ok());
            match numbered {
                Some((kind, _)) => copy.name = free_name(&all, kind).into(),
                None if d.chart.is_none() => copy.name = free_name(&all, "Picture").into(),
                None => {}
            }
            ids.push(copy.id);
            all.push(copy);
        }
        self.set_pictures(label, Some(all));
        if self.message.is_none() {
            self.pictures.picked = ids;
        }
    }

    // ----- Keys ----------------------------------------------------------

    /// A key while pictures are selected. Whether it was for them.
    pub(crate) fn picture_key(&mut self, key: GridKey, mods: Mods) -> bool {
        if self.drag == Some(Drag::Picture) {
            // Escape gives a drag up; nothing else comes between.
            if key == GridKey::Escape {
                self.give_up_picture_drag();
            }
            return true;
        }
        if !self.has_picked_pictures() {
            return false;
        }
        match key {
            GridKey::Nav(NavKey::Arrow(dir)) => {
                self.nudge(dir, mods);
                true
            }
            GridKey::Delete | GridKey::Backspace => {
                let label = self.named("Delete Picture", "Delete Chart");
                self.delete_pictures(label);
                true
            }
            GridKey::Escape => {
                self.unpick_pictures();
                true
            }
            GridKey::SelectAll => {
                self.pictures.picked = self.pictures.placed.iter().map(|p| p.id).collect();
                true
            }
            GridKey::Advance(step @ (Advance::Right | Advance::Left)) => {
                self.next_picture(step == Advance::Right);
                true
            }
            GridKey::Advance(_) | GridKey::StartEdit => true,
            GridKey::Nav(page @ (NavKey::PageUp | NavKey::PageDown)) if !mods.ctrl => {
                // The view goes on, the pictures stay selected.
                let [cols, rows] = self.layout.shown_parts(&self.fitted_viewport());
                let last = |parts: &[(f64, f64)]| parts.last().map_or(0.0, |&(a, z)| z - a);
                let by = if page == NavKey::PageDown { 1.0 } else { -1.0 };
                if mods.alt {
                    self.scroll_by(by * last(&cols), 0.0);
                } else {
                    self.scroll_by(0.0, by * last(&rows));
                }
                true
            }
            GridKey::Undo | GridKey::Redo => false,
            _ => {
                self.unpick_pictures();
                false
            }
        }
    }

    /// Tab, Shift+Tab: selects the next picture up, or down.
    fn next_picture(&mut self, up: bool) {
        let placed = &self.pictures.placed;
        let last = self.pictures.picked.last();
        let Some(at) = placed.iter().position(|p| Some(&p.id) == last) else {
            return;
        };
        let count = placed.len();
        let next = if up { at + 1 } else { at + count - 1 } % count;
        let (id, rect) = (placed[next].id, placed[next].rect);
        self.pictures.picked = vec![id];
        self.reveal_picture(&rect);
    }

    /// Scrolls to the cell a picture starts in, unless part of it shows.
    fn reveal_picture(&mut self, r: &Rect) {
        let [cols, rows] = self.layout.shown_parts(&self.fitted_viewport());
        let shows = |parts: &[(f64, f64)], from: f64, to: f64| {
            parts.iter().any(|&(a, z)| from < z && to > a)
        };
        if shows(&cols, r.x, r.right()) && shows(&rows, r.y, r.bottom()) {
            return;
        }
        let grid = LayoutGrid(&self.layout);
        let cell = CellRef {
            row: grid.line_at(Axis::Rows, to_emu(r.y)),
            col: grid.line_at(Axis::Cols, to_emu(r.x)),
        };
        self.reveal(cell);
    }

    /// An arrow key moves the selected pictures a pixel; with Shift, they
    /// grow (right, up) or shrink by a tenth, with Ctrl too by a hundredth.
    fn nudge(&mut self, dir: Direction, mods: Mods) {
        if mods.shift {
            let more = if mods.ctrl { 1.01 } else { 1.1 };
            let factor = match dir {
                Direction::Right | Direction::Up => more,
                Direction::Left | Direction::Down => 1.0 / more,
            };
            let grid = LayoutGrid(&self.layout);
            let ids = &self.pictures.picked;
            let new = changed(&self.drawn(), ids, |d| scaled(d, factor, &grid));
            self.set_pictures(self.named("Resize Picture", "Resize Chart"), new);
            return;
        }
        let step = EMU_PER_PX;
        let (dx, dy) = match dir {
            Direction::Up => (0, -step),
            Direction::Down => (0, step),
            Direction::Left => (-step, 0),
            Direction::Right => (step, 0),
        };
        let grid = LayoutGrid(&self.layout);
        let ids = &self.pictures.picked;
        let new = changed(&self.drawn(), ids, |d| moved(d, dx, dy, &grid));
        self.set_pictures(self.named("Move Picture", "Move Chart"), new);
    }

    fn delete_pictures(&mut self, label: &'static str) {
        let left = without(&self.drawn(), &self.pictures.picked);
        self.set_pictures(label, Some(left));
    }

    /// A command of the right-click menu.
    pub(crate) fn picture_action(&mut self, action: PictureAction) {
        if !self.has_picked_pictures() {
            return;
        }
        let drawn = self.drawn();
        let ids = &self.pictures.picked;
        match action {
            PictureAction::BringToFront | PictureAction::SendToBack => {
                let front = action == PictureAction::BringToFront;
                let label = if front {
                    "Bring to Front"
                } else {
                    "Send to Back"
                };
                let new = ordered(&drawn, ids, front);
                self.set_pictures(label, (new != *drawn).then_some(new));
            }
            PictureAction::Place(placement) => {
                let grid = LayoutGrid(&self.layout);
                let new = changed(&drawn, ids, |d| placed(d, placement, &grid));
                self.set_pictures(self.named("Format Picture", "Format Chart"), new);
            }
        }
    }

    // ----- Inserting -----------------------------------------------------

    /// Puts images on the sheet, the first with its corner in the active
    /// cell's (or the cell they were dropped on), and selects them.
    pub(crate) fn insert_pictures(&mut self, inserts: &Handoff<Inserts>) {
        let Some(inserts) = inserts.take() else {
            return;
        };
        if inserts.generation != self.generation {
            return;
        }
        if !inserts.failed.is_empty() {
            self.alerts
                .push_back(Alert::Refused(inserts.failed.join("\n\n")));
        }
        if inserts.ready.is_empty() || self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        let cell = match inserts.at {
            Some((x, y)) => {
                let (row, col) = self.layout.cell_near(&self.fitted_viewport(), x, y);
                CellRef { row, col }
            }
            None => self.selection.active(),
        };
        let grid = LayoutGrid(&self.layout);
        let (x, y) = (
            grid.start(Axis::Cols, cell.col),
            grid.start(Axis::Rows, cell.row),
        );
        let new: Vec<Drawn> = inserts
            .ready
            .into_iter()
            .zip(0i64..)
            .map(|(i, n)| {
                // The corner of what shows: a turned one is wider or taller.
                let (w, h) = if i.turn.sideways() {
                    (i.size.1, i.size.0)
                } else {
                    i.size
                };
                let by = n * COPY_OFFSET;
                let frame = Frame {
                    x: x + by,
                    y: y + by,
                    w,
                    h,
                };
                let anchor = Anchor::new(Placement::Move, frame, &grid);
                // Named by its kind, with the next number.
                Drawn::picture(&format!("{} 0", i.kind), anchor, i.turn, i.piece)
            })
            .collect();
        self.add_pictures("Insert Picture", new);
    }

    // ----- The clipboard -------------------------------------------------

    /// Ctrl+C or Ctrl+X on selected pictures. Whether there were any.
    pub(crate) fn copy_pictures(&mut self, cut: bool) -> bool {
        if !self.has_picked_pictures() {
            return false;
        }
        let drawn = self.drawn();
        let grid = LayoutGrid(&self.layout);
        let mine: Arc<[(Drawn, Frame)]> = self
            .picked()
            .filter_map(|p| drawn.get(p.index))
            .filter(|d| d.copies)
            .map(|d| (d.clone(), d.frame(&grid)))
            .collect();
        if mine.is_empty() {
            let what = self.named("picture", "chart");
            self.message = Some(format!("This {what} can't be copied."));
            return true;
        }
        // Other programs get pictures of them.
        let charts: Vec<_> = mine
            .iter()
            .filter(|(d, _)| d.chart.is_some())
            .filter_map(|(d, _)| Some((d.id, self.chart_shown(d.id)?)))
            .collect();
        self.copied = None;
        self.copies += 1;
        let id = self.copies;
        self.pictures.copied = Some(PictureCopy {
            id,
            seq: None,
            sheet: self.sheet,
            drawn: mine.clone(),
            cut,
        });
        self.message = None;
        if cut {
            let ids: Vec<u64> = mine.iter().map(|(d, _)| d.id).collect();
            let left = without(&drawn, &ids);
            self.set_pictures("Cut", Some(left));
        }
        self.clip_task = Some(ClipTask::WritePictures {
            id,
            pictures: PictureWrite {
                drawn: mine,
                charts,
                kept: self.doc.kept.clone(),
                source: self.doc.source.clone(),
            },
        });
        true
    }

    /// Cells were copied: the pictures copied before are no longer what
    /// Paste pastes.
    pub(crate) fn forget_copied_pictures(&mut self) {
        self.pictures.copied = None;
    }

    pub(crate) fn pictures_written(&mut self, id: u64, seq: u32) {
        if let Some(c) = &mut self.pictures.copied
            && c.id == id
        {
            c.seq = Some(seq);
        }
    }

    /// Whether the clipboard still holds the pictures copied here.
    pub(crate) fn pictures_are_ours(&self, current: Option<u32>) -> bool {
        let copied = self.pictures.copied.as_ref();
        copied.is_some_and(|c| c.seq.is_none() || c.seq == current)
    }

    /// Pastes the pictures copied here: beside their originals while those
    /// are selected, else at the active cell. Whether there were any.
    pub(crate) fn paste_pictures(&mut self) -> bool {
        let Some(copy) = self.pictures.copied.clone() else {
            return false;
        };
        let grid = LayoutGrid(&self.layout);
        let corner = |f: fn(&Frame) -> i64| copy.drawn.iter().map(|(_, b)| f(b)).min();
        let (Some(left), Some(top)) = (corner(|f| f.x), corner(|f| f.y)) else {
            return true;
        };
        let beside = !copy.cut && copy.sheet == self.sheet && self.has_picked_pictures();
        let (dx, dy) = if beside {
            // From the last one pasted, so that they don't pile up.
            let picked = |f: fn(&Frame) -> i64| {
                let frames = self.picked().map(|p| frame_of(&p.rect));
                frames.map(|b| f(&b)).min()
            };
            let x = picked(|f| f.x).unwrap_or(left);
            let y = picked(|f| f.y).unwrap_or(top);
            (x + COPY_OFFSET - left, y + COPY_OFFSET - top)
        } else {
            let a = self.selection.active();
            (
                grid.start(Axis::Cols, a.col) - left,
                grid.start(Axis::Rows, a.row) - top,
            )
        };
        let new: Vec<Drawn> = copy
            .drawn
            .iter()
            .map(|(d, f)| {
                let to = Frame {
                    x: f.x + dx,
                    y: f.y + dy,
                    ..*f
                };
                d.at_frame(to, d.anchor.placement(), &grid)
            })
            .collect();
        self.add_pictures("Paste", new);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use sg_calc::drawing::{Media, NewImage, Piece};
    use sg_core::Workbook;

    const CELL: (f64, f64) = (64.0, 20.0);

    fn fake_measure(_font: &str, text: &str) -> f64 {
        7.0 * text.chars().count() as f64
    }

    fn model() -> GridModel {
        let wb = match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        };
        let mut m = GridModel::new(wb, 0, fake_measure);
        m.resize(1000.0, 600.0);
        m
    }

    /// An image `w` × `h` pixels at 96 dpi.
    fn image(w: i64, h: i64) -> Insert {
        let image = Media::New(NewImage::new("png", vec![1, 2, 3]));
        Insert {
            piece: Piece::whole(image, None),
            kind: "Picture",
            size: (w * EMU_PER_PX, h * EMU_PER_PX),
            turn: sg_calc::drawing::Turn::default(),
        }
    }

    /// Input, with what it sends to the worker done, as the view would.
    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn insert_at(m: &mut GridModel, row: u32, col: u32, images: Vec<Insert>) {
        m.selection.select_cell(CellRef { row, col });
        let generation = m.generation;
        m.input(Input::InsertPictures(Handoff::new(Inserts {
            generation,
            at: None,
            ready: images,
            failed: Vec::new(),
        })));
    }

    /// Every picture's rectangle on the sheet.
    fn rects(m: &GridModel) -> Vec<(f64, f64, f64, f64)> {
        let all = m.pictures.placed.iter().map(|p| p.rect);
        all.map(|r| (r.x, r.y, r.w, r.h)).collect()
    }

    fn names(m: &GridModel) -> Vec<String> {
        m.drawn().iter().map(|d| d.name.to_string()).collect()
    }

    /// A point of the sheet, in the view.
    fn at(m: &GridModel, x: f64, y: f64) -> (f64, f64) {
        let vp = m.fitted_viewport();
        (
            x + vp.header_width - vp.scroll_x,
            y + vp.header_height - vp.scroll_y,
        )
    }

    fn press(m: &mut GridModel, x: f64, y: f64, mods: Mods) {
        let (x, y) = at(m, x, y);
        m.input(Input::Press {
            x,
            y,
            mods,
            clicks: 1,
        });
    }

    fn drag(m: &mut GridModel, from: (f64, f64), to: (f64, f64), mods: Mods) {
        press(m, from.0, from.1, mods);
        m.set_pointer_mods(mods);
        let (x, y) = at(m, to.0, to.1);
        m.input(Input::DragTo(x, y));
        m.input(Input::Release(x, y));
    }

    fn paste(m: &mut GridModel) {
        m.input(Input::Paste {
            special: Default::default(),
            ours: true,
        });
    }

    const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };
    const ALT: Mods = Mods { alt: true, ..NONE };

    /// One picture, 100 × 50, on B2, selected.
    fn with_one() -> GridModel {
        let mut m = model();
        insert_at(&mut m, 2, 2, vec![image(100, 50)]);
        m
    }

    #[test]
    fn inserted_at_the_active_cell_and_selected() {
        let mut m = with_one();
        assert_eq!(rects(&m), [(CELL.0, CELL.1, 100.0, 50.0)]);
        assert_eq!(m.name_box(), "Picture 1");
        assert_eq!(m.picked_placement(), Some(Placement::Move));
        insert_at(&mut m, 5, 1, vec![image(10, 10), image(10, 10)]);
        assert_eq!(names(&m), ["Picture 1", "Picture 2", "Picture 3"]);
        assert_eq!(m.pictures.picked.len(), 2);
        m.undo();
        assert_eq!(names(&m), ["Picture 1"]);
        assert!(!m.has_picked_pictures());
        assert_eq!(m.name_box(), "A5");
        m.undo();
        assert!(names(&m).is_empty());
        m.redo();
        assert_eq!(rects(&m).len(), 1);
    }

    #[test]
    fn one_for_another_workbook_or_unreadable_stays_out() {
        let mut m = model();
        let generation = m.generation;
        m.input(Input::InsertPictures(Handoff::new(Inserts {
            generation: generation + 1,
            at: None,
            ready: vec![image(1, 1)],
            failed: Vec::new(),
        })));
        assert!(names(&m).is_empty());
        m.input(Input::InsertPictures(Handoff::new(Inserts {
            generation,
            at: Some((300.0, 200.0)),
            ready: vec![image(1, 1)],
            failed: vec!["a.png can't be inserted.".to_owned()],
        })));
        assert_eq!(names(&m).len(), 1);
        assert!(matches!(m.alerts.pop_front(), Some(Alert::Refused(_))));
        // On the cell it was dropped on.
        let (x, y, ..) = rects(&m)[0];
        assert_eq!((x % CELL.0, y % CELL.1), (0.0, 0.0));
        assert!(x > 0.0 && y > 0.0);
    }

    #[test]
    fn dragged_and_undone() {
        let mut m = with_one();
        m.unpick_pictures();
        let cell = m.selection.active();
        // Two points are no drag.
        drag(&mut m, (100.0, 40.0), (102.0, 40.0), NONE);
        assert_eq!(rects(&m), [(64.0, 20.0, 100.0, 50.0)]);
        assert!(m.has_picked_pictures());
        drag(&mut m, (100.0, 40.0), (131.0, 77.0), NONE);
        assert_eq!(rects(&m), [(95.0, 57.0, 100.0, 50.0)]);
        assert_eq!(m.selection.active(), cell, "the cells stay selected");
        // Shift: one way only; Alt: to the cells' edges.
        drag(&mut m, (110.0, 70.0), (150.0, 80.0), SHIFT);
        assert_eq!(rects(&m), [(135.0, 57.0, 100.0, 50.0)]);
        drag(&mut m, (150.0, 70.0), (151.0, 74.0), ALT);
        assert_eq!(rects(&m), [(128.0, 60.0, 100.0, 50.0)]);
        // Not past the sheet's corner.
        drag(&mut m, (150.0, 75.0), (-50.0, -70.0), NONE);
        assert_eq!(rects(&m), [(0.0, 0.0, 100.0, 50.0)]);
        for x in [128.0, 135.0, 95.0, 64.0] {
            m.undo();
            assert_eq!(rects(&m)[0].0, x);
        }
    }

    #[test]
    fn shift_or_ctrl_press_adds_and_takes_away() {
        let mut m = with_one();
        insert_at(&mut m, 10, 2, vec![image(40, 40)]);
        let click = |m: &mut GridModel, x, y, mods| drag(m, (x, y), (x, y), mods);
        click(&mut m, 100.0, 40.0, SHIFT);
        assert_eq!(m.pictures.picked.len(), 2);
        // Both move together.
        drag(&mut m, (100.0, 40.0), (110.0, 40.0), NONE);
        let x: Vec<f64> = rects(&m).iter().map(|r| r.0).collect();
        assert_eq!(x, [74.0, 74.0]);
        click(&mut m, 100.0, 40.0, CTRL);
        assert_eq!(m.name_box(), "Picture 2");
    }

    #[test]
    fn ctrl_drags_a_copy() {
        let mut m = with_one();
        m.unpick_pictures();
        drag(&mut m, (100.0, 40.0), (200.0, 140.0), CTRL);
        assert_eq!(
            rects(&m),
            [(64.0, 20.0, 100.0, 50.0), (164.0, 120.0, 100.0, 50.0)]
        );
        assert_eq!(names(&m), ["Picture 1", "Picture 2"]);
        assert_eq!(m.name_box(), "Picture 2");
        m.undo();
        assert_eq!(rects(&m).len(), 1);
    }

    #[test]
    fn handles_resize_and_corners_keep_the_proportions() {
        let mut m = with_one();
        drag(&mut m, (164.0, 70.0), (264.0, 120.0), NONE);
        assert_eq!(rects(&m), [(64.0, 20.0, 200.0, 100.0)]);
        // A side stretches.
        drag(&mut m, (264.0, 70.0), (214.0, 90.0), NONE);
        assert_eq!(rects(&m), [(64.0, 20.0, 150.0, 100.0)]);
        // Not past the sheet's top: smaller, the proportions kept.
        drag(&mut m, (64.0, 20.0), (-236.0, -180.0), NONE);
        let r = rects(&m)[0];
        assert!(r.0 >= 0.0 && r.1 >= 0.0, "{r:?}");
        assert!((r.2 / r.3 - 1.5).abs() < 0.01, "{r:?}");
        assert!((r.0 + r.2 - 214.0).abs() < 0.01 && (r.1 + r.3 - 120.0).abs() < 0.01);
        for _ in 0..3 {
            m.undo();
        }
        assert_eq!(rects(&m), [(64.0, 20.0, 100.0, 50.0)]);
    }

    #[test]
    fn escape_gives_a_drag_up() {
        let mut m = with_one();
        press(&mut m, 100.0, 40.0, NONE);
        m.input(Input::DragTo(400.0, 400.0));
        m.input(Input::Key(GridKey::Escape, NONE));
        m.input(Input::Release(400.0, 400.0));
        assert_eq!(rects(&m), [(64.0, 20.0, 100.0, 50.0)]);
        assert_eq!(m.history.undo_label(), Some("Insert Picture"));
    }

    #[test]
    fn keys_work_on_the_selected_ones() {
        let mut m = with_one();
        insert_at(&mut m, 10, 2, vec![image(20, 20)]);
        let key = |m: &mut GridModel, k| m.input(Input::Key(k, NONE));
        key(&mut m, GridKey::Nav(NavKey::Arrow(Direction::Right)));
        key(&mut m, GridKey::Nav(NavKey::Arrow(Direction::Up)));
        assert_eq!(rects(&m)[1], (65.0, 179.0, 20.0, 20.0));
        key(&mut m, GridKey::Advance(Advance::Right));
        assert_eq!(m.name_box(), "Picture 1", "Tab goes round");
        key(&mut m, GridKey::Delete);
        assert_eq!(names(&m), ["Picture 2"]);
        // The view pages on, typing is for no cell, and nothing is lost.
        let scroll = m.viewport.scroll_y;
        drag(&mut m, (70.0, 185.0), (70.0, 185.0), NONE);
        key(&mut m, GridKey::Nav(NavKey::PageDown));
        assert!(m.viewport.scroll_y > scroll);
        m.input(Input::Type("x".to_owned()));
        assert!(m.editor.is_none() && m.has_picked_pictures());
        assert!(
            m.selection_view().blocks.is_empty(),
            "no cell looks selected"
        );
        key(&mut m, GridKey::Nav(NavKey::PageUp));
        m.input(Input::Key(
            GridKey::Nav(NavKey::Arrow(Direction::Right)),
            SHIFT,
        ));
        assert_eq!(rects(&m)[0], (64.0, 178.0, 22.0, 22.0));
        m.input(Input::Key(
            GridKey::Nav(NavKey::Arrow(Direction::Left)),
            SHIFT,
        ));
        assert_eq!(rects(&m)[0], (65.0, 179.0, 20.0, 20.0));
        key(&mut m, GridKey::Escape);
        assert!(!m.selection_view().blocks.is_empty());
        for _ in 0..2 {
            m.undo();
        }
        // None selected: the keys are the cells' again.
        key(&mut m, GridKey::Nav(NavKey::Arrow(Direction::Down)));
        assert_eq!(m.selection.active(), CellRef { row: 11, col: 2 });
        m.undo();
        press(&mut m, 100.0, 40.0, NONE);
        m.input(Input::Release(0.0, 0.0));
        key(&mut m, GridKey::SelectAll);
        key(&mut m, GridKey::Delete);
        assert!(names(&m).is_empty());
        m.undo();
        assert_eq!(names(&m).len(), 2);
    }

    #[test]
    fn copies_land_beside_the_selected_one_else_at_the_cell() {
        let mut m = with_one();
        m.input(Input::Copy { cut: false });
        let Some(ClipTask::WritePictures { id, pictures }) = m.take_clip_task() else {
            panic!("nothing for the clipboard")
        };
        assert_eq!(pictures.drawn.len(), 1);
        m.input(Input::ClipboardWritten { id, result: Ok(7) });
        assert!(m.clipboard_is_ours(Some(7)) && !m.clipboard_is_ours(Some(8)));
        paste(&mut m);
        paste(&mut m);
        assert_eq!(rects(&m)[1], (80.0, 36.0, 100.0, 50.0));
        assert_eq!(rects(&m)[2], (96.0, 52.0, 100.0, 50.0));
        // A cell is selected instead.
        press(&mut m, 3.0 * CELL.0 + 5.0, 10.0 * CELL.1 + 5.0, NONE);
        paste(&mut m);
        assert_eq!(rects(&m)[3], (192.0, 200.0, 100.0, 50.0));
        // Cells copied after it are what is pasted.
        m.unpick_pictures();
        m.input(Input::Copy { cut: false });
        assert!(!m.pictures_are_ours(Some(7)));
    }

    #[test]
    fn cut_goes_at_once_and_comes_back_on_another_sheet() {
        let mut m = with_one();
        m.input(Input::Copy { cut: true });
        assert!(names(&m).is_empty());
        send(
            &mut m,
            Input::Sheet(crate::sheets::SheetAction::InsertAfter),
        );
        paste(&mut m);
        assert_eq!(rects(&m), [(0.0, 0.0, 100.0, 50.0)]);
        m.undo();
        assert!(names(&m).is_empty());
    }

    #[test]
    fn placements_and_order_from_the_menu() {
        let mut m = with_one();
        insert_at(&mut m, 2, 2, vec![image(40, 40)]);
        let (x, y) = at(&m, 150.0, 60.0);
        assert_eq!(m.context_press(x, y), crate::sheets::ContextKind::Pictures);
        assert_eq!(m.name_box(), "Picture 1");
        m.input(Input::Picture(PictureAction::BringToFront));
        assert_eq!(names(&m), ["Picture 2", "Picture 1"]);
        m.input(Input::Picture(PictureAction::Place(Placement::MoveAndSize)));
        assert_eq!(m.picked_placement(), Some(Placement::MoveAndSize));
        // It grows with its column now, the other doesn't.
        let before = rects(&m);
        let wide = sg_core::command::SetColumnWidths::new(0, vec![(2, 20.0)], m.default_width());
        m.run(Box::new(wide));
        let after = rects(&m);
        assert_eq!(after[0], before[0]);
        assert!(after[1].2 > before[1].2);
        m.undo();
        assert_eq!(rects(&m), before);
    }

    #[test]
    fn a_press_beside_it_selects_cells_and_a_formula_points_through_it() {
        let mut m = with_one();
        press(&mut m, 400.0, 300.0, NONE);
        m.input(Input::Release(0.0, 0.0));
        assert!(!m.has_picked_pictures());
        m.selection.select_cell(CellRef { row: 20, col: 1 });
        m.input(Input::Type("=".to_owned()));
        press(&mut m, 100.0, 45.0, NONE);
        let text = m.editor.as_ref().map(|e| e.text().to_owned());
        assert_eq!(text.as_deref(), Some("=B3"));
        assert!(!m.has_picked_pictures());
    }

    #[test]
    fn only_those_in_view_are_drawn() {
        let mut m = with_one();
        insert_at(&mut m, 500, 2, vec![image(30, 30)]);
        m.scroll_by(0.0, -1e9);
        let vp = m.fitted_viewport();
        let views = m.picture_views(&vp);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].pieces[0].images.len(), 1);
        m.show_pictures(false);
        assert!(m.picture_views(&vp).is_empty());
    }

    #[test]
    fn the_images_on_top_come_first() {
        let mut m = with_one();
        insert_at(&mut m, 1, 1, (0..12).map(|_| image(30, 30)).collect());
        m.scroll_by(0.0, -1e9);
        let vp = m.fitted_viewport();
        let views = m.picture_views(&vp);
        let asked: Vec<bool> = views
            .iter()
            .map(|v| !v.pieces[0].images.is_empty())
            .collect();
        assert_eq!(asked.len(), 13);
        assert!(asked[12] && !asked[0], "{asked:?}");
        assert!(asked.is_sorted(), "{asked:?}");
    }

    #[test]
    fn another_sheet_shows_its_own() {
        let mut m = with_one();
        send(
            &mut m,
            Input::Sheet(crate::sheets::SheetAction::InsertAfter),
        );
        assert!(rects(&m).is_empty() && !m.has_picked_pictures());
        send(
            &mut m,
            Input::Sheet(crate::sheets::SheetAction::Activate(0)),
        );
        assert_eq!(rects(&m).len(), 1);
    }
}
