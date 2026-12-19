//! The M3 file targets: opening a 50 MB .xlsx and the memory of a
//! 1,000,000-cell workbook. Ignored by default; the files are generated
//! (never committed). Make them, then time them:
//!
//! ```powershell
//! $env:FS_BIG_DIR = "D:\cargo-target\big-files"
//! cargo test -p fs-io --profile dev-release --test big_files -- --ignored --nocapture make_big_files
//! cargo run -p fs-io --profile dev-release --example open_file -- $env:FS_BIG_DIR\cells-1m.xlsx
//! ```

use std::path::PathBuf;
use std::time::Instant;

use rust_xlsxwriter::Workbook;

fn dir() -> PathBuf {
    let dir = std::env::var_os("FS_BIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("fs-big-files"));
    if let Err(err) = std::fs::create_dir_all(&dir) {
        panic!("{}: {err}", dir.display());
    }
    dir
}

/// `rows` × `cols` cells: numbers, short texts that repeat (as names and
/// categories do) and formulas, written with constant memory.
fn make(name: &str, rows: u32, cols: u16) {
    let started = Instant::now();
    let mut wb = Workbook::new();
    let ws = match wb.add_worksheet_with_constant_memory() {
        Ok(ws) => ws,
        Err(err) => panic!("{err}"),
    };
    for row in 0..rows {
        for col in 0..cols {
            let written = match col % 4 {
                0 => ws
                    .write_number(row, col, f64::from(row) * 1.5 + f64::from(col))
                    .map(|_| ()),
                1 => ws
                    .write_string(row, col, format!("item {}", row % 5000))
                    .map(|_| ()),
                2 => ws.write_number(row, col, f64::from(row % 977)).map(|_| ()),
                _ => ws
                    .write_formula(row, col, format!("=A{}*2", row + 1).as_str())
                    .map(|_| ()),
            };
            if let Err(err) = written {
                panic!("{err}");
            }
        }
    }
    let path = dir().join(name);
    if let Err(err) = wb.save(&path) {
        panic!("{err}");
    }
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!(
        "{}: {rows} x {cols} cells, {:.1} MB, made in {:.1} s",
        path.display(),
        size as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
}

#[test]
#[ignore]
fn make_big_files() {
    make("cells-1m.xlsx", 100_000, 10);
    make("big-50mb.xlsx", 940_000, 12);
}
