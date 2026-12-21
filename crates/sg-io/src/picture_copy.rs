//! Pictures on the clipboard, for other programs: copied ones drawn as one
//! image, as they lie on the sheet, and the bitmap formats Windows
//! programs trade them in. Worker threads only.

use std::io::Cursor;

use image::codecs::bmp::BmpDecoder;
use image::{DynamicImage, ImageDecoder};
use sg_calc::drawing::{Drawn, Frame, Media, Turn};

use crate::picture::{DrawSvg, Insert, Pixels, cropped, insert, shown, with_resolution};

const EMU_PER_METER: f64 = 36_000_000.0;
/// Pixels per EMU at 96 dpi: copies have at least this many.
const SCREEN: f64 = 1.0 / 9_525.0;
/// The longest side of a copy, in pixels.
const LONGEST: u32 = 4_096;

/// What is copied, drawn: `pixels`, and how many of them a meter has.
pub struct Drawing {
    pub pixels: Pixels,
    pub per_meter: u32,
}

impl Drawing {
    /// As a PNG that says how large it is.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        Ok(with_resolution(self.pixels.png(true)?, self.per_meter))
    }

    /// As a `CF_DIB`: 24 bits, on white, for programs that take no PNG.
    pub fn dib(&self) -> Vec<u8> {
        let (w, h) = (self.pixels.width, self.pixels.height);
        let stride = (w as usize * 3).next_multiple_of(4);
        let size = stride * h as usize;
        let mut out = Vec::with_capacity(40 + size);
        let mut word = |n: u32| out.extend(n.to_le_bytes());
        word(40);
        word(w);
        word(h);
        // One plane, 24 bits a pixel; not compressed.
        word(1 | 24 << 16);
        word(0);
        word(u32::try_from(size).unwrap_or(0));
        word(self.per_meter);
        word(self.per_meter);
        word(0);
        word(0);
        // From the bottom row up, blue first.
        for row in self.pixels.rgba.chunks_exact((w as usize * 4).max(1)).rev() {
            let start = out.len();
            for p in row.as_chunks::<4>().0 {
                let a = u32::from(p[3]);
                let on_white = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
                out.extend([on_white(p[2]), on_white(p[1]), on_white(p[0])]);
            }
            out.resize(start + stride, 0);
        }
        out
    }
}

/// One image of what is copied, read.
struct Layer {
    /// Its object's frame and turn, then its own inside that.
    outer: (Frame, Turn),
    inner: ([f64; 4], Turn),
    pixels: Pixels,
}

/// (`x`, `y`) around (`cx`, `cy`) with `turn` taken out.
fn unturned((x, y): (f64, f64), (cx, cy): (f64, f64), turn: &Turn) -> (f64, f64) {
    let (dx, dy) = (x - cx, y - cy);
    let (sin, cos) = match turn.degrees.rem_euclid(360.0) {
        // Exact, so that no pixel is blurred.
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        d => d.to_radians().sin_cos(),
    };
    let (mut u, mut v) = (dx * cos + dy * sin, dy * cos - dx * sin);
    if turn.flip_h {
        u = -u;
    }
    if turn.flip_v {
        v = -v;
    }
    (cx + u, cy + v)
}

/// The box `frame` fills once turned.
fn bounds(frame: &Frame, turn: &Turn) -> [f64; 4] {
    let (w, h) = (frame.w as f64, frame.h as f64);
    let (cx, cy) = (frame.x as f64 + w / 2.0, frame.y as f64 + h / 2.0);
    let (sin, cos) = match turn.degrees.rem_euclid(180.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        d => d.to_radians().sin_cos(),
    };
    let (tw, th) = (
        (w * cos).abs() + (h * sin).abs(),
        (w * sin).abs() + (h * cos).abs(),
    );
    [cx - tw / 2.0, cy - th / 2.0, cx + tw / 2.0, cy + th / 2.0]
}

impl Layer {
    /// The color at (`x`, `y`) of the sheet, its channels times alpha.
    fn at(&self, x: f64, y: f64) -> [f32; 4] {
        let (f, turn) = &self.outer;
        let (w, h) = (f.w as f64, f.h as f64);
        let middle = (f.x as f64 + w / 2.0, f.y as f64 + h / 2.0);
        let p = unturned((x, y), middle, turn);
        let ([left, top, pw, ph], turn) = &self.inner;
        let (left, top) = (f.x as f64 + left * w, f.y as f64 + top * h);
        let (pw, ph) = ((pw * w).max(1.0), (ph * h).max(1.0));
        let p = unturned(p, (left + pw / 2.0, top + ph / 2.0), turn);
        let (u, v) = ((p.0 - left) / pw, (p.1 - top) / ph);
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return [0.0; 4];
        }
        // Between the four nearest pixels' middles.
        let (iw, ih) = (self.pixels.width, self.pixels.height);
        let (fx, fy) = (u * f64::from(iw) - 0.5, v * f64::from(ih) - 0.5);
        let mut out = [0.0f32; 4];
        for (px, sx) in [
            (fx.floor(), 1.0 - fx.rem_euclid(1.0)),
            (fx.floor() + 1.0, fx.rem_euclid(1.0)),
        ] {
            for (py, sy) in [
                (fy.floor(), 1.0 - fy.rem_euclid(1.0)),
                (fy.floor() + 1.0, fy.rem_euclid(1.0)),
            ] {
                let share = (sx * sy) as f32;
                let px = px.clamp(0.0, f64::from(iw - 1)) as usize;
                let py = py.clamp(0.0, f64::from(ih - 1)) as usize;
                let at = (py * iw as usize + px) * 4;
                let Some(c) = self.pixels.rgba.get(at..at + 4) else {
                    continue;
                };
                let alpha = f32::from(c[3]) / 255.0 * share;
                for (to, from) in out.iter_mut().zip(&c[..3]) {
                    *to += f32::from(*from) * alpha;
                }
                out[3] += alpha;
            }
        }
        out
    }
}

/// `pictures` (the lowest first, each with its frame before turning) as
/// one image; `read` gives an image's bytes.
pub fn drawing(
    pictures: &[(Drawn, Frame)],
    read: &dyn Fn(&Media) -> Result<Vec<u8>, String>,
    svg: &DrawSvg<'_>,
) -> Result<Drawing, String> {
    let mut all = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (d, f) in pictures {
        let b = bounds(f, &d.turn);
        all = [
            all[0].min(b[0]),
            all[1].min(b[1]),
            all[2].max(b[2]),
            all[3].max(b[3]),
        ];
    }
    let (w, h) = (all[2] - all[0], all[3] - all[1]);
    if !(w >= 1.0 && h >= 1.0) {
        return Err("there is nothing to draw".to_owned());
    }
    // As sharp as the sharpest of them, within reason.
    let mut density = SCREEN;
    let mut layers = Vec::new();
    for (d, f) in pictures {
        for piece in d.pieces.iter() {
            let side = (piece.frame[2] * f.w as f64).max(piece.frame[3] * f.h as f64);
            // A drawing has any size: twice the screen's.
            let asked = (side * SCREEN * 2.0).ceil().clamp(1.0, f64::from(LONGEST)) as u32;
            let drawn = piece.svg.as_ref().and_then(|m| {
                let bytes = read(m).ok()?;
                shown(&bytes, piece.crop, asked, svg).ok()
            });
            let shown = match drawn {
                Some(s) => s,
                None => shown(&read(&piece.image)?, piece.crop, LONGEST, svg)?,
            };
            let longest = shown.pixels.width.max(shown.pixels.height);
            density = density.max(f64::from(longest) / side.max(1.0));
            layers.push(Layer {
                outer: (*f, d.turn),
                inner: (piece.frame, piece.turn),
                pixels: shown.pixels,
            });
        }
    }
    let scale = density.min(f64::from(LONGEST) / w.max(h));
    for l in &mut layers {
        // Averaged down first when much larger than it is drawn.
        let side = (l.inner.0[2] * l.outer.0.w as f64).max(l.inner.0[3] * l.outer.0.h as f64);
        let need = (side * scale).ceil().max(1.0) as u32;
        let p = &l.pixels;
        if p.width.max(p.height) > need + need / 4 {
            l.pixels = cropped((&p.rgba, 4, p.width, p.height), [0.0; 4], need);
        }
    }
    let side = |n: f64| (n * scale).round().clamp(1.0, f64::from(LONGEST)) as u32;
    let (pw, ph) = (side(w), side(h));
    let mut rgba = Vec::with_capacity(pw as usize * ph as usize * 4);
    for row in 0..ph {
        let y = all[1] + (f64::from(row) + 0.5) * h / f64::from(ph);
        for col in 0..pw {
            let x = all[0] + (f64::from(col) + 0.5) * w / f64::from(pw);
            let mut c = [0.0f32; 4];
            for l in &layers {
                let over = l.at(x, y);
                for (to, from) in c.iter_mut().zip(&over) {
                    *to = from + *to * (1.0 - over[3]);
                }
            }
            let byte = |n: f32| n.round().clamp(0.0, 255.0) as u8;
            let color = |n: f32| if c[3] > 0.0 { byte(n / c[3]) } else { 0 };
            rgba.extend([color(c[0]), color(c[1]), color(c[2]), byte(c[3] * 255.0)]);
        }
    }
    Ok(Drawing {
        pixels: Pixels {
            width: pw,
            height: ph,
            rgba,
        },
        per_meter: (scale * EMU_PER_METER).round().max(1.0) as u32,
    })
}

/// A `CF_DIB` off the clipboard, ready to insert.
pub fn insert_dib(dib: &[u8]) -> Result<Insert, String> {
    let decoder =
        BmpDecoder::new_without_file_header(Cursor::new(dib)).map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 1 << 28 {
        return Err("the picture on the clipboard is too large".to_owned());
    }
    let decoded = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let mut rgba = decoded.into_rgba8().into_raw();
    // Many programs leave the fourth byte 0 and mean "opaque".
    if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        for p in rgba.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
    }
    let pixels = Pixels {
        width,
        height,
        rgba,
    };
    let per_meter = dib
        .get(24..28)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut png = pixels.png(true)?;
    if (100..1_000_000).contains(&per_meter) {
        png = with_resolution(png, per_meter);
    }
    insert(png, &|_, _| Err("not a drawing".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sg_calc::drawing::{Anchor, NewImage, Piece};

    fn ok<T>(r: Result<T, String>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn no_svg(_: &[u8], _: u32) -> Result<(Pixels, (f64, f64)), String> {
        Err("none".to_owned())
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const NONE: [u8; 4] = [0, 0, 0, 0];

    /// Red beside blue, 2 × 1 pixels, on `frame`.
    fn pair(frame: Frame, turn: Turn) -> (Drawn, Frame) {
        let pixels = Pixels {
            width: 2,
            height: 1,
            rgba: [RED, BLUE].concat(),
        };
        let image = Media::New(NewImage::new("png", ok(pixels.png(true))));
        let d = Drawn::picture(
            "p",
            Anchor::Absolute(frame),
            turn,
            Piece::whole(image, None),
        );
        (d, frame)
    }

    fn drawn(pictures: &[(Drawn, Frame)]) -> Drawing {
        let read = |m: &Media| match m {
            Media::New(i) => Ok(i.bytes.clone()),
            Media::Part(p) => Err(p.to_string()),
        };
        ok(drawing(pictures, &read, &no_svg))
    }

    fn frame(x: i64, y: i64, w: i64, h: i64) -> Frame {
        let px = 9_525;
        Frame {
            x: x * px,
            y: y * px,
            w: w * px,
            h: h * px,
        }
    }

    fn pixel(d: &Drawing, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * d.pixels.width + x) * 4) as usize;
        let p = &d.pixels.rgba[at..at + 4];
        [p[0], p[1], p[2], p[3]]
    }

    #[test]
    fn a_copy_looks_as_it_does_on_the_sheet() {
        let d = drawn(&[pair(frame(5, 5, 2, 1), Turn::default())]);
        assert_eq!((d.pixels.width, d.pixels.height), (2, 1));
        assert_eq!(d.pixels.rgba, [RED, BLUE].concat());
        assert_eq!(d.per_meter, 3_780);
        // A quarter clockwise: the left side is on top.
        let quarter = Turn {
            degrees: 90.0,
            ..Turn::default()
        };
        let d = drawn(&[pair(frame(5, 5, 2, 1), quarter)]);
        assert_eq!((d.pixels.width, d.pixels.height), (1, 2));
        assert_eq!(d.pixels.rgba, [RED, BLUE].concat());
        let mirrored = Turn {
            flip_h: true,
            ..Turn::default()
        };
        let d = drawn(&[pair(frame(5, 5, 2, 1), mirrored)]);
        assert_eq!(d.pixels.rgba, [BLUE, RED].concat());
    }

    #[test]
    fn several_lie_as_on_the_sheet() {
        let d = drawn(&[
            pair(frame(0, 0, 2, 1), Turn::default()),
            pair(frame(1, 2, 2, 1), Turn::default()),
        ]);
        assert_eq!((d.pixels.width, d.pixels.height), (3, 3));
        assert_eq!(pixel(&d, 0, 0), RED);
        assert_eq!(pixel(&d, 0, 1), NONE);
        assert_eq!(pixel(&d, 2, 2), BLUE);
    }

    #[test]
    fn bitmaps_come_back_with_their_size() {
        // Shown at half its resolution: 192 dpi.
        let big = Pixels {
            width: 5,
            height: 3,
            rgba: RED.repeat(15),
        };
        let image = Media::New(NewImage::new("png", ok(big.png(true))));
        let f = Frame {
            x: 0,
            y: 0,
            w: 5 * 4_762,
            h: 3 * 4_762,
        };
        let d = Drawn::picture(
            "p",
            Anchor::Absolute(f),
            Turn::default(),
            Piece::whole(image, None),
        );
        let d = drawn(&[(d, f)]);
        assert_eq!((d.pixels.width, d.pixels.height), (5, 3));
        let back = ok(insert_dib(&d.dib()));
        for (got, want) in [(back.size.0, f.w), (back.size.1, f.h)] {
            assert!((got - want).abs() < 20, "{got} {want}");
        }
        let Media::New(image) = &back.piece.image else {
            panic!("not new")
        };
        let again = ok(shown(&image.bytes, [0.0; 4], 100, &no_svg));
        assert_eq!(again.pixels, big);
        assert!(insert_dib(b"nothing").is_err());
        // The PNG says the same size.
        let png = ok(insert(ok(d.png()), &no_svg));
        assert!((png.size.0 - f.w).abs() < 20);
    }
}
