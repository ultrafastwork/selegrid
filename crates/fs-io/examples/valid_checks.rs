//! What validation makes of a file's cells, as our engine sees it: a line
//! per validated cell (sheet, row, column, whether its content fits), for
//! `scripts/excel-valid.ps1` to compare with Excel. Saves a copy to
//! `<saved>` when given.
//!
//! `cargo run -p fs-io --example valid_checks -- <file.xlsx> [<saved.xlsx>]`

use std::path::PathBuf;

use fs_calc::Engine;

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let file = args.next().ok_or("usage: valid_checks <file> [<saved>]")?;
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
    let sheets = u32::try_from(engine.sheet_names().len()).map_err(|e| e.to_string())?;
    for sheet in 0..sheets {
        let Some(valids) = engine.validations(sheet) else {
            continue;
        };
        let mut cells = std::collections::BTreeSet::new();
        for a in valids.rules.iter().flat_map(|r| r.areas()) {
            let (bottom, right) = (a.bottom.min(a.top + 100), a.right.min(a.left + 20));
            cells.extend((a.top..=bottom).flat_map(|r| (a.left..=right).map(move |c| (r, c))));
        }
        for (row, col) in cells {
            let fits = engine.is_valid(sheet, row, col);
            println!("{}\t{row}\t{col}\t{fits}", sheet + 1);
        }
    }
    Ok(())
}
