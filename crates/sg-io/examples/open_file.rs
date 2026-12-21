//! Opens a file as the app does and times each step, then saves it back to
//! a copy (`<name>.saved.xlsx`). Memory is read from outside (see
//! `scripts/measure-open.ps1`), so the process waits a moment after
//! opening.
//!
//! `cargo run -p sg-io --profile dev-release --example open_file -- <file> [--recalc]`
//!
//! Saving times what the app does: the engine is out (input waits) only
//! while the export takes its copy of the workbook; writing the file runs
//! after that, on another thread in the app.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use sg_calc::Engine;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let recalc = args.iter().any(|a| a == "--recalc");
    let Some(path) = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from)
    else {
        eprintln!("usage: open_file <file.xlsx|file.csv> [--recalc]");
        return std::process::ExitCode::from(2);
    };
    let started = Instant::now();
    let mut reading = None;
    let opened = sg_io::open(&path, &mut |p| {
        if matches!(p, sg_io::Progress::Loading(_)) && reading.is_none() {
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
        "opened in {:.2} s (file read {:.2} s), held open: {}, lost: {:?}",
        open_time.as_secs_f64(),
        reading.unwrap_or_default().as_secs_f64(),
        opened.source.is_some(),
        opened.kept.lost
    );
    println!("OPENED");
    // Memory is sampled now.
    std::thread::sleep(Duration::from_secs(3));
    if let Ok(file) = std::fs::File::open(&path) {
        let t = Instant::now();
        let _ = sg_io::Kept::read_from(file, opened.source.is_some());
        println!(
            "of which reading what to keep: {:.2} s",
            t.elapsed().as_secs_f64()
        );
    }

    if recalc {
        let t = Instant::now();
        opened.engine.evaluate();
        println!("recalculated in {:.2} s", t.elapsed().as_secs_f64());
    }
    let t = Instant::now();
    let exported = match (sg_io::exporter(opened.format, 0))(&opened.engine as &dyn Engine) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("{err}");
            return std::process::ExitCode::from(1);
        }
    };
    println!(
        "input waits {:.2} s (the engine's copy for saving)",
        t.elapsed().as_secs_f64()
    );
    let t = Instant::now();
    let out = path.with_extension(format!("saved.{}", opened.format.extension()));
    if let Err(err) = sg_io::write_file(
        &out,
        opened.format,
        exported,
        Some(&opened.kept),
        opened.source.as_ref(),
    ) {
        eprintln!("{err}");
        return std::process::ExitCode::from(1);
    }
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    println!(
        "written in {:.2} s to {} ({:.1} MB)",
        t.elapsed().as_secs_f64(),
        out.display(),
        size as f64 / 1e6
    );
    std::process::ExitCode::SUCCESS
}
