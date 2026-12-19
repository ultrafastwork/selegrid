//! Where IronCalc's importer and exporter spend their time on a file.
//! `cargo run -p fs-calc --profile dev-release --example profile_open -- <file.xlsx>`

use std::io::{Cursor, Read};
use std::time::Instant;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: profile_open <file.xlsx>");
        return;
    };
    let t = Instant::now();
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return eprintln!("{e}"),
    };
    println!("read file: {:.2} s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let mut zip = match zip::ZipArchive::new(Cursor::new(bytes.as_slice())) {
        Ok(z) => z,
        Err(e) => return eprintln!("{e}"),
    };
    let mut sheets = Vec::new();
    for i in 0..zip.len() {
        let Ok(mut f) = zip.by_index(i) else { continue };
        let Ok(name) = f.name().map(|n| n.into_owned()) else {
            continue;
        };
        if name.starts_with("xl/worksheets/sheet") {
            let mut v = Vec::with_capacity(usize::try_from(f.size()).unwrap_or(0));
            if f.read_to_end(&mut v).is_ok() {
                sheets.push((name, v));
            }
        }
    }
    let total: usize = sheets.iter().map(|(_, v)| v.len()).sum();
    println!(
        "inflate sheets: {:.2} s ({} sheets, {:.0} MB of XML)",
        t.elapsed().as_secs_f64(),
        sheets.len(),
        total as f64 / 1e6
    );

    let t = Instant::now();
    let mut events = 0u64;
    for (_, xml) in &sheets {
        let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                Ok(_) => events += 1,
            }
            buf.clear();
        }
    }
    println!(
        "quick-xml events only: {:.2} s ({events} events)",
        t.elapsed().as_secs_f64()
    );

    let t = Instant::now();
    let workbook = match ironcalc::import::load_from_xlsx_bytes(&bytes, "x", "en", "UTC") {
        Ok(w) => w,
        Err(e) => return eprintln!("{e}"),
    };
    println!("IronCalc importer: {:.2} s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let model = match ironcalc::base::Model::from_workbook(workbook, "en") {
        Ok(m) => m,
        Err(e) => return eprintln!("{e}"),
    };
    println!("Model::from_workbook: {:.2} s", t.elapsed().as_secs_f64());

    let t = Instant::now();
    let copy = model.workbook.clone();
    println!("clone the workbook: {:.2} s", t.elapsed().as_secs_f64());
    drop(copy);

    let t = Instant::now();
    match ironcalc::export::save_xlsx_to_writer(&model, Cursor::new(Vec::new())) {
        Ok(c) => println!(
            "IronCalc exporter: {:.2} s ({:.1} MB)",
            t.elapsed().as_secs_f64(),
            c.into_inner().len() as f64 / 1e6
        ),
        Err(e) => eprintln!("{e}"),
    }
}
