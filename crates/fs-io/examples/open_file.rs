//! Opens a file as the app does and times each step, then saves it back to
//! a copy (`<name>.saved.xlsx`). For the M3 measurements; memory is read
//! from outside (see `scripts/measure-open.ps1`), so the process waits a
//! moment after opening.
//!
//! `cargo run -p fs-io --profile dev-release --example open_file -- <file>`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fs_calc::Engine;

fn main() -> std::process::ExitCode {
    let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: open_file <file.xlsx|file.csv>");
        return std::process::ExitCode::from(2);
    };
    let started = Instant::now();
    let mut reading = None;
    let opened = fs_io::open(&path, &mut |p| {
        if matches!(p, fs_io::Progress::Loading) && reading.is_none() {
            reading = Some(started.elapsed());
        }
    });
    let mut opened = match opened {
        Ok(o) => o,
        Err(err) => {
            eprintln!("{err}");
            return std::process::ExitCode::from(1);
        }
    };
    let open_time = started.elapsed();
    println!(
        "opened in {:.2} s (file read {:.2} s), lost: {:?}",
        open_time.as_secs_f64(),
        reading.unwrap_or_default().as_secs_f64(),
        opened.kept.lost
    );
    println!("OPENED");
    // Memory is sampled now.
    std::thread::sleep(Duration::from_secs(3));
    if let Ok(bytes) = std::fs::read(&path) {
        let t = Instant::now();
        let _ = fs_io::Kept::read(&bytes);
        println!(
            "of which reading what to keep: {:.2} s",
            t.elapsed().as_secs_f64()
        );
    }

    let t = Instant::now();
    opened.engine.evaluate();
    println!("recalculated in {:.2} s", t.elapsed().as_secs_f64());
    let t = Instant::now();
    let bytes = match (fs_io::exporter(opened.format, 0))(&opened.engine as &dyn Engine) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("{err}");
            return std::process::ExitCode::from(1);
        }
    };
    println!(
        "exported in {:.2} s ({:.1} MB)",
        t.elapsed().as_secs_f64(),
        bytes.len() as f64 / 1e6
    );
    let t = Instant::now();
    let out = path.with_extension(format!("saved.{}", opened.format.extension()));
    if let Err(err) = fs_io::write_file(&out, opened.format, bytes, Some(&opened.kept)) {
        eprintln!("{err}");
        return std::process::ExitCode::from(1);
    }
    println!(
        "merged and written in {:.2} s to {}",
        t.elapsed().as_secs_f64(),
        out.display()
    );
    std::process::ExitCode::SUCCESS
}
