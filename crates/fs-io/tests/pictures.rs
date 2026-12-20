//! Pictures (M9): opened, moved, inserted, copied and deleted, then saved,
//! saved again and undone after saving. Set `FS_PICTURES_OUT` to a folder to
//! keep the saved files (for `scripts/excel-check.ps1`).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs_calc::drawing::{Media, NewImage, Piece, Turn, free_name};
use fs_calc::{Anchor, Axis, Drawn, Engine, Frame, LineShift, Placement};
use fs_io::{FileFormat, KeepParts, Opened};
use rust_xlsxwriter::{Chart, ChartType, Image, Workbook};

const PX: i64 = fs_calc::drawing::EMU_PER_PX;

fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
    r.unwrap_or_else(|e| panic!("{e}"))
}

fn out_dir() -> PathBuf {
    let dir = match std::env::var_os("FS_PICTURES_OUT") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir().join(format!("fs-io-pictures-{}", std::process::id())),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A PNG of one color, `w` by `h`, which no other color shares its bytes
/// with.
fn png(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    let crc = |bytes: &[u8]| {
        !bytes.iter().fold(!0u32, |crc, b| {
            (0..8).fold(crc ^ u32::from(*b), |c, _| {
                if c & 1 == 1 {
                    (c >> 1) ^ 0xEDB8_8320
                } else {
                    c >> 1
                }
            })
        })
    };
    let mut raw = Vec::new();
    for _ in 0..h {
        raw.push(0);
        raw.extend((0..w).flat_map(|_| color));
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    // Stored, not compressed.
    let len = u16::try_from(raw.len()).unwrap_or(0);
    let mut zlib = vec![0x78, 0x01, 1];
    zlib.extend(len.to_le_bytes());
    zlib.extend((!len).to_le_bytes());
    zlib.extend(&raw);
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend(w.to_be_bytes());
    header.extend(h.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", header), (b"IDAT", zlib), (b"IEND", Vec::new())] {
        let mut chunk = kind.to_vec();
        chunk.extend(&data);
        out.extend(u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        out.extend(&chunk);
        out.extend(crc(&chunk).to_be_bytes());
    }
    out
}

/// Two pictures and a chart on the first sheet, another picture on the
/// second, nothing on the third.
fn workbook(path: &Path) {
    let mut wb = Workbook::new();
    let image = |color| ok(Image::new_from_buffer(&png(40, 20, color)));
    let ws = wb.add_worksheet();
    for row in 0..9u32 {
        ok(ws.write(row, 0, f64::from(row)));
    }
    ok(ws.insert_image(1, 1, &image([255, 0, 0])));
    ok(ws.insert_image(3, 1, &image([0, 255, 0])));
    let mut chart = Chart::new(ChartType::Column);
    chart.add_series().set_values("Sheet1!$A$1:$A$5");
    ok(ws.insert_chart(8, 4, &chart));
    let ws = wb.add_worksheet();
    ok(ws.insert_image(5, 2, &image([0, 0, 255])));
    wb.add_worksheet();
    ok(wb.save(path));
}

fn open(path: &Path) -> Opened {
    ok(fs_io::open(path, &mut |_| {}))
}

fn save(opened: &Opened, path: &Path) {
    let exported = ok((fs_io::exporter(FileFormat::Xlsx, 0))(&opened.engine));
    ok(fs_io::write_file(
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

/// Each object's name, box, placement and images' bytes.
type Seen = Vec<(String, Frame, Placement, Vec<Vec<u8>>)>;

fn seen(o: &Opened, sheet: u32) -> Seen {
    let sizes = ok(o.engine.sizes(sheet));
    let image = |m: &Media| ok(o.kept.image(m, o.source.as_ref()));
    drawn(o, sheet)
        .iter()
        .map(|d| {
            let pieces = d.pieces.iter();
            let images = pieces.flat_map(|p| [Some(&p.image), p.svg.as_ref()]);
            (
                d.name.to_string(),
                d.anchor.frame(&sizes),
                d.anchor.placement(),
                images.flatten().map(image).collect(),
            )
        })
        .collect()
}

/// The parts of the file at `path`, and that every relationship leads to
/// one.
fn parts(path: &Path) -> Vec<String> {
    let mut zip = ok(zip::ZipArchive::new(Cursor::new(ok(std::fs::read(path)))));
    let mut names = Vec::new();
    for i in 0..zip.len() {
        let mut part = ok(zip.by_index(i));
        let name = ok(part.name().map(|n| n.into_owned()));
        if name.ends_with(".rels") && name.contains("drawings") {
            let mut text = String::new();
            ok(part.read_to_string(&mut text));
            names.extend(text.split("Target=\"").skip(1).map(|t| {
                let target = t.split('"').next().unwrap_or_default();
                let target = target.trim_start_matches("../").trim_start_matches("/xl/");
                format!("needs xl/{target}")
            }));
        }
        names.push(name);
    }
    for need in names.iter().filter_map(|n| n.strip_prefix("needs ")) {
        assert!(names.iter().any(|n| n == need), "{need} is missing");
    }
    names.retain(|n| !n.starts_with("needs "));
    names.sort();
    names
}

fn count(parts: &[String], folder: &str) -> usize {
    let inside = |p: &&String| p.starts_with(folder) && !p.contains("_rels");
    parts.iter().filter(inside).count()
}

fn inserted(o: &Opened, sheet: u32, color: [u8; 3], placement: Placement) -> Drawn {
    let sizes = ok(o.engine.sizes(sheet));
    let frame = Frame {
        x: 300 * PX,
        y: 45 * PX,
        w: 80 * PX,
        h: 40 * PX,
    };
    let image = Media::New(NewImage::new("png", png(40, 20, color)));
    Drawn::picture(
        &free_name(&drawn(o, sheet), "Picture"),
        Anchor::new(placement, frame, &sizes),
        Turn::default(),
        Piece::whole(image, None),
    )
}

#[test]
fn pictures_are_read_with_their_places_and_images() {
    let path = out_dir().join("read.xlsx");
    workbook(&path);
    let o = open(&path);
    let first = seen(&o, 0);
    assert_eq!(first.len(), 3, "two pictures and the chart");
    let cell = |col: i64, row: i64| (col * 64 * PX, row * 20 * PX);
    assert_eq!((first[0].1.x, first[0].1.y), cell(1, 1));
    assert_eq!((first[0].1.w, first[0].1.h), (40 * PX, 20 * PX));
    assert_eq!((first[1].1.x, first[1].1.y), cell(1, 3));
    assert_eq!(first[0].3, [png(40, 20, [255, 0, 0])]);
    assert!(first[2].3.is_empty() && drawn(&o, 0)[2].chart.is_some());
    assert_eq!(seen(&o, 1)[0].3, [png(40, 20, [0, 0, 255])]);
    assert!(o.engine.drawings(2).is_none());
    assert!(o.kept.lost.is_empty());
}

#[test]
fn every_edit_survives_saving_and_saving_again() {
    let dir = out_dir();
    for (name, in_memory) in [("file", false), ("memory", true)] {
        let original = dir.join(format!("edits-{name}-original.xlsx"));
        workbook(&original);
        let keep = if in_memory {
            KeepParts::InMemory
        } else {
            KeepParts::InFile
        };
        let mut o = ok(fs_io::open_with(&original, keep, &mut |_| {}));
        let sizes = ok(o.engine.sizes(0));
        // Moved, made free, inserted, copied here and to the empty sheet.
        let mut first = drawn(&o, 0);
        first[0].anchor = first[0].anchor.moved_by(4, 2);
        let frame = first[1].anchor.frame(&sizes);
        first[1] = first[1].at_frame(frame, Placement::Free, &sizes);
        first.push(inserted(&o, 0, [9, 9, 9], Placement::Move));
        let there = [
            first[0].copy_at(first[0].anchor),
            first[3].copy_at(first[3].anchor),
        ];
        first.push(there[1].copy_at(there[1].anchor.moved_by(5, 0)));
        // The chart under everything.
        let chart = first.remove(2);
        first.insert(0, chart);
        set(&mut o, 0, first);
        set(&mut o, 2, there.to_vec());
        let want: Vec<Seen> = (0..3).map(|s| seen(&o, s)).collect();

        let mut all = Vec::new();
        for n in 1..4 {
            let saved = dir.join(format!("edits-{name}-{n}.xlsx"));
            save(&o, &saved);
            let back = open(&saved);
            let got: Vec<Seen> = (0..3).map(|s| seen(&back, s)).collect();
            assert_eq!(got, want, "save {n}, from {name}");
            assert!(back.kept.lost.is_empty());
            all.push(parts(&saved));
        }
        assert!(all.iter().all(|p| *p == all[0]), "no part more each time");
        assert_eq!(count(&all[0], "xl/media/"), 4, "each image once");
        assert_eq!(count(&all[0], "xl/drawings/"), 3);
    }
}

#[test]
fn saving_over_the_file_keeps_what_undo_needs() {
    let path = out_dir().join("in-place.xlsx");
    workbook(&path);
    let mut o = open(&path);
    let as_opened: Vec<Seen> = (0..3).map(|s| seen(&o, s)).collect();
    save(&o, &path);
    let parts_before = parts(&path);
    let (first, second) = (drawn(&o, 0), drawn(&o, 1));
    let reopened = |path: &Path| -> Vec<Seen> {
        let back = open(path);
        (0..3).map(|s| seen(&back, s)).collect()
    };

    // One picture less at each save, then none, then a sheet less.
    set(&mut o, 0, first[1..].to_vec());
    save(&o, &path);
    assert_eq!(count(&parts(&path), "xl/media/"), 2);
    set(&mut o, 0, Vec::new());
    save(&o, &path);
    let now = parts(&path);
    assert_eq!(count(&now, "xl/media/"), 1);
    assert_eq!(count(&now, "xl/charts/"), 0);
    assert_eq!(count(&now, "xl/drawings/"), 1);
    assert!(reopened(&path)[0].is_empty());
    let gone = ok(o.engine.remove_sheet(1));
    save(&o, &path);
    assert_eq!(count(&parts(&path), "xl/media/"), 0);

    // All of it undone after those saves.
    ok(o.engine.restore_sheet(gone));
    set(&mut o, 0, first);
    assert_eq!(drawn(&o, 1), second);
    for _ in 0..2 {
        save(&o, &path);
        assert_eq!(parts(&path), parts_before);
        assert_eq!(reopened(&path), as_opened);
    }
    // And saved elsewhere after that, where the old files are let go of.
    set(&mut o, 1, Vec::new());
    let other = out_dir().join("in-place-other.xlsx");
    save(&o, &other);
    assert_eq!(count(&parts(&other), "xl/media/"), 2);
    set(&mut o, 1, second);
    save(&o, &other);
    assert_eq!(reopened(&other), as_opened);
}

#[test]
fn pictures_follow_the_cells_into_the_file() {
    let path = out_dir().join("follow-original.xlsx");
    workbook(&path);
    let mut o = open(&path);
    let mut list = drawn(&o, 0);
    list.push(inserted(&o, 0, [1, 2, 3], Placement::MoveAndSize));
    list.push(inserted(&o, 0, [3, 2, 1], Placement::Free));
    set(&mut o, 0, list);
    let before = seen(&o, 0);
    let undo = ok(o.engine.shift_lines(0, LineShift::insert(Axis::Rows, 4, 2)));
    let saved = out_dir().join("follow.xlsx");
    save(&o, &saved);
    let now = seen(&open(&saved), 0);
    assert_eq!(now, seen(&o, 0));
    let ys = |s: &Seen| {
        s.iter()
            .map(|d| (d.1.y / PX, d.1.h / PX))
            .collect::<Vec<_>>()
    };
    assert_eq!(ys(&before)[..2], [(20, 20), (60, 20)]);
    assert_eq!(ys(&now)[..2], [(20, 20), (100, 20)]);
    assert_eq!(ys(&now)[3..], [(45, 80), (45, 40)], "sized, and left alone");
    ok(o.engine.unshift_lines(undo));
    save(&o, &saved);
    assert_eq!(seen(&open(&saved), 0), before);
}

/// A picture that moves but doesn't size with cells is written with where it
/// ends, so it must be written again when only a row's height changed.
#[test]
fn a_changed_row_doesnt_stretch_a_move_only_picture() {
    let path = out_dir().join("heights-original.xlsx");
    let new = out_dir().join("heights.xlsx");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let image = ok(Image::new_from_buffer(&png(40, 60, [5, 5, 5])))
        .set_object_movement(rust_xlsxwriter::ObjectMovement::MoveButDontSizeWithCells);
    ok(ws.insert_image(1, 1, &image));
    ok(wb.save(&path));
    let mut o = open(&path);
    let before = seen(&o, 0);
    assert_eq!(before[0].2, Placement::Move);
    ok(o.engine.set_row_height(0, 3, 60.0));
    save(&o, &new);
    assert_eq!(seen(&open(&new), 0), before);
}

#[test]
fn a_new_workbook_takes_pictures() {
    let mut o = open(&{
        let path = out_dir().join("new-original.xlsx");
        let mut wb = Workbook::new();
        wb.add_worksheet();
        ok(wb.save(&path));
        path
    });
    o.kept = fs_io::Kept::default();
    o.source = None;
    let mut one = inserted(&o, 0, [7, 7, 7], Placement::Move);
    one.turn.degrees = 90.0;
    let sizes = ok(o.engine.sizes(0));
    let frame = Frame {
        x: 100 * PX,
        y: 100 * PX,
        w: 120 * PX,
        h: 40 * PX,
    };
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
    let mut piece = one.pieces[0].clone();
    piece.svg = Some(Media::New(NewImage::new("svg", svg)));
    one.pieces = Arc::new([piece]);
    let one = one.at_frame(frame, Placement::Move, &sizes);
    set(&mut o, 0, vec![one]);
    let saved = out_dir().join("new.xlsx");
    save(&o, &saved);
    let back = open(&saved);
    assert_eq!(seen(&back, 0), seen(&o, 0));
    let d = &drawn(&back, 0)[0];
    assert_eq!(d.frame(&sizes), frame, "before it is turned");
    assert_eq!(d.turn.degrees, 90.0);
}

/// Excel counts columns in digits of the workbook's font: in a workbook of
/// Excel's newer theme they are 72 pixels where the PC lacks the font, and
/// what lies over them moves along.
#[test]
fn columns_are_as_wide_as_the_workbooks_font_says() {
    let path = out_dir().join("aptos-original.xlsx");
    let mut wb = Workbook::new();
    ok(wb.use_excel_2023_theme());
    let ws = wb.add_worksheet();
    ok(ws.insert_image(1, 2, &ok(Image::new_from_buffer(&png(40, 20, [9, 9, 9])))));
    ok(wb.save(&path));
    let mut o = open(&path);
    let digit = o.engine.digit_width();
    assert_eq!(digit, 8.0);
    let columns = |o: &Opened| {
        let (_, chars) = o.engine.default_sizes(0);
        ((256.0 * chars + 16.0) / 256.0 * digit).trunc() as i64
    };
    let wide = columns(&o);
    assert_eq!(seen(&o, 0)[0].1.x, 2 * wide * PX);
    // Moved, saved and opened again, it is where it was put.
    let sizes = ok(o.engine.sizes(0));
    let mut all = drawn(&o, 0);
    let mut frame = all[0].frame(&sizes);
    frame.x = (3 * wide + 5) * PX;
    all[0] = all[0].at_frame(frame, Placement::MoveAndSize, &sizes);
    set(&mut o, 0, all);
    let saved = out_dir().join("aptos.xlsx");
    save(&o, &saved);
    assert_eq!(seen(&open(&saved), 0)[0].1, frame);
}
