//! Lists the charts of a file, for `scripts/excel-charts.ps1`, and saves
//! the file again when asked.
//!
//! `cargo run -p sg-io --example charts -- <file.xlsx> [<copy.xlsx>]`
//!
//! A line each, with tabs between: sheet (from 1), name, placement (Excel's
//! number), left, top, width, height (points), title, title of the
//! categories' axis and of the values' axis, legend, and the series with
//! ` | ` between, each as its kind and Excel's `=SERIES(...)`. A chart we
//! don't draw has `?` and what it is for its title and nothing after it.

use std::path::PathBuf;

use sg_calc::Engine;
use sg_calc::chart::{Chart, Grouping, Kind, Side, Source, Title};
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

fn formula(source: &Source, chart: &Chart) -> Option<String> {
    match source {
        Source::Link(i) => chart.links.get(*i).map(|l| l.formula.to_string()),
        _ => None,
    }
}

/// A title as Excel's `Formula` gives it: its text, or `=` and its cell.
fn title_text(title: &Title, chart: &Chart, automatic: &str) -> String {
    match &title.text {
        Source::None => automatic.to_owned(),
        Source::Text(t) => t.replace(['\r', '\n'], " "),
        source => format!("={}", formula(source, chart).unwrap_or_default()),
    }
}

/// One argument of `=SERIES(...)`.
fn argument(source: &Source, chart: &Chart) -> String {
    match source {
        Source::None => String::new(),
        Source::Text(t) => format!("\"{}\"", t.replace('"', "\"\"")),
        Source::Values(p) => {
            let item = |i: usize| match p.text(i) {
                Some(t) => format!("\"{t}\""),
                None => p.numbers[i].to_string(),
            };
            let items: Vec<String> = (0..p.len()).map(item).collect();
            format!("{{{}}}", items.join(","))
        }
        link => formula(link, chart).unwrap_or_default(),
    }
}

fn kind(kind: Kind, grouping: Grouping) -> &'static str {
    match (kind, grouping) {
        (Kind::Column, Grouping::Plain) => "column",
        (Kind::Column, Grouping::Stacked) => "column stacked",
        (Kind::Column, Grouping::Percent) => "column 100%",
        (Kind::Bar, Grouping::Plain) => "bar",
        (Kind::Bar, Grouping::Stacked) => "bar stacked",
        (Kind::Bar, Grouping::Percent) => "bar 100%",
        (Kind::Line, Grouping::Plain) => "line",
        (Kind::Line, Grouping::Stacked) => "line stacked",
        (Kind::Line, Grouping::Percent) => "line 100%",
        (Kind::Pie, _) => "pie",
        (Kind::Scatter, _) => "scatter",
    }
}

fn describe(chart: &Chart) -> String {
    let spec = &chart.spec;
    if let Some(what) = spec.unknown {
        return format!("? {what}");
    }
    let mut all: Vec<(u32, String)> = Vec::new();
    for g in &spec.groups {
        for s in &g.series {
            let args = [&s.name, &s.cats, &s.vals].map(|a| argument(a, chart));
            let text = format!("{} =SERIES({}", kind(g.kind, g.grouping), args.join(","));
            all.push((s.order, text));
        }
    }
    all.sort();
    let series: Vec<String> = (1..)
        .zip(&all)
        .map(|(n, (_, text))| format!("{text},{n})"))
        .collect();
    // The title Excel makes up itself.
    let pie = spec.groups.iter().any(|g| g.kind == Kind::Pie);
    let mut ordered: Vec<_> = spec.series().collect();
    ordered.sort_by_key(|s| s.order);
    let automatic = match &ordered[..] {
        [first, rest @ ..] if (pie || rest.is_empty()) && first.name != Source::None => {
            format!("(name) {}", argument(&first.name, chart))
        }
        _ => "Chart Title".to_owned(),
    };
    let title = spec
        .title
        .as_ref()
        .map_or("-".to_owned(), |t| title_text(t, chart, &automatic));
    let axis = |n: usize| {
        let id = spec.groups.first().and_then(|g| g.axes.get(n));
        let axis = spec.axes.iter().find(|a| Some(&a.id) == id && !a.deleted);
        let title = axis.and_then(|a| a.title.as_ref());
        title.map_or("-".to_owned(), |t| title_text(t, chart, "Axis Title"))
    };
    let legend = match spec.legend.as_ref().map(|l| l.side) {
        None => "-",
        Some(Side::Left) => "left",
        Some(Side::Top) => "top",
        Some(Side::Right) => "right",
        Some(Side::Bottom) => "bottom",
        Some(Side::TopRight) => "corner",
    };
    [
        title,
        axis(0),
        axis(1),
        legend.to_owned(),
        series.join(" | "),
    ]
    .join("\t")
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let path = args
        .next()
        .ok_or("usage: charts <file.xlsx> [<copy.xlsx>]")?;
    let opened = sg_io::open(&path, &mut |_| {})?;
    let engine = &opened.engine;
    let sheets = engine.sheet_names().len();
    for sheet in 0..u32::try_from(sheets).unwrap_or(0) {
        let Some(drawn) = engine.drawings(sheet) else {
            continue;
        };
        let sizes = engine.sizes(sheet).map_err(|e| e.to_string())?;
        for d in drawn.iter() {
            let Some(chart) = &d.chart else { continue };
            let f = d.frame(&sizes);
            let pt = |n: i64| n as f64 / EMU_PER_PT as f64;
            let placement = match d.anchor.placement() {
                Placement::MoveAndSize => 1,
                Placement::Move => 2,
                Placement::Free => 3,
            };
            println!(
                "{}\t{}\t{placement}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{}",
                sheet + 1,
                d.name,
                pt(f.x),
                pt(f.y),
                pt(f.w),
                pt(f.h),
                describe(chart)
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
