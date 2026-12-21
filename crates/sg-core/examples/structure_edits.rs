//! Opens a workbook, makes structure edits through the same commands the
//! app runs, and saves it: `scripts/excel-structure.ps1` makes the same
//! edits in Excel and compares the two files.
//!
//! Usage: `structure_edits <in.xlsx> <out.xlsx> <edit>...`, each edit one
//! of (sheet names as they are at that point; `|` separates):
//! `insert-rows|Sheet|at|count`, `delete-rows|Sheet|at|count`,
//! `insert-cols|Sheet|at|count`, `delete-cols|Sheet|at|count`,
//! `insert-cells|Sheet|B4:C5|down` (or `right`), `delete-cells|Sheet|B4:C5|up`
//! (or `left`), `hide-rows|Sheet|first|last`, `hide-cols|Sheet|first|last`,
//! `add-sheet|before-index`, `delete-sheet|Sheet`, `rename|Sheet|New`,
//! `move|Sheet|to-index`, `sort|Sheet|A2:F90|B,D-[|case]` (the range without
//! its header; by column B, then D from the largest),
//! `filter|Sheet|A1:F90|2|what` (column 2 of the range), what being
//! `>=5` or `=a*` (two joined by `&`: and), `values:a;b`, `top:10` or
//! `above` (the average); on the same range it adds to the filter.

use std::path::PathBuf;
use std::process::ExitCode;

use sg_calc::filter::{Compare, Test};
use sg_calc::{AutoFilter, Axis, Criteria, SortKey, SortOn};
use sg_core::filter::SetFilter;
use sg_core::sort::Sort;
use sg_core::structure::{AddSheet, DeleteSheet, HideLines, MoveSheet, RenameSheet, ShiftLines};
use sg_core::{CellRange, Command, History, Workbook};

fn sheet_index(wb: &Workbook, name: &str) -> Result<u32, String> {
    wb.engine()
        .sheet_names()
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .and_then(|i| u32::try_from(i).ok())
        .ok_or_else(|| format!("no sheet named {name}"))
}

fn number(text: Option<&&str>) -> Result<u32, String> {
    let text = text.ok_or("a number is missing")?;
    text.parse().map_err(|_| format!("{text} is no number"))
}

fn criteria(what: &str) -> Result<Criteria, String> {
    if what == "above" {
        return Ok(Criteria::Dynamic("aboveAverage".to_owned()));
    }
    if let Some(n) = what.strip_prefix("top:") {
        return Ok(Criteria::Top {
            top: true,
            percent: false,
            count: n.parse().map_err(|_| format!("{n} is no number"))?,
        });
    }
    if let Some(values) = what.strip_prefix("values:") {
        return Ok(Criteria::Values {
            blanks: false,
            values: values.split(';').map(str::to_owned).collect(),
            dates: Vec::new(),
        });
    }
    let tests = what.split('&').map(|t| {
        [
            ("<>", Compare::NotEqual),
            (">=", Compare::GreaterOrEqual),
            ("<=", Compare::LessOrEqual),
            (">", Compare::Greater),
            ("<", Compare::Less),
            ("=", Compare::Equal),
        ]
        .into_iter()
        .find_map(|(sign, compare)| {
            let value = t.strip_prefix(sign)?.to_owned();
            Some(Test { compare, value })
        })
        .ok_or_else(|| format!("{t}: no comparison"))
    });
    Ok(Criteria::Custom {
        and: true,
        tests: tests.collect::<Result<_, _>>()?,
    })
}

fn command(wb: &Workbook, edit: &str) -> Result<Box<dyn Command>, String> {
    let parts: Vec<&str> = edit.split('|').collect();
    let sheet = || sheet_index(wb, parts.get(1).copied().unwrap_or_default());
    let axis = |what: &str| {
        if what.ends_with("rows") {
            Axis::Rows
        } else {
            Axis::Cols
        }
    };
    let kind = parts.first().copied().unwrap_or_default();
    Ok(match kind {
        "insert-rows" | "insert-cols" => Box::new(ShiftLines::insert(
            wb,
            sheet()?,
            axis(kind),
            number(parts.get(2))?,
            number(parts.get(3))?,
        )),
        "delete-rows" | "delete-cols" => Box::new(ShiftLines::delete(
            wb,
            sheet()?,
            axis(kind),
            number(parts.get(2))?,
            number(parts.get(3))?,
        )),
        "insert-cells" | "delete-cells" => {
            let text = parts.get(2).copied().unwrap_or_default();
            let range = CellRange::parse(text).map_err(|e| format!("{text}: {e}"))?;
            let axis = match parts.get(3).copied() {
                Some("down" | "up") => Axis::Rows,
                _ => Axis::Cols,
            };
            let insert = kind == "insert-cells";
            Box::new(ShiftLines::cells(wb, sheet()?, axis, &range, insert))
        }
        "hide-rows" | "hide-cols" => Box::new(HideLines::new(
            sheet()?,
            axis(kind),
            vec![(number(parts.get(2))?, number(parts.get(3))?)],
            true,
        )),
        "add-sheet" => Box::new(AddSheet::new(wb, number(parts.get(1))?)),
        "delete-sheet" => Box::new(DeleteSheet::new(wb, sheet()?)),
        "rename" => Box::new(RenameSheet::new(
            wb,
            sheet()?,
            parts.get(2).ok_or("the new name is missing")?.to_string(),
        )),
        "move" => Box::new(MoveSheet::new(wb, sheet()?, number(parts.get(2))?)),
        "sort" => {
            let text = parts.get(2).copied().unwrap_or_default();
            let range = CellRange::parse(text).map_err(|e| format!("{text}: {e}"))?;
            let mut keys = Vec::new();
            for key in parts.get(3).copied().unwrap_or_default().split(',') {
                let col = key.trim_end_matches('-');
                let at = CellRange::parse(&format!("{col}1")).map_err(|e| format!("{key}: {e}"))?;
                keys.push(SortKey {
                    col: at.left,
                    descending: key.ends_with('-'),
                    on: SortOn::Values,
                });
            }
            let case = parts.get(4) == Some(&"case");
            Box::new(Sort::new(sheet()?, range, keys, case))
        }
        "filter" => {
            let sheet = sheet()?;
            let text = parts.get(2).copied().unwrap_or_default();
            let r = CellRange::parse(text).map_err(|e| format!("{text}: {e}"))?;
            let area = sg_calc::CellArea {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            };
            let filter = match wb.engine().filter(sheet) {
                Some(f) if f.area == area => (*f).clone(),
                _ => AutoFilter::new(area),
            };
            let col = r.left + number(parts.get(3))? - 1;
            let what = criteria(parts.get(4).copied().unwrap_or_default())?;
            Box::new(SetFilter::new(
                wb,
                sheet,
                Some(filter.with_criteria(col, Some(what))),
            ))
        }
        other => return Err(format!("unknown edit {other}")),
    })
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, edits @ ..] = args.as_slice() else {
        return Err("usage: structure_edits <in.xlsx> <out.xlsx> <edit>...".to_owned());
    };
    let (input, output) = (PathBuf::from(input), PathBuf::from(output));
    let opened = sg_io::open_with(&input, sg_io::KeepParts::InMemory, &mut |_| {})?;
    for note in &opened.notes {
        println!("note: {note}");
    }
    let mut wb = Workbook::from_engine(Box::new(opened.engine));
    let mut history = History::new();
    for edit in edits {
        let command = command(&wb, edit)?;
        history
            .run(&mut wb, command)
            .map_err(|e| format!("{edit}: {e}"))?;
        println!("{edit}: done");
    }
    wb.recalculate();
    let export = sg_io::exporter(sg_io::FileFormat::Xlsx, 0);
    let exported = export(wb.engine())?;
    sg_io::write_file(
        &output,
        sg_io::FileFormat::Xlsx,
        exported,
        Some(&opened.kept),
        None,
    )?;
    println!("saved {}", output.display());
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
