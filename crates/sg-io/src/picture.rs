//! Image files: what inserting one stores (Excel's formats, the size its
//! resolution gives, how a camera held it), and the pixels of one as they
//! are shown, cropped and no larger than needed. Nothing here needs a
//! window; everything here is slow enough to belong on a worker thread.
//!
//! What Excel does with each format was asked of the installed Excel: PNG,
//! JPEG and GIF are stored as they are, WebP as a PNG at 72 dpi, SVG as it
//! is beside a PNG of it for programs that can't draw it.

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
};
use sg_calc::drawing::{Media, NewImage, Piece, Turn};

/// EMU in an inch.
const EMU_PER_INCH: f64 = 914_400.0;

/// The resolution of an image that doesn't say.
const DEFAULT_DPI: f64 = 96.0;

/// Pixels in a meter that Excel gives the PNG it makes of a WebP: 72 dpi.
const WEBP_PER_METER: u32 = 2_834;

/// The longest side of an image we read, and the most memory one may take.
const MAX_SIDE: u32 = 32_768;
const MAX_BYTES: u64 = 1 << 30;

/// Straight RGBA, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    /// The whole as a PNG: quickly and large (to hand to the screen), or
    /// small (to store).
    pub fn png(&self, small: bool) -> Result<Vec<u8>, String> {
        let (compression, filter) = if small {
            (CompressionType::Default, FilterType::Adaptive)
        } else {
            (CompressionType::Uncompressed, FilterType::NoFilter)
        };
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, compression, filter)
            .write_image(
                &self.rgba,
                self.width,
                self.height,
                ExtendedColorType::Rgba8,
            )
            .map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// An SVG drawn with its longest side so many pixels long, and its own
/// size in pixels at 96 dpi. The app draws them; nothing here can.
pub type DrawSvg<'a> = dyn Fn(&[u8], u32) -> Result<(Pixels, (f64, f64)), String> + 'a;

/// Whether `bytes` are an SVG drawing.
pub fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let head = String::from_utf8_lossy(head);
    let start = head.trim_start_matches('\u{feff}').trim_start();
    start.starts_with('<') && head.contains("<svg")
}

fn reader(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES);
    reader.limits(limits);
    Ok(reader)
}

fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    reader(bytes)?.decode().map_err(|e| e.to_string())
}

// ----- Showing -------------------------------------------------------------

/// What to show of an image.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub pixels: Pixels,
    /// How long its longest side is when nothing is shrunk: asking for more
    /// gives no more.
    pub natural: u32,
}

/// An image without the shares `crop` (left, top, right, bottom) of it, its
/// longest side at most `longest` pixels.
pub fn shown(
    bytes: &[u8],
    crop: [f64; 4],
    longest: u32,
    svg: &DrawSvg<'_>,
) -> Result<Shown, String> {
    let kept = |a: f64, b: f64| (1.0 - a - b).max(0.001);
    if is_svg(bytes) {
        // Drawn so large that what is left of it has the size asked for.
        let share = kept(crop[0], crop[2]).min(kept(crop[1], crop[3]));
        let whole = f64::from(longest.max(1)) / share;
        let (pixels, _) = svg(bytes, (whole.ceil() as u32).clamp(1, 8_192))?;
        let image = (pixels.rgba.as_slice(), 4, pixels.width, pixels.height);
        return Ok(Shown {
            pixels: cropped(image, crop, longest),
            natural: u32::MAX,
        });
    }
    let decoded = decode(bytes)?;
    let (w, h) = (decoded.width(), decoded.height());
    let natural = (f64::from(w) * kept(crop[0], crop[2]))
        .max(f64::from(h) * kept(crop[1], crop[3]))
        .round()
        .max(1.0) as u32;
    let pixels = match decoded {
        DynamicImage::ImageRgb8(i) => cropped((i.as_raw(), 3, w, h), crop, longest),
        other => cropped((other.into_rgba8().as_raw(), 4, w, h), crop, longest),
    };
    Ok(Shown { pixels, natural })
}

/// An image for paper.
#[derive(Debug, Clone, PartialEq)]
pub enum OnPaper {
    /// As it is in the file: a JPEG or a PNG not much larger than needed.
    Whole,
    /// Made again as a JPEG, smaller.
    Jpeg(Vec<u8>),
    /// With see-through parts.
    Pixels(Pixels),
}

/// `bytes` as paper needs it, with `longest` pixels along its longest side:
/// photos of thousands of pixels would make a file of hundreds of MB.
pub fn on_paper(
    bytes: &[u8],
    crop: [f64; 4],
    longest: u32,
    svg: &DrawSvg<'_>,
) -> Result<OnPaper, String> {
    let known = bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG");
    if known && crop == [0.0; 4] {
        let (w, h) = reader(bytes)?
            .into_dimensions()
            .map_err(|e| e.to_string())?;
        if w.max(h) <= longest.saturating_mul(3) / 2 {
            return Ok(OnPaper::Whole);
        }
    }
    let pixels = shown(bytes, crop, longest, svg)?.pixels;
    let (dots, _) = pixels.rgba.as_chunks::<4>();
    if dots.iter().any(|p| p[3] != 255) {
        return Ok(OnPaper::Pixels(pixels));
    }
    let rgb: Vec<u8> = dots.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode(
            &rgb,
            pixels.width,
            pixels.height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| e.to_string())?;
    Ok(OnPaper::Jpeg(out))
}

/// Pixels, how many bytes each has (3: opaque), width and height.
pub(crate) type Raw<'a> = (&'a [u8], usize, u32, u32);

pub(crate) fn cropped((data, channels, w, h): Raw<'_>, crop: [f64; 4], longest: u32) -> Pixels {
    let (fw, fh) = (f64::from(w), f64::from(h));
    let window = [
        crop[0] * fw,
        crop[1] * fh,
        (1.0 - crop[2]) * fw,
        (1.0 - crop[3]) * fh,
    ];
    let (cw, ch) = (
        (window[2] - window[0]).max(0.5),
        (window[3] - window[1]).max(0.5),
    );
    let scale = (f64::from(longest.max(1)) / cw.max(ch)).min(1.0);
    let side = |n: f64| (n * scale).round().clamp(1.0, f64::from(MAX_SIDE)) as u32;
    let (tw, th) = (side(cw), side(ch));
    if crop == [0.0; 4] && (tw, th) == (w, h) {
        let rgba = match channels {
            3 => data
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            _ => data.to_vec(),
        };
        return Pixels {
            width: w,
            height: h,
            rgba,
        };
    }
    resample((data, channels, w, h), window, tw, th)
}

/// Which of `len` pixels each of `count` new ones covers, and the share of
/// each. The window may reach past the image: those shares are left out.
fn spans(from: f64, to: f64, count: u32, len: u32) -> Vec<(usize, Vec<f32>)> {
    let step = (to - from) / f64::from(count);
    (0..count)
        .map(|i| {
            let a = from + step * f64::from(i);
            let b = a + step;
            let first = a.floor().max(0.0) as usize;
            let last = (b.ceil().max(0.0) as usize).min(len as usize);
            let shares = (first..last)
                .map(|p| {
                    let p = p as f64;
                    ((b.min(p + 1.0) - a.max(p)).max(0.0) / step) as f32
                })
                .collect();
            (first, shares)
        })
        .collect()
}

/// The average of the pixels each new one covers; transparent ones weigh
/// nothing in its color.
fn resample((data, channels, w, h): Raw<'_>, window: [f64; 4], tw: u32, th: u32) -> Pixels {
    let cols = spans(window[0], window[2], tw, w);
    let rows = spans(window[1], window[3], th, h);
    let stride = w as usize * channels;
    let mut rgba = Vec::with_capacity(tw as usize * th as usize * 4);
    let mut sums = vec![0.0f32; w as usize * 4];
    for (first, shares) in &rows {
        sums.fill(0.0);
        for (row, share) in (*first..).zip(shares) {
            let Some(line) = data.get(row * stride..(row + 1) * stride) else {
                break;
            };
            for (sum, p) in sums
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(line.chunks_exact(channels))
            {
                let alpha = p.get(3).map_or(1.0, |&a| f32::from(a) / 255.0) * share;
                sum[0] += f32::from(p[0]) * alpha;
                sum[1] += f32::from(p[1]) * alpha;
                sum[2] += f32::from(p[2]) * alpha;
                sum[3] += alpha;
            }
        }
        for (first, shares) in &cols {
            let mut pixel = [0.0f32; 4];
            let covered = sums.get(first * 4..).unwrap_or(&[]);
            for (sum, share) in covered.as_chunks::<4>().0.iter().zip(shares) {
                for (to, from) in pixel.iter_mut().zip(sum) {
                    *to += from * share;
                }
            }
            let alpha = pixel[3];
            let color = |c: f32| {
                if alpha > 0.0 {
                    (c / alpha).round().clamp(0.0, 255.0) as u8
                } else {
                    0
                }
            };
            rgba.extend([
                color(pixel[0]),
                color(pixel[1]),
                color(pixel[2]),
                (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
            ]);
        }
    }
    Pixels {
        width: tw,
        height: th,
        rgba,
    }
}

// ----- Inserting -----------------------------------------------------------

/// An image ready to be put on a sheet.
#[derive(Debug, Clone)]
pub struct Insert {
    pub piece: Piece,
    /// What Excel counts it as: `Picture 3`, `Graphic 3`.
    pub kind: &'static str,
    /// Width and height in EMU, before it is turned.
    pub size: (i64, i64),
    pub turn: Turn,
}

/// The extensions of the files [`insert`] takes.
pub const EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "jfif", "gif", "svg", "webp"];

/// Makes an image file's bytes ready to insert, in a format Excel stores.
pub fn insert(bytes: Vec<u8>, svg: &DrawSvg<'_>) -> Result<Insert, String> {
    if is_svg(&bytes) {
        return insert_svg(bytes, svg);
    }
    let format = image::guess_format(&bytes)
        .map_err(|_| "it isn't a PNG, JPEG, GIF, SVG or WebP picture".to_owned())?;
    let mut decoder = reader(&bytes)?.into_decoder().map_err(|e| e.to_string())?;
    let exif = decoder
        .exif_metadata()
        .ok()
        .flatten()
        .map(|e| Exif::read(&e))
        .unwrap_or_default();
    // All of it, so that a damaged file is refused now.
    let decoded = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let (w, h) = (decoded.width(), decoded.height());
    let own = |ext| NewImage::new(ext, bytes.clone());
    let (image, dpi, turn) = match format {
        ImageFormat::Png => (own("png"), png_dpi(&bytes), Turn::default()),
        ImageFormat::Gif => (own("gif"), None, Turn::default()),
        ImageFormat::Jpeg => (own("jpg"), exif.dpi.or(jpeg_dpi(&bytes)), exif.turn()),
        ImageFormat::WebP => {
            let pixels = Pixels {
                width: w,
                height: h,
                rgba: decoded.into_rgba8().into_raw(),
            };
            let png = with_resolution(pixels.png(true)?, WEBP_PER_METER);
            let dpi = f64::from(WEBP_PER_METER) * 0.0254;
            (NewImage::new("png", png), Some((dpi, dpi)), Turn::default())
        }
        _ => return Err("it isn't a PNG, JPEG, GIF, SVG or WebP picture".to_owned()),
    };
    let (across, down) = dpi.unwrap_or((DEFAULT_DPI, DEFAULT_DPI));
    Ok(Insert {
        piece: Piece::whole(Media::New(image), None),
        kind: "Picture",
        size: (emu(f64::from(w), across), emu(f64::from(h), down)),
        turn,
    })
}

fn insert_svg(bytes: Vec<u8>, svg: &DrawSvg<'_>) -> Result<Insert, String> {
    let (_, (w, h)) = svg(&bytes, 16)?;
    // Twice its size, for programs that show the PNG.
    let longest = (w.max(h) * 2.0).ceil().clamp(16.0, 4_096.0) as u32;
    let (pixels, _) = svg(&bytes, longest)?;
    let png = NewImage::new("png", pixels.png(true)?);
    let drawing = NewImage::new("svg", bytes);
    Ok(Insert {
        piece: Piece::whole(Media::New(png), Some(Media::New(drawing))),
        kind: "Graphic",
        size: (emu(w, DEFAULT_DPI), emu(h, DEFAULT_DPI)),
        turn: Turn::default(),
    })
}

fn emu(pixels: f64, dpi: f64) -> i64 {
    (pixels / dpi * EMU_PER_INCH).round().max(1.0) as i64
}

type Dpi = Option<(f64, f64)>;

fn some_dpi(across: f64, down: f64) -> Dpi {
    (across >= 1.0 && down >= 1.0).then_some((across, down))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

/// A PNG's `pHYs`.
fn png_dpi(bytes: &[u8]) -> Dpi {
    let mut at = 8;
    loop {
        let len = be32(bytes, at)? as usize;
        match bytes.get(at + 4..at + 8)? {
            b"pHYs" => {
                let per_meter = |n: u32| f64::from(n) * 0.0254;
                let (x, y) = (be32(bytes, at + 8)?, be32(bytes, at + 12)?);
                let meters = *bytes.get(at + 16)? == 1;
                return meters
                    .then(|| some_dpi(per_meter(x), per_meter(y)))
                    .flatten();
            }
            b"IDAT" | b"IEND" => return None,
            _ => at = at.checked_add(len)?.checked_add(12)?,
        }
    }
}

/// `png` saying how many pixels a meter has, after its header chunk.
pub(crate) fn with_resolution(mut png: Vec<u8>, per_meter: u32) -> Vec<u8> {
    let mut body = b"pHYs".to_vec();
    body.extend(per_meter.to_be_bytes());
    body.extend(per_meter.to_be_bytes());
    body.push(1);
    let mut chunk = 9u32.to_be_bytes().to_vec();
    chunk.extend(&body);
    chunk.extend(crc32(&body).to_be_bytes());
    // Signature 8, IHDR 8 + 13 + 4.
    if png.len() > 33 {
        png.splice(33..33, chunk);
    }
    png
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1))
        })
    })
}

/// A JPEG's JFIF density.
fn jpeg_dpi(bytes: &[u8]) -> Dpi {
    let mut at = 2;
    while *bytes.get(at)? == 0xFF {
        let marker = *bytes.get(at + 1)?;
        let len = usize::from(be16(bytes, at + 2)?);
        if marker == 0xE0 && bytes.get(at + 4..at + 9)? == b"JFIF\0" {
            let (x, y) = (be16(bytes, at + 12)?, be16(bytes, at + 14)?);
            let (x, y) = (f64::from(x), f64::from(y));
            return match *bytes.get(at + 11)? {
                1 => some_dpi(x, y),
                2 => some_dpi(x * 2.54, y * 2.54),
                _ => None,
            };
        }
        if marker == 0xDA || len < 2 {
            return None;
        }
        at += 2 + len;
    }
    None
}

/// What a camera wrote about a photo.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Exif {
    orientation: u16,
    dpi: Dpi,
}

impl Exif {
    /// Reads the first directory of `tiff` (what follows `Exif\0\0`).
    fn read(tiff: &[u8]) -> Exif {
        Self::parse(tiff).unwrap_or_default()
    }

    fn parse(t: &[u8]) -> Option<Exif> {
        let little = t.get(..2)? == b"II";
        let short = |at: usize| {
            let n = be16(t, at)?;
            Some(if little { n.swap_bytes() } else { n })
        };
        let long = |at: usize| {
            let n = be32(t, at)?;
            Some(if little { n.swap_bytes() } else { n })
        };
        let ratio = |at: usize| {
            let at = long(at)? as usize;
            let (n, d) = (long(at)?, long(at.checked_add(4)?)?);
            (d != 0).then(|| f64::from(n) / f64::from(d))
        };
        let start = long(4)? as usize;
        let (mut orientation, mut x, mut y, mut unit) = (1, None, None, 2);
        for i in 0..usize::from(short(start)?) {
            let at = start.checked_add(2 + i * 12)?;
            let Some(tag) = short(at) else { break };
            match tag {
                0x0112 => orientation = short(at + 8)?,
                0x011A => x = ratio(at + 8),
                0x011B => y = ratio(at + 8),
                0x0128 => unit = short(at + 8)?,
                _ => {}
            }
        }
        let scale = match unit {
            3 => 2.54,
            _ => 1.0,
        };
        let dpi = x.zip(y).and_then(|(x, y)| some_dpi(x * scale, y * scale));
        Some(Exif { orientation, dpi })
    }

    fn turn(&self) -> Turn {
        // As Excel writes each.
        let turn = |degrees, flip_h, flip_v| Turn {
            degrees,
            flip_h,
            flip_v,
        };
        match self.orientation {
            2 => turn(0.0, true, false),
            3 => turn(180.0, false, false),
            4 => turn(0.0, false, true),
            5 => turn(90.0, false, true),
            6 => turn(90.0, false, false),
            7 => turn(270.0, false, true),
            8 => turn(270.0, false, false),
            _ => Turn::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn no_svg(_: &[u8], _: u32) -> Result<(Pixels, (f64, f64)), String> {
        Err("no SVG here".to_owned())
    }

    /// Red on the left half, see-through green on the right.
    fn halves(width: u32, height: u32) -> Pixels {
        let rgba = (0..height)
            .flat_map(|_| 0..width)
            .flat_map(|x| {
                if x < width / 2 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 0]
                }
            })
            .collect();
        Pixels {
            width,
            height,
            rgba,
        }
    }

    fn pixel(p: &Pixels, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * p.width + x) * 4) as usize;
        [p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]
    }

    #[test]
    fn shrinks_without_mixing_in_what_is_transparent() {
        let png = ok(halves(30, 10).png(false));
        let s = ok(shown(&png, [0.0; 4], 10, &no_svg));
        assert_eq!((s.pixels.width, s.pixels.height, s.natural), (10, 3, 30));
        assert_eq!(pixel(&s.pixels, 0, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&s.pixels, 9, 1)[3], 0);
        // Half red, half nothing: red still, half there.
        let s = ok(shown(&png, [0.0; 4], 3, &no_svg));
        assert_eq!(pixel(&s.pixels, 1, 0), [255, 0, 0, 128]);
    }

    #[test]
    fn crops_and_pads_and_never_enlarges() {
        let png = ok(halves(30, 10).png(true));
        // The right half.
        let s = ok(shown(&png, [0.5, 0.0, 0.0, 0.0], 1000, &no_svg));
        assert_eq!((s.pixels.width, s.pixels.height, s.natural), (15, 10, 15));
        assert_eq!(pixel(&s.pixels, 0, 0)[3], 0);
        // Cut less than nothing: room around it.
        let s = ok(shown(&png, [-0.5, 0.0, 0.0, 0.0], 1000, &no_svg));
        assert_eq!((s.pixels.width, s.pixels.height), (45, 10));
        assert_eq!(pixel(&s.pixels, 0, 0)[3], 0);
        assert_eq!(pixel(&s.pixels, 16, 0), [255, 0, 0, 255]);
        // Opaque images take the same way.
        let jpeg = jpeg(30, 10);
        let s = ok(shown(&jpeg, [0.0; 4], 15, &no_svg));
        assert_eq!((s.pixels.width, s.pixels.height), (15, 5));
        assert_eq!(pixel(&s.pixels, 3, 3)[3], 255);
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let gray = vec![128u8; (width * height * 3) as usize];
        ok(image::codecs::jpeg::JpegEncoder::new(&mut out).write_image(
            &gray,
            width,
            height,
            ExtendedColorType::Rgb8,
        ));
        out
    }

    /// A JPEG with an Exif block: orientation, and 300 dpi.
    fn photo(orientation: u16) -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0\x04\0".to_vec();
        let entry = |tag: u16, kind: u16, value: u32| {
            let mut e = tag.to_le_bytes().to_vec();
            e.extend(kind.to_le_bytes());
            e.extend(1u32.to_le_bytes());
            e.extend(value.to_le_bytes());
            e
        };
        tiff.extend(entry(0x0112, 3, orientation.into()));
        tiff.extend(entry(0x011A, 5, 62));
        tiff.extend(entry(0x011B, 5, 62));
        tiff.extend(entry(0x0128, 3, 2));
        tiff.extend(0u32.to_le_bytes());
        assert_eq!(tiff.len(), 62);
        tiff.extend(300u32.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        let mut block = b"Exif\0\0".to_vec();
        block.extend(tiff);
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend(u16::try_from(block.len() + 2).unwrap_or(0).to_be_bytes());
        out.extend(block);
        // Without the JFIF block the encoder wrote.
        let plain = jpeg(30, 10);
        let jfif = 4 + usize::from(be16(&plain, 4).unwrap_or(0)) - 2;
        out.extend(&plain[jfif + 2..]);
        out
    }

    #[test]
    fn photos_keep_their_bytes_and_are_turned() {
        let bytes = photo(6);
        let p = ok(insert(bytes.clone(), &no_svg));
        let Media::New(image) = &p.piece.image else {
            panic!("not new")
        };
        assert_eq!((image.ext, &image.bytes), ("jpg", &bytes));
        assert_eq!(p.turn.degrees, 90.0);
        // 30 × 10 pixels at 300 dpi.
        assert_eq!(p.size, (91_440, 30_480));
        assert!(p.turn.sideways());
    }

    #[test]
    fn pngs_say_their_resolution() {
        let plain = ok(halves(192, 96).png(true));
        let p = ok(insert(plain.clone(), &no_svg));
        assert_eq!(p.size, (1_828_800, 914_400));
        // 192 dpi.
        let p = ok(insert(with_resolution(plain, 7_559), &no_svg));
        assert!((p.size.0 - 914_400).abs() < 100, "{:?}", p.size);
        assert_eq!(p.kind, "Picture");
    }

    #[test]
    fn webp_becomes_a_png_at_72_dpi() {
        let mut webp = Vec::new();
        ok(
            image::codecs::webp::WebPEncoder::new_lossless(&mut webp).write_image(
                &halves(200, 120).rgba,
                200,
                120,
                ExtendedColorType::Rgba8,
            ),
        );
        let p = ok(insert(webp, &no_svg));
        let Media::New(image) = &p.piece.image else {
            panic!("not new")
        };
        assert_eq!(image.ext, "png");
        assert_eq!(
            png_dpi(&image.bytes).map(|d| d.0.round()),
            Some(72.0),
            "the PNG says so"
        );
        // Excel: 200.05 × 120.03 pt.
        let pt = |emu: i64| (emu as f64 / 12_700.0 * 100.0).round() / 100.0;
        assert_eq!((pt(p.size.0), pt(p.size.1)), (200.05, 120.03));
        assert_eq!(
            pixel(
                &ok(shown(&image.bytes, [0.0; 4], 200, &no_svg)).pixels,
                5,
                5
            )[0],
            255
        );
    }

    #[test]
    fn svg_goes_with_a_png_of_it() {
        let text = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
        let draw = |_: &[u8], longest: u32| Ok((halves(longest, longest / 2), (200.0, 100.0)));
        let p = ok(insert(text.clone(), &draw));
        assert_eq!((p.kind, p.size), ("Graphic", (1_905_000, 952_500)));
        let Some(Media::New(svg)) = &p.piece.svg else {
            panic!("no SVG")
        };
        assert_eq!((svg.ext, &svg.bytes), ("svg", &text));
        let s = ok(shown(&text, [0.5, 0.0, 0.0, 0.0], 100, &draw));
        assert_eq!(s.pixels.width, 100);
    }

    #[test]
    fn refuses_what_is_no_picture() {
        for bytes in [
            &b"hello"[..],
            &[],
            &[0x89, b'P', b'N', b'G'],
            b"<html></html>",
        ] {
            assert!(insert(bytes.to_vec(), &no_svg).is_err());
            assert!(shown(bytes, [0.0; 4], 10, &no_svg).is_err());
        }
        // Damaged halfway.
        let png = ok(halves(100, 100).png(true));
        assert!(insert(png[..png.len() / 2].to_vec(), &no_svg).is_err());
    }
}
