//! The FastSpreadsheet window: its root component, which `cargo run -p fs-app`
//! and `nsh run crates/fs-app` mount.
//!
//! This is the only crate that imports NSH. Spreadsheet logic lives in the
//! other crates and is tested there without a window.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use fs_calc::IronCalcEngine;
use nsh_base::theme;
use nsh_core::desktop::WindowAttributes;
use nsh_core::element::desktop::{quit, window as app_window};
use nsh_core::keymap::{OverFocused, When};
use nsh_core::prelude::*;

pub mod bench;
pub mod clipboard;
pub mod document;
pub mod editing;
pub mod files;
pub mod find_bar;
pub mod formatting;
pub mod grid;
pub mod looks;
pub mod model;
pub mod paint;
pub mod sheets;
pub mod startup;
pub mod system_clipboard;
pub mod tabs;
pub mod toolbar;

use files::Files;
use fs_core::Workbook;
use grid::Grid;
use model::GridModel;

/// The app's UI set (`nsh.json` `"rust"`): what a TSX entry or `nsh test`
/// may mount.
#[native_module("fs-app/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// When the process started, as early as `main` can tell.
static PROCESS_START: OnceLock<Instant> = OnceLock::new();
/// Where `--startup-bench` writes the time to the first frame, if asked.
static STARTUP_BENCH: OnceLock<PathBuf> = OnceLock::new();
/// The `--scroll-bench` run, if asked.
static SCROLL_BENCH: OnceLock<bench::ScrollBench> = OnceLock::new();

/// Records the process start; call first thing in `main`.
pub fn mark_process_start() {
    let _ = PROCESS_START.set(Instant::now());
}

/// Asks the app to write the time from process start to its first frame
/// into `path`, then quit.
pub fn bench_startup_into(path: PathBuf) {
    let _ = STARTUP_BENCH.set(path);
}

/// Asks the app to run the scroll benchmark, then quit.
pub fn bench_scrolling(bench: bench::ScrollBench) {
    let _ = SCROLL_BENCH.set(bench);
}

/// The file named on the command line (double-click in Explorer).
static FILE_ARG: OnceLock<PathBuf> = OnceLock::new();

/// Asks the app to open `path` once it shows.
pub fn open_at_start(path: PathBuf) {
    let _ = FILE_ARG.set(path);
}

/// Binds an app-wide shortcut: in text boxes too, ahead of their own use.
fn shortcut(keystroke: &str, handler: impl Fn() + 'static) {
    on_key_with(
        keystroke,
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            ..KeyOptions::default()
        },
        move |_| handler(),
    );
}

/// The workbook the window opens with: an empty one, or the benchmark's
/// filled one. `None` (logged) when the engine can't make one.
fn first_workbook() -> Option<(IronCalcEngine, String)> {
    if let Some(b) = SCROLL_BENCH.get() {
        return match bench::filled_engine(b.rows, b.cols, b.formatted) {
            Ok((engine, took)) => Some((
                engine,
                format!(
                    "filled {} rows x {} columns{} in {:.1} s",
                    b.rows,
                    b.cols,
                    if b.formatted { " (formatted)" } else { "" },
                    took.as_secs_f64()
                ),
            )),
            Err(err) => {
                log::error!("could not fill the benchmark sheet: {err}");
                None
            }
        };
    }
    match IronCalcEngine::new_empty() {
        Ok(engine) => Some((engine, String::new())),
        Err(err) => {
            log::error!("could not create a workbook: {err}");
            None
        }
    }
}

/// The main window's title, shown on the taskbar and in Alt+Tab. NSH
/// leaves it empty unless the window element sets it.
pub const APP_TITLE: &str = "FastSpreadsheet";

/// The application's root component: the main window's content.
#[component]
pub fn App() -> impl IntoElement {
    let workbook = first_workbook();
    let (engine, bench_header) = match workbook {
        Some(w) => w,
        // Without an engine there is nothing to show but the error; an
        // empty engine failing means a broken build, not user data.
        None => {
            return app_window().id("main").title(APP_TITLE).content(move || {
                view()
                    .flex_1()
                    .p_6()
                    .bg(move || theme().background)
                    .text_color(move || theme().foreground)
                    .child(text(
                        "FastSpreadsheet could not create a workbook. See the log for details.",
                    ))
            });
        }
    };
    let grid = Grid::new(GridModel::new(
        Workbook::from_engine(Box::new(engine)),
        0,
        grid::measure,
    ));
    let files = Files::new(grid);
    let benchmarking = STARTUP_BENCH.get().is_some() || SCROLL_BENCH.get().is_some();

    // Excel's file shortcuts.
    shortcut("ctrl+n", move || files.new_workbook());
    shortcut("ctrl+o", move || files.open(None));
    shortcut("ctrl+f12", move || files.open(None));
    shortcut("ctrl+s", move || files.save(false));
    shortcut("shift+f12", move || files.save(false));
    shortcut("f12", move || files.save(true));

    // Find and Replace, Go To.
    let panel = signal(None::<find_bar::Panel>);
    shortcut("ctrl+f", move || panel.set(Some(find_bar::Panel::Find)));
    shortcut("ctrl+h", move || panel.set(Some(find_bar::Panel::Replace)));
    shortcut("ctrl+g", move || panel.set(Some(find_bar::Panel::GoTo)));
    shortcut("f5", move || panel.set(Some(find_bar::Panel::GoTo)));

    // Time to the first frame (for `--startup-bench`), then the scroll
    // benchmark if asked, else the files (recent, AutoRecover, the one on
    // the command line).
    let frame_task = stored(None::<Spawned<()>>);
    frame_task.replace(Some(request_animation_frame(move |at| {
        // The grid takes the keys from the start, as Excel's does.
        grid.focus.focus();
        if let Some(start) = PROCESS_START.get() {
            let ms = at.saturating_duration_since(*start).as_secs_f64() * 1000.0;
            log::info!("first frame {ms:.1} ms after process start");
            if let Some(path) = STARTUP_BENCH.get() {
                if let Err(err) = startup::append_measurement(path, ms) {
                    log::error!("could not write the startup measurement: {err}");
                }
                quit();
                return;
            }
        }
        if let Some(b) = SCROLL_BENCH.get() {
            bench::run(grid, b.clone(), bench_header.clone());
        }
        if !benchmarking {
            files.start(FILE_ARG.get().cloned());
        }
    })));

    // The close button and Alt+F4 ask about unsaved changes first (the
    // benchmarks just close).
    let mut attributes = WindowAttributes::default();
    attributes.close_on_press = Some(benchmarking);
    app_window()
        .id("main")
        .title(move || grid.read(|m| m.title()))
        .attributes(attributes)
        .on_close_press(move |reason| files.close_pressed(reason))
        .content(move || {
            view()
                .flex_1()
                .flex_col()
                .bg(move || theme().background)
                .text_color(move || theme().foreground)
                .on_file_drop(move |e: &FileDropEvent| {
                    if let Some(path) = e.uris.first().and_then(|u| files::path_of_file_url(u)) {
                        files.open(Some(path));
                    }
                })
                .child(toolbar(grid, files))
                .child(toolbar::format_bar(grid))
                .child(grid.formula_bar())
                .child(find_bar::panels(grid, panel))
                .child(grid.view())
                .child(tabs::sheet_tabs(grid))
                .child(status_bar(grid))
        })
}

/// A toolbar button.
fn button(
    label: impl Fn() -> &'static str + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .px_3()
        .py_1()
        .rounded(px(4.0))
        .hover(|s| s.bg(theme().accent))
        .on_press(on_press)
        .child(text(move || SharedString::from(label())).text_sm())
}

/// The strip above the grid: the File menu and Freeze Panes.
fn toolbar(grid: Grid, files: Files) -> impl IntoElement {
    let freeze = move || {
        if grid.read(|m| m.is_frozen()) {
            "Unfreeze Panes"
        } else {
            "Freeze Panes"
        }
    };
    view()
        .flex_row()
        .items_center()
        .px_2()
        .py_1()
        .gap_2()
        .border_b(px(1.0))
        .border_color(move || theme().border)
        .child(button(|| "File", move || files.menu()))
        .child(button(freeze, move || {
            grid.send(editing::Input::ToggleFreeze);
            grid.focus.focus();
        }))
}

/// The strip below the grid: the active cell, End mode, messages.
fn status_bar(grid: Grid) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .px_2()
        .py_1()
        .border_t(px(1.0))
        .border_color(move || theme().border)
        .bg(move || theme().muted)
        .child(text(move || SharedString::from(grid.read(|m| m.status()))).text_xs())
}
