//! Where our pages break, and their PDF, to compare with Excel's:
//! `cargo run -p fs-app --example print_pages -- <out-folder> a.xlsx ...`
//! prints a line per visible sheet (the first row and column of each page
//! after the first) and writes `<name>.pdf` and `<name>.saved.xlsx`, a copy
//! saved twice (`scripts/excel-print.ps1` compares both with Excel).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use fs_app::printing::pages::{Order, Printout};
use fs_calc::{Engine, Views};

/// Opens `from` and saves it as `to`.
fn save(from: &Path, to: &Path) -> Result<(), String> {
    let opened = fs_io::open(from, &mut |_| {})?;
    let exported = (fs_io::exporter(opened.format, 0))(&opened.engine as &dyn Engine)?;
    let (kept, source) = (Some(&opened.kept), opened.source.as_ref());
    fs_io::write_file(to, opened.format, exported, kept, source).map(|_| ())
}

fn run(file: &Path, out: &Path) -> Result<(), String> {
    let opened = fs_io::open(file, &mut |_| {})?;
    let mut engine = opened.engine;
    engine.evaluate();
    let sheets = 0..u32::try_from(engine.sheet_names().len()).unwrap_or(0);
    let name = file.file_stem().unwrap_or_default().to_string_lossy();
    let order = Order {
        sheets: sheets.filter(|s| !engine.sheet_hidden(*s)).collect(),
        selection: None,
        ignore_area: false,
        file: file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        folder: String::new(),
        views: Views::default(),
        kept: Arc::new(opened.kept),
        source: opened.source.map(Arc::new),
    };
    let once = out.join(format!("{name}.once.xlsx"));
    save(file, &once)?;
    save(&once, &out.join(format!("{name}.saved.xlsx")))?;
    std::fs::remove_file(&once).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut printout = Printout::new(&mut engine, order);
    let cut = started.elapsed();
    for (sheet, scale, pages) in printout.outline() {
        let mut rows: Vec<u32> = pages.iter().map(|p| p.rows.0).collect();
        let mut cols: Vec<u32> = pages.iter().map(|p| p.cols.0).collect();
        for lines in [&mut rows, &mut cols] {
            lines.sort_unstable();
            lines.dedup();
        }
        let list = |lines: &[u32]| {
            let after: Vec<String> = lines.iter().skip(1).map(u32::to_string).collect();
            after.join(",")
        };
        println!(
            "{name} | {sheet} | pages {} | rows {} | cols {} | scale {scale}",
            pages.len(),
            list(&rows),
            list(&cols)
        );
    }
    let count = printout.count();
    if count == 0 {
        return Ok(());
    }
    let started = Instant::now();
    let pdf = printout.pdf(&mut engine, (0, count - 1), &mut |_| true)?;
    let pdf = pdf.ok_or("stopped")?;
    eprintln!(
        "{name}: cut in {:.0} ms, {count} pages written in {:.0} ms, {} KB",
        cut.as_secs_f64() * 1000.0,
        started.elapsed().as_secs_f64() * 1000.0,
        pdf.len() / 1024
    );
    std::fs::write(out.join(format!("{name}.pdf")), pdf).map_err(|e| e.to_string())
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(out) = args.next() else {
        eprintln!("print_pages <out-folder> <file.xlsx>...");
        return;
    };
    let out = Path::new(&out);
    if let Err(err) = std::fs::create_dir_all(out) {
        eprintln!("{}: {err}", out.display());
        return;
    }
    for file in args {
        if let Err(why) = run(Path::new(&file), out) {
            eprintln!("{}: {why}", Path::new(&file).display());
        }
    }
}
