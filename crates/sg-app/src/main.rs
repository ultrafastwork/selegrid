//! Starts Selegrid on the native Win32 backend.

// Release builds are GUI programs with no console. Dev builds keep the
// console so logs (`RUST_LOG=info`) show in the terminal.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    use nsh_platform_windows as platform;

    sg_app::mark_process_start();

    let options = match sg_app::startup::parse_args(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            env_logger::init();
            log::error!("{message}");
            return std::process::ExitCode::from(2);
        }
    };
    let fps = options.scroll_bench.is_some();
    if options.window_size.is_some() {
        sg_app::fix_window_size();
    }
    let size = options.window_size.unwrap_or((1200, 800));
    match &options.scroll_bench {
        // The benchmark logs NSH's per-second frame report (`nsh::fps`) to
        // a file next to its results: release builds have no console.
        Some(bench) => {
            let log_path = bench.out.with_extension("fps.log");
            match std::fs::File::create(&log_path) {
                Ok(file) => {
                    env_logger::Builder::new()
                        .parse_filters("info")
                        .target(env_logger::Target::Pipe(Box::new(file)))
                        .init();
                }
                Err(err) => {
                    env_logger::init();
                    log::error!("could not create {}: {err}", log_path.display());
                }
            }
        }
        None => env_logger::init(),
    }
    // The app's folders under its old name (FastSpreadsheet) become its own
    // before anything reads them: settings, the window's place, AutoRecover.
    sg_io::move_old_folders();
    if let Some(path) = options.startup_bench {
        sg_app::bench_startup_into(path);
    }
    if let Some(bench) = options.scroll_bench {
        sg_app::bench_scrolling(bench);
    }
    if let Some(folder) = options.chart_images {
        sg_app::write_chart_images(folder);
    }
    if let Some(file) = options.file {
        sg_app::open_at_start(file);
    }

    // An installed copy updates itself: NSH's updater reads its settings
    // from the assets beside the program, and downloads through ours.
    let asset_base = sg_app::updates::update_assets().map(platform::AssetBase::Directory);
    if asset_base.is_some() {
        sg_app::updates::use_own_http();
    }

    platform::run_app(
        platform::AppSource::Rust(
            platform::Root::of::<sg_app::App>().tokens(sg_app::colors::tokens()),
        ),
        platform::AppOptions {
            title: sg_app::APP_TITLE.to_owned(),
            app_id: sg_app::APP_ID.to_owned(),
            size,
            fps,
            // NSH's storage (the window's kept place) beside our own files:
            // without it NSH uses `%APPDATA%\default`, shared by any app
            // that leaves its id unset.
            data_dir: sg_io::app_data_dir(),
            asset_base,
            ..Default::default()
        },
    )
}

#[cfg(not(target_os = "windows"))]
compile_error!("Selegrid targets Windows 11 only.");
