//! The grid view: one canvas that draws the visible cells, headers and
//! selection, and takes the pointer and wheel.

use std::time::{Duration, Instant};

use fs_calc::{Engine, IronCalcEngine, MAX_COLS, MAX_ROWS, ValueKind};
use fs_render::scene::{self, Align, CellSource, CellText, ResizeGuide, Scene, SelectionView};
use fs_render::units::{
    DEFAULT_COLUMN_WIDTH_CHARS, DEFAULT_ROW_HEIGHT_PT, column_chars_to_points, row_pt_to_points,
};
use fs_render::{SheetLayout, TextWidthCache, Viewport};
use nsh_core::prelude::*;

use crate::paint::{CELL_FONT, Palette, painter};

/// Height of the column-letter band: one default row.
pub const HEADER_HEIGHT: f64 = 20.0;

/// The cells of one sheet as the grid reads them.
struct SheetCells<'a> {
    engine: &'a IronCalcEngine,
    sheet: u32,
    widths: &'a mut TextWidthCache,
}

impl CellSource for SheetCells<'_> {
    fn cell(&self, row: u32, col: u32) -> Option<CellText> {
        let kind = self.engine.value_kind(self.sheet, row, col).ok()?;
        if kind == ValueKind::Empty {
            return None;
        }
        let text = self.engine.display_value(self.sheet, row, col).ok()?;
        // Excel's default alignment: numbers right, booleans and errors
        // centered, text left.
        let align = match kind {
            ValueKind::Number => Align::Right,
            ValueKind::Boolean | ValueKind::Error => Align::Center,
            ValueKind::Text | ValueKind::Empty => Align::Left,
        };
        Some(CellText { text, align })
    }

    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.engine.is_blank(self.sheet, row, col).unwrap_or(true)
    }

    fn text_width(&mut self, text: &str) -> f64 {
        self.widths.width(CELL_FONT, text, |font, text| {
            f64::from(measure_text(font, text).0)
        })
    }
}

/// Per-frame costs of the grid's drawing, for the scroll benchmark.
#[derive(Debug, Default, Clone)]
pub struct DrawStats {
    /// Building the display list and recording it, per drawing.
    pub record: Vec<Duration>,
    /// Display-list items per drawing.
    pub items: Vec<usize>,
}

/// Everything the grid view shows, outside the reactive system; changes
/// bump [`Grid::revision`].
pub struct GridModel {
    pub engine: IronCalcEngine,
    pub sheet: u32,
    pub layout: SheetLayout,
    pub viewport: Viewport,
    pub selection: SelectionView,
    pub guide: Option<ResizeGuide>,
    widths: TextWidthCache,
    pub stats: Option<DrawStats>,
}

impl GridModel {
    /// The grid of `sheet` in `engine`, scrolled to the top left.
    pub fn new(engine: IronCalcEngine, sheet: u32) -> Self {
        let layout = layout_of(&engine, sheet);
        Self {
            engine,
            sheet,
            layout,
            viewport: Viewport {
                header_height: HEADER_HEIGHT,
                header_width: scene::row_header_width(1),
                ..Viewport::default()
            },
            selection: SelectionView {
                blocks: vec![scene::Block {
                    top: 1,
                    left: 1,
                    bottom: 1,
                    right: 1,
                }],
                active: (1, 1),
            },
            guide: None,
            widths: TextWidthCache::new(),
            stats: None,
        }
    }

    /// The view with its row-number band as wide as the rows shown need.
    pub fn fitted_viewport(&self) -> Viewport {
        let rows = self.layout.visible_rows(&self.viewport);
        let last = rows.lines().map(|l| l.index).max().unwrap_or(1);
        Viewport {
            header_width: scene::row_header_width(last),
            ..self.viewport
        }
    }

    /// Scrolls by (`dx`, `dy`) points, within the sheet.
    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        let vp = Viewport {
            scroll_x: self.viewport.scroll_x + dx,
            scroll_y: self.viewport.scroll_y + dy,
            ..self.fitted_viewport()
        };
        self.viewport = self.layout.clamp_scroll(vp);
    }

    /// Sets the view's size.
    pub fn resize(&mut self, width: f64, height: f64) {
        let vp = Viewport {
            width,
            height,
            ..self.viewport
        };
        self.viewport = self.layout.clamp_scroll(vp);
    }

    /// What the view shows now.
    pub fn scene(&mut self) -> Scene {
        let viewport = self.fitted_viewport();
        let mut cells = SheetCells {
            engine: &self.engine,
            sheet: self.sheet,
            widths: &mut self.widths,
        };
        let scene = scene::build(
            &self.layout,
            &viewport,
            &mut cells,
            &self.selection,
            self.guide,
        );
        self.viewport.header_width = scene.header_width;
        scene
    }
}

/// The layout of `sheet`: Excel's default sizes, the sheet's own sizes and
/// frozen panes. A sheet the engine can't read gets the defaults.
pub fn layout_of(engine: &IronCalcEngine, sheet: u32) -> SheetLayout {
    let mut layout = SheetLayout::new(
        MAX_ROWS,
        MAX_COLS,
        row_pt_to_points(DEFAULT_ROW_HEIGHT_PT),
        column_chars_to_points(DEFAULT_COLUMN_WIDTH_CHARS),
    );
    match engine.custom_row_heights(sheet) {
        Ok(rows) => {
            for (row, pt) in rows {
                layout.rows.set_size(row, row_pt_to_points(pt));
            }
        }
        Err(err) => log::error!("could not read row heights: {err}"),
    }
    match engine.custom_column_widths(sheet) {
        Ok(cols) => {
            for (col, chars) in cols {
                layout.cols.set_size(col, column_chars_to_points(chars));
            }
        }
        Err(err) => log::error!("could not read column widths: {err}"),
    }
    match engine.frozen_panes(sheet) {
        Ok((rows, cols)) => {
            layout.frozen_rows = rows;
            layout.frozen_cols = cols;
        }
        Err(err) => log::error!("could not read frozen panes: {err}"),
    }
    layout
}

/// The grid's state in the reactive system: the model and a counter bumped
/// on every change, which the canvas reads to draw again.
#[derive(Clone, Copy)]
pub struct Grid {
    pub model: Stored<GridModel>,
    pub revision: Signal<u64>,
}

impl Grid {
    pub fn new(model: GridModel) -> Self {
        Self {
            model: stored(model),
            revision: signal(0),
        }
    }

    /// Changes the model and draws again.
    pub fn update<R>(&self, f: impl FnOnce(&mut GridModel) -> R) -> R {
        let result = self.model.with(f);
        self.revision.update(|r| *r = r.wrapping_add(1));
        result
    }

    /// The canvas element of the grid.
    pub fn view(self) -> impl IntoElement {
        let grid = self;
        canvas(move || {
            grid.revision.get();
            let palette = Palette::current();
            grid.model.with(|m| {
                let started = Instant::now();
                let scene = m.scene();
                let drawing = painter(&scene, &palette);
                if let Some(stats) = &mut m.stats {
                    stats.record.push(started.elapsed());
                    stats.items.push(scene.items.len());
                }
                drawing
            })
        })
        .flex_1()
        .on_layout(move |frame: &Bounds<Points>| {
            let (w, h) = (
                f64::from(frame.size.width.0),
                f64::from(frame.size.height.0),
            );
            grid.update(|m| m.resize(w, h));
        })
        .on_wheel(move |e: &WheelEvent| {
            // A wheel notch scrolls three rows, as in Excel; touchpads
            // scroll by their points.
            let row = grid.model.with(|m| m.layout.rows.default_size());
            let (mut dx, mut dy) = match e.delta {
                WheelDelta::Lines(l) => (f64::from(l.x) * 3.0 * row, f64::from(l.y) * 3.0 * row),
                WheelDelta::Points(p) => (f64::from(p.x.0), f64::from(p.y.0)),
            };
            if e.modifiers.shift && dx == 0.0 {
                (dx, dy) = (dy, 0.0);
            }
            grid.update(|m| m.scroll_by(dx, dy));
        })
    }
}
