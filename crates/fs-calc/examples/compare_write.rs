//! Checks FastSpreadsheet's .xlsx writer against IronCalc's exporter, part
//! by part, and times both.
//!
//! `cargo run -p fs-calc --profile dev-release --example compare_write -- <file or folder>...`
//! `--ours` only writes with ours (timing); `--out <folder>` keeps our files.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::time::Instant;

use fs_calc::xlsx::{self, Body, zip::ZipOut};
use ironcalc::base::Model;

fn files(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for a in args {
        let p = PathBuf::from(a);
        if p.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&p) {
                for e in entries.flatten() {
                    let path = e.path();
                    let name = path.to_string_lossy().to_lowercase();
                    if name.ends_with(".xlsx")
                        && !name.ends_with(".saved.xlsx")
                        && !name.ends_with(".ours.xlsx")
                    {
                        out.push(path);
                    }
                }
            }
        } else {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn unzip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().map_err(|e| e.to_string())?.into_owned();
        let mut b = Vec::new();
        f.read_to_end(&mut b).map_err(|e| e.to_string())?;
        out.insert(name, b);
    }
    Ok(out)
}

fn first_difference(a: &[u8], b: &[u8]) -> String {
    let at = a
        .iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let from = at.saturating_sub(80);
    format!(
        "at byte {at} ({} vs {} bytes):\n  ours:     {}\n  IronCalc: {}",
        a.len(),
        b.len(),
        String::from_utf8_lossy(&a[from..(at + 80).min(a.len())]),
        String::from_utf8_lossy(&b[from..(at + 80).min(b.len())]),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ours_only = args.iter().any(|a| a == "--ours");
    let out_dir = args
        .iter()
        .position(|a| a == "--out")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let args: Vec<String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            !a.starts_with("--") && args.get(i.wrapping_sub(1)).map(String::as_str) != Some("--out")
        })
        .map(|(_, a)| a.clone())
        .collect();
    let mut failed = false;
    for path in files(&args) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(bytes) = std::fs::read(&path) else {
            println!("{name}: can't read");
            failed = true;
            continue;
        };
        let read = match xlsx::read(
            std::io::Cursor::new(&bytes[..]),
            &stem,
            !ours_only,
            &mut |_| {},
        ) {
            Ok(r) => r,
            Err(e) => {
                println!("{name}: can't open: {e}");
                failed = true;
                continue;
            }
        };
        drop(bytes);
        let formulas = read.formulas;
        let styles = read.styles.unwrap_or_default();
        let Ok(model) = Model::from_workbook(read.workbook, "en") else {
            println!("{name}: no model");
            failed = true;
            continue;
        };
        let keep = if out_dir.is_some() {
            formulas.clone()
        } else {
            Vec::new()
        };
        let t = Instant::now();
        let snapshot = xlsx::SaveSnapshot::new(
            &model,
            std::sync::Arc::new(keep),
            Vec::new(),
            styles,
            Vec::new(),
            std::collections::HashMap::new(),
            fs_calc::RuleSet::default(),
            std::collections::HashMap::new(),
            7.0,
            std::collections::HashMap::new(),
        );
        let snap_s = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let package = match xlsx::write(snapshot) {
            Ok(p) => p,
            Err(e) => {
                println!("{name}: ours failed: {e}");
                failed = true;
                continue;
            }
        };
        let write_s = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let mut zip = ZipOut::new(Cursor::new(Vec::new()));
        for (part, body) in &package.parts {
            let r = match body {
                Body::Plain(b) => zip.add(part, b, true),
                Body::Streamed(s) => zip.add_streamed(part, s),
            };
            if let Err(e) = r {
                println!("{name}: zip failed: {e}");
            }
        }
        let ours = zip.finish().map(Cursor::into_inner).unwrap_or_default();
        let zip_s = t.elapsed().as_secs_f64();
        let ours_line = format!(
            "snapshot {snap_s:.2} s, cells {write_s:.2} s, zip {zip_s:.2} s, {:.1} MB",
            ours.len() as f64 / 1e6
        );
        if let Some(dir) = &out_dir {
            let target = PathBuf::from(dir).join(format!("{stem}.ours.xlsx"));
            if let Err(e) = std::fs::write(&target, &ours) {
                println!("{name}: can't write {}: {e}", target.display());
            }
        }
        if ours_only || out_dir.is_some() {
            println!(
                "{name}: ours {ours_line}, recalc on load: {}",
                package.recalc_on_load
            );
            continue;
        }
        let t = Instant::now();
        let theirs = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ironcalc::export::save_xlsx_to_writer(&model, Cursor::new(Vec::new()))
                .map(Cursor::into_inner)
        }));
        let theirs_s = t.elapsed().as_secs_f64();
        let theirs = match theirs {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => {
                println!("{name}: IronCalc failed: {e}");
                continue;
            }
            Err(_) => {
                println!("{name}: IronCalc panicked; ours {ours_line}");
                continue;
            }
        };
        let (Ok(a), Ok(b)) = (unzip(&ours), unzip(&theirs)) else {
            println!("{name}: can't unzip");
            failed = true;
            continue;
        };
        let mut differences = Vec::new();
        for (part, mine) in &a {
            if part == "docProps/core.xml" {
                continue;
            }
            let mut mine = mine.clone();
            if part == "xl/sharedStrings.xml" {
                mine = String::from_utf8_lossy(&mine)
                    .replace("<t xml:space=\"preserve\">", "<t>")
                    .into_bytes();
            }
            match b.get(part) {
                Some(their) if *their == mine => {}
                Some(their) => {
                    differences.push(format!("{part} {}", first_difference(&mine, their)))
                }
                None => differences.push(format!("{part} only in ours")),
            }
        }
        for part in b.keys() {
            if !a.contains_key(part) {
                differences.push(format!("{part} only in IronCalc's"));
            }
        }
        println!(
            "{name}: ours {ours_line}; IronCalc {theirs_s:.2} s, {:.1} MB: {}",
            theirs.len() as f64 / 1e6,
            if differences.is_empty() {
                "same parts".to_owned()
            } else {
                differences.join("\n")
            }
        );
        failed |= !differences.is_empty();
    }
    if failed {
        std::process::exit(1);
    }
}
