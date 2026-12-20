//! Makes charts the way the app's buttons and window do, for
//! `scripts/excel-charts.ps1 -Made`.
//!
//! `cargo run -p fs-app --example chart_cases -- <out.xlsx>`
//!
//! A line each, with tabs between: `insert`, the chart's name, the cells
//! selected and Excel's number of the type (Excel then makes the same chart
//! itself); or `edit`, the name and what Excel has to find: title, title of
//! the categories' and values' axis, legend, series.

use std::path::PathBuf;

use fs_app::chart_edit::{ChartAction, ChartDraft, ChartPage};
use fs_app::data::Dialog;
use fs_app::editing::Input;
use fs_app::model::GridModel;
use fs_calc::chart::{Kind, Side};
use fs_core::{CellRange, CellRef, Workbook};
use fs_io::FileFormat;

/// Blocks of cells, each from its first cell on.
const DATA: &[(u32, u32, &[&[&str]])] = &[
    (
        1,
        1,
        &[
            &["Month", "Tea", "Coffee", "Water"],
            &["Jan", "12", "20", "7"],
            &["Feb", "15", "18", "9"],
            &["Mar", "11", "25", "8"],
            &["Apr", "19", "22", "12"],
            &["May", "23", "17", "14"],
        ],
    ),
    // Wider than tall, with years on top.
    (
        10,
        1,
        &[
            &["", "2021", "2022", "2023", "2024"],
            &["North", "3", "5", "8", "6"],
            &["South", "4", "4", "7", "9"],
        ],
    ),
    // Numbers only.
    (
        15,
        1,
        &[&["1", "2.5"], &["2", "3.5"], &["3", "1.5"], &["4", "4.5"]],
    ),
    // Dates.
    (
        21,
        1,
        &[
            &["Day", "Sold"],
            &["2026-01-05", "4"],
            &["2026-01-06", "7"],
            &["2026-01-09", "5"],
        ],
    ),
];

const KINDS: [(Kind, i32); 5] = [
    (Kind::Column, 51),
    (Kind::Bar, 57),
    (Kind::Line, 4),
    (Kind::Pie, 5),
    (Kind::Scatter, -4169),
];

const SELECTIONS: [&str; 10] = [
    "A1:D6", "A1:B6", "B1:D6", "B2:D6", "A10:E12", "A15:B18", "B15:B18", "A21:B24", "C3", "J40",
];

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            std::process::ExitCode::from(1)
        }
    }
}

fn settle(m: &mut GridModel, input: Input) {
    m.input(input);
    while let Some(job) = m.take_job() {
        m.finish_recalc(job.run());
    }
}

fn insert(m: &mut GridModel, cells: &str, kind: Kind) -> Result<String, String> {
    let range = CellRange::parse(cells).map_err(|e| e.to_string())?;
    let active = CellRef {
        row: range.top,
        col: range.left,
    };
    m.selection.select_range(range, active);
    settle(m, Input::Chart(ChartAction::Insert(kind)));
    if let Some(alert) = m.alerts.pop_front() {
        return Err(format!("{cells}: {alert:?}"));
    }
    Ok(m.name_box())
}

/// Opens the window on the selected chart, changes it and presses OK.
fn in_window(m: &mut GridModel, change: impl Fn(&mut ChartDraft)) -> Result<(), String> {
    settle(m, Input::Chart(ChartAction::Edit(ChartPage::Titles)));
    let Some(Dialog::Chart(mut draft)) = m.dialog.take() else {
        return Err("the window did not open".to_owned());
    };
    change(&mut draft);
    settle(m, Input::Chart(ChartAction::Apply(draft)));
    match m.alerts.pop_front() {
        Some(alert) => Err(format!("{alert:?}")),
        None => Ok(()),
    }
}

fn run() -> Result<(), String> {
    let out = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: chart_cases <out.xlsx>")?;
    let mut wb = Workbook::new_empty().map_err(|e| e.to_string())?;
    for (top, left, rows) in DATA {
        for (r, row) in (*top..).zip(*rows) {
            for (c, text) in (*left..).zip(*row) {
                wb.set_input(0, r, c, text).map_err(|e| e.to_string())?;
            }
        }
    }
    wb.recalculate();
    let mut m = GridModel::new(wb, 0, |_, text| 7.0 * text.chars().count() as f64);
    m.resize(1200.0, 700.0);
    for cells in SELECTIONS {
        for (kind, number) in KINDS {
            let name = insert(&mut m, cells, kind)?;
            println!("insert\t{name}\t{cells}\t{number}");
        }
    }

    let tea = "=SERIES(Sheet1!$B$1,Sheet1!$A$2:$A$6,Sheet1!$B$2:$B$6";
    let coffee = "=SERIES(Sheet1!$C$1,Sheet1!$A$2:$A$6,Sheet1!$C$2:$C$6";

    // The tab's buttons.
    let name = insert(&mut m, "A1:C6", Kind::Column)?;
    for action in [
        ChartAction::AxisTitle { across: true },
        ChartAction::AxisTitle { across: false },
        ChartAction::Legend(Some(Side::Right)),
        ChartAction::Title(false),
    ] {
        settle(&mut m, Input::Chart(action));
    }
    println!(
        "edit\t{name}\t-\tAxis Title\tAxis Title\tright\tcolumn {tea},1) | column {coffee},2)"
    );

    // Texts, and one from a cell; the series the other way round.
    let name = insert(&mut m, "A1:C6", Kind::Bar)?;
    in_window(&mut m, |d| {
        d.title.text = "Drinks & \"more\"".to_owned();
        for axis in &mut d.axes {
            axis.title.on = true;
            axis.title.text = match axis.label {
                "Horizontal axis" => "Cups",
                _ => "=A1",
            }
            .to_owned();
        }
        d.legend = Some(Side::Top);
        d.at = 1;
        d.shift(true);
    })?;
    println!(
        "edit\t{name}\tDrinks & \"more\"\t=Sheet1!$A$1\tCups\ttop\tbar {coffee},1) | bar {tea},2)"
    );

    // Another name, other values, one more and other categories.
    let name = insert(&mut m, "A1:C6", Kind::Line)?;
    in_window(&mut m, |d| {
        d.title.text = "=$A$10".to_owned();
        d.series[0].name = "Green \"tea\"".to_owned();
        d.series[0].vals = "=B3:B5".to_owned();
        d.add();
        d.series[2].name = "=D1".to_owned();
        d.series[2].vals = "=(D2:D3,D5)".to_owned();
        d.cats = "=A3:A5".to_owned();
        d.legend = Some(Side::TopRight);
    })?;
    println!(
        "edit\t{name}\t=Sheet1!$A$10\t-\t-\tcorner\t\
         line =SERIES(\"Green \"\"tea\"\"\",Sheet1!$A$3:$A$5,Sheet1!$B$3:$B$5,1) | \
         line =SERIES(Sheet1!$C$1,Sheet1!$A$3:$A$5,Sheet1!$C$2:$C$6,2) | \
         line =SERIES(Sheet1!$D$1,Sheet1!$A$3:$A$5,(Sheet1!$D$2:$D$3,Sheet1!$D$5),3)"
    );

    // One series left, and no legend.
    let name = insert(&mut m, "A1:D6", Kind::Pie)?;
    in_window(&mut m, |d| {
        d.remove();
        d.remove();
        d.legend = None;
    })?;
    println!(
        "edit\t{name}\tWater\t-\t-\t-\t\
         pie =SERIES(Sheet1!$D$1,Sheet1!$A$2:$A$6,Sheet1!$D$2:$D$6,1)"
    );

    // Each with its own X.
    let name = insert(&mut m, "A15:B18", Kind::Scatter)?;
    in_window(&mut m, |d| {
        d.add();
        d.series[1].cats = "=B2:B5".to_owned();
        d.series[1].vals = "=C2:C5".to_owned();
    })?;
    println!(
        "edit\t{name}\tChart Title\t-\t-\t-\t\
         scatter =SERIES(,Sheet1!$A$15:$A$18,Sheet1!$B$15:$B$18,1) | \
         scatter =SERIES(,Sheet1!$B$2:$B$5,Sheet1!$C$2:$C$5,2)"
    );

    // Filled from nothing.
    let name = insert(&mut m, "J40", Kind::Column)?;
    in_window(&mut m, |d| {
        d.add();
        d.series[0].vals = "=B2:B6".to_owned();
    })?;
    println!("edit\t{name}\tChart Title\t-\t-\t-\tcolumn =SERIES(,,Sheet1!$B$2:$B$6,1)");

    settle(
        &mut m,
        Input::Save {
            path: out.clone(),
            format: FileFormat::Xlsx,
        },
    );
    let task = m.take_file_task().ok_or("nothing to write")?;
    fs_io::write_file(
        &out,
        task.format,
        task.exported,
        Some(&task.kept),
        task.source.as_deref(),
    )
}
