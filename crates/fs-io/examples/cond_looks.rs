//! What conditional formats make of a file's cells, as our engine sees it:
//! a line per formatted cell (sheet, row, column, fill, font color, bold),
//! for `scripts/excel-cond.ps1` to compare with Excel. Saves a copy to
//! `<saved>` when given.
//!
//! `cargo run -p fs-io --example cond_looks -- <file.xlsx> [<saved.xlsx>]`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fs_calc::Engine;

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let file = args.next().ok_or("usage: cond_looks <file> [<saved>]")?;
    let mut opened = fs_io::open(&file, &mut |_| {}).map_err(|e| e.to_string())?;
    if let Some(saved) = args.next() {
        let format = fs_io::FileFormat::Xlsx;
        let exported = (fs_io::exporter(format, 0))(&opened.engine as &dyn Engine)
            .map_err(|e| e.to_string())?;
        fs_io::write_file(
            &saved,
            format,
            exported,
            Some(&opened.kept),
            opened.source.as_ref(),
        )
        .map_err(|e| e.to_string())?;
    }
    let engine = &mut opened.engine;
    engine.evaluate();
    let hex = |c: Option<u32>| c.map_or_else(|| "none".to_owned(), |c| format!("{c:06X}"));
    let sheets = u32::try_from(engine.sheet_names().len()).map_err(|e| e.to_string())?;
    for sheet in 0..sheets {
        let Some(conds) = engine.cond_formats(sheet) else {
            continue;
        };
        engine.ready_conds(sheet);
        let mut cells = std::collections::BTreeSet::new();
        for a in conds.rules.iter().flat_map(|r| r.areas()) {
            let (bottom, right) = (a.bottom.min(a.top + 2_000), a.right.min(a.left + 60));
            let later = Instant::now() + Duration::from_secs(600);
            engine.run_conds(sheet, &[(a.top, bottom)], &[(a.left, right)], later);
            cells.extend((a.top..=bottom).flat_map(|r| (a.left..=right).map(move |c| (r, c))));
        }
        for (row, col) in cells {
            let look = engine.cond_look(sheet, row, col).unwrap_or_default();
            let bar = look.bar.map_or_else(String::new, |b| {
                format!("\tbar {:.3} {:.3} {:06X}", b.from, b.to, b.color)
            });
            println!(
                "{}\t{row}\t{col}\t{}\t{}\t{}{bar}",
                sheet + 1,
                look.fill.map_or_else(String::new, hex),
                look.font_color.map_or_else(String::new, hex),
                look.bold.unwrap_or(false),
            );
        }
    }
    Ok(())
}
