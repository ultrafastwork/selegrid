//! Writes pictures of every kind we insert into a folder (resolutions said
//! in each way, photos held in each way), and what inserting each gives:
//! `insert_pictures <folder>` prints name, width and height in points,
//! degrees and mirroring, tab-separated. `scripts/excel-insert.ps1` inserts
//! the same files in the installed Excel and compares.

use std::path::Path;

use fs_io::picture::{Pixels, insert};
use image::codecs::gif::GifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder};

fn pixels(width: u32, height: u32) -> Vec<u8> {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| [(x * 255 / width) as u8, (y * 255 / height) as u8, 90, 255])
        .collect()
}

fn png(width: u32, height: u32) -> Result<Vec<u8>, String> {
    Pixels {
        width,
        height,
        rgba: pixels(width, height),
    }
    .png(true)
}

/// `png` with a `pHYs` chunk: pixels per `unit` (1: meter).
fn with_phys(png: &[u8], x: u32, y: u32, unit: u8) -> Vec<u8> {
    let mut body = b"pHYs".to_vec();
    body.extend(x.to_be_bytes());
    body.extend(y.to_be_bytes());
    body.push(unit);
    let crc = !body.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1))
        })
    });
    let mut out = png[..33].to_vec();
    out.extend(9u32.to_be_bytes());
    out.extend(body);
    out.extend(crc.to_be_bytes());
    out.extend(&png[33..]);
    out
}

/// A JPEG with what `jfif` (unit, x, y) and `exif` (orientation, dpi) say.
fn jpeg(
    width: u32,
    height: u32,
    jfif: Option<(u8, u16, u16)>,
    exif: Option<(u16, Option<u32>)>,
) -> Result<Vec<u8>, String> {
    let rgb: Vec<u8> = pixels(width, height)
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut plain = Vec::new();
    JpegEncoder::new(&mut plain)
        .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    let mut out = vec![0xFF, 0xD8];
    if let Some((unit, x, y)) = jfif {
        out.extend([0xFF, 0xE0, 0, 16]);
        out.extend(b"JFIF\0\x01\x01");
        out.push(unit);
        out.extend(x.to_be_bytes());
        out.extend(y.to_be_bytes());
        out.extend([0, 0]);
    }
    if let Some((orientation, dpi)) = exif {
        let mut entries = vec![(0x0112u16, 3u16, u32::from(orientation))];
        let end = if dpi.is_some() { 62 } else { 26 };
        if dpi.is_some() {
            entries.extend([(0x011A, 5, end), (0x011B, 5, end), (0x0128, 3, 2)]);
        }
        let mut tiff = b"II*\0\x08\0\0\0".to_vec();
        tiff.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend(0u32.to_le_bytes());
        if let Some(dpi) = dpi {
            tiff.extend(dpi.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
        }
        out.extend([0xFF, 0xE1]);
        out.extend((tiff.len() as u16 + 8).to_be_bytes());
        out.extend(b"Exif\0\0");
        out.extend(tiff);
    }
    // The encoder's own JFIF block is left out.
    out.extend(&plain[20..]);
    Ok(out)
}

fn run(folder: &Path) -> Result<(), String> {
    let plain = png(200, 120)?;
    let mut files = vec![
        ("plain.png".to_owned(), plain.clone()),
        ("300dpi.png".to_owned(), with_phys(&plain, 11811, 11811, 1)),
        ("uneven.png".to_owned(), with_phys(&plain, 11811, 5906, 1)),
        ("ratio.png".to_owned(), with_phys(&plain, 2, 1, 0)),
        (
            "large.png".to_owned(),
            with_phys(&png(5000, 3000)?, 2835, 2835, 1),
        ),
        ("nothing.jpg".to_owned(), jpeg(200, 120, None, None)?),
        (
            "jfif-inch.jpg".to_owned(),
            jpeg(200, 120, Some((1, 150, 150)), None)?,
        ),
        (
            "jfif-cm.jpg".to_owned(),
            jpeg(200, 120, Some((2, 50, 50)), None)?,
        ),
        (
            "jfif-ratio.jpg".to_owned(),
            jpeg(200, 120, Some((0, 1, 1)), None)?,
        ),
        (
            "exif-only.jpg".to_owned(),
            jpeg(200, 120, None, Some((1, Some(300))))?,
        ),
        (
            "both.jpg".to_owned(),
            jpeg(200, 120, Some((1, 150, 150)), Some((1, Some(300))))?,
        ),
        (
            "ratio-exif.jpg".to_owned(),
            jpeg(200, 120, Some((0, 1, 1)), Some((1, Some(300))))?,
        ),
    ];
    for o in 1..=8 {
        files.push((
            format!("held-{o}.jpg"),
            jpeg(200, 120, None, Some((o, None)))?,
        ));
    }
    let mut webp = Vec::new();
    WebPEncoder::new_lossless(&mut webp)
        .write_image(&pixels(200, 120), 200, 120, ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    files.push(("plain.webp".to_owned(), webp));
    let mut gif = Vec::new();
    GifEncoder::new(&mut gif)
        .encode(&pixels(200, 120), 200, 120, ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    files.push(("plain.gif".to_owned(), gif));

    let no_svg = |_: &[u8], _: u32| Err("no SVG here".to_owned());
    for (name, bytes) in files {
        std::fs::write(folder.join(&name), &bytes).map_err(|e| e.to_string())?;
        let p = insert(bytes, &no_svg).map_err(|e| format!("{name}: {e}"))?;
        let pt = |emu: i64| emu as f64 / 12_700.0;
        println!(
            "{name}\t{:.2}\t{:.2}\t{}\t{}\t{}",
            pt(p.size.0),
            pt(p.size.1),
            p.turn.degrees,
            p.turn.flip_h,
            p.turn.flip_v
        );
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let Some(folder) = std::env::args_os().nth(1) else {
        eprintln!("usage: insert_pictures <folder>");
        return std::process::ExitCode::FAILURE;
    };
    match run(Path::new(&folder)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            std::process::ExitCode::FAILURE
        }
    }
}
