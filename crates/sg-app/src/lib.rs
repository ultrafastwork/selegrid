//! The Selegrid window: its root component, which `cargo run -p sg-app`
//! and `nsh run crates/sg-app` mount.
//!
//! This is the only crate that imports NSH. Spreadsheet logic lives in the
//! other crates and is tested there without a window.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use nsh_base::theme;
use nsh_core::desktop::{
    TitleBarOptions, TitleBarStyle, WindowAttributes, WindowMode, WindowPosition,
};
use nsh_core::element::desktop::{quit, window as app_window};
use nsh_core::keymap::{OverFocused, When};
use nsh_core::prelude::*;
use sg_calc::IronCalcEngine;

pub mod actions;
pub mod alt_key;
pub mod bench;
pub mod chart_edit;
pub mod chart_windows;
pub mod charts;
pub mod clipboard;
pub mod colors;
pub mod data;
pub mod dialogs;
pub mod document;
pub mod editing;
pub mod files;
pub mod filter_menu;
pub mod filters;
pub mod find_bar;
pub mod format_cells;
pub mod format_windows;
pub mod formatting;
pub mod grid;
pub mod looks;
pub mod menu_paint;
pub mod message;
pub mod model;
pub mod paint;
pub mod pictures;
pub mod printing;
pub mod ribbon;
pub mod rule_windows;
pub mod rules;
pub mod sheets;
pub mod shelf;
pub mod shortcuts;
pub mod startup;
pub mod system_clipboard;
pub mod tabs;
pub mod totals;
pub mod updates;
pub mod valid;
pub mod valid_windows;
pub mod view;
pub mod zoom_bar;

use files::Files;
use grid::Grid;
use model::GridModel;
use ribbon::Ribbon;
use sg_core::Workbook;

/// The app's UI set (`nsh.json` `"rust"`): what a TSX entry or `nsh test`
/// may mount.
#[native_module("sg-app/native")]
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

/// Where `--chart-images` writes, if asked.
static CHART_IMAGES: OnceLock<PathBuf> = OnceLock::new();

/// Asks the app to write pictures of the charts of the file it opens into
/// `folder`, then quit.
pub fn write_chart_images(folder: PathBuf) {
    let _ = CHART_IMAGES.set(folder);
}

/// `--window-size` was given: the window opens at that size, not where
/// the user left it, and its place isn't kept.
static FIXED_SIZE: OnceLock<()> = OnceLock::new();

/// Opens the window at the size `--window-size` gives, ignoring (and not
/// changing) the place kept from the last run.
pub fn fix_window_size() {
    let _ = FIXED_SIZE.set(());
}

/// The file named on the command line (double-click in Explorer).
static FILE_ARG: OnceLock<PathBuf> = OnceLock::new();

/// Asks the app to open `path` once it shows.
pub fn open_at_start(path: PathBuf) {
    let _ = FILE_ARG.set(path);
}

/// Binds an app-wide shortcut: in text boxes too, ahead of their own use.
pub(crate) fn shortcut(keystroke: &str, handler: impl Fn() + 'static) {
    on_key_with(
        keystroke,
        KeyOptions {
            when: When::Always,
            over_focused: OverFocused::Always,
            ..KeyOptions::default()
        },
        move |_| {
            // A message box is answered first.
            if !message::is_open() {
                handler();
            }
        },
    );
}

/// The workbook the window opens with: an empty one, or the benchmark's
/// filled one. `None` (logged) when the engine can't make one.
fn first_workbook() -> Option<(IronCalcEngine, String)> {
    if let Some(b) = SCROLL_BENCH.get()
        && FILE_ARG.get().is_none()
    {
        let filled = bench::filled_engine(b.rows, b.cols, b.formatted).and_then(|(mut e, t)| {
            if b.rules {
                bench::rule_cells(&mut e, b.rows, b.cols).map_err(|e| e.to_string())?;
            }
            Ok((e, t))
        });
        return match filled {
            Ok((engine, took)) => Some((
                engine,
                format!(
                    "filled {} rows x {} columns{}{} in {:.1} s",
                    b.rows,
                    b.cols,
                    if b.formatted { " (formatted)" } else { "" },
                    if b.rules { " (with rules)" } else { "" },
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
pub const APP_TITLE: &str = document::APP_NAME;

/// The app's id: Windows groups its windows on the taskbar by it
/// (AppUserModelID). `nsh.json` holds it too.
pub const APP_ID: &str = "dev.selegrid.app";

/// The application's root component: the main window's content.
#[component]
pub fn App() -> impl IntoElement {
    use printing::page::{PrintPage, print_page};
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
                    .child(text(format!(
                        "{APP_TITLE} could not create a workbook. See the log for details."
                    )))
            });
        }
    };
    let grid = Grid::new(GridModel::new(
        Workbook::from_engine(Box::new(engine)),
        0,
        grid::measure,
    ));
    let files = Files::new(grid);
    if STARTUP_BENCH.get().is_none() && SCROLL_BENCH.get().is_none() && CHART_IMAGES.get().is_none()
    {
        files.watch_session_end();
    }
    shelf::install();
    let pictures_task = stored(None::<Spawned<()>>);
    pictures_task.replace(Some(grid.watch_pictures()));
    // For checking both looks without changing Windows' setting.
    match std::env::var("SG_APPEARANCE").as_deref() {
        Ok("light") => set_color_scheme(Appearance::Light),
        Ok("dark") => set_color_scheme(Appearance::Dark),
        _ => {}
    }
    effect(|| menu_paint::set_dark(dark()));
    let benchmarking = STARTUP_BENCH.get().is_some()
        || SCROLL_BENCH.get().is_some()
        || CHART_IMAGES.get().is_some();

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
    shortcut("shift+f5", move || panel.set(Some(find_bar::Panel::Find)));
    // One workbook a window: closing it closes the window.
    shortcut("ctrl+w", move || files.close());
    shortcut("ctrl+f4", move || files.close());

    let renaming = signal(None::<(u32, String)>);
    let print = PrintPage::new(grid);
    shortcut("ctrl+p", move || print.open());
    shortcut("ctrl+f2", move || print.open());
    let updates = updates::Updates::new(grid, files);
    let ribbon = Ribbon::new(grid, files, print, panel, renaming, updates);
    shortcut("ctrl+f1", move || ribbon.toggle_collapsed());
    shortcut("shift+f3", move || ribbon.insert_function());

    // Time to the first frame (for `--startup-bench`), then the scroll
    // benchmark if asked, else the files (recent, AutoRecover, the one on
    // the command line).
    let frame_task = stored(None::<Spawned<()>>);
    let alt_task = stored(None::<Spawned<()>>);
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
            match FILE_ARG.get() {
                Some(path) => files.bench(path.clone(), b.clone()),
                None => bench::run(grid, b.clone(), bench_header.clone()),
            }
        }
        if let (Some(folder), Some(path)) = (CHART_IMAGES.get(), FILE_ARG.get()) {
            files.chart_images(path.clone(), folder.clone());
        } else if !benchmarking {
            files.start(FILE_ARG.get().cloned());
            updates.start();
        }
        alt_task.replace(Some(grid.spawn_task(async move {
            if !matches!(run_on_main_thread(alt_key::listen).await, Ok(true)) {
                log::warn!("Alt alone won't show the key tips: no window to listen on");
                return;
            }
            loop {
                alt_key::Tap.await;
                if !message::is_open() {
                    ribbon.alt_tapped();
                }
            }
        })));
    })));

    // The close button and Alt+F4 ask about unsaved changes first (the
    // benchmarks just close).
    let mut attributes = WindowAttributes::default();
    attributes.close_on_press = Some(benchmarking);
    // The title bar is ours: it holds the Quick Access Toolbar.
    let mut title_bar = TitleBarOptions::default();
    title_bar.style = TitleBarStyle::Hidden;
    title_bar.height = Some(px(ribbon::view::TITLE_HEIGHT));
    attributes.title_bar = Some(title_bar);
    // Opens where the user left it, maximized or not, as Excel does: NSH
    // keeps the place in the app's storage and moves it onto a screen if
    // that one is gone. The first time, maximized (un-maximized: 1200 x 800
    // in the middle). Benchmarks and `--window-size` keep their size.
    let restore = !benchmarking && FIXED_SIZE.get().is_none();
    let mut window = app_window().id("main").restore_bounds(restore);
    if restore {
        window = window
            .default_mode(WindowMode::Maximized)
            .default_position(WindowPosition::Center);
    }
    window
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
                    let paths = e.uris.iter().filter_map(|u| files::path_of_file_url(u));
                    files.dropped(paths.collect(), e.page_position);
                })
                .child(ribbon::view::title_row(ribbon))
                .child(ribbon::view::ribbon_view(ribbon))
                .child(grid.formula_bar())
                .child(find_bar::panels(grid, panel))
                .child(grid.view())
                .child(tabs::sheet_tabs(grid, renaming))
                .child(status_bar(grid))
                .child(ribbon::file_page::file_page(ribbon))
                .child(print_page(print))
                .child(dialogs::dialogs(grid))
                .child(message::messages(grid))
        })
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
        .gap_2()
        .child(
            view()
                .flex_1()
                .overflow_hidden()
                .child(text(move || SharedString::from(grid.read(|m| m.status()))).text_xs()),
        )
        .child(
            text(move || SharedString::from(grid.read(|m| m.totals_text())))
                .text_xs()
                .whitespace_nowrap(),
        )
        .child(zoom_bar::zoom_bar(grid))
}
