//! The FastSpreadsheet window: its root component, which `cargo run -p fs-app`
//! and `nsh run crates/fs-app` mount.
//!
//! This is the only crate that imports NSH. Spreadsheet logic lives in the
//! other crates and is tested there without a window.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use fs_calc::{Engine, IronCalcEngine};
use nsh_base::theme;
use nsh_core::element::desktop::{quit, window as app_window};
use nsh_core::prelude::*;

pub mod startup;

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

/// Records the process start; call first thing in `main`.
pub fn mark_process_start() {
    let _ = PROCESS_START.set(Instant::now());
}

/// Asks the app to write the time from process start to its first frame
/// into `path`, then quit.
pub fn bench_startup_into(path: PathBuf) {
    let _ = STARTUP_BENCH.set(path);
}

/// A one-line check that the formula engine is wired in.
fn engine_check() -> String {
    let result = IronCalcEngine::new_empty().and_then(|mut engine| {
        engine.set_input(0, 1, 1, "2")?;
        engine.set_input(0, 2, 1, "40")?;
        engine.set_input(0, 3, 1, "=SUM(A1:A2)")?;
        engine.evaluate();
        engine.display_value(0, 3, 1)
    });
    match result {
        Ok(value) => format!("Engine check: =SUM(2, 40) = {value}"),
        Err(err) => format!("Engine check failed: {err}"),
    }
}

/// The application's root component: the main window's content.
#[component]
pub fn App() -> impl IntoElement {
    let first_frame = signal(None::<f64>);
    let engine_line = engine_check();

    // Time to the first frame: shown in the window, and written out for
    // `--startup-bench`.
    let frame_task = stored(None::<Spawned<()>>);
    frame_task.replace(Some(request_animation_frame(move |at| {
        let Some(start) = PROCESS_START.get() else {
            return;
        };
        let ms = at.saturating_duration_since(*start).as_secs_f64() * 1000.0;
        first_frame.set(Some(ms));
        log::info!("first frame {ms:.1} ms after process start");
        if let Some(path) = STARTUP_BENCH.get() {
            if let Err(err) = startup::append_measurement(path, ms) {
                log::error!("could not write the startup measurement: {err}");
            }
            quit();
        }
    })));

    let content = move || {
        let engine_line = engine_line.clone();
        view()
            .flex_1()
            .bg(move || theme().background)
            .text_color(move || theme().foreground)
            .p_6()
            .gap_3()
            .child(text("FastSpreadsheet").text_size(px(24.0)))
            .child(text("M0: the window opens. The grid arrives in M1.").text_size(px(14.0)))
            .child(text(engine_line).text_size(px(14.0)))
            .child(
                text(move || match first_frame.get() {
                    Some(ms) => format!("First frame: {ms:.0} ms after process start"),
                    None => "First frame: measuring…".to_owned(),
                })
                .text_size(px(14.0)),
            )
    };
    app_window().id("main").content(content)
}
