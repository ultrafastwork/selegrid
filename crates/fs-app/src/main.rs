//! Starts FastSpreadsheet on the native Win32 backend.

// Release builds are GUI programs with no console. Dev builds keep the
// console so logs (`RUST_LOG=info`) show in the terminal.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    use nsh_platform_windows as platform;

    fs_app::mark_process_start();
    env_logger::init();

    match fs_app::startup::parse_args(std::env::args_os().skip(1)) {
        Ok(options) => {
            if let Some(path) = options.startup_bench {
                fs_app::bench_startup_into(path);
            }
        }
        Err(message) => {
            log::error!("{message}");
            return std::process::ExitCode::from(2);
        }
    }

    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<fs_app::App>()),
        platform::AppOptions {
            title: "FastSpreadsheet".to_owned(),
            app_id: "dev.fastspreadsheet.app".to_owned(),
            size: (1200, 800),
            ..Default::default()
        },
    )
}

#[cfg(not(target_os = "windows"))]
compile_error!("FastSpreadsheet targets Windows 11 only.");
