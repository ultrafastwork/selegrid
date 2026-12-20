//! How each sheet is shown, on top of [`GridModel`]: its zoom, gridlines,
//! headings, zeros and formulas, and the selection and scroll it was left
//! with. As in Excel it isn't undone, and it is saved with the file (zoom,
//! selection and scroll alone don't make the file ask to be saved).
//!
//! The model counts in points of the sheet at 100%: the window's size and
//! the pointer are divided by the zoom before they come here
//! ([`GridModel::zoom`]), and what is drawn is scaled by it.

use fs_calc::view::ZOOM_RANGE;
use fs_calc::{CellArea, SheetView, Views};
use fs_core::{CellRange, CellRef, Selection};
use fs_render::scene::Rect;
use fs_render::{SheetLayout, Viewport};

use crate::model::{GridModel, HEADER_HEIGHT};

/// How much a wheel notch with Ctrl zooms, in percent, as in Excel.
const WHEEL_STEP: u32 = 15;

/// Where the buttons beside the zoom slider stop: every 10%.
const BUTTON_STEP: u32 = 10;

/// A change of how the sheet is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewAction {
    /// Percent.
    Zoom(u32),
    /// Ctrl+wheel, by notches (up: larger).
    ZoomWheel(i32),
    /// The - and + beside the slider: to the next 10%.
    ZoomStep(bool),
    /// So that the selection fills the window.
    ZoomToSelection,
    Gridlines,
    Headings,
    Formulas,
    Zeros,
}

/// A sheet as it was left.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeftView {
    /// For the file.
    pub(crate) shown: SheetView,
    pub(crate) selection: Selection,
    pub(crate) scroll: (f64, f64),
}

/// The selection a file's view has.
fn selection_of(view: &SheetView) -> Selection {
    let active = CellRef {
        row: view.active.0,
        col: view.active.1,
    };
    let range = |a: &CellArea| CellRange {
        top: a.top,
        left: a.left,
        bottom: a.bottom,
        right: a.right,
    };
    let ranges: Vec<CellRange> = view.selected.iter().map(range).collect();
    Selection::of(ranges, active)
}

/// `r`, in points of the sheet, on the screen.
pub fn on_screen(r: &Rect, zoom: f64) -> Rect {
    Rect::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom)
}

impl GridModel {
    /// Points of the screen to a point of the sheet.
    pub fn zoom(&self) -> f64 {
        f64::from(self.view.zoom) / 100.0
    }

    /// The active sheet's settings (its selection and scroll are the
    /// model's own).
    pub fn sheet_view(&self) -> &SheetView {
        &self.view
    }

    /// The grid's size on screen.
    pub fn resize(&mut self, width: f64, height: f64) {
        self.screen = (width, height);
        self.fit_viewport();
    }

    /// Device pixels to a point of the screen.
    pub fn set_pixel_ratio(&mut self, ratio: f64) {
        self.ratio = ratio;
        self.pictures.set_ratio(ratio * self.zoom());
        self.viewport.hair = self.snap().hair();
    }

    /// The scale the grid is drawn at.
    pub fn snap(&self) -> crate::paint::Snap {
        crate::paint::Snap {
            zoom: self.zoom(),
            ratio: self.ratio,
        }
    }

    /// The viewport for the window's size, the zoom and the headings.
    pub(crate) fn fit_viewport(&mut self) {
        let zoom = self.zoom();
        self.viewport = Viewport {
            width: self.screen.0 / zoom,
            height: self.screen.1 / zoom,
            header_height: if self.view.headings {
                HEADER_HEIGHT
            } else {
                0.0
            },
            unit: 1.0 / zoom,
            hair: self.snap().hair(),
            ..self.viewport
        };
        self.pictures.set_ratio(self.ratio * zoom);
        self.viewport = self.layout.clamp_scroll(self.fitted_viewport());
    }

    /// The active sheet's layout, as it is shown.
    pub(crate) fn shown_layout(&self) -> SheetLayout {
        crate::model::layout_shown(self.workbook.engine(), self.sheet, self.view.formulas)
    }

    /// The active sheet as the file keeps it.
    fn shown_now(&self) -> SheetView {
        let active = self.selection.active();
        let vp = self.fitted_viewport();
        let first = (self.layout.frozen_rows + 1, self.layout.frozen_cols + 1);
        let at = self.layout.top_left(&vp);
        SheetView {
            active: (active.row, active.col),
            selected: self
                .selection
                .ranges()
                .iter()
                .map(|r| CellArea {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right,
                })
                .collect(),
            top_left: (at != first).then_some(at),
            ..self.view.clone()
        }
    }

    /// Keeps how the active sheet is shown, for when it shows again.
    pub(crate) fn leave_view(&mut self) {
        let left = LeftView {
            shown: self.shown_now(),
            selection: self.selection.clone(),
            scroll: (self.viewport.scroll_x, self.viewport.scroll_y),
        };
        self.views.insert(self.active_id, left);
    }

    /// Shows the active sheet as it was left, else as the file has it.
    pub(crate) fn enter_view(&mut self) {
        let left = self.views.get(&self.active_id).cloned();
        self.select_mode = crate::shortcuts::SelectMode::Normal;
        match left {
            Some(left) => {
                self.view = left.shown;
                self.selection = left.selection;
                self.layout = self.shown_layout();
                self.viewport.scroll_x = left.scroll.0;
                self.viewport.scroll_y = left.scroll.1;
                self.fit_viewport();
            }
            None => {
                self.view = self.workbook.engine().file_view(self.sheet);
                self.selection = selection_of(&self.view);
                self.layout = self.shown_layout();
                self.viewport.scroll_x = 0.0;
                self.viewport.scroll_y = 0.0;
                self.fit_viewport();
                self.scroll_to_file();
            }
        }
    }

    /// Scrolls as far as the file says. The window may not have its size
    /// yet, which can't stop it: there is always more sheet below.
    fn scroll_to_file(&mut self) {
        let Some((row, col)) = self.view.top_left else {
            return;
        };
        let vp = self.viewport;
        let vp = self
            .layout
            .scroll_to_row(vp, row.max(self.layout.frozen_rows + 1));
        self.viewport = self
            .layout
            .scroll_to_col(vp, col.max(self.layout.frozen_cols + 1));
    }

    /// Every sheet's view, for saving.
    pub(crate) fn views_to_save(&self) -> Views {
        let mut sheets: Vec<(u32, SheetView)> = self
            .views
            .iter()
            .filter(|(id, _)| **id != self.active_id)
            .map(|(id, v)| (*id, v.shown.clone()))
            .collect();
        sheets.push((self.active_id, self.shown_now()));
        Views {
            active: self.sheet,
            sheets,
        }
    }

    pub(crate) fn view_action(&mut self, action: ViewAction) {
        let flip = |on: &mut bool| *on = !*on;
        match action {
            ViewAction::Zoom(percent) => return self.set_zoom(percent),
            ViewAction::ZoomWheel(notches) => {
                let by = i64::from(notches) * i64::from(WHEEL_STEP);
                let to = (i64::from(self.view.zoom) + by).clamp(0, i64::from(u32::MAX));
                return self.set_zoom(u32::try_from(to).unwrap_or(0));
            }
            ViewAction::ZoomStep(up) => {
                let now = self.view.zoom;
                return self.set_zoom(if up {
                    (now / BUTTON_STEP + 1) * BUTTON_STEP
                } else {
                    now.saturating_sub(1) / BUTTON_STEP * BUTTON_STEP
                });
            }
            ViewAction::ZoomToSelection => return self.zoom_to_selection(),
            ViewAction::Gridlines => flip(&mut self.view.gridlines),
            ViewAction::Headings => flip(&mut self.view.headings),
            ViewAction::Zeros => flip(&mut self.view.zeros),
            ViewAction::Formulas => {
                // The columns show twice as wide: the first one stays.
                let (_, col) = self.layout.top_left(&self.fitted_viewport());
                flip(&mut self.view.formulas);
                self.layout = self.shown_layout();
                self.viewport = self.layout.scroll_to_col(self.viewport, col);
                self.place_pictures();
            }
        }
        // Excel asks to save these.
        self.view_changes += 1;
        self.fit_viewport();
    }

    /// Zooms; the top left cell stays.
    pub fn set_zoom(&mut self, percent: u32) {
        self.view.zoom = percent.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        self.fit_viewport();
    }

    fn zoom_to_selection(&mut self) {
        let r = self.selection.last();
        let (rows, cols) = (&self.layout.rows, &self.layout.cols);
        let w = cols.start(r.right) + cols.size(r.right) - cols.start(r.left);
        let h = rows.start(r.bottom) + rows.size(r.bottom) - rows.start(r.top);
        // The frozen lines stay in view beside it.
        let frozen = |axis: &fs_render::Axis, frozen: u32, first: u32| {
            if first > frozen {
                axis.start(frozen + 1)
            } else {
                0.0
            }
        };
        let vp = self.fitted_viewport();
        let w = w + vp.header_width + frozen(cols, self.layout.frozen_cols, r.left);
        let h = h + vp.header_height + frozen(rows, self.layout.frozen_rows, r.top);
        let fits = (self.screen.0 / w.max(1.0)).min(self.screen.1 / h.max(1.0));
        self.set_zoom((fits * 100.0).floor().clamp(0.0, 1e6) as u32);
        let vp = self.layout.scroll_to_row(self.fitted_viewport(), r.top);
        self.viewport = self.layout.scroll_to_col(vp, r.left);
    }

    /// How often anything changed that the file should keep.
    pub fn changes(&self) -> u64 {
        self.history.changes() + self.view_changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use crate::sheets::SheetAction;
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::Workbook;
    use fs_render::scene::{Item, Role};

    fn model() -> GridModel {
        let mut e = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for (row, text) in [(1, "0"), (2, "=1-1"), (3, "0.004"), (4, "=A1+5"), (5, "x")] {
            assert_eq!(e.set_input(0, row, 1, text), Ok(()));
        }
        let wb = Workbook::from_engine(Box::new(e));
        let mut m = GridModel::new(wb, 0, |_, t| 7.0 * t.chars().count() as f64);
        m.workbook.recalculate();
        // Here, not on a worker the test would have to wait for.
        m.recalc_measured = true;
        m.resize(1000.0, 600.0);
        m
    }

    fn texts(m: &mut GridModel) -> Vec<String> {
        m.scene()
            .items
            .into_iter()
            .filter_map(|i| match i {
                Item::Text {
                    text,
                    role: Role::CellText,
                    ..
                } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn zoom_shows_more_or_less_and_keeps_the_top_left_cell() {
        let mut m = model();
        m.scroll_by(640.0, 2000.0);
        let at = m.layout.top_left(&m.fitted_viewport());
        for zoom in [50, 200, 400, 10] {
            m.input(Input::View(ViewAction::Zoom(zoom)));
            assert_eq!(m.sheet_view().zoom, zoom);
            assert_eq!(m.viewport.width, 1000.0 * 100.0 / f64::from(zoom));
            assert_eq!(m.layout.top_left(&m.fitted_viewport()), at, "{zoom}%");
        }
        m.input(Input::View(ViewAction::Zoom(5)));
        assert_eq!(m.sheet_view().zoom, 10);
        m.input(Input::View(ViewAction::Zoom(1000)));
        assert_eq!(m.sheet_view().zoom, 400);
        // A zoom alone doesn't ask to be saved, as in Excel.
        assert!(!m.is_dirty());
    }

    #[test]
    fn the_wheel_and_the_buttons_step() {
        let mut m = model();
        m.input(Input::View(ViewAction::ZoomWheel(1)));
        assert_eq!(m.sheet_view().zoom, 115);
        m.input(Input::View(ViewAction::ZoomStep(true)));
        assert_eq!(m.sheet_view().zoom, 120);
        m.input(Input::View(ViewAction::ZoomStep(true)));
        m.input(Input::View(ViewAction::ZoomWheel(-1)));
        m.input(Input::View(ViewAction::ZoomStep(false)));
        assert_eq!(m.sheet_view().zoom, 110);
        m.input(Input::View(ViewAction::ZoomWheel(-100)));
        assert_eq!(m.sheet_view().zoom, 10);
    }

    #[test]
    fn the_selection_fills_the_window() {
        let mut m = model();
        m.selection.select_range(
            CellRange {
                top: 20,
                left: 4,
                bottom: 24,
                right: 6,
            },
            CellRef { row: 20, col: 4 },
        );
        m.input(Input::View(ViewAction::ZoomToSelection));
        assert!(m.sheet_view().zoom > 100);
        let vp = m.fitted_viewport();
        assert_eq!(m.layout.top_left(&vp), (20, 4));
        assert!(m.layout.col_pos(&vp, 7) <= vp.width + 0.01);
        assert!(m.layout.row_pos(&vp, 25) <= vp.height + 0.01);
    }

    #[test]
    fn every_sheet_keeps_its_view_through_renames_and_moves() {
        let mut m = model();
        m.input(Input::View(ViewAction::Zoom(70)));
        m.selection.select_cell(CellRef { row: 9, col: 3 });
        m.input(Input::Sheet(SheetAction::InsertAfter));
        assert_eq!(m.sheet_view().zoom, 100, "a new sheet starts over");
        m.input(Input::Sheet(SheetAction::Rename(0, "Other".to_owned())));
        m.input(Input::Sheet(SheetAction::Move { from: 0, to: 1 }));
        m.input(Input::Sheet(SheetAction::Activate(1)));
        assert_eq!(m.sheet_view().zoom, 70);
        assert_eq!(m.selection.active(), CellRef { row: 9, col: 3 });
        let views = m.views_to_save();
        assert_eq!((views.active, views.sheets.len()), (1, 2));
        let zooms: Vec<u32> = views.sheets.iter().map(|(_, v)| v.zoom).collect();
        assert_eq!(zooms, vec![100, 70]);
    }

    #[test]
    fn zeros_and_formulas_show_or_not() {
        let mut m = model();
        assert_eq!(texts(&mut m), ["0", "0", "0.004", "5", "x"]);
        m.input(Input::View(ViewAction::Zeros));
        assert_eq!(texts(&mut m), ["0.004", "5", "x"]);
        assert!(m.is_dirty(), "Excel asks to save this");
        let width = m.layout.cols.size(1);
        let chars = m.active_size(fs_calc::Axis::Cols);
        m.input(Input::View(ViewAction::Formulas));
        assert_eq!(texts(&mut m), ["0", "=1-1", "0.004", "=A1+5", "x"]);
        assert_eq!(m.layout.cols.size(1), 2.0 * width);
        // The width itself is the same.
        assert_eq!(m.active_size(fs_calc::Axis::Cols), chars);
        m.input(Input::View(ViewAction::Formulas));
        assert_eq!(m.layout.cols.size(1), width);
    }

    #[test]
    fn gridlines_and_headings_hide() {
        let mut m = model();
        let drawn = |m: &mut GridModel, role: Role| {
            m.scene()
                .items
                .iter()
                .any(|i| matches!(i, Item::Lines { role: r, .. } if *r == role))
        };
        assert!(drawn(&mut m, Role::Gridline) && drawn(&mut m, Role::HeaderLine));
        m.input(Input::View(ViewAction::Gridlines));
        assert!(!drawn(&mut m, Role::Gridline));
        m.input(Input::View(ViewAction::Headings));
        assert!(!drawn(&mut m, Role::HeaderLine));
        // The cells start at the corner.
        assert_eq!(
            m.layout.hit(&m.fitted_viewport(), 1.0, 1.0),
            fs_render::Hit::Cell { row: 1, col: 1 }
        );
    }
}
