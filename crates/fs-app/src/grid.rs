//! The grid view: one canvas that draws the visible cells, headers and
//! selection, and forwards the pointer, wheel and keys to [`GridModel`].

use std::sync::Arc;
use std::time::Instant;

use fs_core::navigation::{Direction, NavKey};
use nsh_core::keymap::Keystroke;
use nsh_core::prelude::*;

use crate::model::{GridKey, GridModel, Mods, PointerShape};
use crate::paint::{Palette, painter};

/// The canvas's text measurer, in points.
pub fn measure(font: &str, text: &str) -> f64 {
    f64::from(measure_text(font, text).0)
}

/// The grid's state in the reactive system: the model, a counter bumped on
/// every change (the canvas and status bar read it to draw again), the
/// pointer's shape and the handle that focuses the canvas.
#[derive(Clone, Copy)]
pub struct Grid {
    pub model: Stored<GridModel>,
    pub revision: Signal<u64>,
    cursor: Signal<Cursor>,
    /// The running drag auto-scroll, if any (dropping it stops it).
    auto_scroll: Stored<Option<Spawned<()>>>,
    pub focus: ElementRef,
}

/// The keys the grid takes before the platform's own defaults (focus moves,
/// the Alt menu). Others, such as Alt+F4, keep their usual meaning.
fn captured_keys() -> KeyCapture {
    let mut names: Vec<String> = Vec::new();
    for key in [
        "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
    ] {
        for mods in ["", "shift+", "ctrl+", "ctrl+shift+"] {
            names.push(format!("{mods}{key}"));
        }
    }
    for key in [
        "alt+pageup",
        "alt+pagedown",
        "alt+shift+pageup",
        "alt+shift+pagedown",
    ] {
        names.push(key.to_owned());
    }
    for key in ["ctrl+a", "shift+space", "ctrl+space", "ctrl+z", "ctrl+y"] {
        names.push(key.to_owned());
    }
    let keys: Arc<[Keystroke]> = names
        .iter()
        .filter_map(|name| match Keystroke::parse_with(name, false) {
            Ok(k) => Some(k),
            Err(err) => {
                log::error!("bad key name {name}: {err}");
                None
            }
        })
        .collect();
    KeyCapture::Keys(keys)
}

/// The grid key for a key event, if the grid uses it.
fn grid_key(e: &KeyEvent) -> Option<GridKey> {
    let m = e.modifiers;
    let nav = |k| Some(GridKey::Nav(k));
    match e.key.as_ref() {
        "ArrowUp" => nav(NavKey::Arrow(Direction::Up)),
        "ArrowDown" => nav(NavKey::Arrow(Direction::Down)),
        "ArrowLeft" => nav(NavKey::Arrow(Direction::Left)),
        "ArrowRight" => nav(NavKey::Arrow(Direction::Right)),
        "Home" => nav(NavKey::Home),
        "End" => nav(NavKey::End),
        "PageUp" => nav(NavKey::PageUp),
        "PageDown" => nav(NavKey::PageDown),
        " " if m.shift && !m.ctrl => Some(GridKey::WholeRows),
        " " if m.ctrl && !m.shift => Some(GridKey::WholeCols),
        _ if m.ctrl && !m.alt && !m.shift => match e.code.as_ref() {
            // By the physical key, as Excel does on other layouts.
            "KeyA" => Some(GridKey::SelectAll),
            "KeyZ" => Some(GridKey::Undo),
            "KeyY" => Some(GridKey::Redo),
            _ => None,
        },
        _ => None,
    }
}

fn mods_of(m: nsh_core::keymap::Modifiers) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
    }
}

fn point(p: Point<Points>) -> (f64, f64) {
    (f64::from(p.x.0), f64::from(p.y.0))
}

impl Grid {
    pub fn new(model: GridModel) -> Self {
        Self {
            model: stored(model),
            revision: signal(0),
            cursor: signal(Cursor::Default),
            auto_scroll: stored(None),
            focus: element_ref(),
        }
    }

    /// Changes the model and draws again.
    pub fn update<R>(&self, f: impl FnOnce(&mut GridModel) -> R) -> R {
        let result = self.model.with(f);
        self.revision.update(|r| *r = r.wrapping_add(1));
        result
    }

    /// Reads the model; call inside a reactive closure that should rerun
    /// on changes.
    pub fn read<R>(&self, f: impl FnOnce(&GridModel) -> R) -> R {
        self.revision.get();
        self.model.with(|m| f(m))
    }

    /// Starts the drag auto-scroll if the pointer is past an edge and it
    /// isn't running yet.
    fn start_auto_scroll(self) {
        let needed = self.model.with(|m| m.auto_scroll_speed() != (0.0, 0.0));
        let running = self.auto_scroll.with(|t| t.is_some());
        if needed && !running {
            self.auto_scroll_tick(None);
        }
    }

    /// One frame of the auto-scroll: scrolls by the time since the last
    /// frame, then asks for the next while the pointer stays out.
    fn auto_scroll_tick(self, last: Option<Instant>) {
        let grid = self;
        self.auto_scroll
            .replace(Some(request_animation_frame(move |now: Instant| {
                // The first frame scrolls a 60 Hz frame's worth.
                let dt = last.map_or(1.0 / 60.0, |l| {
                    now.saturating_duration_since(l).as_secs_f64().min(0.1)
                });
                let changed = grid.model.with(|m| m.auto_scroll(dt));
                if changed {
                    grid.revision.update(|r| *r = r.wrapping_add(1));
                }
                let more = grid.model.with(|m| m.auto_scroll_speed() != (0.0, 0.0));
                if more {
                    grid.auto_scroll_tick(Some(now));
                } else {
                    grid.auto_scroll.replace(None);
                }
            })));
    }

    fn set_cursor(self, shape: PointerShape) {
        let cursor = match shape {
            PointerShape::Normal => Cursor::Default,
            PointerShape::ColResize => Cursor::ColResize,
            PointerShape::RowResize => Cursor::RowResize,
        };
        if self.cursor.get_untracked() != cursor {
            self.cursor.set(cursor);
        }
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
        .focusable(true)
        .element_ref(&grid.focus)
        .capture_keys(captured_keys())
        .cursor(move || grid.cursor.get())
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
            if grid.model.with(|m| m.scroll_by(dx, dy)) {
                // A drag goes on extending under the pointer.
                grid.update(|m| {
                    if m.drag.is_some() {
                        let (x, y) = (f64::from(e.position.x.0), f64::from(e.position.y.0));
                        m.drag_to(x, y);
                    }
                });
            }
        })
        .on_press_down(move |e: &PressEvent| {
            grid.focus.focus();
            let (x, y) = point(e.position);
            grid.update(|m| m.press(x, y, mods_of(e.modifiers), e.clicks));
            let shape = grid.model.with(|m| m.pointer_shape(x, y));
            grid.set_cursor(shape);
        })
        .on_mouse_move(move |e: &MouseEvent| {
            let (x, y) = point(e.position);
            let dragging = grid.model.with(|m| m.drag.is_some());
            if dragging && e.pressed_button.is_some() {
                grid.update(|m| m.drag_to(x, y));
                grid.start_auto_scroll();
            } else if dragging {
                // The button came up where we did not hear it.
                grid.update(|m| m.release(x, y));
            }
            let shape = grid.model.with(|m| m.pointer_shape(x, y));
            grid.set_cursor(shape);
        })
        .on_mouse_leave(move |e: &MouseEvent| {
            let (x, y) = point(e.position);
            if grid.model.with(|m| m.drag.is_some()) {
                grid.update(|m| m.pointer_left(x, y));
                grid.start_auto_scroll();
            }
        })
        .on_press_up(move |e: &PressEvent| {
            let (x, y) = point(e.position);
            if grid.model.with(|m| m.drag.is_some()) {
                grid.update(|m| m.release(x, y));
            }
            grid.auto_scroll.replace(None);
            let shape = grid.model.with(|m| m.pointer_shape(x, y));
            grid.set_cursor(shape);
        })
        .on_key_down(move |e: &KeyEvent| {
            if let Some(key) = grid_key(e) {
                grid.update(|m| m.key(key, mods_of(e.modifiers)));
            }
        })
    }
}
