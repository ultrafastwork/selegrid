//! Rows, columns and sheets inserted, deleted and renamed (M6): what the
//! file keeps outside the engine (pictures, charts, notes, data
//! validation, AutoFilter, tables, tab colors) follows when it is saved.
//! Set `SG_STRUCTURE_OUT` to a folder to keep the saved files (to open
//! them in Excel with `scripts/excel-check.ps1`).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Chart, ChartType, Color, DataValidation, Image, Note, Table, Workbook};
use sg_calc::{Axis, CellArea, Engine, LineShift, SheetColor, SortKey, SortOn};
use sg_io::{FileFormat, Opened};

/// A 1 × 1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
    r.unwrap_or_else(|e| panic!("{e}"))
}

fn out_dir() -> PathBuf {
    let dir = match std::env::var_os("SG_STRUCTURE_OUT") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir().join(format!("sg-io-structure-{}", std::process::id())),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn workbook() -> Vec<u8> {
    let mut wb = Workbook::new();
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Data"));
        ok(ws.write(0, 0, "Amount"));
        ok(ws.write(0, 1, "Item"));
        for row in 1..6u32 {
            ok(ws.write(row, 0, f64::from(row) * 10.0));
            ok(ws.write(row, 1, format!("item {row}")));
        }
        ok(ws.write_formula(6, 0, "=SUM(A2:A6)"));
        ok(ws.insert_image(1, 4, &ok(Image::new_from_buffer(PNG))));
        let mut chart = Chart::new(ChartType::Column);
        chart.add_series().set_values("Data!$A$2:$A$6");
        ok(ws.insert_chart(8, 4, &chart));
        ok(ws.insert_note(2, 1, &Note::new("A note on B3")));
        let list = DataValidation::new().allow_list_strings(&["yes", "no"]);
        ok(ws.add_data_validation(1, 2, 5, 2, &ok(list)));
        ok(ws.autofilter(0, 0, 5, 1));
        ws.set_tab_color(Color::Red);
    }
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Table"));
        ok(ws.write(0, 0, "Name"));
        ok(ws.write(0, 1, "Qty"));
        ok(ws.write(0, 2, "Price"));
        ok(ws.write(1, 0, "Tea"));
        ok(ws.write(1, 1, 3));
        ok(ws.write(1, 2, 2.5));
        ok(ws.add_table(0, 0, 1, 2, &Table::new()));
        ok(ws.write_formula(4, 0, "=SUM(Data!A2:A6)"));
    }
    ok(wb.save_to_buffer())
}

fn open(path: &Path) -> Opened {
    ok(sg_io::open(path, &mut |_| {}))
}

fn save(opened: &mut Opened, path: &Path) {
    opened.engine.evaluate();
    let exported = ok((sg_io::exporter(FileFormat::Xlsx, 0))(&opened.engine));
    ok(sg_io::write_file(
        path,
        FileFormat::Xlsx,
        exported,
        Some(&opened.kept),
        opened.source.as_ref(),
    ));
}

struct Package(zip::ZipArchive<Cursor<Vec<u8>>>);

impl Package {
    fn read(path: &Path) -> Package {
        Package(ok(zip::ZipArchive::new(Cursor::new(ok(std::fs::read(
            path,
        ))))))
    }

    fn has(&self, name: &str) -> bool {
        self.0.index_for_name(name).is_some()
    }

    fn text(&mut self, name: &str) -> String {
        let mut file = ok(self.0.by_name(name));
        let mut text = String::new();
        ok(file.read_to_string(&mut text));
        text
    }

    /// Every relationship points at a part that is there.
    fn check_links(&mut self) {
        let names: Vec<String> = self
            .0
            .file_names()
            .filter_map(Result::ok)
            .map(|n| n.into_owned())
            .collect::<Vec<_>>();
        for rels in names.iter().filter(|n| n.ends_with(".rels")) {
            let text = self.text(rels);
            let dir = rels
                .rsplit_once("_rels/")
                .map_or("", |(d, _)| d.trim_end_matches('/'))
                .to_owned();
            for target in values(&text, "Target") {
                if text.contains(&format!("Target=\"{target}\" TargetMode=\"External\"")) {
                    continue;
                }
                let path = resolve(&dir, &target);
                assert!(names.contains(&path), "{rels} points at missing {path}");
            }
        }
    }
}

fn values(text: &str, name: &str) -> Vec<String> {
    let key = format!(" {name}=\"");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&key) {
        rest = &rest[i + key.len()..];
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].to_owned());
        }
    }
    out
}

fn resolve(dir: &str, target: &str) -> String {
    let full = match target.strip_prefix('/') {
        Some(abs) => abs.to_owned(),
        None if dir.is_empty() => target.to_owned(),
        None => format!("{dir}/{target}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for p in full.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

#[test]
fn inserted_rows_move_what_the_file_keeps() {
    let dir = out_dir();
    let original = dir.join("m6-original.xlsx");
    ok(std::fs::write(&original, workbook()));
    let mut opened = open(&original);
    // Two rows above everything on Data; Table renamed, colored.
    ok(opened
        .engine
        .shift_lines(0, LineShift::insert(Axis::Rows, 1, 2)));
    ok(opened.engine.rename_sheet(1, "Stock"));
    ok(opened
        .engine
        .set_sheet_color(1, Some(SheetColor::Rgb("#0070C0".to_owned()))));
    let saved = dir.join("m6-rows-inserted.xlsx");
    save(&mut opened, &saved);

    let mut p = Package::read(&saved);
    p.check_links();
    let data = p.text("xl/worksheets/sheet1.xml");
    assert!(data.contains(r#"sqref="C4:C8""#), "{data}");
    assert!(data.contains(r#"<autoFilter ref="A3:B8""#), "{data}");
    assert_eq!(data.matches("<tabColor").count(), 1, "{data}");
    assert!(data.contains("FFFF0000"), "{data}");
    let notes = p.text("xl/comments1.xml");
    assert!(notes.contains(r#"ref="B5""#), "{notes}");
    let vml = p.text("xl/drawings/vmlDrawing1.vml");
    assert!(vml.contains("<x:Row>4</x:Row>"), "{vml}");
    let drawing = p.text("xl/drawings/drawing1.xml");
    assert!(drawing.contains("<xdr:row>3</xdr:row>"), "{drawing}");
    let chart = p.text("xl/charts/chart1.xml");
    assert!(chart.contains("<c:f>Data!$A$4:$A$8</c:f>"), "{chart}");
    let stock = p.text("xl/worksheets/sheet2.xml");
    assert!(stock.contains("<f>SUM(Data!A4:A8)</f>"), "{stock}");
    assert!(stock.contains(r#"<tabColor rgb="FF0070C0"/>"#), "{stock}");
    let book = p.text("xl/workbook.xml");
    assert!(book.contains(r#"name="Stock""#), "{book}");

    // It opens again as it was left.
    let mut again = open(&saved);
    again.engine.evaluate();
    assert_eq!(again.engine.display_value(1, 5, 1), Ok("150".to_owned()));
    assert_eq!(
        again.engine.sheet_color(1),
        Some(SheetColor::Rgb("#0070C0".to_owned()))
    );
}

#[test]
fn sorted_rows_take_their_notes() {
    let dir = out_dir();
    let original = dir.join("m8-sort-original.xlsx");
    ok(std::fs::write(&original, workbook()));
    let mut opened = open(&original);
    let area = CellArea {
        top: 2,
        left: 1,
        bottom: 6,
        right: 2,
    };
    let key = SortKey {
        col: 1,
        descending: true,
        on: SortOn::Values,
    };
    let order = ok(opened.engine.sort_order(0, area, &[key], false));
    ok(opened.engine.reorder_rows(0, area, &order));
    let saved = dir.join("m8-sorted.xlsx");
    save(&mut opened, &saved);

    // "item 2" and its note went from row 3 to row 5; the rest stayed.
    let mut p = Package::read(&saved);
    p.check_links();
    let notes = p.text("xl/comments1.xml");
    assert!(notes.contains(r#"ref="B5""#), "{notes}");
    let vml = p.text("xl/drawings/vmlDrawing1.vml");
    assert!(vml.contains("<x:Row>4</x:Row>"), "{vml}");
    let data = p.text("xl/worksheets/sheet1.xml");
    assert!(data.contains(r#"sqref="C2:C6""#), "{data}");
    let mut again = open(&saved);
    again.engine.evaluate();
    let shown = |row, col| again.engine.display_value(0, row, col);
    assert_eq!(shown(5, 2), Ok("item 2".to_owned()));
    assert_eq!(shown(7, 1), Ok("150".to_owned()));
}

#[test]
fn sorted_rows_take_their_pictures() {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    for row in 0..5u32 {
        ok(ws.write(row, 0, f64::from(row)));
        ok(ws.set_row_height(row, 40));
    }
    let image = ok(Image::new_from_buffer(PNG))
        .set_scale_width(10.0)
        .set_scale_height(10.0);
    for row in [0, 3] {
        ok(ws.insert_image_with_offset(row, 1, &image, 3, 3));
    }
    let dir = out_dir();
    let original = dir.join("m8-pictures-original.xlsx");
    ok(wb.save(&original));
    let mut opened = open(&original);
    let area = CellArea {
        top: 1,
        left: 1,
        bottom: 5,
        right: 2,
    };
    let key = SortKey {
        col: 1,
        descending: true,
        on: SortOn::Values,
    };
    let rows_in = |path: &Path| {
        let drawing = Package::read(path).text("xl/drawings/drawing1.xml");
        let row = |s: &str| s.split('<').next().map(str::to_owned);
        let rows = drawing.split("<xdr:row>").skip(1).filter_map(row);
        rows.collect::<Vec<_>>()
    };
    let order = ok(opened.engine.sort_order(0, area, &[key], false));
    let undo = ok(opened.engine.reorder_rows(0, area, &order));
    let saved = dir.join("m8-pictures-sorted.xlsx");
    save(&mut opened, &saved);
    // From rows 1 and 4 to rows 5 and 2 (0-based, from and to).
    assert_eq!(rows_in(&saved), ["4", "4", "1", "1"]);
    ok(opened.engine.unsort(undo));
    save(&mut opened, &saved);
    assert_eq!(rows_in(&saved), ["0", "0", "3", "3"]);
}

/// The second save reads the parts from the file the first one wrote, where
/// they have moved already.
#[test]
fn saving_again_moves_nothing_twice() {
    let dir = out_dir();
    let original = dir.join("again-original.xlsx");
    ok(std::fs::write(&original, workbook()));
    let mut opened = open(&original);
    let before = dir.join("again-0.xlsx");
    save(&mut opened, &before);
    let undo = ok(opened
        .engine
        .shift_lines(0, LineShift::insert(Axis::Rows, 1, 3)));
    let parts = |path: &Path| {
        let mut package = Package::read(path);
        [
            "xl/drawings/drawing1.xml",
            "xl/drawings/vmlDrawing1.vml",
            "xl/comments1.xml",
            "xl/charts/chart1.xml",
            "xl/tables/table1.xml",
            "xl/worksheets/sheet1.xml",
        ]
        .map(|name| package.text(name))
    };
    let before = parts(&before);
    let first = dir.join("again-1.xlsx");
    save(&mut opened, &first);
    let once = parts(&first);
    for n in 2..4 {
        let next = dir.join(format!("again-{n}.xlsx"));
        save(&mut opened, &next);
        assert_eq!(parts(&next), once, "save {n}");
    }
    assert_ne!(once, before);
    ok(opened.engine.unshift_lines(undo));
    save(&mut opened, &first);
    assert_eq!(parts(&first), before, "undone");
    // A sheet deleted, saved without it, and brought back.
    let undo = ok(opened.engine.remove_sheet(0));
    save(&mut opened, &first);
    assert!(!Package::read(&first).has("xl/drawings/drawing1.xml"));
    ok(opened.engine.restore_sheet(undo));
    save(&mut opened, &first);
    assert_eq!(parts(&first), before, "the sheet is back");
    Package::read(&first).check_links();
}

#[test]
fn deleted_lines_take_what_was_on_them() {
    let dir = out_dir();
    let original = dir.join("m6-original-2.xlsx");
    ok(std::fs::write(&original, workbook()));
    let mut opened = open(&original);
    // Row 3 (the note's) on Data; column B (Qty) of the table.
    ok(opened
        .engine
        .shift_lines(0, LineShift::delete(Axis::Rows, 3, 1)));
    ok(opened
        .engine
        .shift_lines(1, LineShift::delete(Axis::Cols, 2, 1)));
    // A column inserted inside the table.
    ok(opened
        .engine
        .shift_lines(1, LineShift::insert(Axis::Cols, 2, 1)));
    let saved = dir.join("m6-lines-deleted.xlsx");
    save(&mut opened, &saved);

    let mut p = Package::read(&saved);
    p.check_links();
    let data = p.text("xl/worksheets/sheet1.xml");
    assert!(data.contains(r#"sqref="C2:C5""#), "{data}");
    assert!(data.contains("<f>SUM(A2:A5)</f>"), "{data}");
    let notes = p.text("xl/comments1.xml");
    assert!(!notes.contains("<comment "), "{notes}");
    let chart = p.text("xl/charts/chart1.xml");
    assert!(chart.contains("<c:f>Data!$A$2:$A$5</c:f>"), "{chart}");
    let table = p.text("xl/tables/table1.xml");
    assert!(table.contains(r#"ref="A1:C2""#), "{table}");
    assert!(table.contains(r#"<tableColumns count="3">"#), "{table}");
    assert!(table.contains(r#"name="Column1""#), "{table}");
    assert!(!table.contains(r#"name="Qty""#), "{table}");
    let again = open(&saved);
    assert_eq!(again.engine.content(1, 1, 2), Ok("Column1".to_owned()));
    assert_eq!(again.engine.content(1, 1, 3), Ok("Price".to_owned()));
}

#[test]
fn a_deleted_sheet_takes_its_parts() {
    let dir = out_dir();
    let original = dir.join("m6-original-3.xlsx");
    ok(std::fs::write(&original, workbook()));
    let mut opened = open(&original);
    ok(opened.engine.remove_sheet(0));
    let saved = dir.join("m6-sheet-deleted.xlsx");
    save(&mut opened, &saved);

    let mut p = Package::read(&saved);
    p.check_links();
    for gone in [
        "xl/drawings/drawing1.xml",
        "xl/charts/chart1.xml",
        "xl/comments1.xml",
    ] {
        assert!(!p.has(gone), "{gone} stayed");
    }
    assert!(p.has("xl/tables/table1.xml"));
    let types = p.text("[Content_Types].xml");
    assert!(!types.contains("chart1"), "{types}");
    let table_sheet = p.text("xl/worksheets/sheet1.xml");
    assert!(table_sheet.contains("<f>SUM(#REF!)</f>"), "{table_sheet}");
    assert!(table_sheet.contains("<tableParts"), "{table_sheet}");
}

/// Formulas moved by an insertion keep the text the file gave them (Excel's
/// parentheses), on their own sheet and on others pointing at it, as Excel
/// writes them.
#[test]
fn tables_are_known_by_their_cells() {
    let path = out_dir().join("tables.xlsx");
    ok(std::fs::write(&path, workbook()));
    let opened = open(&path);
    let tables: usize = (0..2).map(|s| opened.engine.table_areas(s).len()).sum();
    assert_eq!(tables, 1);
}

/// Filters survive opening and saving, work on, and can be changed; what
/// can't be applied here (an icon filter) stays as it was.
#[test]
fn filters_round_trip() {
    use sg_calc::Criteria;
    use sg_calc::filter::{Compare, Test};
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    for (row, (name, qty)) in [("a", 1.0), ("b", 2.0), ("a", 3.0), ("c", 4.0)]
        .into_iter()
        .enumerate()
    {
        let row = row as u32 + 1;
        ok(sheet.write_string(row, 0, name));
        ok(sheet.write_number(row, 1, qty));
    }
    ok(sheet.write_string(0, 0, "Name"));
    ok(sheet.write_string(0, 1, "Qty"));
    ok(sheet.autofilter(0, 0, 4, 1));
    let condition = rust_xlsxwriter::FilterCondition::new().add_list_filter("a");
    ok(sheet.filter_column(0, &condition));
    let path = out_dir().join("filter.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));

    let mut opened = open(&path);
    assert!(opened.notes.is_empty(), "{:?}", opened.notes);
    assert_eq!(opened.engine.filtered_rows(0), [(3, 3), (5, 5)]);
    let Some(filter) = opened.engine.filter(0) else {
        panic!("the filter is gone");
    };
    let dxf = opened.engine.color_dxf(Some(0xFFFF00), false);
    let greater = Criteria::Custom {
        and: false,
        tests: vec![Test {
            compare: Compare::Greater,
            value: "1".to_owned(),
        }],
    };
    let changed = (*filter).clone().with_criteria(2, Some(greater.clone()));
    ok(opened.engine.set_filter(0, Some(changed)));
    let saved = out_dir().join("filter.saved.xlsx");
    save(&mut opened, &saved);

    let mut again = open(&saved);
    assert_eq!(again.engine.filtered_rows(0), [(2, 3), (5, 5)]);
    let Some(filter) = again.engine.filter(0) else {
        panic!("the filter is gone");
    };
    assert_eq!(filter.criteria(2), Some(&greater));
    assert_eq!(again.engine.color_dxf(Some(0xFFFF00), false), dxf);
    let names = again.engine.defined_names();
    assert!(
        !names.iter().any(|n| n.0.contains("FilterDatabase")),
        "{names:?}"
    );
    // Taken off: every row shows, and the file says nothing of it.
    ok(again.engine.set_filter(0, None));
    save(&mut again, &saved);
    let last = open(&saved);
    assert!(last.engine.filter(0).is_none());
    assert!(last.engine.hidden_lines(0, Axis::Rows).is_empty());
}

/// Conditional formats survive opening and saving, follow inserted rows,
/// and leave what they don't know (icon sets) as it was.
#[test]
fn conditional_formats_round_trip() {
    use rust_xlsxwriter::{
        ConditionalFormat2ColorScale, ConditionalFormatDataBar, ConditionalFormatIconSet,
        ConditionalFormatIconType,
    };
    use sg_calc::cond::{BarStyle, CellOp};
    use sg_calc::style::Dxf;
    use sg_calc::{CellArea, CondFormats, CondKind, CondRule};
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    for row in 0..9u32 {
        for col in 0..3u16 {
            ok(sheet.write_number(row, col, f64::from(row)));
        }
    }
    let scale = ConditionalFormat2ColorScale::new();
    ok(sheet.add_conditional_format(0, 0, 8, 0, &scale));
    let bar = ConditionalFormatDataBar::new().set_negative_border_color("FF00FF");
    ok(sheet.add_conditional_format(0, 1, 8, 1, &bar));
    let icons =
        ConditionalFormatIconSet::new().set_icon_type(ConditionalFormatIconType::ThreeStars);
    ok(sheet.add_conditional_format(0, 2, 8, 2, &icons));
    // Another entry of the same list, which the app only keeps.
    let list = ok(DataValidation::new().allow_list_strings(&["a", "b"]));
    ok(sheet.add_data_validation(0, 4, 8, 4, &list));
    let path = out_dir().join("cond.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));

    let mut opened = open(&path);
    assert!(opened.notes.is_empty(), "{:?}", opened.notes);
    let titles = |opened: &Opened| -> Vec<String> {
        let conds = opened.engine.cond_formats(0);
        let rules = conds.iter().flat_map(|c| &c.rules);
        rules
            .map(|r| {
                let rows = r.areas().iter().map(|a| (a.top, a.bottom));
                format!("{} {:?}", r.kind().title(), rows.collect::<Vec<_>>())
            })
            .collect()
    };
    let before = titles(&opened);
    assert_eq!(before.len(), 3, "{before:?}");
    ok(opened
        .engine
        .shift_lines(0, LineShift::insert(Axis::Rows, 3, 2)));
    let dxf = opened.engine.add_dxf(Dxf {
        bold: Some(true),
        ..Dxf::default()
    });
    let area = CellArea {
        top: 1,
        left: 1,
        bottom: 11,
        right: 1,
    };
    let big = CondKind::Cell {
        op: CellOp::Greater,
        a: "5".to_owned(),
        b: None,
    };
    let mut rules = opened
        .engine
        .cond_formats(0)
        .map(|c| c.rules.clone())
        .unwrap_or_default();
    rules.insert(0, CondRule::new(vec![area], big, Some(dxf)));
    let bar = CondKind::Bar(BarStyle::preset(0x63_8EC6, true));
    rules.push(CondRule::new(vec![area], bar, None));
    ok(opened
        .engine
        .set_cond_formats(0, Some(std::sync::Arc::new(CondFormats { rules }))));
    let now = titles(&opened);
    assert!(now.iter().all(|t| t.ends_with("[(1, 11)]")), "{now:?}");
    let saved = out_dir().join("cond.saved.xlsx");
    save(&mut opened, &saved);

    let mut package = Package::read(&saved);
    let xml = package.text("xl/worksheets/sheet1.xml");
    // The sheet's own list, and one in each of the two bars' rules.
    assert_eq!(xml.matches("<extLst>").count(), 3, "{xml}");
    assert!(xml.ends_with("</extLst></worksheet>"), "{xml}");
    assert!(xml.contains("FFFF00FF"), "the bar's border: {xml}");
    assert!(xml.contains("3Stars"), "{xml}");
    assert!(xml.contains("<dataValidation "), "{xml}");
    let mut again = open(&saved);
    assert_eq!(titles(&again), now);
    again.engine.evaluate();
    again.engine.ready_conds(0);
    let bold = |row| again.engine.cond_look(0, row, 1).and_then(|l| l.bold);
    assert_eq!((bold(8), bold(9)), (None, Some(true)));
    // Cleared: the file says nothing of them, and keeps the rest.
    ok(again.engine.set_cond_formats(0, None));
    save(&mut again, &saved);
    let xml = Package::read(&saved).text("xl/worksheets/sheet1.xml");
    assert!(!xml.contains("onditionalFormatting"), "{xml}");
    assert!(xml.contains("<dataValidation "), "{xml}");
}

/// Validations of every kind, also those that read another sheet, follow
/// inserted rows, sheets renamed, copies and edits, and stay in the file.
#[test]
fn validations_round_trip() {
    use rust_xlsxwriter::{DataValidationErrorStyle, DataValidationRule, Formula};
    use sg_calc::{AlertStyle, CellArea, PasteOptions, ValidKind};
    let mut wb = Workbook::new();
    let sheet = wb.add_worksheet();
    ok(sheet.write(0, 5, "x"));
    let list = DataValidation::new().allow_list_strings(&["red", "green"]);
    let list = ok(ok(ok(list).set_input_title("Pick")).set_input_message("One of\nthese"));
    ok(sheet.add_data_validation(0, 0, 8, 0, &list));
    let other = DataValidation::new().allow_list_formula(Formula::new("=Lists!$A$1:$A$4"));
    ok(sheet.add_data_validation(0, 1, 8, 1, &other));
    let whole = DataValidation::new()
        .allow_whole_number(DataValidationRule::Between(1, 10))
        .set_error_style(DataValidationErrorStyle::Warning)
        .ignore_blank(false);
    let whole = ok(ok(whole.set_error_title("No")).set_error_message("1 to 10"));
    ok(sheet.add_data_validation(0, 2, 8, 2, &whole));
    let custom = DataValidation::new().allow_custom(Formula::new("=D1>C1"));
    ok(sheet.add_data_validation(0, 3, 8, 3, &custom));
    let lists = wb.add_worksheet();
    ok(lists.set_name("Lists"));
    for row in 0..4u32 {
        ok(lists.write(row, 0, format!("item{row}")));
    }
    let path = out_dir().join("valid.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));

    let mut opened = open(&path);
    assert!(opened.kept.lost.is_empty(), "{:?}", opened.kept.lost);
    let rules = |opened: &Opened| {
        opened
            .engine
            .validations(0)
            .map(|v| v.rules.clone())
            .unwrap_or_default()
    };
    let read = rules(&opened);
    assert_eq!(read.len(), 4);
    let by = |col: u32| {
        let rule = read.iter().find(|r| r.areas()[0].left == col);
        rule.cloned().unwrap_or_else(|| panic!("column {col}"))
    };
    assert_eq!(by(1).prompt, "One of\nthese");
    assert_eq!(
        (by(2).kind, by(2).a.as_str()),
        (ValidKind::List, "Lists!$A$1:$A$4")
    );
    assert_eq!(
        (by(3).alert, by(3).allow_blank),
        (AlertStyle::Warning, false)
    );
    // Saved as it was.
    let saved = out_dir().join("valid.saved.xlsx");
    save(&mut opened, &saved);
    let same = open(&saved);
    let sorted = |mut v: Vec<sg_calc::Validation>| {
        v.sort_by_key(|r| r.areas()[0].left);
        v.into_iter()
            .map(|r| format!("{r:?}").replace("newer: true", "newer: false"))
            .collect::<Vec<_>>()
    };
    assert_eq!(sorted(rules(&same)), sorted(read.clone()));

    // Rows inserted in both sheets, the list's sheet renamed, D1 copied.
    ok(opened
        .engine
        .shift_lines(0, LineShift::insert(Axis::Rows, 3, 2)));
    ok(opened
        .engine
        .shift_lines(1, LineShift::insert(Axis::Rows, 1, 1)));
    ok(opened.engine.rename_sheet(1, "My lists"));
    let cell = |row: u32, col: u32| CellArea {
        top: row,
        left: col,
        bottom: row,
        right: col,
    };
    let block = ok(opened.engine.copy_block(0, cell(1, 4), false));
    ok(opened
        .engine
        .paste_block(0, cell(20, 5), 20, 5, &block, PasteOptions::default()));
    let check = |opened: &mut Opened| {
        let now = opened.engine.validations(0).unwrap_or_default();
        let at = |row, col| {
            now.at(row, col)
                .cloned()
                .unwrap_or_else(|| panic!("R{row}C{col}"))
        };
        assert_eq!(at(11, 1).areas()[0].bottom, 11);
        assert_eq!(at(5, 2).a, "'My lists'!$A$2:$A$5");
        assert_eq!(at(20, 5).formulas_at((20, 5)).0, "E20>D20");
        let items = opened.engine.list_items(0, 5, 2);
        let shown: Vec<String> = items.into_iter().map(|i| i.shown).collect();
        assert_eq!(shown, ["item0", "item1", "item2", "item3"]);
        assert_eq!(opened.engine.accepts_input(0, 5, 1, "blue"), Ok(false));
        assert_eq!(opened.engine.accepts_input(0, 5, 2, "ITEM3"), Ok(true));
    };
    check(&mut opened);
    save(&mut opened, &saved);
    let mut package = Package::read(&saved);
    let xml = package.text("xl/worksheets/sheet1.xml");
    assert_eq!(xml.matches("<dataValidations").count(), 1, "{xml}");
    assert_eq!(xml.matches("<x14:dataValidations").count(), 1, "{xml}");
    assert!(xml.ends_with("</extLst></worksheet>"), "{xml}");
    check(&mut open(&saved));
    // All gone: the file says nothing of them.
    ok(opened.engine.set_validations(0, None));
    save(&mut opened, &saved);
    let xml = Package::read(&saved).text("xl/worksheets/sheet1.xml");
    assert!(!xml.contains("ataValidation"), "{xml}");
}

#[test]
fn moved_formulas_keep_their_text() {
    let mut wb = Workbook::new();
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Data"));
        for row in 1..5u32 {
            ok(ws.write(row, 1, f64::from(row)));
            ok(ws.write_formula(row, 5, format!("=(7*14)+B{}", row + 1).as_str()));
        }
    }
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Other"));
        ok(ws.write_formula(0, 0, "=(2*3)+Data!F3"));
    }
    let dir = out_dir();
    let path = dir.join("moved-formulas.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));
    let mut opened = open(&path);
    ok(opened
        .engine
        .shift_lines(0, LineShift::insert(Axis::Cols, 3, 2)));
    let saved = dir.join("moved-formulas.saved.xlsx");
    save(&mut opened, &saved);
    let mut package = Package::read(&saved);
    let data = package.text("xl/worksheets/sheet1.xml");
    assert!(data.contains("<f>(7*14)+B3</f>"), "{data}");
    let other = package.text("xl/worksheets/sheet2.xml");
    assert!(other.contains("<f>(2*3)+Data!H3</f>"), "{other}");
}
