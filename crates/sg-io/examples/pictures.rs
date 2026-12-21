//! Lists what lies over the cells of a file, for `scripts/excel-pictures.ps1`,
//! and saves the file again when asked.
//!
//! `cargo run -p sg-io --example pictures -- <file.xlsx> [<copy.xlsx>]`
//!
//! A line each, with tabs between: sheet (from 1), name, placement (Excel's
//! number), degrees turned, left, top, width and height in points.

use std::path::PathBuf;

use sg_calc::Engine;
use sg_calc::drawing::{EMU_PER_PT, Placement};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            std::process::ExitCode::from(1)
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let path = args
        .next()
        .ok_or("usage: pictures <file.xlsx> [<copy.xlsx>]")?;
    let opened = sg_io::open(&path, &mut |_| {})?;
    let engine = &opened.engine;
    let sheets = engine.sheet_names().len();
    for sheet in 0..u32::try_from(sheets).unwrap_or(0) {
        let Some(drawn) = engine.drawings(sheet) else {
            continue;
        };
        let sizes = engine.sizes(sheet).map_err(|e| e.to_string())?;
        for d in drawn.iter() {
            let f = d.frame(&sizes);
            let pt = |n: i64| n as f64 / EMU_PER_PT as f64;
            let placement = match d.anchor.placement() {
                Placement::MoveAndSize => 1,
                Placement::Move => 2,
                Placement::Free => 3,
            };
            println!(
                "{}\t{}\t{placement}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}",
                sheet + 1,
                d.name,
                d.turn.degrees,
                pt(f.x),
                pt(f.y),
                pt(f.w),
                pt(f.h)
            );
        }
    }
    if let Some(copy) = args.next() {
        let exported = (sg_io::exporter(opened.format, 0))(engine as &dyn Engine)?;
        sg_io::write_file(
            &copy,
            opened.format,
            exported,
            Some(&opened.kept),
            opened.source.as_ref(),
        )?;
    }
    Ok(())
}
