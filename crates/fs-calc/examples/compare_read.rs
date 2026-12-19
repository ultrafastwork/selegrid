//! Checks FastSpreadsheet's .xlsx reader against IronCalc's importer, cell
//! by cell, and times both.
//!
//! `cargo run -p fs-calc --profile dev-release --example compare_read -- <file or folder>...`
//! `--ours` only reads with ours (for timing and memory).

use std::path::PathBuf;
use std::time::Instant;

use fs_calc::xlsx;
use ironcalc::base::types::Workbook;

fn files(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for a in args {
        let p = PathBuf::from(a);
        if p.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&p) {
                for e in entries.flatten() {
                    let path = e.path();
                    let name = path.to_string_lossy().to_lowercase();
                    if name.ends_with(".xlsx") && !name.ends_with(".saved.xlsx") {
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

fn describe(ours: &Workbook, theirs: &Workbook) -> String {
    if ours.shared_strings != theirs.shared_strings {
        let i = ours
            .shared_strings
            .iter()
            .zip(&theirs.shared_strings)
            .position(|(a, b)| a != b);
        return format!(
            "shared strings differ ({} vs {}), first at {i:?}",
            ours.shared_strings.len(),
            theirs.shared_strings.len()
        );
    }
    if ours.worksheets.len() != theirs.worksheets.len() {
        return "sheet count differs".to_owned();
    }
    for (a, b) in ours.worksheets.iter().zip(&theirs.worksheets) {
        if a.shared_formulas != b.shared_formulas {
            let i = a
                .shared_formulas
                .iter()
                .zip(&b.shared_formulas)
                .position(|(x, y)| x != y);
            return format!(
                "{}: formulas differ ({} vs {}), first at {i:?}: {:?} vs {:?}",
                a.name,
                a.shared_formulas.len(),
                b.shared_formulas.len(),
                i.and_then(|i| a.shared_formulas.get(i)),
                i.and_then(|i| b.shared_formulas.get(i)),
            );
        }
        if a.rows != b.rows {
            return format!(
                "{}: row styles differ ({} vs {})",
                a.name,
                a.rows.len(),
                b.rows.len()
            );
        }
        if a.sheet_data != b.sheet_data {
            let ac: Vec<_> = a.sheet_data.cells().collect();
            let bc: Vec<_> = b.sheet_data.cells().collect();
            for (x, y) in ac.iter().zip(&bc) {
                if x != y {
                    return format!("{}: cell differs: {x:?} vs {y:?}", a.name);
                }
            }
            return format!(
                "{}: cell count differs ({} vs {})",
                a.name,
                ac.len(),
                bc.len()
            );
        }
        let mut a2 = a.clone();
        a2.sheet_data = b.sheet_data.clone();
        if a2 != *b {
            return format!("{}: something besides the cells differs", a.name);
        }
    }
    "the workbooks differ outside the sheets".to_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ours_only = args.iter().any(|a| a == "--ours");
    let args: Vec<String> = args.into_iter().filter(|a| !a.starts_with("--")).collect();
    let mut failed = false;
    for path in files(&args) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                println!("{name}: can't read: {e}");
                failed = true;
                continue;
            }
        };
        let stem = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let t = Instant::now();
        let ours = xlsx::read(std::io::Cursor::new(&bytes[..]), &stem, true, &mut |_| {});
        let ours_s = t.elapsed().as_secs_f64();
        if ours_only {
            drop(bytes);
            match ours {
                Ok(w) => {
                    let formulas = w.formulas;
                    let model = ironcalc::base::Model::from_workbook(w.workbook, "en");
                    match &model {
                        Ok(m) => println!(
                            "{name}: ours {ours_s:.3} s, {} sheets, {} kept texts, {} shared groups",
                            m.workbook.worksheets.len(),
                            formulas.iter().map(|f| f.texts.len()).sum::<usize>(),
                            formulas.iter().map(|f| f.groups.len()).sum::<usize>(),
                        ),
                        Err(e) => println!("{name}: model failed: {e}"),
                    }
                    println!("OPENED");
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    drop(model);
                }
                Err(e) => {
                    println!("{name}: ours failed: {e}");
                    failed = true;
                }
            }
            continue;
        }
        let t = Instant::now();
        let theirs = ironcalc::import::load_from_xlsx_bytes(&bytes, &stem, "en", "UTC");
        let theirs_s = t.elapsed().as_secs_f64();
        match (ours, theirs) {
            (Ok(ours), Ok(theirs)) => {
                let same = ours.workbook == theirs;
                println!(
                    "{name}: ours {ours_s:.3} s, IronCalc {theirs_s:.3} s, {} kept texts, {} shared groups: {}",
                    ours.formulas.iter().map(|f| f.texts.len()).sum::<usize>(),
                    ours.formulas.iter().map(|f| f.groups.len()).sum::<usize>(),
                    if same {
                        "identical".to_owned()
                    } else {
                        describe(&ours.workbook, &theirs)
                    }
                );
                failed |= !same;
            }
            (Err(e), Ok(_)) => {
                println!("{name}: ours failed, IronCalc read it: {e}");
                failed = true;
            }
            (Ok(_), Err(e)) => println!("{name}: IronCalc failed ({e}), ours read it"),
            (Err(a), Err(b)) => println!("{name}: both failed: {a} / {b}"),
        }
    }
    if failed {
        std::process::exit(1);
    }
}
