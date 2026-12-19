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
use nsh_core::element::desktop::{quit, window as app_window};
use nsh_core::prelude::*;

pub mod bench;
pub mod document;
pub mod editing;
pub mod grid;
pub mod model;
pub mod paint;
pub mod startup;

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

/// The workbook the window opens with: an empty one, or the benchmark's
/// filled one. `None` (logged) when the engine can't make one.
fn first_workbook() -> Option<(IronCalcEngine, String)> {
    if let Some(b) = SCROLL_BENCH.get() {
        return match bench::filled_engine(b.rows, b.cols) {
            Ok((engine, took)) => Some((
                engine,
                format!(
                    "filled {} rows x {} columns in {:.1} s",
                    b.rows,
                    b.cols,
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

    // Time to the first frame (for `--startup-bench`), then the scroll
    // benchmark if asked.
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
    })));

    app_window().id("main").title(APP_TITLE).content(move || {
        view()
            .flex_1()
            .flex_col()
            .bg(move || theme().background)
            .text_color(move || theme().foreground)
            .child(toolbar(grid))
            .child(grid.formula_bar())
            .child(grid.view())
            .child(status_bar(grid))
    })
}

/// The strip above the grid: for now, Freeze Panes.
fn toolbar(grid: Grid) -> impl IntoElement {
    let label = move || {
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
        .child(
            view()
                .px_3()
                .py_1()
                .rounded(px(4.0))
                .hover(|s| s.bg(theme().accent))
                .on_press(move || {
                    grid.send(editing::Input::ToggleFreeze);
                    grid.focus.focus();
                })
                .child(text(move || SharedString::from(label())).text_sm()),
        )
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
