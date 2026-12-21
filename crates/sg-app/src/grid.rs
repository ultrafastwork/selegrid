//! The grid view: one canvas that draws the visible cells, headers and
//! selection, the in-cell editor over it, and the formula bar above. Input
//! goes to [`GridModel::input`]; this file only translates events, moves
//! the keyboard focus, runs recalculations on a worker thread and shows the
//! model's dialogs.

use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use sg_core::navigation::{Direction, NavKey};
use sg_core::{Advance, EditMode, RecalcJob};
use sg_io::recovery::{RecoveryInfo, RecoveryStore};

use crate::chart_edit::{ChartAction, ChartPage};
use crate::charts::ChartJob;
use crate::clipboard::{ClipTask, PasteKind, PasteSpecial};
use crate::colors;
use crate::data::{DataAction, Dialog};
use crate::document::{FileTask, Handoff, WriteTarget};
use crate::filters::{FilterAction, FilterChoice};
use crate::system_clipboard;
use crate::view::{ViewAction, on_screen};
use nsh_base::theme;
use nsh_core::ScrollbarSetting;
use nsh_core::element::desktop::{MenuItem, popup_menu, popup_menu_at};
use nsh_core::element::{create_root, input};
use nsh_core::keymap::{Keystroke, OverFocused, When};
use nsh_core::prelude::*;
use sg_render::scene::Rect;

use crate::actions::{RibbonKey, RibbonState};
use crate::editing::{
    Alert, Ask, CALCULATING_HINT, EditKey, Input, LINE_HEIGHT, chars_of, utf16_of,
};
use crate::format_cells::FormatPage;
use crate::formatting::{FormatAction, shortcut_code};
use crate::message::{self, Question, message};
use crate::model::{GridKey, GridModel, Mods, PointerShape};
use crate::paint::{ANT_DASH, Palette, chart_painter, painter};
use crate::pictures::{Inserts, PictureAction, PictureWrite, load};
use crate::ribbon::icons::Icon;
use crate::ribbon::spec::Prompt;
use crate::ribbon::view::glyph;
use crate::sheets::{ContextKind, LineAction, SheetAction};
use crate::shelf;
use crate::shortcuts::QuickKey;
use crate::valid::ValidAction;
use sg_calc::Axis;
use sg_calc::drawing::{Drawn, Media, NewImage, Piece, Placement};
use sg_calc::style::{FormatChange, Underline};
use sg_core::format::BorderPreset;

/// The canvas's text measurer, in points.
pub fn measure(font: &str, text: &str) -> f64 {
    f64::from(measure_text(font, text).0)
}

/// What the ribbon does with the grid's keys and presses before the grid.
#[derive(Clone)]
pub struct Hooks {
    /// A key down: whether it was used.
    pub key: Rc<dyn Fn(&KeyEvent) -> bool>,
    /// Whether the character typed now belongs to a key used there.
    pub character: Rc<dyn Fn() -> bool>,
    /// A press on the cells.
    pub press: Rc<dyn Fn()>,
    /// Asks for a value (Row Height...).
    pub ask: Rc<dyn Fn(Prompt)>,
    /// Opens Find.
    pub find: Rc<dyn Fn()>,
}

/// The grid's state in the reactive system: the model, a counter bumped on
/// every change (what draws reads it to draw again), the pointer's shape,
/// the handles of the canvas and the two text boxes, and running tasks.
#[derive(Clone, Copy)]
pub struct Grid {
    pub model: Stored<GridModel>,
    pub revision: Signal<u64>,
    cursor: Signal<Cursor>,
    /// The running drag auto-scroll, if any (dropping it stops it).
    auto_scroll: Stored<Option<Spawned<()>>>,
    /// The frame that goes on with conditional formats.
    rules_frame: Stored<Option<Spawned<()>>>,
    /// A worker works out large charts.
    chart_work: Stored<Option<Spawned<()>>>,
    chart_running: Stored<bool>,
    /// The frame that sends what a closed window of ours asked for.
    after_dialog: Stored<Option<Spawned<()>>>,
    /// The canvas, which has the keyboard while no cell is edited.
    pub focus: ElementRef,
    /// Find's text box while its strip shows: it gets the keyboard back after
    /// Find's messages.
    pub find_box: Stored<Option<ElementRef>>,
    /// The Print page covers the grid.
    pub printing: Signal<bool>,
    /// The in-cell editor.
    pub cell_input: ElementRef,
    /// The formula bar's text box.
    pub bar_input: ElementRef,
    /// The editor was showing after the last change.
    editing: Stored<bool>,
    /// The model's `push` the text boxes have.
    pushed: Stored<u64>,
    /// The recalculations running on a worker thread, one after another.
    recalc: Stored<Option<Spawned<()>>>,
    recalc_running: Stored<bool>,
    /// Redraws the status bar when a recalculation takes long.
    hint: Stored<Option<Spawned<()>>>,
    /// The dialogs shown one after another.
    alerts: Stored<Option<Spawned<()>>>,
    alert_open: Stored<bool>,
    /// Where AutoRecover copies go (made at startup, off the UI thread).
    pub recovery: Stored<Option<Arc<RecoveryStore>>>,
    /// File writes running on worker threads, and how many.
    writes: Stored<Vec<Spawned<()>>>,
    writes_running: Stored<u32>,
    /// The latest clipboard write and read, on worker threads.
    clip_write: Stored<Option<Spawned<()>>>,
    clip_read: Stored<Option<Spawned<()>>>,
    /// Image files being read, and how many are.
    reading: Stored<Vec<Spawned<()>>>,
    readers: Stored<usize>,
    /// The copied cells' dash offset, marching while there are any.
    ants: Stored<Option<AnimatedValue>>,
    /// A popup menu is open: the canvas captures no keys meanwhile (NSH's
    /// key hook would take the menu's Escape, arrows and Enter, and the
    /// menu would stop answering), and the task waiting for it to close.
    menu_open: Signal<bool>,
    menu: Stored<Option<Spawned<()>>>,
    /// The open menu's owner (disposing it closes the menu), and where
    /// the last one opened.
    menu_owner: Stored<Option<Owner>>,
    menu_place: Stored<Option<Point<Points>>>,
    /// When the last menu closed ([`Grid::menu_took_key`]).
    menu_closed: Stored<Option<Instant>>,
    /// Finds the place of a menu a key opens ([`Grid::show_menu_by`]).
    menu_opening: Stored<Option<Spawned<()>>>,
    /// What the ribbon's buttons show, and what it was made from: set only
    /// when it changes, so scrolling reruns nothing in the ribbon.
    pub ribbon: Signal<RibbonState>,
    ribbon_key: Stored<Option<RibbonKey>>,
    hooks: Stored<Option<Hooks>>,
    /// The window of ours open over the grid, if any.
    pub dialog: Signal<Option<Dialog>>,
    /// The message boxes to answer, the one shown first.
    pub messages: Signal<Vec<Question>>,
    /// The open list of a filter's button, if any.
    pub filter_menu: Signal<Option<FilterChoice>>,
    /// The open list of a cell.
    pub valid_list: Signal<Option<crate::valid::ListChoice>>,
    /// A box for several lines has the keyboard: Enter is a new line there.
    pub in_message: Signal<bool>,
    /// The message beside the active cell.
    pub prompt: Signal<Option<crate::valid::Prompt>>,
    /// Adds up a big selection for the status bar, slice by slice.
    totals: Stored<Option<Spawned<()>>>,
    /// What is left of a Ctrl+wheel turn, in notches, until it zooms.
    zoom_turn: Stored<f64>,
    /// The canvas takes every key (key tips or the File page show).
    all_keys: Signal<bool>,
    /// The owner the grid was made under. Tasks start under it: an input
    /// handler may run under a key binding that ends with the edit, and
    /// its owner would cancel them.
    owner: Owner,
}

/// The keys the canvas takes before the platform's own defaults (focus
/// moves, the Alt menu). Others, such as Alt+F4, keep their usual meaning.
fn captured_names() -> Vec<String> {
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
        "ctrl+a",
        "space",
        "shift+space",
        "ctrl+space",
        "ctrl+z",
        "ctrl+y",
        "enter",
        "shift+enter",
        "tab",
        "shift+tab",
        "f2",
        "delete",
        "backspace",
        "escape",
        "ctrl+c",
        "ctrl+x",
        "ctrl+v",
        "ctrl+d",
        "ctrl+r",
        "ctrl+alt+v",
        "ctrl+alt+l",
        "ctrl+shift+l",
        "alt+down",
        "ctrl+shift+space",
        "ctrl+backspace",
        "shift+backspace",
        "alt+backspace",
        "shift+delete",
        "ctrl+insert",
        "shift+insert",
        "alt+;",
    ] {
        names.push(key.to_owned());
    }
    names
}

fn captured_keys() -> KeyCapture {
    let keys: Arc<[Keystroke]> = captured_names()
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

/// What a key on the canvas means, if anything.
fn canvas_input(e: &KeyEvent) -> Option<Input> {
    let m = e.modifiers;
    let mods = mods_of(m);
    let key = |k| Some(Input::Key(k, mods));
    let nav = |k| key(GridKey::Nav(k));
    let format = |a| Some(Input::Format(a));
    let quick = |k| Some(Input::Quick(k));
    let plain = !m.ctrl && !m.alt;
    match e.key.as_ref() {
        "ArrowUp" => nav(NavKey::Arrow(Direction::Up)),
        // Alt+Down opens the active cell's list, or its filter button's.
        "ArrowDown" if m.alt && !m.ctrl && !m.shift => {
            Some(Input::Data(DataAction::Valid(ValidAction::OpenList)))
        }
        "ArrowDown" => nav(NavKey::Arrow(Direction::Down)),
        "ArrowLeft" => nav(NavKey::Arrow(Direction::Left)),
        "ArrowRight" => nav(NavKey::Arrow(Direction::Right)),
        "Home" => nav(NavKey::Home),
        "End" => nav(NavKey::End),
        "PageUp" => nav(NavKey::PageUp),
        "PageDown" => nav(NavKey::PageDown),
        // Typed characters come through `on_key_char`, but not a space.
        " " if plain && !m.shift => Some(Input::Type(" ".to_owned())),
        " " if m.shift && !m.ctrl => key(GridKey::WholeRows),
        " " if m.ctrl && !m.shift => key(GridKey::WholeCols),
        "Enter" if plain => key(GridKey::Advance(if m.shift {
            Advance::Up
        } else {
            Advance::Down
        })),
        "Tab" if plain => key(GridKey::Advance(if m.shift {
            Advance::Left
        } else {
            Advance::Right
        })),
        " " if m.ctrl && m.shift => quick(QuickKey::EntireSheet),
        "F2" if plain && !m.shift => key(GridKey::StartEdit),
        "F4" if plain && !m.shift => quick(QuickKey::Repeat),
        "F4" if !m.alt && m.shift => quick(QuickKey::FindAgain { backwards: m.ctrl }),
        "F8" if plain && !m.shift => quick(QuickKey::ExtendMode),
        "F8" if plain => quick(QuickKey::AddMode),
        "F9" if plain => quick(QuickKey::Calculate),
        "Delete" if plain && !m.shift => key(GridKey::Delete),
        "Delete" if plain => Some(Input::Copy { cut: true }),
        "Insert" if m.ctrl && !m.alt && !m.shift => Some(Input::Copy { cut: false }),
        "Insert" if plain && m.shift => Some(Input::Paste {
            special: PasteSpecial::default(),
            ours: false,
        }),
        "Backspace" if plain && !m.shift => key(GridKey::Backspace),
        "Backspace" if plain => quick(QuickKey::OnlyActive),
        "Backspace" if m.ctrl && !m.alt && !m.shift => quick(QuickKey::ShowActive),
        "Backspace" if m.alt && !m.ctrl && !m.shift => key(GridKey::Undo),
        "Escape" if plain && !m.shift => key(GridKey::Escape),
        _ if m.alt && !m.ctrl && !m.shift && e.code.as_ref() == "Semicolon" => {
            quick(QuickKey::VisibleCells)
        }
        _ if m.ctrl && m.alt && !m.shift && e.code.as_ref() == "KeyL" => {
            Some(Input::Data(DataAction::Filter(FilterAction::Reapply)))
        }
        // Ctrl+Alt+Plus and Minus zoom.
        _ if m.ctrl && m.alt => match e.code.as_ref() {
            "Equal" | "NumpadAdd" => Some(Input::View(ViewAction::ZoomStep(true))),
            "Minus" | "NumpadSubtract" => Some(Input::View(ViewAction::ZoomStep(false))),
            _ => None,
        },
        _ if m.ctrl && !m.alt && !m.shift => match e.code.as_ref() {
            "Backquote" => Some(Input::View(ViewAction::Formulas)),
            // By the physical key, as Excel does on other layouts.
            "KeyA" => key(GridKey::SelectAll),
            "KeyC" => Some(Input::Copy { cut: false }),
            "KeyX" => Some(Input::Copy { cut: true }),
            "KeyV" => Some(Input::Paste {
                special: PasteSpecial::default(),
                ours: false,
            }),
            "KeyD" => key(GridKey::FillDown),
            "KeyR" => key(GridKey::FillRight),
            "KeyZ" => key(GridKey::Undo),
            "KeyY" => key(GridKey::Redo),
            "KeyB" | "Digit2" => format(FormatAction::Bold),
            "KeyI" | "Digit3" => format(FormatAction::Italic),
            "KeyU" | "Digit4" => format(FormatAction::Underline(Underline::Single)),
            "Digit5" => format(FormatAction::Strike),
            "Digit1" => quick(QuickKey::FormatCells(FormatPage::Number)),
            "Semicolon" => quick(QuickKey::Now { time: false }),
            "Quote" => quick(QuickKey::CopyAbove { value: false }),
            "Period" => quick(QuickKey::NextCorner),
            "NumpadMultiply" => quick(QuickKey::Region),
            _ => None,
        },
        _ if m.ctrl && !m.alt && m.shift => {
            // Ctrl+Shift+~ ! # $ % @ ^ & _, by the US layout's keys.
            let c = match e.code.as_ref() {
                "Backquote" => '~',
                "Digit1" => '!',
                "Digit2" => '@',
                "Digit3" => '#',
                "Digit4" => '$',
                "Digit5" => '%',
                "Digit6" => '^',
                "Digit7" => return format(FormatAction::Borders(BorderPreset::Outside)),
                "Minus" => return format(FormatAction::Borders(BorderPreset::None)),
                "KeyL" => return Some(Input::Data(DataAction::Filter(FilterAction::Toggle))),
                "Digit8" => return quick(QuickKey::Region),
                "Semicolon" => return quick(QuickKey::Now { time: true }),
                "Quote" => return quick(QuickKey::CopyAbove { value: true }),
                "KeyF" | "KeyP" => return quick(QuickKey::FormatCells(FormatPage::Font)),
                "KeyV" => {
                    return Some(Input::Paste {
                        special: PasteSpecial {
                            what: PasteKind::Values,
                            ..PasteSpecial::default()
                        },
                        ours: false,
                    });
                }
                _ => return None,
            };
            let code = shortcut_code(c)?;
            format(FormatAction::Set(FormatChange::NumberFormat(
                code.to_owned(),
            )))
        }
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

/// Binds `keystroke` while the current owner lives, in text boxes too and
/// ahead of their own use of it.
pub(crate) fn bind(keystroke: &str, handler: impl Fn() + 'static) {
    on_key_with(
        keystroke,
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            repeat: true,
            ..KeyOptions::default()
        },
        move |_| handler(),
    );
}

/// Ctrl+wheel: the notches turned. NSH's lines are already a notch times
/// Windows' setting, so a step of them counts as one notch whatever it says.
fn zoom_turn(delta: WheelDelta) -> f64 {
    match delta {
        WheelDelta::Lines(l) if l.y == 0.0 => 0.0,
        WheelDelta::Lines(l) => f64::from(l.y.signum()),
        WheelDelta::Points(p) => f64::from(p.y.0) / NOTCH,
    }
}

/// How far `x` and `y` lines of a wheel scroll, in sheet points: a row a line,
/// and sideways (or with Shift) a column a line.
fn wheel_scroll(x: f64, y: f64, sideways: bool, col: f64, row: f64) -> (f64, f64) {
    if sideways && x == 0.0 {
        (y * col, 0.0)
    } else {
        (x * col, y * row)
    }
}

/// A wheel notch, as the points a touchpad or a fine wheel sends.
const NOTCH: f64 = 48.0;

/// How long after a menu closes the key that closed it can still arrive
/// elsewhere.
const MENU_KEY: std::time::Duration = std::time::Duration::from_millis(200);

/// Binds Enter to what OK does in a window or list of ours while the
/// current owner lives: from its text boxes, and from a control that was
/// clicked. A control that Tab reached is pressed instead.
pub(crate) fn bind_ok(grid: Grid, ok: impl Fn() + 'static) {
    on_key_with(
        "enter",
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Pointer,
            ..KeyOptions::default()
        },
        move |_| {
            if !grid.menu_took_key() {
                ok();
            }
        },
    );
}

/// A text box that takes the keyboard as it appears, with `text` (what it
/// starts with) selected, so typing replaces it. `select_text_on_focus`
/// alone leaves the text unselected when the box opens from a menu.
pub(crate) fn open_selected(
    field: nsh_core::element::Input,
    text: &str,
) -> nsh_core::element::Input {
    open_selected_as(field, text, element_ref())
}

/// The same, as `field_ref`.
pub(crate) fn open_selected_as(
    field: nsh_core::element::Input,
    text: &str,
    field_ref: ElementRef,
) -> nsh_core::element::Input {
    let end = utf16_of(text, text.chars().count());
    let task = stored(None::<Spawned<()>>);
    task.replace(Some(request_animation_frame(move |_| {
        field_ref.focus();
        field_ref.set_selection(0, end);
    })));
    field
        .element_ref(&field_ref)
        .auto_focus(true)
        .select_text_on_focus(true)
}

/// Lets file writes take turns in the order they were asked for.
static WRITES: Turns = Turns::new();

/// Tickets served in order: [`Turns::wait_for`] returns once every
/// earlier ticket's turn is over.
struct Turns {
    /// (next ticket, ticket being served)
    state: Mutex<(u64, u64)>,
    changed: Condvar,
}

/// A turn, over when dropped.
struct Turn(u64);

impl Turns {
    const fn new() -> Self {
        Turns {
            state: Mutex::new((0, 0)),
            changed: Condvar::new(),
        }
    }

    fn take_ticket(&self) -> u64 {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.0 += 1;
        state.0 - 1
    }

    fn wait_for(&'static self, ticket: u64) -> Turn {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while state.1 != ticket {
            state = self.changed.wait(state).unwrap_or_else(|p| p.into_inner());
        }
        Turn(ticket)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = WRITES.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 = self.0 + 1;
        WRITES.changed.notify_all();
    }
}

impl Grid {
    pub fn new(model: GridModel) -> Self {
        let state = model.ribbon_state();
        Self {
            model: stored(model),
            revision: signal(0),
            cursor: signal(Cursor::Default),
            auto_scroll: stored(None),
            rules_frame: stored(None),
            chart_work: stored(None),
            chart_running: stored(false),
            after_dialog: stored(None),
            focus: element_ref(),
            find_box: stored(None),
            printing: signal(false),
            cell_input: element_ref(),
            bar_input: element_ref(),
            editing: stored(false),
            pushed: stored(0),
            recalc: stored(None),
            recalc_running: stored(false),
            hint: stored(None),
            alerts: stored(None),
            alert_open: stored(false),
            recovery: stored(None),
            writes: stored(Vec::new()),
            writes_running: stored(0),
            clip_write: stored(None),
            clip_read: stored(None),
            reading: stored(Vec::new()),
            readers: stored(0),
            ants: stored(None),
            menu_open: signal(false),
            menu: stored(None),
            menu_owner: stored(None),
            menu_opening: stored(None),
            menu_place: stored(None),
            menu_closed: stored(None),
            ribbon: signal(state),
            ribbon_key: stored(None),
            hooks: stored(None),
            dialog: signal(None),
            messages: signal(Vec::new()),
            filter_menu: signal(None),
            valid_list: signal(None),
            in_message: signal(false),
            prompt: signal(None),
            totals: stored(None),
            zoom_turn: stored(0.0),
            all_keys: signal(false),
            owner: Owner::current(),
        }
    }

    /// A point of the canvas, in points of the sheet at 100%.
    fn at(self, p: Point<Points>) -> (f64, f64) {
        let (x, y) = point(p);
        let zoom = self.model.with(|m| m.zoom());
        (x / zoom, y / zoom)
    }

    /// Ctrl+wheel: `turn` notches (down is positive) zoom, as in Excel.
    fn turn_zoom(self, turn: f64) {
        let notches = self.zoom_turn.with(|t| {
            *t += turn;
            let whole = t.trunc();
            *t -= whole;
            whole
        });
        if notches != 0.0 {
            let up = -notches.clamp(-50.0, 50.0) as i32;
            self.send(Input::View(ViewAction::ZoomWheel(up)));
        }
    }

    /// Shows a popup menu of `items` at the pointer. Every menu of the app
    /// opens here: while it is open the canvas lets its keys go, or the
    /// menu's own keys would not reach it (see `menu_open`).
    pub fn show_menu(self, items: Vec<MenuItem>) {
        self.show_menu_at(items, None, || {});
    }

    /// As [`Grid::show_menu`], with its top left corner at `at` (window
    /// points); `closed` runs once it closes.
    pub fn show_menu_at(
        self,
        items: Vec<MenuItem>,
        at: Option<Point<Points>>,
        closed: impl FnOnce() + 'static,
    ) {
        self.close_menu();
        self.menu_open.set(true);
        self.menu_place.replace(at);
        let (owner, answer) = self.owner.run(|| {
            create_root(|| match at {
                Some(at) => popup_menu_at(items, at),
                None => popup_menu(items),
            })
        });
        self.menu_owner.replace(Some(owner));
        let grid = self;
        let task = self.spawn_task(async move {
            let () = answer.await;
            grid.menu_open.set(false);
            grid.menu_closed.replace(Some(Instant::now()));
            closed();
        });
        self.menu.replace(Some(task));
    }

    /// Closes the open list of a filter's button.
    pub fn close_filter(self) {
        self.filter_menu.set(None);
        self.refocus();
    }

    /// Closes the open list of a cell.
    pub fn close_list(self) {
        self.valid_list.set(None);
        self.refocus();
    }

    /// The same, then sends `input` in the next frame: the grid must not
    /// hear the key that closed the list.
    pub fn close_list_then(self, input: Input) {
        self.valid_list.set(None);
        self.send_next_frame(input);
    }

    /// Adds up the selection for the status bar: a slice now, the rest in
    /// slices between other work.
    fn count_totals(self) {
        self.totals.replace(None);
        if self.model.with(|m| m.count_selection()) {
            let next = self.owner.run(|| {
                set_timeout(std::time::Duration::from_millis(1), move || {
                    self.count_totals();
                    if self.totals.with(|t| t.is_none()) {
                        self.revision.update(|r| *r = r.wrapping_add(1));
                    }
                })
            });
            self.totals.replace(Some(next));
        }
    }

    /// Closes the window of ours that is open.
    pub fn close_dialog(self) {
        self.dialog.set(None);
        self.refocus();
    }

    /// Closes the open menu, if any, with nothing chosen.
    pub fn close_menu(self) {
        // The task first: what it does at the end is for this menu only.
        self.menu.replace(None);
        if let Some(owner) = self.menu_owner.replace(None) {
            owner.dispose();
        }
        self.menu_open.set(false);
    }

    /// Whether a key or press now is the menu's: it is open, or that very
    /// key closed it (the window behind can hear it just after).
    pub fn menu_took_key(self) -> bool {
        self.menu_is_open()
            || self
                .menu_closed
                .with(|t| t.is_some_and(|t| t.elapsed() < MENU_KEY))
    }

    /// Opens a menu at `dx`, `dy` (points) from the top left corner of
    /// `control`, the one `e` pressed: by the pointer or by a key, which
    /// has no place of its own.
    pub fn show_menu_by(
        self,
        control: &ElementRef,
        e: &PressEvent,
        (dx, dy): (f32, f32),
        items: Vec<MenuItem>,
    ) {
        let open = move |x: f32, y: f32| {
            let at = Point {
                x: Points(x + dx),
                y: Points(y + dy),
            };
            self.show_menu_at(items, Some(at), || {});
        };
        if e.clicks > 0 {
            open(
                e.page_position.x.0 - e.position.x.0,
                e.page_position.y.0 - e.position.y.0,
            );
            return;
        }
        let place = control.measure();
        let task = self.spawn_task(async move {
            if let Some(m) = place.await {
                open(m.page.x.0, m.page.y.0);
            }
        });
        self.menu_opening.replace(Some(task));
    }

    pub fn menu_is_open(self) -> bool {
        self.menu_open.get_untracked()
    }

    /// Where the last menu opened, unless at the pointer.
    pub fn last_menu_place(self) -> Option<Point<Points>> {
        self.menu_place.with(|p| *p)
    }

    /// Lets the ribbon see keys and presses first.
    pub fn set_hooks(self, hooks: Hooks) {
        self.hooks.replace(Some(hooks));
    }

    fn hooks(self) -> Option<Hooks> {
        self.hooks.with(|h| h.clone())
    }

    /// Whether the canvas takes every key.
    pub fn take_all_keys(self, all: bool) {
        if self.all_keys.get_untracked() != all {
            self.all_keys.set(all);
        }
    }

    /// Gives the keyboard to the editor if a cell is edited, else to the
    /// canvas.
    ///
    /// A window of ours that is open keeps the keyboard.
    pub fn refocus(self) {
        if self.dialog.with_untracked(Option::is_some)
            || self.printing.get_untracked()
            || message::is_open()
        {
            return;
        }
        let in_bar = self.model.with(|m| match &m.editor {
            Some(e) if !m.hide_editor => Some(e.in_formula_bar()),
            _ => None,
        });
        match in_bar {
            Some(in_bar) => self.editor_input(in_bar).focus(),
            None => self.focus.focus(),
        }
    }

    /// Sends the ribbon what its buttons show, if it changed.
    fn refresh_ribbon(self) {
        let Some(key) = self.model.with(|m| m.ribbon_key()) else {
            return;
        };
        if self.ribbon_key.replace(Some(key)) == Some(key) {
            return;
        }
        let state = self.model.with(|m| m.ribbon_state());
        if self.ribbon.with_untracked(|s| *s != state) {
            self.ribbon.set(state);
        }
    }

    /// Runs `future` under the grid's owner: it lives as long as the grid,
    /// whatever handler starts it, until the returned handle is dropped.
    pub fn spawn_task(self, future: impl Future<Output = ()> + 'static) -> Spawned<()> {
        self.owner.run(|| spawn(future))
    }

    /// Writes an export on a worker thread (the file, or the AutoRecover
    /// copy), then tells the model how it went. A saved file makes the
    /// AutoRecover copy needless.
    fn write(self, task: FileTask) {
        let FileTask {
            target,
            format,
            exported,
            kept,
            source,
            changes,
        } = task;
        let recovery = self.recovery.with(|r| r.clone());
        let info = self.model.with(|m| RecoveryInfo {
            name: m.doc.name.clone(),
            path: m.doc.path.clone(),
            saved_at: sg_io::recovery::now(),
        });
        let grid = self;
        let job_target = target.clone();
        let turn = WRITES.take_ticket();
        let task = self.spawn_task(async move {
            let written = blocking(move || {
                // Writes run in the order they were asked for: a big save
                // can still be writing when the next one comes.
                let _turn = WRITES.wait_for(turn);
                match &job_target {
                    WriteTarget::File(path) => {
                        let result = sg_io::write_file(
                            path,
                            format,
                            exported,
                            Some(&kept),
                            source.as_deref(),
                        );
                        if result.is_ok()
                            && let Some(store) = &recovery
                        {
                            store.clear();
                        }
                        result
                    }
                    WriteTarget::Recovery => match &recovery {
                        Some(store) => {
                            let bytes = sg_io::xlsx_bytes(exported, &kept, source.as_deref())?;
                            store.save(&bytes, &info).map_err(|e| e.to_string())
                        }
                        None => Err("no AutoRecover folder".to_owned()),
                    },
                }
            })
            .await;
            let result = written.unwrap_or_else(|err| Err(format!("the save stopped: {err}")));
            grid.update(|m| {
                m.input(Input::Written {
                    target,
                    format,
                    result,
                    changes,
                });
            });
            grid.writes_running.with(|n| *n = n.saturating_sub(1));
        });
        self.writes.with(|tasks| {
            if self.writes_running.with(|n| *n == 0) {
                tasks.clear();
            }
            tasks.push(task);
        });
        self.writes_running.with(|n| *n += 1);
    }

    /// Pastes: our copy if the clipboard still holds it, else what another
    /// program copied.
    pub fn paste(self, special: PasteSpecial) {
        let current = system_clipboard::sequence();
        self.update(|m| {
            let ours = m.clipboard_is_ours(current);
            m.input(Input::Paste { special, ours });
        });
    }

    /// Paste Special (Ctrl+Alt+V): Excel's common choices as a menu.
    pub fn paste_special_menu(self) {
        self.show_menu(self.paste_items());
    }

    /// The Paste menu's items.
    pub fn paste_items(self) -> Vec<MenuItem> {
        let grid = self;
        let item = move |label: &'static str, what: PasteKind, transpose: bool, skip: bool| {
            MenuItem::new(label).on_select(move || {
                grid.paste(PasteSpecial {
                    what,
                    transpose,
                    skip_blanks: skip,
                });
                grid.focus.focus();
            })
        };
        vec![
            item("Paste", PasteKind::All, false, false),
            item("Formulas", PasteKind::Formulas, false, false),
            item("Values", PasteKind::Values, false, false),
            item("Formatting", PasteKind::Formats, false, false),
            item("Validation", PasteKind::Validation, false, false),
            MenuItem::separator(),
            item("Transpose", PasteKind::All, true, false),
            item("Values, Transposed", PasteKind::Values, true, false),
            item("Skip Blanks", PasteKind::All, false, true),
        ]
    }

    /// Clipboard work on a worker thread: our copy onto the clipboard, or
    /// what another program put there into a paste.
    fn clip(self, task: ClipTask) {
        let grid = self;
        match task {
            ClipTask::Write { id, data } => {
                system_clipboard::newest(id);
                let task = self.spawn_task(async move {
                    let done = blocking(move || system_clipboard::write(id, &data)).await;
                    let result = done.unwrap_or_else(|err| Err(err.to_string()));
                    if result.as_ref().is_err_and(|e| e == "a newer copy came") {
                        return;
                    }
                    grid.update(|m| m.input(Input::ClipboardWritten { id, result }));
                });
                self.clip_write.replace(Some(task));
            }
            ClipTask::WritePictures { id, pictures } => {
                system_clipboard::newest(id);
                let task = self.spawn_task(async move {
                    let pictures = grid.with_chart_images(pictures).await;
                    let done =
                        blocking(move || system_clipboard::write_pictures(id, &pictures)).await;
                    let result = done.unwrap_or_else(|err| Err(err.to_string()));
                    if result.as_ref().is_err_and(|e| e == "a newer copy came") {
                        return;
                    }
                    grid.update(|m| m.input(Input::ClipboardWritten { id, result }));
                });
                self.clip_write.replace(Some(task));
            }
            ClipTask::Read { special } => {
                let generation = self.model.with(|m| m.generation);
                let task = self.spawn_task(async move {
                    let read = blocking(move || {
                        let found = system_clipboard::read()?;
                        Ok(found.map(|f| f.images(generation)))
                    })
                    .await;
                    let read = read.unwrap_or_else(|err| Err(err.to_string()));
                    grid.update(|m| match read {
                        Ok(Some(Ok(images))) => {
                            m.input(Input::InsertPictures(Handoff::new(images)));
                        }
                        Ok(Some(Err(block))) => m.input(Input::PasteForeign {
                            block: Arc::new(block),
                            special,
                        }),
                        Ok(None) => {
                            m.message = Some("There's nothing on the clipboard to paste.".into());
                        }
                        Err(why) => m.message = Some(format!("Couldn't use the clipboard: {why}")),
                    });
                });
                self.clip_read.replace(Some(task));
            }
        }
    }

    /// With images in place of the charts: light, as on paper, and sharp
    /// when they are made larger.
    async fn with_chart_images(self, mut pictures: PictureWrite) -> PictureWrite {
        const SCALE: f64 = 2.0;
        const LONGEST: f64 = 4_096.0;
        let mut drawn = pictures.drawn.to_vec();
        for (id, (items, (w, h))) in std::mem::take(&mut pictures.charts) {
            let Some((d, _)) = drawn.iter_mut().find(|(d, _)| d.id == id) else {
                continue;
            };
            let painter = self.model.with(|m| {
                let looks = &m.looks;
                chart_painter(&items, &Palette::light(), &mut |key, size| {
                    looks.borrow_mut().css(key, size).to_owned()
                })
            });
            let size = nsh_core::geometry::size(Points(w.ceil() as f32), Points(h.ceil() as f32));
            let mut options = nsh_core::canvas::render::RenderOptions::default();
            options.scale = Some(SCALE.min(LONGEST / w.max(h).max(1.0)) as f32);
            match painter.render(size, options).await {
                Ok(png) => {
                    let image = Media::New(NewImage::new("png", png.to_vec()));
                    let piece = Piece::whole(image, None);
                    *d = Drawn::picture(&d.name, d.anchor, d.turn, piece);
                }
                Err(err) => log::error!("{} could not be drawn: {err:?}", d.name),
            }
        }
        pictures.drawn = drawn.into();
        pictures
    }

    /// Reads image files on a worker and puts them on the sheet: at `at` (a
    /// point of the window they were dropped on), else at the active cell.
    pub fn insert_files(self, paths: Vec<PathBuf>, at: Option<Point<Points>>) {
        let grid = self;
        let generation = self.model.with(|m| m.generation);
        let task = self.spawn_task(async move {
            let canvas = grid.focus.measure().await;
            let at = at.zip(canvas).map(|(at, canvas)| {
                let (x, y) = point(at);
                let (left, top) = point(canvas.page);
                let zoom = grid.model.with(|m| m.zoom());
                ((x - left) / zoom, (y - top) / zoom)
            });
            let read = blocking(move || load(&paths)).await;
            let (ready, failed) = read.unwrap_or_else(|err| (Vec::new(), vec![err.to_string()]));
            grid.send(Input::InsertPictures(Handoff::new(Inserts {
                generation,
                at,
                ready,
                failed,
            })));
            grid.refocus();
            grid.readers.with(|n| *n = n.saturating_sub(1));
        });
        self.reading.with(|tasks| {
            // The finished ones go once none runs.
            if self.readers.with(|n| *n == 0) {
                tasks.clear();
            }
            tasks.push(task);
        });
        self.readers.with(|n| *n += 1);
    }

    /// Draws again whenever pictures are ready, and once more when they
    /// show: what they replace goes then.
    pub fn watch_pictures(self) -> Spawned<()> {
        let grid = self;
        self.spawn_task(async move {
            loop {
                shelf::came().await;
                grid.revision.update(|r| *r = r.wrapping_add(1));
                timer(shelf::SETTLES + Duration::from_millis(20)).await;
                grid.revision.update(|r| *r = r.wrapping_add(1));
            }
        })
    }

    /// Starts the marching ants when cells are copied and stops them after:
    /// the canvas reads the animated dash offset, so marching costs no
    /// redraws of the scene.
    fn march_ants(self) {
        let copied = self.model.with(|m| m.copied.is_some());
        let running = self.ants.with(|a| a.is_some());
        if copied && !running {
            let value = self.owner.run(|| animated_value(0.0));
            drop(
                value.keyframes(
                    [Keyframe::new(0.0), Keyframe::new(-2.0 * ANT_DASH)],
                    KeyframeTiming::new(500.0)
                        .easing(Easing::Linear)
                        .infinite()
                        .frame_rate(20.0),
                ),
            );
            self.ants.replace(Some(value));
            self.revision.update(|r| *r = r.wrapping_add(1));
        } else if !copied && running {
            if let Some(value) = self.ants.with(|a| a.take()) {
                value.stop();
            }
            self.revision.update(|r| *r = r.wrapping_add(1));
        }
    }

    /// Changes the model and draws again, then follows up: a recalculation
    /// to run, the keyboard focus, the editor's selection, dialogs.
    pub fn update<R>(&self, f: impl FnOnce(&mut GridModel) -> R) -> R {
        let result = self.model.with(f);
        self.revision.update(|r| *r = r.wrapping_add(1));
        self.follow_up(false);
        result
    }

    /// Hands input to the model.
    pub fn send(&self, input: Input) {
        self.update(|m| m.input(input));
    }

    /// Reads the model; call inside a reactive closure that should rerun
    /// on changes.
    pub fn read<R>(&self, f: impl FnOnce(&GridModel) -> R) -> R {
        self.revision.get();
        self.model.with(|m| f(m))
    }

    /// The text box the editor types in.
    fn editor_input(self, in_bar: bool) -> ElementRef {
        if in_bar {
            self.bar_input
        } else {
            self.cell_input
        }
    }

    /// After a change: starts a waiting recalculation, gives the keyboard
    /// to the editor (or back to the canvas), copies a selection the model
    /// set into the text box, and shows the next dialog. `refocus`: put the
    /// focus back in the editor even if it was there (a press on the canvas
    /// took it).
    fn follow_up(self, refocus: bool) {
        if !self.recalc_running.with(|r| *r)
            && let Some(job) = self.model.with(|m| m.take_job())
        {
            self.run_recalc(job);
        }
        if let Some(task) = self.model.with(|m| m.take_file_task()) {
            self.write(task);
        }
        if let Some(task) = self.model.with(|m| m.take_clip_task()) {
            self.clip(task);
        }
        if let Some(dialog) = self.model.with(|m| m.dialog.take()) {
            self.dialog.set(Some(dialog));
        }
        if let Some(list) = self.model.with(|m| m.filter_menu.take()) {
            self.filter_menu.set(Some(list));
        }
        if let Some(list) = self.model.with(|m| m.valid_list.take()) {
            self.valid_list.set(Some(list));
        }
        // While the engine is out nobody knows; the message stays.
        let prompt = self
            .model
            .with(|m| (!m.workbook.is_calculating()).then(|| m.prompt()));
        if let Some(prompt) = prompt
            && self.prompt.with_untracked(|p| *p != prompt)
        {
            self.prompt.set(prompt);
        }
        self.count_totals();
        self.march_ants();
        self.refresh_ribbon();
        let (shown, in_bar, push, range) = self.model.with(|m| match &m.editor {
            Some(e) if !m.hide_editor => {
                let (a, c) = e.selection();
                let (a, c) = (utf16_of(e.text(), a), utf16_of(e.text(), c));
                (true, e.in_formula_bar(), m.push, (a.min(c), a.max(c)))
            }
            _ => (false, false, m.push, (0, 0)),
        });
        let was = self.editing.with(|e| std::mem::replace(e, shown));
        let target = self.editor_input(in_bar);
        if shown && (!was || refocus) {
            target.focus();
        } else if !shown && was {
            self.focus.focus();
        }
        if shown && self.pushed.with(|p| std::mem::replace(p, push)) != push {
            target.set_selection(range.0, range.1);
        }
        self.show_alerts();
    }

    /// Runs `job` on a worker thread, then the recalculations that the
    /// input waiting for it starts.
    fn run_recalc(self, job: RecalcJob) {
        self.recalc_running.replace(true);
        let task = self.owner.run(|| spawn(self.recalc_loop(job)));
        self.recalc.replace(Some(task));
    }

    async fn recalc_loop(self, mut job: RecalcJob) {
        let grid = self;
        loop {
            let hint = grid.owner.run(|| {
                set_timeout(CALCULATING_HINT, move || {
                    grid.revision.update(|r| *r = r.wrapping_add(1));
                })
            });
            grid.hint.replace(Some(hint));
            match blocking(move || job.run()).await {
                Ok(done) => grid.update(|m| m.finish_recalc(done)),
                Err(err) => {
                    // `run` catches panics, so this is a shutdown; the
                    // engine is gone with the worker.
                    log::error!("the recalculation worker ended: {err}");
                    grid.update(|m| {
                        m.message = Some(format!("Recalculation stopped: {err}"));
                    });
                    break;
                }
            }
            match grid.model.with(|m| m.take_job()) {
                Some(next) => job = next,
                None => break,
            }
        }
        grid.hint.replace(None);
        grid.recalc_running.replace(false);
    }

    /// Shows the model's dialogs one after another, then gives the
    /// keyboard back.
    fn show_alerts(self) {
        if self.alert_open.with(|o| *o) || self.model.with(|m| m.alerts.is_empty()) {
            return;
        }
        self.alert_open.replace(true);
        let task = self.owner.run(|| spawn(self.alert_loop()));
        self.alerts.replace(Some(task));
    }

    async fn alert_loop(self) {
        let mut from_find = false;
        while let Some(alert) = self.model.with(|m| m.alerts.pop_front()) {
            from_find = matches!(alert, Alert::Info(_));
            let (title, body) = alert.text();
            if let Alert::Ask(ask) = alert {
                self.ask(*ask).await;
                continue;
            }
            if let Alert::MergeLosesValues(kind) = alert {
                let question = message(title)
                    .text(body)
                    .action("ok", "OK")
                    .cancel("cancel", "Cancel");
                if question.show(self).await == Some("ok") {
                    self.send(Input::Format(FormatAction::MergeConfirmed(kind)));
                }
                continue;
            }
            if let Alert::DeleteSheet { index, .. } = alert {
                // Delete and Cancel only, as Excel asks.
                let question = message(title)
                    .text(body)
                    .destructive("delete", "Delete")
                    .cancel("cancel", "Cancel");
                if question.show(self).await == Some("delete") {
                    self.send(Input::Sheet(SheetAction::Delete(index)));
                }
                continue;
            }
            if let Alert::SortExpand {
                selected,
                expanded,
                descending,
            } = alert
            {
                let answer = message(title)
                    .text(body)
                    // The last one is what Enter does: Excel's default.
                    .action("only", "Continue with the current selection")
                    .action("expand", "Expand the selection")
                    .cancel("cancel", "Cancel")
                    .show(self)
                    .await;
                let range = match answer {
                    Some("expand") => expanded,
                    Some("only") => selected,
                    _ => continue,
                };
                self.send(Input::Data(match descending {
                    Some(descending) => DataAction::SortRange { range, descending },
                    None => DataAction::CustomSort(Some(range)),
                }));
                continue;
            }
            message(title)
                .text(body)
                .action("ok", "OK")
                .show(self)
                .await;
        }
        self.alert_open.replace(false);
        match self.find_box.with(|b| *b) {
            Some(find) if from_find => find.focus(),
            _ => self.refocus(),
        }
    }

    /// Asks a question and sends what its answer does.
    async fn ask(self, ask: Ask) {
        let mut question = message(ask.title).text(ask.text);
        for (name, _) in &ask.answers {
            question = question.action(name, name);
        }
        let (other, otherwise) = ask.otherwise;
        let answer = question.cancel(other, other).show(self).await;
        let chosen = ask
            .answers
            .into_iter()
            .find(|(name, _)| answer == Some(*name))
            .map(|(_, input)| input);
        if let Some(input) = chosen.or(otherwise) {
            self.send(input);
        }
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

    /// Works out the steps large charts wait for on a worker, then draws
    /// again (which starts the steps after them).
    fn work_on_charts(self) {
        if self.chart_running.with(|r| *r) {
            return;
        }
        let jobs = self.model.with(GridModel::take_chart_jobs);
        if jobs.is_empty() {
            return;
        }
        self.chart_running.replace(true);
        let task = self.spawn_task(async move {
            let run = move || jobs.into_iter().map(ChartJob::run).collect::<Vec<_>>();
            let done = blocking(run).await;
            self.chart_running.replace(false);
            match done {
                Ok(done) => self.update(|m| done.into_iter().for_each(|d| m.chart_done(d))),
                Err(err) => log::error!("a chart could not be worked out: {err}"),
            }
        });
        self.chart_work.replace(Some(task));
    }

    /// In the next frame, goes on with the conditional formats and charts
    /// the last drawing left out.
    fn go_on_drawing(self) {
        let frame = self.owner.run(|| {
            request_animation_frame(move |_: Instant| {
                self.update(GridModel::go_on_drawing);
            })
        });
        self.rules_frame.replace(Some(frame));
    }

    /// Closes the window of ours that is open and sends `input` in the next
    /// frame: a window it opens must not hear the key that closed this one.
    pub fn close_dialog_then(self, input: Input) {
        self.close_dialog();
        self.send_next_frame(input);
    }

    fn send_next_frame(self, input: Input) {
        let frame = self.owner.run(|| {
            request_animation_frame(move |_: Instant| {
                self.refocus();
                self.send(input);
            })
        });
        self.after_dialog.replace(Some(frame));
    }

    /// Asks for the auto-scroll's next frame.
    fn auto_scroll_tick(self, last: Option<Instant>) {
        let frame = self
            .owner
            .run(|| request_animation_frame(move |now: Instant| self.auto_scroll_frame(last, now)));
        self.auto_scroll.replace(Some(frame));
    }

    /// One frame of the auto-scroll: scrolls by the time since the last
    /// frame, then asks for the next while the pointer stays out.
    fn auto_scroll_frame(self, last: Option<Instant>, now: Instant) {
        // The first frame scrolls a 60 Hz frame's worth.
        let dt = last.map_or(1.0 / 60.0, |l| {
            now.saturating_duration_since(l).as_secs_f64().min(0.1)
        });
        self.send(Input::AutoScroll(dt));
        let more = self.model.with(|m| m.auto_scroll_speed() != (0.0, 0.0));
        if more {
            self.auto_scroll_tick(Some(now));
        } else {
            self.auto_scroll.replace(None);
        }
    }
    /// The mouse button went up at (`x`, `y`) on the canvas: ends a drag
    /// and its auto-scroll.
    fn release_at(self, x: f64, y: f64) {
        if self.model.with(|m| m.is_pressed()) {
            self.send(Input::Release(x, y));
        }
        self.auto_scroll.replace(None);
        let shape = self.model.with(|m| m.pointer_shape(x, y));
        self.set_cursor(shape);
    }

    fn set_cursor(self, shape: PointerShape) {
        let cursor = match shape {
            PointerShape::Normal => Cursor::Default,
            PointerShape::ColResize => Cursor::ColResize,
            PointerShape::RowResize => Cursor::RowResize,
            PointerShape::Crosshair => Cursor::Crosshair,
            PointerShape::Move => Cursor::Move,
            PointerShape::Handle(0) => Cursor::EwResize,
            PointerShape::Handle(1) => Cursor::NwseResize,
            PointerShape::Handle(2) => Cursor::NsResize,
            PointerShape::Handle(_) => Cursor::NeswResize,
        };
        if self.cursor.get_untracked() != cursor {
            self.cursor.set(cursor);
        }
    }

    /// The canvas with the in-cell editor over it, and the editing keys.
    pub fn view(self) -> impl IntoElement {
        let grid = self;
        // Typing on the grid starts editing (characters, not keys; the
        // binding only fires while no text box has the keyboard).
        on_key_char(KeyOptions::default(), move |text| {
            if grid.dialog.with_untracked(|d| d.is_some())
                || grid.filter_menu.with_untracked(|d| d.is_some())
                || grid.valid_list.with_untracked(|d| d.is_some())
                || grid.hooks().is_some_and(|h| (h.character)())
            {
                return;
            }
            grid.send(Input::Type(text.to_owned()));
        });
        grid.cell_input.on_focus_in(move || {
            grid.send(Input::EditorFocus { formula_bar: false });
        });
        let editing = move || grid.read(|m| m.editor.is_some() && !m.hide_editor);
        view()
            .flex_1()
            .relative()
            .overflow_hidden()
            .child(grid.canvas())
            .child(grid.cell_editor())
            .child(crate::valid_windows::cell_prompt(grid))
            .child(crate::filter_menu::filter_menu(grid))
            .child(crate::valid_windows::cell_list(grid))
            .child(when(editing, move || grid.edit_keys()))
    }

    /// The keys of an edit, bound while it lasts: they come before the
    /// text box's own use. An empty view holds the arrows' region.
    fn edit_keys(self) -> impl IntoElement {
        let grid = self;
        let key = move |k: EditKey| move || grid.send(Input::EditKey(k));
        bind("enter", key(EditKey::Commit(Advance::Down)));
        bind("shift+enter", key(EditKey::Commit(Advance::Up)));
        bind("tab", key(EditKey::Commit(Advance::Right)));
        bind("shift+tab", key(EditKey::Commit(Advance::Left)));
        bind("ctrl+enter", key(EditKey::Fill));
        bind("alt+enter", key(EditKey::NewLine));
        bind("escape", key(EditKey::Cancel));
        bind("f4", key(EditKey::CycleReference));
        bind("f2", key(EditKey::ToggleMode));
        bind("ctrl+delete", key(EditKey::DeleteToEnd));
        let quick = move |k: QuickKey| move || grid.send(Input::Quick(k));
        bind("ctrl+;", quick(QuickKey::Now { time: false }));
        bind("ctrl+shift+;", quick(QuickKey::Now { time: true }));
        bind("ctrl+'", quick(QuickKey::CopyAbove { value: false }));
        bind("ctrl+shift+'", quick(QuickKey::CopyAbove { value: true }));
        // The arrows point or commit in Enter and Point modes; in Edit
        // mode they move the caret, as the text box does on its own.
        let arrows_act = move || {
            grid.read(|m| {
                m.editor
                    .as_ref()
                    .is_some_and(|e| e.mode() != EditMode::Edit || e.arrows_point())
            })
        };
        view().absolute().child(when(arrows_act, move || {
            for (name, dir) in [
                ("up", Direction::Up),
                ("down", Direction::Down),
                ("left", Direction::Left),
                ("right", Direction::Right),
            ] {
                bind(name, key(EditKey::Arrow(dir, false)));
                bind(&format!("shift+{name}"), key(EditKey::Arrow(dir, true)));
            }
            view().absolute()
        }))
    }

    /// The text box over the edited cell, off the view while nothing is
    /// edited.
    fn cell_editor(self) -> impl IntoElement {
        let grid = self;
        let zoom = move || grid.read(|m| m.zoom());
        let rect = move || {
            let r = grid.read(|m| if m.hide_editor { None } else { m.editor_rect() })?;
            let off = r.x < -1_000.0;
            Some(on_screen(
                &Rect::new(r.x, r.y, r.w, r.h),
                if off { 1.0 } else { zoom() },
            ))
        };
        let is_ours = move || {
            grid.model.with(|m| {
                m.editor
                    .as_ref()
                    .is_some_and(|e| !e.in_formula_bar() && !m.hide_editor)
            })
        };
        input()
            .element_ref(&grid.cell_input)
            .multiline(true)
            .scrollbar(ScrollbarSetting::Hidden)
            .auto_correct(false)
            .value(move || {
                grid.read(|m| {
                    m.editor
                        .as_ref()
                        .map(|e| e.text().to_owned())
                        .unwrap_or_default()
                })
            })
            .on_change(move |text: &str| {
                if is_ours() {
                    grid.send(Input::EditorText {
                        text: text.to_owned(),
                    });
                }
            })
            .on_selection_change(move |s: &Selection| {
                if is_ours() {
                    grid.send(selection_input(grid, s));
                }
            })
            .absolute()
            .left(move || px(rect().map_or(-10_000.0, |r| r.x) as f32))
            .top(move || px(rect().map_or(-10_000.0, |r| r.y) as f32))
            .w(move || px(rect().map_or(100.0, |r| r.w) as f32))
            .h(move || px(rect().map_or(LINE_HEIGHT, |r| r.h) as f32))
            .pl(move || px((3.0 * zoom() - 1.0).max(0.0) as f32))
            .pt(move || px((2.0 * zoom() - 1.0).max(0.0) as f32))
            .border(px(1.0))
            .border_color(move || theme().ring)
            .bg(AdaptiveColor::from(colors::CELLS))
            .text_color(move || theme().foreground)
            .font_family(move || SharedString::from(grid.read(|m| m.editor_font().0)))
            .text_size(move || px((grid.read(|m| m.editor_font().1) * zoom()) as f32))
    }

    /// The grid's canvas.
    ///
    /// A press ends at `on_press_up` only if the pointer stayed put: NSH
    /// cancels a press that moves past its slop (sending `on_press_up` with
    /// the button still down) and starts a pan instead, whose `on_pan_end`
    /// comes when the button goes up, inside the window or out.
    fn canvas(self) -> impl IntoElement {
        let grid = self;
        // A pan runs (the press was cancelled).
        let panning = stored(false);
        // The canvas's top-left corner in the window, for a pan's points.
        let origin = stored((0.0_f64, 0.0_f64));
        canvas(move || {
            grid.revision.get();
            let palette = Palette::current();
            let ratio = f64::from(pixel_ratio());
            let drawing = grid.model.with(|m| {
                let started = Instant::now();
                m.set_pixel_ratio(ratio);
                let scene = m.scene();
                let looks = &m.looks;
                let drawing = grid.ants.with(|ants| {
                    painter(
                        &scene,
                        m.snap(),
                        &palette,
                        ants.as_ref(),
                        &mut |key, size| looks.borrow_mut().css(key, size).to_owned(),
                    )
                });
                if let Some(stats) = &mut m.stats {
                    stats.record.push(started.elapsed());
                    stats.items.push(scene.items.len());
                }
                drawing
            });
            if !grid.model.with(|m| m.is_drawn()) {
                grid.go_on_drawing();
            }
            grid.work_on_charts();
            drawing
        })
        .test_id("grid")
        .absolute()
        .inset(px(0.0))
        .focusable(true)
        .element_ref(&grid.focus)
        .capture_keys({
            let keys = captured_keys();
            move || {
                if grid.menu_open.get() {
                    KeyCapture::None
                } else if grid.all_keys.get() {
                    KeyCapture::All
                } else {
                    keys.clone()
                }
            }
        })
        .cursor(move || grid.cursor.get())
        .on_layout(move |frame: &Bounds<Points>| {
            let (w, h) = (
                f64::from(frame.size.width.0),
                f64::from(frame.size.height.0),
            );
            grid.send(Input::Resize(w, h));
        })
        .on_wheel(move |e: &WheelEvent| {
            if e.modifiers.ctrl {
                return grid.turn_zoom(zoom_turn(e.delta));
            }
            // A wheel scrolls rows or columns, as many as Windows' setting
            // says (3 a notch by default), as in Excel; touchpads scroll by
            // their points.
            let (col, row) = grid
                .model
                .with(|m| (m.layout.cols.default_size(), m.layout.rows.default_size()));
            let sideways = e.modifiers.shift;
            let (mut dx, mut dy) = match e.delta {
                WheelDelta::Lines(l) => {
                    wheel_scroll(f64::from(l.x), f64::from(l.y), sideways, col, row)
                }
                WheelDelta::Points(p) => grid.at(Point { x: p.x, y: p.y }),
            };
            if sideways && dx == 0.0 {
                (dx, dy) = (dy, 0.0);
            }
            let (x, y) = grid.at(e.position);
            grid.send(Input::Wheel { dx, dy, x, y });
        })
        .on_press_down(move |e: &PressEvent| {
            if let Some(hooks) = grid.hooks() {
                (hooks.press)();
            }
            let (x, y) = point(e.position);
            let (px, py) = point(e.page_position);
            origin.replace((px - x, py - y));
            let (x, y) = grid.at(e.position);
            panning.replace(false);
            grid.model.with(|m| {
                m.input(Input::Press {
                    x,
                    y,
                    mods: mods_of(e.modifiers),
                    clicks: e.clicks,
                });
            });
            grid.revision.update(|r| *r = r.wrapping_add(1));
            // Pointing keeps the keyboard in the editor; otherwise the
            // canvas takes it.
            let editing = grid.model.with(|m| m.editor.is_some() && !m.hide_editor);
            if !editing {
                grid.focus.focus();
            }
            grid.follow_up(editing);
            let shape = grid.model.with(|m| m.pointer_shape(x, y));
            grid.set_cursor(shape);
        })
        .on_mouse_move(move |e: &MouseEvent| {
            let (x, y) = grid.at(e.position);
            let dragging = grid.model.with(|m| m.is_pressed());
            if dragging && e.pressed_button.is_some() {
                grid.model
                    .with(|m| m.set_pointer_mods(mods_of(e.modifiers)));
                grid.send(Input::DragTo(x, y));
                grid.start_auto_scroll();
            } else if dragging {
                // The button came up where we did not hear it.
                grid.send(Input::Release(x, y));
            }
            let shape = grid.model.with(|m| m.pointer_shape(x, y));
            grid.set_cursor(shape);
        })
        .on_mouse_leave(move |e: &MouseEvent| {
            let (x, y) = grid.at(e.position);
            if grid.model.with(|m| m.is_pressed()) {
                grid.send(Input::PointerLeft(x, y));
                grid.start_auto_scroll();
            }
        })
        .on_press_up(move |e: &PressEvent| {
            if panning.with(|p| *p) {
                return;
            }
            let (x, y) = grid.at(e.position);
            grid.release_at(x, y);
        })
        .on_pan_start(move |_: &PanEvent| {
            panning.replace(true);
        })
        .on_pan_end(move |e: &PanEvent| {
            panning.replace(false);
            let (ox, oy) = origin.with(|o| *o);
            let zoom = grid.model.with(|m| m.zoom());
            let x = (f64::from(e.origin.x.0 + e.translation.x.0) - ox) / zoom;
            let y = (f64::from(e.origin.y.0 + e.translation.y.0) - oy) / zoom;
            grid.release_at(x, y);
        })
        .on_context_menu(move |e: &ContextMenuEvent| {
            if e.pointer_type.is_none() {
                // The Menu key or Shift+F10: at the active cell.
                let (px, py) = point(e.page_position);
                let (x, y) = point(e.position);
                return grid.keyboard_menu(px - x, py - y);
            }
            let (x, y) = grid.at(e.position);
            grid.context_menu(x, y);
        })
        .on_key_down(move |e: &KeyEvent| {
            if grid.hooks().is_some_and(|h| (h.key)(e)) {
                return;
            }
            let m = e.modifiers;
            if m.ctrl && m.alt && !m.shift && e.code.as_ref() == "KeyV" {
                grid.paste_special_menu();
                return;
            }
            if grid.structure_key(e) {
                return;
            }
            match canvas_input(e) {
                Some(Input::Paste { special, .. }) => grid.paste(special),
                // Nothing looked for yet: Find opens.
                Some(Input::Quick(QuickKey::FindAgain { .. }))
                    if grid.model.with(|m| m.last_find.is_none()) =>
                {
                    if let Some(hooks) = grid.hooks() {
                        (hooks.find)();
                    }
                }
                Some(input) => grid.send(input),
                None => {}
            }
        })
    }

    /// Excel's structure keys on the grid: Ctrl+Plus / Ctrl+Minus insert or
    /// delete (asking which lines for a cell selection), Ctrl+9 / Ctrl+0 hide
    /// rows or columns and Ctrl+Shift+9 / 0 unhide them, Shift+F11 inserts a
    /// sheet, Alt+F1 a chart. Whether the key was one.
    fn structure_key(self, e: &KeyEvent) -> bool {
        let m = e.modifiers;
        let code = e.code.as_ref();
        let lines = |a: LineAction| Some(Input::Lines(a));
        let input = match (m.ctrl, m.shift, m.alt) {
            (true, _, false) if code == "NumpadAdd" || (m.shift && code == "Equal") => {
                Some(Input::Quick(QuickKey::AskCells { insert: true }))
            }
            (true, false, false) if code == "Minus" || code == "NumpadSubtract" => {
                Some(Input::Quick(QuickKey::AskCells { insert: false }))
            }
            (true, false, false) if code == "Digit9" => lines(LineAction::Hide(Axis::Rows)),
            (true, false, false) if code == "Digit0" => lines(LineAction::Hide(Axis::Cols)),
            (true, true, false) if code == "Digit9" => lines(LineAction::Unhide(Axis::Rows)),
            (true, true, false) if code == "Digit0" => lines(LineAction::Unhide(Axis::Cols)),
            (false, true, false) if e.key.as_ref() == "F11" => {
                Some(Input::Sheet(SheetAction::InsertBefore))
            }
            _ => None,
        };
        match input {
            Some(input) => {
                self.send(input);
                true
            }
            None => false,
        }
    }

    /// A right-click on the grid: Excel's menu for cells, rows or columns.
    fn context_menu(self, x: f64, y: f64) {
        if self.model.with(|m| m.is_busy()) {
            return;
        }
        let kind = self.update(|m| m.context_press(x, y));
        if kind != ContextKind::Nothing {
            self.show_menu(self.context_items(kind));
        }
    }

    /// The menu the keyboard asks for, under the active cell; the canvas
    /// starts at (`left`, `top`) in the window.
    fn keyboard_menu(self, left: f64, top: f64) {
        if self.model.with(|m| m.is_busy() || m.editor.is_some()) {
            return;
        }
        let (kind, (x, y), zoom) = self
            .model
            .with(|m| (m.context_kind(), m.menu_point(), m.zoom()));
        let at = Point {
            x: Points((left + x * zoom) as f32),
            y: Points((top + y * zoom) as f32),
        };
        self.show_menu_at(self.context_items(kind), Some(at), || {});
    }

    /// The right-click menu of what was hit.
    fn context_items(self, kind: ContextKind) -> Vec<MenuItem> {
        let grid = self;
        let send = move |input: Input| {
            move || {
                grid.send(input.clone());
                grid.focus.focus();
            }
        };
        let mut items = vec![
            MenuItem::new("Cut\tCtrl+X").on_select(send(Input::Copy { cut: true })),
            MenuItem::new("Copy\tCtrl+C").on_select(send(Input::Copy { cut: false })),
        ];
        if kind == ContextKind::Pictures {
            let now = self.model.with(|m| m.picked_placement());
            let place = |label: &'static str, placement: Placement| {
                MenuItem::new(label)
                    .checked(now == Some(placement))
                    .on_select(send(Input::Picture(PictureAction::Place(placement))))
            };
            items.extend([
                MenuItem::new("Paste\tCtrl+V").on_select(move || {
                    grid.paste(PasteSpecial::default());
                    grid.focus.focus();
                }),
                MenuItem::new("Delete\tDel")
                    .on_select(send(Input::Key(GridKey::Delete, Mods::default()))),
                MenuItem::separator(),
            ]);
            if self.model.with(|m| m.chart_is_editable()) {
                // The window takes the keyboard.
                let open = |label: &'static str, page: ChartPage| {
                    MenuItem::new(label)
                        .on_select(move || grid.send(Input::Chart(ChartAction::Edit(page))))
                };
                items.extend([
                    open("Edit Titles and Legend...", ChartPage::Titles),
                    open("Select Data...", ChartPage::Data),
                    MenuItem::separator(),
                ]);
            }
            items.extend([
                MenuItem::new("Bring to Front")
                    .on_select(send(Input::Picture(PictureAction::BringToFront))),
                MenuItem::new("Send to Back")
                    .on_select(send(Input::Picture(PictureAction::SendToBack))),
                MenuItem::separator(),
                place("Move and size with cells", Placement::MoveAndSize),
                place("Move but don't size with cells", Placement::Move),
                place("Don't move or size with cells", Placement::Free),
            ]);
            return items;
        }
        // What opens a window, which takes the keyboard.
        let open = |label: &'static str, key: QuickKey| {
            MenuItem::new(label).on_select(move || grid.send(Input::Quick(key)))
        };
        let format_cells = open(
            "Format Cells...\tCtrl+1",
            QuickKey::FormatCells(FormatPage::Number),
        );
        items.extend([
            MenuItem::submenu("Paste Options", grid.paste_items()),
            MenuItem::separator(),
        ]);
        match kind {
            ContextKind::Rows | ContextKind::Cols => {
                let axis = if kind == ContextKind::Rows {
                    Axis::Rows
                } else {
                    Axis::Cols
                };
                let (label, prompt) = match axis {
                    Axis::Rows => ("Row Height...", Prompt::RowHeight),
                    Axis::Cols => ("Column Width...", Prompt::ColumnWidth),
                };
                items.extend([
                    MenuItem::new("Insert").on_select(send(Input::Lines(LineAction::Insert(axis)))),
                    MenuItem::new("Delete").on_select(send(Input::Lines(LineAction::Delete(axis)))),
                    MenuItem::new("Clear Contents")
                        .on_select(send(Input::Key(GridKey::Delete, Mods::default()))),
                    MenuItem::separator(),
                    format_cells,
                    MenuItem::new(label).on_select(move || {
                        if let Some(hooks) = grid.hooks() {
                            (hooks.ask)(prompt);
                        }
                    }),
                    MenuItem::new("Hide").on_select(send(Input::Lines(LineAction::Hide(axis)))),
                    MenuItem::new("Unhide").on_select(send(Input::Lines(LineAction::Unhide(axis)))),
                ]);
            }
            ContextKind::Cells => {
                items.extend([
                    open("Insert...", QuickKey::AskCells { insert: true }),
                    open("Delete...", QuickKey::AskCells { insert: false }),
                    MenuItem::new("Clear Contents")
                        .on_select(send(Input::Key(GridKey::Delete, Mods::default()))),
                    MenuItem::separator(),
                    MenuItem::submenu("Filter", grid.filter_items()),
                    MenuItem::submenu("Sort", grid.sort_items()),
                    MenuItem::separator(),
                    format_cells,
                ]);
            }
            ContextKind::Pictures | ContextKind::Nothing => return Vec::new(),
        }
        items
    }

    /// The right-click menu's Filter.
    fn filter_items(self) -> Vec<MenuItem> {
        let grid = self;
        let (on, working) = self.ribbon.with_untracked(|s| (s.filter, s.filtering));
        let item = move |label: &'static str, enabled: bool, action: FilterAction| {
            MenuItem::new(label).disabled(!enabled).on_select(move || {
                grid.send(Input::Data(DataAction::Filter(action.clone())));
            })
        };
        vec![
            item("Filter\tCtrl+Shift+L", true, FilterAction::Toggle).checked(on),
            item("Clear", working, FilterAction::Clear),
            item("Reapply\tCtrl+Alt+L", working, FilterAction::Reapply),
        ]
    }

    /// The right-click menu's Sort.
    fn sort_items(self) -> Vec<MenuItem> {
        let grid = self;
        let orders = self.model.with(|m| m.active_kind()).orders();
        let item = move |label: String, action: DataAction| {
            MenuItem::new(label).on_select(move || {
                grid.send(Input::Data(action.clone()));
            })
        };
        vec![
            item(
                format!("Sort {}", orders[0]),
                DataAction::Sort { descending: false },
            ),
            item(
                format!("Sort {}", orders[1]),
                DataAction::Sort { descending: true },
            ),
            MenuItem::separator(),
            item("Custom Sort...".to_owned(), DataAction::CustomSort(None)),
        ]
    }

    /// The row above the grid: the name box, cancel and enter buttons,
    /// and the formula bar.
    pub fn formula_bar(self) -> impl IntoElement {
        let grid = self;
        // What the user is typing in the name box, until Return.
        let name_typed = signal(None::<String>);
        let name_ref = element_ref();
        grid.bar_input.on_focus_in(move || {
            grid.send(Input::EditorFocus { formula_bar: true });
        });
        let is_ours = move || {
            grid.model.with(|m| {
                m.editor
                    .as_ref()
                    .is_some_and(|e| e.in_formula_bar() && !m.hide_editor)
            })
        };
        let editing = move || grid.read(|m| m.editor.is_some() && !m.hide_editor);
        let button = move |label: &'static str, icon: Icon, key: EditKey| {
            view()
                .label(label)
                .w(px(24.0))
                .h(px(22.0))
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .hover(|s| s.bg(theme().accent))
                .opacity(move || if editing() { 1.0_f32 } else { 0.4 })
                .on_press(move || {
                    grid.send(Input::EditKey(key));
                    // The press left the keyboard on this button.
                    grid.refocus();
                })
                .child(glyph(icon, 16.0))
        };
        view()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b(px(1.0))
            .border_color(move || theme().border)
            .child(
                input()
                    .element_ref(&name_ref)
                    .test_id("name-box")
                    .w(px(96.0))
                    .px_1()
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .text_sm()
                    .select_text_on_focus(true)
                    .auto_correct(false)
                    .value(move || {
                        name_typed
                            .get()
                            .unwrap_or_else(|| grid.read(|m| m.name_box()))
                    })
                    .on_change(move |text: &str| name_typed.set(Some(text.to_owned())))
                    .on_submit(move |text: &str| {
                        name_typed.set(None);
                        grid.send(Input::NameBox(text.to_owned()));
                        grid.focus.focus();
                    })
                    .on_blur(move || name_typed.set(None)),
            )
            .child(button("Cancel", Icon::Exit, EditKey::Cancel))
            .child(button("Enter", Icon::Accept, EditKey::Accept))
            .child(view().px_1().child(glyph(Icon::Function, 18.0)))
            .child(
                input()
                    .element_ref(&grid.bar_input)
                    .flex_1()
                    .px_1()
                    .border(px(1.0))
                    .border_color(move || theme().border)
                    .text_sm()
                    .multiline(true)
                    // One line high, as Excel's formula bar: growing with a
                    // cell's lines would move the grid under the pointer.
                    // More lines scroll inside it.
                    .h(px(22.0))
                    .auto_correct(false)
                    .value(move || grid.read(|m| m.formula_bar_text()))
                    .on_change(move |text: &str| {
                        if is_ours() {
                            grid.send(Input::EditorText {
                                text: text.to_owned(),
                            });
                        }
                    })
                    .on_selection_change(move |s: &Selection| {
                        if is_ours() {
                            grid.send(selection_input(grid, s));
                        }
                    }),
            )
    }
}

/// A text box's selection (UTF-16) as the editor's (characters).
fn selection_input(grid: Grid, s: &Selection) -> Input {
    grid.model.with(|m| {
        let text = m.editor.as_ref().map_or("", |e| e.text());
        Input::EditorSelection {
            anchor: chars_of(text, s.start),
            caret: chars_of(text, s.end),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_notch_is_three_rows_and_one_zoom_step() {
        // What NSH sends for a notch with Windows' setting at 3, and at 5.
        let lines = |y| WheelDelta::Lines(Point { x: 0.0, y });
        assert_eq!(zoom_turn(lines(3.0)), 1.0);
        assert_eq!(zoom_turn(lines(-5.0)), -1.0);
        assert_eq!(zoom_turn(lines(0.0)), 0.0);
        assert_eq!(wheel_scroll(0.0, 3.0, false, 64.0, 20.0), (0.0, 60.0));
        assert_eq!(wheel_scroll(0.0, 3.0, true, 64.0, 20.0), (192.0, 0.0));
        assert_eq!(wheel_scroll(-3.0, 0.0, false, 64.0, 20.0), (-192.0, 0.0));
    }

    #[test]
    fn every_captured_key_has_a_name_nsh_knows() {
        for name in captured_names() {
            assert!(Keystroke::parse_with(&name, false).is_ok(), "{name}");
        }
    }
}
