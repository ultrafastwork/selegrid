//! Charts (M10): opened, edited, copied, inserted and deleted, then saved,
//! saved again and undone after saving. Set `SG_CHARTS_OUT` to a folder to
//! keep the saved files (for `scripts/excel-check.ps1`).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rust_xlsxwriter::{Chart as WrittenChart, ChartType, Workbook};
use sg_calc::chart::{Chart, ChartTheme, Kind, Side, Source};
use sg_calc::drawing::free_name;
use sg_calc::{Anchor, Axis, Drawn, Engine, Frame, LineShift, Placement};
use sg_io::chart::{Edit, Named, NewChart, NewSeries, edit, new_chart};
use sg_io::{FileFormat, Opened};

const PX: i64 = sg_calc::drawing::EMU_PER_PX;

fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
    r.unwrap_or_else(|e| panic!("{e}"))
}

fn out_dir() -> PathBuf {
    let dir = match std::env::var_os("SG_CHARTS_OUT") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir().join(format!("sg-io-charts-{}", std::process::id())),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Data on the first sheet with a column chart beside it; a pie and a radar
/// chart of the same data on the second; nothing on the third.
fn workbook(path: &Path) {
    let mut wb = Workbook::new();
    let ws = ok(wb.add_worksheet().set_name("Data"));
    ok(ws.write_row(0, 0, ["Month", "North", "South"]));
    for (row, month) in (1..).zip(["Jan", "Feb", "Mar", "Apr"]) {
        ok(ws.write(row, 0, month));
        ok(ws.write(row, 1, f64::from(row) * 1.5));
        ok(ws.write(row, 2, f64::from(row) * 10.0));
    }
    let chart = |kind: ChartType, columns: &[&str]| {
        let mut chart = WrittenChart::new(kind);
        for c in columns {
            chart
                .add_series()
                .set_name(format!("=Data!${c}$1").as_str())
                .set_categories("=Data!$A$2:$A$5")
                .set_values(format!("=Data!${c}$2:${c}$5").as_str());
        }
        chart
    };
    ok(ws.insert_chart(1, 4, &chart(ChartType::Column, &["B", "C"])));
    let ws = ok(wb.add_worksheet().set_name("Charts"));
    ok(ws.insert_chart(0, 0, &chart(ChartType::Pie, &["B"])));
    ok(ws.insert_chart(20, 0, &chart(ChartType::Radar, &["C"])));
    ok(wb.add_worksheet().set_name("Empty"));
    ok(wb.save(path));
}

fn open(path: &Path) -> Opened {
    ok(sg_io::open(path, &mut |_| {}))
}

fn save(opened: &Opened, path: &Path) {
    let exported = ok((sg_io::exporter(FileFormat::Xlsx, 0))(&opened.engine));
    ok(sg_io::write_file(
        path,
        FileFormat::Xlsx,
        exported,
        Some(&opened.kept),
        opened.source.as_ref(),
    ));
}

fn drawn(o: &Opened, sheet: u32) -> Vec<Drawn> {
    o.engine
        .drawings(sheet)
        .map(|d| (*d).clone())
        .unwrap_or_default()
}

fn set(o: &mut Opened, sheet: u32, drawn: Vec<Drawn>) {
    ok(o.engine.set_drawings(sheet, Some(Arc::new(drawn))));
}

/// Every part of the file, but those the engine writes anew.
fn parts(path: &Path) -> BTreeMap<String, String> {
    let mut zip = ok(zip::ZipArchive::new(Cursor::new(ok(std::fs::read(path)))));
    let mut parts = BTreeMap::new();
    for i in 0..zip.len() {
        let mut part = ok(zip.by_index(i));
        let name = ok(part.name().map(|n| n.into_owned()));
        if name.contains("charts/") || name.contains("drawings/") {
            let mut text = String::new();
            ok(part.read_to_string(&mut text));
            parts.insert(name, text);
        }
    }
    // Every relationship leads to a part.
    for (name, text) in parts.iter().filter(|(n, _)| n.ends_with(".rels")) {
        for target in text.split("Target=\"").skip(1) {
            let target = target.split('"').next().unwrap_or_default();
            let path = match target.contains('/') {
                true => target
                    .trim_start_matches("../")
                    .trim_start_matches("/xl/")
                    .to_owned(),
                false => format!("charts/{target}"),
            };
            let there = parts.contains_key(&format!("xl/{path}")) || path.contains("media");
            assert!(there, "{name} leads to {target}");
        }
    }
    parts
}

fn chart_parts(path: &Path) -> Vec<String> {
    let of = parts(path).into_iter();
    of.filter(|(n, _)| n.starts_with("xl/charts/chart"))
        .map(|(_, text)| text)
        .collect()
}

/// Each chart's object name, kind or why it isn't drawn, box and the
/// references of its series.
type Seen = Vec<(String, String, Frame, Vec<String>)>;

fn seen(o: &Opened, sheet: u32) -> Seen {
    let sizes = ok(o.engine.sizes(sheet));
    drawn(o, sheet)
        .iter()
        .filter_map(|d| {
            let chart = d.chart.as_ref()?;
            let kind = match chart.spec.unknown {
                Some(what) => what.to_owned(),
                None => format!("{:?}", chart.spec.groups[0].kind),
            };
            Some((
                d.name.to_string(),
                kind,
                d.anchor.frame(&sizes),
                chart.links.iter().map(|l| l.formula.to_string()).collect(),
            ))
        })
        .collect()
}

fn all_seen(o: &Opened) -> Vec<Seen> {
    let count = u32::try_from(o.engine.sheet_names().len()).unwrap_or(0);
    (0..count).map(|s| seen(o, s)).collect()
}

fn type_in(o: &mut Opened, sheet: u32, row: u32, col: u32, text: &str) {
    ok(o.engine.set_input(sheet, row, col, text));
    o.engine.evaluate();
}

fn changed(d: &Drawn, chart: Chart) -> Drawn {
    Drawn {
        chart: Some(Arc::new(chart)),
        ..d.clone()
    }
}

fn chart_of(d: &Drawn) -> Arc<Chart> {
    d.chart.clone().unwrap_or_else(|| panic!("no chart"))
}

#[test]
fn charts_are_read_with_their_places_and_ranges() {
    let path = out_dir().join("read.xlsx");
    workbook(&path);
    let o = open(&path);
    let first = &seen(&o, 0)[0];
    assert_eq!((first.0.as_str(), first.1.as_str()), ("Chart 1", "Column"));
    assert_eq!((first.2.x, first.2.y), (4 * 64 * PX, 20 * PX));
    assert_eq!((first.2.w, first.2.h), (480 * PX, 288 * PX));
    assert_eq!(
        first.3[..3],
        ["Data!$B$1", "Data!$A$2:$A$5", "Data!$B$2:$B$5"]
    );
    let kinds: Vec<String> = seen(&o, 1).into_iter().map(|s| s.1).collect();
    assert_eq!(kinds, ["Pie", "Radar chart"]);
    assert!(drawn(&o, 1).iter().all(|d| d.copies && d.is_shown()));
    assert!(o.kept.lost.is_empty());
}

#[test]
fn charts_nobody_touched_stay_as_they_were_written() {
    let dir = out_dir();
    let path = dir.join("same-original.xlsx");
    workbook(&path);
    // Saved once by us: their values are the cells'.
    let first = dir.join("same-1.xlsx");
    save(&open(&path), &first);
    let mut o = open(&first);
    let second = dir.join("same-2.xlsx");
    save(&o, &second);
    assert_eq!(parts(&first), parts(&second));
    assert!(chart_parts(&second)[0].contains("<c:pt idx=\"0\"><c:v>1.5</c:v></c:pt>"));
    // A cell typed over: only the charts of it say something else.
    type_in(&mut o, 0, 2, 2, "99");
    let third = dir.join("same-3.xlsx");
    save(&o, &third);
    let (was, now) = (parts(&second), parts(&third));
    let differ: Vec<&String> = was
        .iter()
        .filter(|(n, text)| now.get(*n) != Some(text))
        .map(|(n, _)| n)
        .collect();
    assert_eq!(differ, ["xl/charts/chart1.xml", "xl/charts/chart2.xml"]);
    assert!(chart_parts(&third)[0].contains("<c:pt idx=\"0\"><c:v>99</c:v></c:pt>"));
}

#[test]
fn every_edit_survives_saving_twice_and_undo_after_it() {
    let dir = out_dir();
    let path = dir.join("edits.xlsx");
    workbook(&path);
    let mut o = open(&path);
    save(&o, &path);
    let (as_opened, parts_then) = (all_seen(&o), parts(&path));
    let before = [drawn(&o, 0), drawn(&o, 1)];
    let sizes = ok(o.engine.sizes(0));

    // Renamed, its legend moved; copied here and to the empty sheet; a new
    // one; the radar chart gone.
    let theme = ChartTheme::of(o.engine.styles());
    let one = &before[0][0];
    let titled = ok(edit(
        &chart_of(one),
        &Edit::Title(Some(Named::Text("Sales".into()))),
    ));
    let titled = ok(edit(&titled, &Edit::Legend(Some(Side::Top))));
    let one = changed(one, titled);
    let mut copy = one.copy_at(one.anchor.moved_by(3, 3));
    copy.name = "Chart 2".into();
    let new = ok(new_chart(
        &NewChart {
            kind: Kind::Line,
            series: vec![NewSeries {
                name: Some("Data!$C$1".into()),
                cats: Some("Data!$A$2:$A$5".into()),
                vals: "Data!$C$2:$C$5".into(),
            }],
            slices: 0,
            dates: false,
            title: true,
            legend: false,
        },
        &theme,
    ));
    let frame = Frame {
        x: 10 * PX,
        y: 300 * PX,
        w: 480 * PX,
        h: 288 * PX,
    };
    let list = vec![one.clone(), copy];
    let anchor = Anchor::new(Placement::MoveAndSize, frame, &sizes);
    let inserted = Drawn::chart(&free_name(&list, "Chart"), anchor, Arc::new(new));
    assert_eq!(&*inserted.name, "Chart 3");
    let there = vec![one.copy_at(one.anchor), inserted.copy_at(inserted.anchor)];
    set(&mut o, 0, [list, vec![inserted]].concat());
    set(&mut o, 1, vec![before[1][0].clone()]);
    set(&mut o, 2, there);

    let want = all_seen(&o);
    let mut first = None;
    for n in 1..4 {
        save(&o, &path);
        let back = open(&path);
        assert_eq!(all_seen(&back), want, "save {n}");
        assert!(back.kept.lost.is_empty());
        let title = chart_of(&drawn(&back, 2)[0]).spec.title.clone();
        assert_eq!(title.map(|t| t.text), Some(Source::Text("Sales".into())));
        let now = parts(&path);
        let first = first.get_or_insert_with(|| now.clone());
        assert_eq!(*first, now, "no part more each time");
        // Four column and line charts and the pie.
        assert_eq!(chart_parts(&path).len(), 6);
        assert_eq!(now.keys().filter(|n| n.contains("drawing")).count(), 6);
    }

    // All of it undone after those saves.
    let [a, b] = before;
    set(&mut o, 0, a);
    set(&mut o, 1, b);
    set(&mut o, 2, Vec::new());
    assert_eq!(all_seen(&o), as_opened);
    save(&o, &path);
    assert_eq!(parts(&path), parts_then);
}

#[test]
fn charts_follow_the_cells_into_the_file() {
    let dir = out_dir();
    let path = dir.join("follow-original.xlsx");
    workbook(&path);
    let mut o = open(&path);
    let before = all_seen(&o);
    let undo = ok(o.engine.shift_lines(0, LineShift::insert(Axis::Rows, 3, 2)));
    ok(o.engine.rename_sheet(0, "My data"));
    let saved = dir.join("follow.xlsx");
    save(&o, &saved);
    let back = open(&saved);
    assert_eq!(all_seen(&back), all_seen(&o));
    let refs = &seen(&back, 1);
    assert_eq!(refs[0].3[2], "'My data'!$B$2:$B$7", "a pie, once");
    assert_eq!(refs[1].3[2], "'My data'!$C$2:$C$7", "and a radar chart");
    // Two rows of blanks in the middle.
    assert!(chart_parts(&saved)[0].contains("<c:ptCount val=\"6\"/>"));

    ok(o.engine.rename_sheet(0, "Data"));
    ok(o.engine.unshift_lines(undo));
    save(&o, &saved);
    assert_eq!(all_seen(&open(&saved)), before);

    // The data's sheet deleted: the other sheet's charts lose their cells.
    let gone = ok(o.engine.remove_sheet(0));
    save(&o, &saved);
    let back = open(&saved);
    assert_eq!(seen(&back, 0)[0].3, ["#REF!", "#REF!", "#REF!"]);
    assert_eq!(chart_parts(&saved).len(), 2);
    ok(o.engine.restore_sheet(gone));
    save(&o, &saved);
    assert_eq!(all_seen(&open(&saved)), before);
}

/// Files of Excel's own, outside the repository: what nobody touched is
/// written as it was. `SG_CHART_FILES`: them, `;` between.
#[test]
fn excels_files_come_back_the_same() {
    let Ok(files) = std::env::var("SG_CHART_FILES") else {
        return;
    };
    for file in files.split(';') {
        let file = Path::new(file);
        let mut o = open(file);
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        let saved = out_dir().join(format!("{name}.saved.xlsx"));
        save(&o, &saved);
        let (was, now) = (parts(file), parts(&saved));
        let names = |p: &BTreeMap<String, String>| p.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&was), names(&now));
        let differ: Vec<&String> = was
            .iter()
            .filter(|(n, text)| now.get(*n) != Some(text))
            .map(|(n, _)| n)
            .collect();
        println!("{name}: {} parts, written anew: {differ:?}", was.len());
        if let Some(n) = differ.first() {
            let (a, b) = (&was[*n], &now[*n]);
            let at = a.bytes().zip(b.bytes()).position(|(a, b)| a != b);
            let at = at.unwrap_or(0).saturating_sub(120);
            println!("was {:.300}\nnow {:.300}", &a[at..], &b[at..]);
        }
        // Every chart changed: written by us, read back the same.
        for sheet in 0..u32::try_from(o.engine.sheet_names().len()).unwrap_or(0) {
            let list = drawn(&o, sheet);
            let new = list.iter().map(|d| match &d.chart {
                Some(c) if c.part.is_some() => {
                    let named = Edit::Title(Some(Named::Text(format!("New {}", d.name))));
                    changed(d, ok(edit(c, &named)))
                }
                _ => d.clone(),
            });
            let new: Vec<Drawn> = new.collect();
            set(&mut o, sheet, new);
        }
        let edited = out_dir().join(format!("{name}.edited.xlsx"));
        save(&o, &edited);
        assert_eq!(all_seen(&open(&edited)), all_seen(&o));
    }
}
