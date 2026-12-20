//! Round trips through `fs_io::open` and `fs_io::write_file` on files
//! generated with rust_xlsxwriter: what IronCalc drops comes back, the
//! saved package is consistent, and edits survive.

use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use fs_calc::{Engine, Exported};
use fs_io::{FileFormat, Opened, Progress};
use rust_xlsxwriter::{
    Chart, ChartType, Color, DataValidation, Format, Image, Note, Table, Workbook,
};

/// A 1 × 1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fs-io-tests-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(name)
}

fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    }
}

/// A workbook with most of what IronCalc doesn't keep.
fn rich_workbook() -> Vec<u8> {
    let mut wb = Workbook::new();
    let bold = Format::new().set_bold();
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Data"));
        for row in 0..5u32 {
            ok(ws.write(row, 0, f64::from(row + 1) * 10.0));
            ok(ws.write(row, 1, format!("item {row}")));
        }
        ok(ws.write_formula(5, 0, "=SUM(A1:A5)"));
        ok(ws.insert_image(1, 4, &ok(Image::new_from_buffer(PNG))));
        let mut chart = Chart::new(ChartType::Column);
        chart.add_series().set_values("Data!$A$1:$A$5");
        ok(ws.insert_chart(8, 4, &chart));
        ok(ws.insert_note(0, 1, &Note::new("A comment")));
        let list = DataValidation::new().allow_list_strings(&["yes", "no"]);
        ok(ws.add_data_validation(0, 2, 4, 2, &ok(list)));
        ok(ws.autofilter(0, 0, 4, 1));
        ws.set_landscape();
        ws.set_header("&CQuarterly");
        ws.set_tab_color(Color::Red);
        ok(ws.group_rows(1, 2));
        ok(ws.write_rich_string(7, 0, &[(&bold, "bold "), (&Format::new(), "plain")]));
    }
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Table"));
        ok(ws.write(0, 0, "Name"));
        ok(ws.write(0, 1, "Qty"));
        ok(ws.write(1, 0, "Tea"));
        ok(ws.write(1, 1, 3));
        ok(ws.add_table(0, 0, 1, 1, &Table::new()));
    }
    ok(wb.save_to_buffer())
}

fn open(path: &Path) -> Opened {
    let mut stages = Vec::new();
    let opened = ok(fs_io::open(path, &mut |p| stages.push(p)));
    // A held .xlsx file is read as it loads; others are read first.
    assert!(
        stages
            .iter()
            .any(|p| matches!(p, Progress::Reading(_) | Progress::Loading(_)))
    );
    opened
}

/// Saves `opened` (after `evaluate`) to `path` the way the app does.
fn save(opened: &mut Opened, path: &Path, format: FileFormat) {
    opened.engine.evaluate();
    let exported = ok((fs_io::exporter(format, opened.active_sheet))(
        &opened.engine,
    ));
    ok(fs_io::write_file(
        path,
        format,
        exported,
        Some(&opened.kept),
        opened.source.as_ref(),
    ));
}

struct Package {
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
}

impl Package {
    fn read(path: &Path) -> Package {
        let bytes = ok(std::fs::read(path));
        Package {
            zip: ok(zip::ZipArchive::new(Cursor::new(bytes))),
        }
    }

    fn names(&self) -> BTreeSet<String> {
        self.zip
            .file_names()
            .filter_map(Result::ok)
            .map(|n| n.into_owned())
            .collect()
    }

    fn text(&mut self, name: &str) -> String {
        let mut file = ok(self.zip.by_name(name));
        let mut text = String::new();
        ok(file.read_to_string(&mut text));
        text
    }

    /// Every relationship points at a part that exists, every part has a
    /// content type, every `r:id` in a sheet has its relationship.
    fn check_consistent(&mut self) {
        let names = self.names();
        let types = self.text("[Content_Types].xml");
        for name in names.iter().filter(|n| !n.ends_with('/')) {
            let ext = name.rsplit('.').next().unwrap_or("");
            let typed = types.contains(&format!("PartName=\"/{name}\""))
                || types.contains(&format!("Extension=\"{ext}\""));
            assert!(typed, "{name} has no content type");
        }
        for rels_name in names.iter().filter(|n| n.ends_with(".rels")) {
            let rels = self.text(rels_name);
            let dir = rels_name
                .trim_end_matches(".rels")
                .rsplit_once("/_rels/")
                .map_or("", |(d, _)| d)
                .to_owned();
            let dir = if rels_name.starts_with("_rels/") {
                String::new()
            } else {
                dir
            };
            for target in attr_values(&rels, "Target") {
                if rels.contains(&format!("Target=\"{target}\" TargetMode=\"External\"")) {
                    continue;
                }
                let path = resolve(&dir, &target);
                assert!(
                    names.contains(&path),
                    "{rels_name} points at missing {path}"
                );
            }
            if let Some(sheet) = rels_name
                .strip_prefix("xl/worksheets/_rels/")
                .and_then(|s| s.strip_suffix(".rels"))
            {
                let sheet_xml = self.text(&format!("xl/worksheets/{sheet}"));
                let ids = attr_values(&rels, "Id");
                for id in attr_values(&sheet_xml, "r:id") {
                    assert!(
                        ids.contains(&id),
                        "{sheet} uses {id}, missing from its rels"
                    );
                }
            }
        }
    }
}

fn attr_values(text: &str, name: &str) -> Vec<String> {
    let key = format!(" {name}=\"");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&key) {
        rest = &rest[i + key.len()..];
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].replace("&amp;", "&"));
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
    parts.join("/").replace("%20", " ")
}

#[test]
fn keeps_what_ironcalc_drops_and_warns_about_the_rest() {
    let original = temp("rich.xlsx");
    ok(std::fs::write(&original, rich_workbook()));
    let mut opened = open(&original);
    assert_eq!(opened.format, FileFormat::Xlsx);
    assert_eq!(opened.engine.sheet_names(), ["Data", "Table"]);
    // rust_xlsxwriter saves formulas without values and asks for a
    // recalculation on open, as the app does then.
    assert!(opened.kept.recalc_on_load);
    opened.engine.evaluate();
    assert_eq!(opened.engine.display_value(0, 6, 1), Ok("150".to_owned()));
    let lost = opened.kept.lost.join(" | ");
    assert!(lost.contains("outlines"), "{lost}");
    assert!(lost.contains("mixed formatting"), "{lost}");

    // An edit, then save over a copy.
    ok(opened.engine.set_input(0, 1, 1, "100"));
    let saved = temp("rich-saved.xlsx");
    save(&mut opened, &saved, FileFormat::Xlsx);

    let mut package = Package::read(&saved);
    package.check_consistent();
    let names = package.names();
    for part in [
        "xl/media/image1.png",
        "xl/charts/chart1.xml",
        "xl/drawings/drawing1.xml",
        "xl/comments1.xml",
        "xl/drawings/vmlDrawing1.vml",
        "xl/tables/table1.xml",
    ] {
        assert!(names.contains(part), "{part} missing from {names:?}");
    }
    let data = package.text("xl/worksheets/sheet1.xml");
    for element in [
        "<tabColor",
        "<autoFilter",
        "<dataValidations",
        "<pageSetup",
        "<headerFooter",
        "<drawing ",
        "<legacyDrawing ",
    ] {
        assert!(data.contains(element), "{element} missing from {data}");
    }
    // In the file format's order.
    let order = [
        "<sheetPr",
        "<dimension",
        "<sheetData",
        "<autoFilter",
        "<dataValidations",
        "<pageMargins",
        "<drawing ",
    ];
    let positions: Vec<usize> = order.iter().filter_map(|e| data.find(e)).collect();
    assert_eq!(positions.len(), order.len(), "{data}");
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{data}");
    assert!(
        package
            .text("xl/worksheets/sheet2.xml")
            .contains("<tableParts")
    );

    // It opens again, with the edit and the kept parts.
    let mut again = open(&saved);
    assert_eq!(again.engine.display_value(0, 1, 1), Ok("100".to_owned()));
    assert_eq!(again.engine.display_value(0, 6, 1), Ok("240".to_owned()));
    // Saving the saved file again keeps everything once.
    let twice = temp("rich-twice.xlsx");
    save(&mut again, &twice, FileFormat::Xlsx);
    let mut package = Package::read(&twice);
    package.check_consistent();
    let data = package.text("xl/worksheets/sheet1.xml");
    assert_eq!(data.matches("<drawing ").count(), 1);
    assert_eq!(data.matches("<dataValidations").count(), 1);
}

#[test]
fn a_plain_workbook_loses_nothing() {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ok(ws.write(0, 0, "hello"));
    ok(ws.write(1, 0, 42));
    ok(ws.set_column_width(0, 20));
    let path = temp("plain.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));
    let mut opened = open(&path);
    assert!(opened.kept.lost.is_empty(), "{:?}", opened.kept.lost);
    let saved = temp("plain-saved.xlsx");
    save(&mut opened, &saved, FileFormat::Xlsx);
    Package::read(&saved).check_consistent();
}

#[test]
fn cell_formatting_is_kept_and_not_reported() {
    use rust_xlsxwriter::{FormatBorder, FormatPattern, FormatScript, FormatUnderline};
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let looks = [
        Format::new().set_font_size(10.5).set_italic(),
        Format::new().set_rotation(45),
        Format::new().set_indent(2),
        Format::new().set_shrink(),
        Format::new().set_font_script(FormatScript::Superscript),
        Format::new().set_underline(FormatUnderline::Double),
        Format::new()
            .set_pattern(FormatPattern::DarkGray)
            .set_background_color(Color::Yellow),
        Format::new()
            .set_border(FormatBorder::DashDot)
            .set_num_format("0.0%"),
    ];
    for (i, look) in looks.iter().enumerate() {
        let row = u32::try_from(i).unwrap_or(0);
        ok(ws.write_with_format(row, 0, 0.25, look));
    }
    ok(ws.merge_range(10, 0, 10, 2, "merged", &Format::new().set_bold()));
    let path = temp("formatted.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));
    let mut opened = open(&path);
    assert!(opened.kept.lost.is_empty(), "{:?}", opened.kept.lost);
    let saved = temp("formatted-saved.xlsx");
    save(&mut opened, &saved, FileFormat::Xlsx);
    Package::read(&saved).check_consistent();

    let again = open(&saved);
    let e = &again.engine;
    let look = |row: u32| e.style_look(e.style_index(0, row, 1));
    assert_eq!(look(1).font.size, 10.5);
    assert!(look(1).font.italic);
    assert_eq!(look(2).alignment.rotation, 45);
    assert_eq!(look(3).alignment.indent, 2);
    assert!(look(4).alignment.shrink);
    assert_eq!(
        look(5).font.vert_align,
        fs_calc::style::VertAlign::Superscript
    );
    assert_eq!(look(6).font.underline, fs_calc::style::Underline::Double);
    assert!(look(7).fill.is_some());
    assert_eq!(look(8).edges[0].0, fs_calc::style::LineStyle::DashDot);
    assert_eq!(e.display_value(0, 8, 1), Ok("25.0%".to_owned()));
    assert_eq!(e.merged_areas(0).len(), 1);
    assert!(look(11).font.bold);
}

#[test]
fn circular_references_save_as_excel_values() {
    let mut engine = ok(fs_calc::IronCalcEngine::new_empty());
    ok(engine.set_input(0, 1, 1, "=B1+1"));
    ok(engine.set_input(0, 1, 2, "=A1+1"));
    ok(engine.set_input(0, 2, 1, "=NOSUCH(1)"));
    engine.evaluate();
    let exported = ok((fs_io::exporter(FileFormat::Xlsx, 0))(&engine));
    let path = temp("circular.xlsx");
    ok(fs_io::write_file(
        &path,
        FileFormat::Xlsx,
        exported,
        None,
        None,
    ));
    let mut package = Package::read(&path);
    let sheet = package.text("xl/worksheets/sheet1.xml");
    assert!(!sheet.contains("#CIRC!"), "{sheet}");
    assert!(sheet.contains("<v>0</v>"), "{sheet}");
    assert!(
        package
            .text("xl/workbook.xml")
            .contains("fullCalcOnLoad=\"1\"")
    );
    // And it opens again with the formulas.
    let again = open(&path);
    assert_eq!(again.engine.content(0, 1, 1), Ok("=B1+1".to_owned()));
}

#[test]
fn texts_keep_their_spaces_and_line_breaks() {
    let mut engine = ok(fs_calc::IronCalcEngine::new_empty());
    ok(engine.set_input(0, 1, 1, "Grade "));
    ok(engine.set_input(0, 2, 1, "  "));
    ok(engine.set_input(0, 3, 1, "tape\n"));
    engine.evaluate();
    let exported = ok((fs_io::exporter(FileFormat::Xlsx, 0))(&engine));
    let path = temp("spaces.xlsx");
    ok(fs_io::write_file(
        &path,
        FileFormat::Xlsx,
        exported,
        None,
        None,
    ));
    let strings = Package::read(&path).text("xl/sharedStrings.xml");
    assert!(
        strings.contains(r#"<t xml:space="preserve">Grade </t>"#),
        "{strings}"
    );
    assert!(!strings.contains("<si><t>"), "{strings}");
    let again = open(&path);
    assert_eq!(again.engine.display_value(0, 1, 1), Ok("Grade ".to_owned()));
}

#[test]
fn opens_the_sheet_that_was_active() {
    let mut wb = Workbook::new();
    wb.add_worksheet();
    let second = wb.add_worksheet();
    second.set_active(true);
    let path = temp("active.xlsx");
    ok(std::fs::write(&path, ok(wb.save_to_buffer())));
    assert_eq!(open(&path).active_sheet, 1);
}

#[test]
fn csv_round_trip_keeps_encoding_and_delimiter() {
    let path = temp("semi.csv");
    let text = "Name;Price\r\nCafé;1,5\r\n\"a;b\";=2*3\r\n";
    ok(std::fs::write(
        &path,
        fs_io::csv::encode(text, fs_io::Encoding::Windows1252),
    ));
    let mut opened = open(&path);
    let FileFormat::Csv(format) = opened.format else {
        panic!("not CSV");
    };
    assert_eq!(format.delimiter, ';');
    assert_eq!(format.encoding, fs_io::Encoding::Windows1252);
    assert_eq!(opened.engine.sheet_names(), ["semi"]);
    assert_eq!(opened.engine.display_value(0, 2, 1), Ok("Café".to_owned()));
    let saved = temp("semi-saved.csv");
    let format = opened.format;
    save(&mut opened, &saved, format);
    let (back, encoding) = fs_io::csv::decode(&ok(std::fs::read(&saved)));
    assert_eq!(encoding, fs_io::Encoding::Windows1252);
    assert_eq!(back, "Name;Price\r\nCafé;1,5\r\n\"a;b\";6\r\n");
}

#[test]
fn damaged_and_missing_files_are_errors() {
    let path = temp("broken.xlsx");
    ok(std::fs::write(&path, b"PK\x03\x04 not really"));
    let err = fs_io::open(&path, &mut |_| {}).err().unwrap_or_default();
    assert!(err.contains("isn't an Excel workbook"), "{err}");
    let err = fs_io::open(&temp("nowhere.xlsx"), &mut |_| {})
        .err()
        .unwrap_or_default();
    assert!(err.contains("couldn't find"), "{err}");
}

#[test]
fn a_failed_save_leaves_the_old_file() {
    let path = temp("keep-me.xlsx");
    ok(std::fs::write(&path, b"old"));
    // Saving into a folder that doesn't exist fails before touching it.
    let bad = temp("no-such-dir").join("x.xlsx");
    let csv = FileFormat::Csv(fs_io::CsvFormat::default());
    let bytes = |b: &[u8]| Exported::Bytes(b.to_vec());
    assert!(fs_io::write_file(&bad, csv, bytes(b"new"), None, None).is_err());
    ok(fs_io::write_file(&path, csv, bytes(b"new"), None, None));
    assert_eq!(ok(std::fs::read(&path)), b"new");
    // Bytes aren't a workbook: an .xlsx save fails, and the file stays.
    assert!(fs_io::write_file(&path, FileFormat::Xlsx, bytes(b"junk"), None, None).is_err());
    assert_eq!(ok(std::fs::read(&path)), b"new");
}

#[test]
fn kept_parts_come_from_the_original_file_held_open() {
    let path = temp("held.xlsx");
    ok(std::fs::write(&path, rich_workbook()));
    let mut opened = open(&path);
    assert!(opened.source.is_some(), "the file is held open");
    #[cfg(windows)]
    assert!(
        std::fs::OpenOptions::new().write(true).open(&path).is_err(),
        "no one else can change it"
    );
    // Saved over itself, twice: the second save copies the parts from the
    // file the first one wrote.
    for _ in 0..2 {
        save(&mut opened, &path, FileFormat::Xlsx);
        let mut package = Package::read(&path);
        package.check_consistent();
        let names = package.names();
        assert!(names.contains("xl/media/image1.png"), "{names:?}");
        assert!(names.contains("xl/charts/chart1.xml"), "{names:?}");
    }
    // Saved elsewhere: that file is held instead.
    let other = temp("held-elsewhere.xlsx");
    save(&mut opened, &other, FileFormat::Xlsx);
    #[cfg(windows)]
    {
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_ok());
        assert!(
            std::fs::OpenOptions::new()
                .write(true)
                .open(&other)
                .is_err()
        );
    }
    drop(opened);
    let again = open(&other);
    assert_eq!(again.engine.display_value(0, 1, 1), Ok("10".to_owned()));
}

#[test]
fn kept_parts_can_stay_in_memory() {
    let path = temp("in-memory.xlsx");
    ok(std::fs::write(&path, rich_workbook()));
    let mut opened = ok(fs_io::open_with(
        &path,
        fs_io::KeepParts::InMemory,
        &mut |_| {},
    ));
    assert!(opened.source.is_none());
    // The original can go: what was kept is held.
    ok(std::fs::remove_file(&path));
    let saved = temp("in-memory-saved.xlsx");
    save(&mut opened, &saved, FileFormat::Xlsx);
    let mut package = Package::read(&saved);
    package.check_consistent();
    assert!(package.names().contains("xl/media/image1.png"));
}

/// How each sheet is shown comes back the same, saved twice, with what the
/// app changed; what it doesn't know stays.
#[test]
fn zoom_and_views_are_kept_saved_twice() {
    use fs_calc::{CellArea, SheetView, Views};
    let mut wb = Workbook::new();
    {
        let ws = wb.add_worksheet();
        ok(ws.write(0, 0, 1));
        ws.set_zoom(85);
        ok(ws.set_freeze_panes(2, 1));
        ok(ws.set_top_left_cell(0, 0));
        ok(ws.set_selection(4, 2, 6, 3));
    }
    {
        let ws = wb.add_worksheet();
        ws.set_zoom(150);
        ws.set_screen_gridlines(false);
        ws.set_right_to_left(true);
        ok(ws.set_selection(9, 0, 9, 0));
    }
    wb.add_worksheet();
    let (first, second, third) = (
        temp("views-1.xlsx"),
        temp("views-2.xlsx"),
        temp("views-3.xlsx"),
    );
    ok(std::fs::write(&first, ok(wb.save_to_buffer())));

    // Saved as it was opened.
    let mut opened = open(&first);
    let before: Vec<SheetView> = (0..3).map(|s| opened.engine.file_view(s)).collect();
    assert_eq!(
        (before[0].zoom, before[1].zoom, before[2].zoom),
        (85, 150, 100)
    );
    assert_eq!((before[0].active, before[1].active), ((5, 3), (10, 1)));
    assert!(before[0].gridlines && !before[1].gridlines);
    assert_eq!(ok(opened.engine.frozen_panes(0)), (2, 1));
    save(&mut opened, &second, FileFormat::Xlsx);
    let opened = open(&second);
    let after: Vec<SheetView> = (0..3).map(|s| opened.engine.file_view(s)).collect();
    assert_eq!(before, after);

    // Changed in the app, then saved again.
    let shown = SheetView {
        zoom: 70,
        gridlines: false,
        headings: false,
        zeros: false,
        formulas: true,
        active: (40, 5),
        selected: vec![CellArea {
            top: 40,
            left: 5,
            bottom: 44,
            right: 9,
        }],
        top_left: Some((30, 4)),
    };
    let id = opened.engine.sheet_id(0).unwrap_or_default();
    let views = Views {
        active: 2,
        sheets: vec![(id, shown.clone())],
    };
    let exported = ok((fs_io::exporter_showing(FileFormat::Xlsx, views))(
        &opened.engine,
    ));
    let source = opened.source.as_ref();
    ok(fs_io::write_file(
        &third,
        FileFormat::Xlsx,
        exported,
        Some(&opened.kept),
        source,
    ));
    let opened = open(&third);
    assert_eq!(opened.engine.file_view(0), shown);
    assert_eq!(opened.engine.file_view(1), before[1]);
    assert_eq!(ok(opened.engine.frozen_panes(0)), (2, 1));
    assert_eq!(opened.active_sheet, 2);
    let mut package = Package::read(&third);
    let sheet = package.text("xl/worksheets/sheet2.xml");
    assert!(sheet.contains("rightToLeft=\"1\""), "{sheet}");
    package.check_consistent();
}

/// How each sheet prints comes back the same, saved twice, and what the app
/// changes is written over it.
#[test]
fn page_setup_is_kept_saved_twice() {
    use fs_calc::{CellArea, Margins, PageSetup, PrintErrors};
    let mut wb = Workbook::new();
    {
        let ws = wb.add_worksheet();
        ok(ws.set_name("Two words"));
        ok(ws.write(0, 0, 1));
        ws.set_zoom(85);
        ws.set_paper_size(9);
        ws.set_landscape();
        ws.set_margins(0.5, 0.6, 0.7, 0.8, 0.2, 0.25);
        ws.set_print_fit_to_pages(1, 0);
        ws.set_print_center_horizontally(true);
        ws.set_print_gridlines(true);
        ws.set_header("&L&\"Arial,Bold\"&A&RPage &P of &N");
        ws.set_footer("&C&D <&F>");
        ok(ws.set_print_area(0, 0, 40, 7));
        ok(ws.set_repeat_rows(0, 1));
        ok(ws.set_repeat_columns(0, 0));
        ok(ws.set_page_breaks(&[10, 20]));
    }
    {
        let ws = wb.add_worksheet();
        ws.set_print_scale(75);
        ws.set_print_headings(true);
        ws.set_print_black_and_white(true);
        ws.set_page_order(false);
        ws.set_print_first_page_number(4);
        ok(ws.set_vertical_page_breaks(&[3]));
    }
    wb.add_worksheet();
    let paths = [
        temp("pages-1.xlsx"),
        temp("pages-2.xlsx"),
        temp("pages-3.xlsx"),
        temp("pages-4.xlsx"),
    ];
    ok(std::fs::write(&paths[0], ok(wb.save_to_buffer())));
    let setups =
        |o: &fs_io::Opened| -> Vec<PageSetup> { (0..3).map(|s| o.engine.page_setup(s)).collect() };

    let mut opened = open(&paths[0]);
    let before = setups(&opened);
    let first = &before[0];
    assert!(first.landscape && first.fit && first.center_across && first.gridlines);
    assert_eq!((first.paper, first.fit_wide, first.fit_tall), (9, 1, 0));
    assert_eq!((first.margins.left, first.margins.bottom), (0.5, 0.8));
    assert_eq!(first.row_breaks, [11, 21]);
    assert_eq!(first.area.len(), 1);
    assert_eq!(
        (first.title_rows, first.title_cols),
        (Some((1, 2)), Some((1, 1)))
    );
    assert_eq!(first.head_foot.footer, "&C&D <&F>");
    let second = &before[1];
    assert!(second.headings && second.black_and_white && second.across_first);
    assert_eq!((second.scale, second.first_page), (75, Some(4)));
    assert_eq!(second.col_breaks, [4]);
    save(&mut opened, &paths[1], FileFormat::Xlsx);
    let mut opened = open(&paths[1]);
    assert_eq!(setups(&opened), before);

    let mut page = first.clone();
    page.paper = 8;
    page.landscape = false;
    page.fit = false;
    page.scale = 60;
    page.margins = Margins::NARROW;
    page.errors = PrintErrors::ALL[1];
    page.area = vec![CellArea {
        top: 2,
        left: 2,
        bottom: 9,
        right: 4,
    }];
    page.title_rows = None;
    page.title_cols = None;
    page.row_breaks = vec![6];
    ok(opened.engine.set_page_setup(0, &page));
    save(&mut opened, &paths[2], FileFormat::Xlsx);
    let mut opened = open(&paths[2]);
    assert_eq!(opened.engine.page_setup(0), page);
    assert_eq!(setups(&opened)[1..], before[1..]);
    assert_eq!(opened.engine.file_view(0).zoom, 85);
    save(&mut opened, &paths[3], FileFormat::Xlsx);
    let opened = open(&paths[3]);
    assert_eq!(opened.engine.page_setup(0), page);
    Package::read(&paths[3]).check_consistent();
}
