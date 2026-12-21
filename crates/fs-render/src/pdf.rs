//! Writes pages of display items ([`crate::scene::Item`]) as a PDF, and
//! measures texts in the fonts it writes them with. No window is needed, so
//! it runs on a worker thread.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use fontdb::{Database, Family, Query, Source, Stretch, Style, Weight};
use krilla::Document;
use krilla::SerializeSettings;
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Point, Rect as PdfRect, Size, Transform};
use krilla::image::Image;
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{
    Fill, FillRule, LineCap, LineJoin, LinearGradient, SpreadMethod, Stop, Stroke, StrokeDash,
};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph, TextDirection};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use crate::print::paper_color;
use crate::scene::{Align, DEFAULT_FONT_SIZE, Item, Pen, Rect, Role, Seg};

/// A font by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FontName {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

/// Fonts for characters a cell's own doesn't have, the likeliest first.
const FALLBACKS: [&str; 12] = [
    "Calibri",
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Microsoft JhengHei",
    "Leelawadee UI",
    "Nirmala UI",
    "Ebrima",
    "Cambria Math",
];

/// Ends of family names that are weights or widths of a family.
const STYLES: [(&str, u16, Stretch); 8] = [
    (" Light", 300, Stretch::Normal),
    (" Semilight", 350, Stretch::Normal),
    (" SemiLight", 350, Stretch::Normal),
    (" Semibold", 600, Stretch::Normal),
    (" SemiBold", 600, Stretch::Normal),
    (" Black", 900, Stretch::Normal),
    (" Narrow", 400, Stretch::Condensed),
    (" Condensed", 400, Stretch::Condensed),
];

/// A glyph and how far the next one is, in ems.
type Advance = (u32, f32);

/// A font file in use.
struct Loaded {
    data: Arc<Vec<u8>>,
    index: u32,
    font: Font,
    /// Below the baseline, in ems.
    descent: f32,
    /// It has no bold or italic of its own: they are made.
    bolder: bool,
    slanted: bool,
    known: Mutex<HashMap<char, Option<Advance>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Loaded {
    fn glyph(&self, c: char) -> Option<Advance> {
        *lock(&self.known).entry(c).or_insert_with(|| {
            let font = FontRef::from_index(&self.data, self.index).ok()?;
            let id = font.charmap().map(c)?;
            let size = skrifa::instance::Size::unscaled();
            let metrics = font.glyph_metrics(size, skrifa::instance::LocationRef::default());
            let wide = metrics.advance_width(id)?;
            Some((id.to_u32(), wide / self.font.units_per_em().max(1.0)))
        })
    }
}

/// The fonts Windows has.
pub struct Fonts {
    db: Database,
    loaded: Mutex<HashMap<FontName, Option<Arc<Loaded>>>>,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts").finish_non_exhaustive()
    }
}

impl Fonts {
    /// The installed ones, listed when first asked for (some 100 ms: on a
    /// worker, please).
    pub fn system() -> &'static Fonts {
        static FONTS: OnceLock<Fonts> = OnceLock::new();
        FONTS.get_or_init(|| {
            let mut db = Database::new();
            db.load_system_fonts();
            Fonts {
                db,
                loaded: Mutex::default(),
            }
        })
    }

    fn find(&self, name: &FontName) -> Option<(fontdb::ID, u16)> {
        let style = if name.italic {
            Style::Italic
        } else {
            Style::Normal
        };
        let ask = |family: &str, weight: u16, stretch: Stretch| {
            let id = self.db.query(&Query {
                families: &[Family::Name(family)],
                weight: Weight(weight),
                stretch,
                style,
            })?;
            Some((id, weight))
        };
        let usual = if name.bold { 700 } else { 400 };
        ask(&name.family, usual, Stretch::Normal).or_else(|| {
            STYLES.iter().find_map(|(end, weight, stretch)| {
                let family = name.family.strip_suffix(end)?;
                let weight = if name.bold {
                    (*weight).max(700)
                } else {
                    *weight
                };
                ask(family, weight, *stretch)
            })
        })
    }

    fn load(&self, name: &FontName) -> Option<Arc<Loaded>> {
        if let Some(known) = lock(&self.loaded).get(name) {
            return known.clone();
        }
        let loaded = self.find(name).and_then(|(id, weight)| {
            let face = self.db.face(id)?;
            let data = match &face.source {
                Source::File(path) => Arc::new(std::fs::read(path).ok()?),
                Source::Binary(data) | Source::SharedFile(_, data) => {
                    Arc::new(data.as_ref().as_ref().to_vec())
                }
            };
            let font = Font::new(data.clone().into(), face.index)?;
            let own = FontRef::from_index(&data, face.index).ok()?;
            Some(Arc::new(Loaded {
                descent: descent(&own),
                bolder: weight >= 600 && face.weight.0 < 600,
                slanted: name.italic && face.style == Style::Normal,
                index: face.index,
                data,
                font,
                known: Mutex::default(),
            }))
        });
        lock(&self.loaded).insert(name.clone(), loaded.clone());
        loaded
    }

    /// `name`'s font, or the one that stands in for it (Calibri, as on the
    /// screen).
    fn font(&self, name: &FontName) -> Option<Arc<Loaded>> {
        self.load(name).or_else(|| {
            FALLBACKS.iter().find_map(|family| {
                self.load(&FontName {
                    family: (*family).to_owned(),
                    ..name.clone()
                })
            })
        })
    }

    /// The font that has `c`: `first`, if it does.
    fn font_for(&self, name: &FontName, first: &Arc<Loaded>, c: char) -> Option<Arc<Loaded>> {
        if first.glyph(c).is_some() {
            return Some(first.clone());
        }
        FALLBACKS.iter().find_map(|family| {
            let other = self.load(&FontName {
                family: (*family).to_owned(),
                ..name.clone()
            })?;
            other.glyph(c).map(|_| other)
        })
    }

    /// How wide `text` is in `name` at `size`.
    pub fn width(&self, name: &FontName, size: f64, text: &str) -> f64 {
        let Some(font) = self.font(name) else {
            return size * 0.5 * text.chars().count() as f64;
        };
        if is_complex(text) {
            let shaped = self.pieces(name, &font, text);
            return shaped.iter().map(|p| f64::from(p.width)).sum::<f64>() * size;
        }
        let ems: f64 = text
            .chars()
            .map(|c| {
                let glyph = font
                    .glyph(c)
                    .or_else(|| self.font_for(name, &font, c)?.glyph(c));
                glyph.map_or(0.0, |(_, w)| f64::from(w))
            })
            .sum();
        ems * size
    }

    /// `text` in stretches of one font.
    fn pieces(&self, name: &FontName, first: &Arc<Loaded>, text: &str) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        for (at, c) in text.char_indices() {
            if c.is_control() {
                continue;
            }
            let end = at + c.len_utf8();
            let font = self
                .font_for(name, first, c)
                .unwrap_or_else(|| first.clone());
            let (id, wide) = font.glyph(c).unwrap_or((0, 0.5));
            let glyph = |from: usize| {
                KrillaGlyph::new(
                    GlyphId::new(id),
                    wide,
                    0.0,
                    0.0,
                    0.0,
                    at - from..end - from,
                    None,
                )
            };
            match out.last_mut() {
                Some(p) if Arc::ptr_eq(&p.font, &font) && p.range.end == at => {
                    p.glyphs.push(glyph(p.range.start));
                    p.range.end = end;
                    p.width += wide;
                }
                _ => out.push(Piece {
                    glyphs: vec![glyph(at)],
                    range: at..end,
                    width: wide,
                    font,
                }),
            }
        }
        out
    }
}

/// How far a font goes below the baseline, as DirectWrite takes it.
fn descent(font: &FontRef<'_>) -> f32 {
    let upem = font
        .head()
        .map_or(2048.0, |h| f32::from(h.units_per_em()))
        .max(1.0);
    let hhea = font.hhea().map(|h| -f32::from(h.descender().to_i16()));
    let units = match font.os2() {
        // USE_TYPO_METRICS.
        Ok(os2) if os2.fs_selection().bits() & (1 << 7) != 0 => -f32::from(os2.s_typo_descender()),
        Ok(os2) if os2.us_win_descent() != 0 => f32::from(os2.us_win_descent()),
        _ => hhea.unwrap_or(0.25 * upem),
    };
    units / upem
}

/// Characters that change with those around them, or go right to left.
fn is_complex(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(u32::from(c),
            0x0300..=0x036f | 0x0590..=0x08ff | 0x0900..=0x0dff | 0x0e31 | 0x0e34..=0x0e3a
            | 0x0e47..=0x0e4e | 0x0f00..=0x109f | 0x1780..=0x17ff | 0x200c..=0x200f
            | 0xfb1d..=0xfdff | 0xfe70..=0xfefc)
    })
}

struct Piece {
    font: Arc<Loaded>,
    glyphs: Vec<KrillaGlyph>,
    range: Range<usize>,
    /// In ems.
    width: f32,
}

/// An image to put on a page.
#[derive(Debug, Clone)]
pub enum Picture {
    Jpeg(Vec<u8>),
    Png(Vec<u8>),
    /// 8-bit RGBA.
    Pixels {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

/// A PDF being written, page by page.
pub struct Pdf<'a> {
    document: Document,
    fonts: &'static Fonts,
    /// The image at an address of an [`Item::Image`].
    pictures: &'a mut dyn FnMut(&str) -> Option<Picture>,
    images: HashMap<Arc<str>, Option<Image>>,
}

fn color(rgb: u32) -> rgb::Color {
    // Each part is a byte.
    rgb::Color::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn share(v: f32) -> NormalizedF32 {
    NormalizedF32::new(v.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}

fn fill_of(role: Role) -> Fill {
    let (rgb, opacity) = paper_color(role);
    Fill {
        paint: color(rgb).into(),
        opacity: share(opacity),
        rule: FillRule::NonZero,
    }
}

fn stroke_of(role: Role, width: f64, dash: &[f64], round: bool) -> Stroke {
    let (rgb, opacity) = paper_color(role);
    Stroke {
        paint: color(rgb).into(),
        width: width as f32,
        opacity: share(opacity),
        line_cap: if round { LineCap::Round } else { LineCap::Butt },
        line_join: if round {
            LineJoin::Round
        } else {
            LineJoin::Miter
        },
        dash: (!dash.is_empty()).then(|| StrokeDash {
            array: dash.iter().map(|d| *d as f32).collect(),
            offset: 0.0,
        }),
        ..Stroke::default()
    }
}

fn rect_path(r: &Rect) -> Option<Path> {
    let rect = PdfRect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
        .filter(|_| r.w > 0.0 && r.h > 0.0)?;
    let mut path = PathBuilder::new();
    path.push_rect(rect);
    path.finish()
}

fn segments_path(segments: &[[f64; 4]]) -> Option<Path> {
    let mut path = PathBuilder::new();
    for [x0, y0, x1, y1] in segments {
        path.move_to(*x0 as f32, *y0 as f32);
        path.line_to(*x1 as f32, *y1 as f32);
    }
    path.finish()
}

/// The pieces of an [`Item::Path`].
fn shape_path(pieces: &[Seg]) -> Option<Path> {
    let mut path = PathBuilder::new();
    let mut open = false;
    for seg in pieces {
        match *seg {
            Seg::Move(x, y) => {
                path.move_to(x, y);
                open = true;
            }
            Seg::Line(x, y) if open => path.line_to(x, y),
            Seg::Line(x, y) => {
                path.move_to(x, y);
                open = true;
            }
            Seg::Curve([a, b, c, d, x, y]) => {
                if !open {
                    path.move_to(a, b);
                    open = true;
                }
                path.cubic_to(a, b, c, d, x, y);
            }
            Seg::Arc { x, y, r, from, to } => {
                let at = |angle: f32| (x + r * angle.cos(), y + r * angle.sin());
                let (sx, sy) = at(from);
                if open {
                    path.line_to(sx, sy);
                } else {
                    path.move_to(sx, sy);
                    open = true;
                }
                // Quarter turns or less, each a curve.
                let steps = ((to - from).abs() / std::f32::consts::FRAC_PI_2)
                    .ceil()
                    .max(1.0);
                let step = (to - from) / steps;
                let pull = 4.0 / 3.0 * (step / 4.0).tan() * r;
                let mut angle = from;
                for _ in 0..steps as u32 {
                    let next = angle + step;
                    let ((x0, y0), (x1, y1)) = (at(angle), at(next));
                    path.cubic_to(
                        x0 - pull * angle.sin(),
                        y0 + pull * angle.cos(),
                        x1 + pull * next.sin(),
                        y1 - pull * next.cos(),
                        x1,
                        y1,
                    );
                    angle = next;
                }
            }
            Seg::Rect([x, y, w, h]) => {
                if let Some(r) = PdfRect::from_xywh(x, y, w.max(0.0), h.max(0.0)) {
                    path.push_rect(r);
                }
                open = false;
            }
            Seg::Close => {
                path.close();
                open = false;
            }
        }
    }
    path.finish()
}

/// What an opened clip or turn needs when it closes.
struct Open {
    /// States of the surface to take back.
    pops: usize,
    /// What could be seen before: `None` when anything may (inside a turn).
    seen: Option<Rect>,
    hidden: bool,
}

struct Page<'p, 'a, 'b> {
    surface: Surface<'p>,
    pdf: PageContext<'a, 'b>,
}

/// The document's parts a page draws with.
struct PageContext<'a, 'b> {
    fonts: &'static Fonts,
    names: &'b [FontName],
    pictures: &'b mut (dyn FnMut(&str) -> Option<Picture> + 'a),
    images: &'b mut HashMap<Arc<str>, Option<Image>>,
}

impl<'a> Pdf<'a> {
    /// A document titled `title`, made by `creator` (the app's name).
    pub fn new(
        title: &str,
        creator: &str,
        pictures: &'a mut dyn FnMut(&str) -> Option<Picture>,
    ) -> Pdf<'a> {
        let mut document = Document::new_with(SerializeSettings {
            enable_tagging: false,
            ..SerializeSettings::default()
        });
        document.set_metadata(
            Metadata::new()
                .title(title.to_owned())
                .creator(creator.to_owned()),
        );
        Pdf {
            document,
            fonts: Fonts::system(),
            pictures,
            images: HashMap::new(),
        }
    }

    /// Adds a page of `width` by `height` points holding `items`, whose
    /// fonts are `names` by number.
    pub fn page(
        &mut self,
        (width, height): (f64, f64),
        items: &[Item],
        names: &[FontName],
    ) -> Result<(), String> {
        let settings =
            PageSettings::from_wh(width as f32, height as f32).ok_or("the paper has no size")?;
        let mut page = self.document.start_page_with(settings);
        {
            let mut drawing = Page {
                surface: page.surface(),
                pdf: PageContext {
                    fonts: self.fonts,
                    names,
                    pictures: &mut *self.pictures,
                    images: &mut self.images,
                },
            };
            drawing.draw(items, Some(Rect::new(0.0, 0.0, width, height)));
            drawing.surface.finish();
        }
        page.finish();
        Ok(())
    }

    /// The file.
    pub fn finish(self) -> Result<Vec<u8>, String> {
        self.document
            .finish()
            .map_err(|e| format!("the PDF couldn't be written ({e:?})"))
    }
}

impl Page<'_, '_, '_> {
    /// `seen`: the part of the items' plane that shows, if known.
    fn draw(&mut self, items: &[Item], mut seen: Option<Rect>) {
        let mut open: Vec<Open> = Vec::new();
        let mut hidden = false;
        for item in items {
            match item {
                Item::PushClip(r) => {
                    let now = match &seen {
                        Some(s) => s.intersect(r),
                        None => Some(*r).filter(|r| r.w > 0.0 && r.h > 0.0),
                    };
                    let path = now.filter(|_| !hidden).and_then(|_| rect_path(r));
                    open.push(Open {
                        pops: usize::from(path.is_some()),
                        seen,
                        hidden,
                    });
                    match path {
                        Some(path) => {
                            self.surface.push_clip_path(&path, &FillRule::NonZero);
                            if seen.is_some() {
                                seen = now;
                            }
                        }
                        None => hidden = true,
                    }
                    continue;
                }
                Item::PushRotate { x, y, degrees } => {
                    open.push(Open {
                        pops: usize::from(!hidden),
                        seen,
                        hidden,
                    });
                    if !hidden {
                        let turn =
                            Transform::from_rotate_at(-*degrees as f32, *x as f32, *y as f32);
                        self.surface.push_transform(&turn);
                    }
                    seen = None;
                    continue;
                }
                Item::PushFlip { x, y, h, v } => {
                    open.push(Open {
                        pops: usize::from(!hidden),
                        seen,
                        hidden,
                    });
                    if !hidden {
                        let side = |on: bool, at: f64| {
                            if on {
                                (-1.0, 2.0 * at as f32)
                            } else {
                                (1.0, 0.0)
                            }
                        };
                        let ((sx, tx), (sy, ty)) = (side(*h, *x), side(*v, *y));
                        let flip = Transform::from_row(sx, 0.0, 0.0, sy, tx, ty);
                        self.surface.push_transform(&flip);
                    }
                    seen = None;
                    continue;
                }
                Item::PopClip => {
                    if let Some(was) = open.pop() {
                        (0..was.pops).for_each(|_| self.surface.pop());
                        (seen, hidden) = (was.seen, was.hidden);
                    }
                    continue;
                }
                _ if hidden => continue,
                _ => {}
            }
            self.draw_one(item, seen.as_ref());
        }
        for was in open.into_iter().rev() {
            (0..was.pops).for_each(|_| self.surface.pop());
        }
    }

    fn fill(&mut self, path: Option<Path>, fill: Fill) {
        let Some(path) = path else { return };
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(fill));
        self.surface.draw_path(&path);
    }

    fn stroke(&mut self, path: Option<Path>, stroke: Stroke) {
        let Some(path) = path else { return };
        self.surface.set_fill(None);
        self.surface.set_stroke(Some(stroke));
        self.surface.draw_path(&path);
    }

    fn draw_one(&mut self, item: &Item, seen: Option<&Rect>) {
        let shows = |r: &Rect| seen.is_none_or(|s| s.intersect(r).is_some());
        match item {
            Item::Fill { rect, role } if shows(rect) => {
                self.fill(rect_path(rect), fill_of(*role));
            }
            Item::Fade {
                rect,
                role,
                leftward,
            } if shows(rect) => {
                let (rgb, _) = paper_color(*role);
                // Nearly white at its end, as Excel's bars are.
                let pale = |shift: u32| {
                    let c = (rgb >> shift) & 0xff;
                    (255 - (255 - c) * 12 / 100) << shift
                };
                let end = pale(16) | pale(8) | pale(0);
                let (x1, x2) = (rect.x as f32, rect.right() as f32);
                let (x1, x2) = if *leftward { (x2, x1) } else { (x1, x2) };
                let stop = |offset, rgb| Stop {
                    offset,
                    color: color(rgb).into(),
                    opacity: NormalizedF32::ONE,
                };
                let gradient = LinearGradient {
                    x1,
                    y1: rect.y as f32,
                    x2,
                    y2: rect.y as f32,
                    transform: Transform::identity(),
                    spread_method: SpreadMethod::Pad,
                    stops: vec![
                        stop(NormalizedF32::ZERO, rgb),
                        stop(NormalizedF32::ONE, end),
                    ],
                    anti_alias: false,
                };
                let fill = Fill {
                    paint: gradient.into(),
                    ..Fill::default()
                };
                self.fill(rect_path(rect), fill);
            }
            Item::Lines {
                role,
                width,
                segments,
            } => self.lines(segments, stroke_of(*role, *width, &[], false), seen),
            Item::Strokes {
                role,
                width,
                dash,
                segments,
            } => self.lines(segments, stroke_of(*role, *width, dash, false), seen),
            Item::Outline { rect, role, width } if shows(rect) => {
                let inner = Rect::new(
                    rect.x + width / 2.0,
                    rect.y + width / 2.0,
                    rect.w - width,
                    rect.h - width,
                );
                self.stroke(rect_path(&inner), stroke_of(*role, *width, &[], false));
            }
            Item::Path { path, fill, line } => {
                if let Some(role) = fill {
                    self.fill(shape_path(path), fill_of(*role));
                }
                if let Some(Pen {
                    role,
                    width,
                    dash,
                    round,
                }) = line
                {
                    self.stroke(shape_path(path), stroke_of(*role, *width, dash, *round));
                }
            }
            Item::Group {
                x,
                y,
                sx,
                sy,
                items,
            } => {
                let place =
                    Transform::from_row(*sx as f32, 0.0, 0.0, *sy as f32, *x as f32, *y as f32);
                let inside = seen
                    .filter(|_| *sx > 0.0 && *sy > 0.0)
                    .map(|s| Rect::new((s.x - x) / sx, (s.y - y) / sy, s.w / sx, s.h / sy));
                self.surface.push_transform(&place);
                self.draw(items, inside);
                self.surface.pop();
            }
            Item::Image { uri, rect } if shows(rect) => self.image(uri, rect),
            Item::Text {
                text,
                x,
                y,
                align,
                role,
                font,
            } => self.text(text, (*x, *y), *align, *role, *font, seen),
            // Handles and marching ants are the screen's.
            _ => {}
        }
    }

    fn lines(&mut self, segments: &[[f64; 4]], stroke: Stroke, seen: Option<&Rect>) {
        let w = f64::from(stroke.width);
        let shown: Vec<[f64; 4]> = segments
            .iter()
            .filter(|[x0, y0, x1, y1]| {
                seen.is_none_or(|s| {
                    x0.max(*x1) + w > s.x
                        && x0.min(*x1) - w < s.right()
                        && y0.max(*y1) + w > s.y
                        && y0.min(*y1) - w < s.bottom()
                })
            })
            .copied()
            .collect();
        if !shown.is_empty() {
            self.stroke(segments_path(&shown), stroke);
        }
    }

    fn image(&mut self, uri: &Arc<str>, rect: &Rect) {
        let PageContext {
            images, pictures, ..
        } = &mut self.pdf;
        let image = images.entry(uri.clone()).or_insert_with(|| {
            let made = match pictures(uri)? {
                Picture::Jpeg(bytes) => Image::from_jpeg(bytes.into(), true),
                Picture::Png(bytes) => Image::from_png(bytes.into(), true),
                Picture::Pixels {
                    width,
                    height,
                    rgba,
                } => Ok(Image::from_rgba8(rgba, width, height)),
            };
            made.ok()
        });
        if let (Some(image), Some(size)) =
            (image.clone(), Size::from_wh(rect.w as f32, rect.h as f32))
        {
            let place = Transform::from_translate(rect.x as f32, rect.y as f32);
            self.surface.push_transform(&place);
            self.surface.draw_image(image, size);
            self.surface.pop();
        }
    }

    fn text(
        &mut self,
        text: &str,
        (x, y): (f64, f64),
        align: Align,
        role: Role,
        font: Option<(u32, f64)>,
        seen: Option<&Rect>,
    ) {
        let (key, size) = font.unwrap_or((0, DEFAULT_FONT_SIZE));
        let default = FontName {
            family: "Calibri".to_owned(),
            ..FontName::default()
        };
        let name = self.pdf.names.get(key as usize).unwrap_or(&default);
        let fonts = self.pdf.fonts;
        let Some(first) = fonts.font(name) else {
            return;
        };
        let pieces = fonts.pieces(name, &first, text);
        let width = size * pieces.iter().map(|p| f64::from(p.width)).sum::<f64>();
        let mut x = match align {
            Align::Left | Align::Fill => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        let ink = Rect::new(x - size, y - 2.0 * size, width + 2.0 * size, 3.0 * size);
        if pieces.is_empty() || seen.is_some_and(|s| s.intersect(&ink).is_none()) {
            return;
        }
        let baseline = (y - f64::from(first.descent) * size) as f32;
        let fill = fill_of(role);
        let whole = is_complex(text);
        for piece in pieces {
            self.surface.set_stroke(piece.font.bolder.then(|| {
                let mut stroke = stroke_of(role, size / 30.0, &[], false);
                stroke.line_join = LineJoin::Round;
                stroke
            }));
            self.surface.set_fill(Some(fill.clone()));
            if piece.font.slanted {
                // Leaning on the baseline.
                let lean = 0.2;
                let slant = Transform::from_row(1.0, 0.0, -lean, 1.0, lean * baseline, 0.0);
                self.surface.push_transform(&slant);
            }
            let part = &text[piece.range.clone()];
            let start = Point::from_xy(x as f32, baseline);
            let face = piece.font.font.clone();
            if whole {
                let way = TextDirection::Auto;
                self.surface
                    .draw_text(start, face, size as f32, part, false, way);
            } else {
                self.surface
                    .draw_glyphs(start, &piece.glyphs, face, part, size as f32, false);
            }
            if piece.font.slanted {
                self.surface.pop();
            }
            x += f64::from(piece.width) * size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(family: &str, bold: bool, italic: bool) -> FontName {
        FontName {
            family: family.to_owned(),
            bold,
            italic,
        }
    }

    fn text(text: &str, font: u32) -> Item {
        Item::Text {
            text: text.to_owned(),
            x: 20.0,
            y: 40.0,
            align: Align::Left,
            role: Role::CellText,
            font: Some((font, 12.0)),
        }
    }

    fn write(items: &[Item], names: &[FontName]) -> Vec<u8> {
        let mut asked = 0;
        let mut pictures = |_: &str| {
            asked += 1;
            Some(Picture::Pixels {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 0, 255, 128],
            })
        };
        let mut pdf = Pdf::new("Test", "Test", &mut pictures);
        for _ in 0..2 {
            if let Err(why) = pdf.page((200.0, 100.0), items, names) {
                panic!("{why}");
            }
        }
        let bytes = pdf.finish().unwrap_or_else(|e| panic!("{e}"));
        assert!(asked <= 1, "an image is read once");
        bytes
    }

    #[test]
    fn fonts_measure_as_windows_has_them() {
        let fonts = Fonts::system();
        // Calibri's digits are 1038 of 2048 wide.
        let w = fonts.width(&name("Calibri", false, false), 2048.0, "00");
        assert!((w - 2076.0).abs() < 1.0, "{w}");
        // A font that isn't there is Calibri; a weight is found by its name.
        let missing = fonts.width(&name("No Such Font", false, false), 2048.0, "00");
        assert!((missing - w).abs() < 1.0);
        let light = fonts.width(&name("Calibri Light", false, false), 2048.0, "Wide");
        let plain = fonts.width(&name("Calibri", false, false), 2048.0, "Wide");
        assert!((light - plain).abs() > 0.5, "{light} {plain}");
        // Characters of other fonts count.
        assert!(fonts.width(&name("Calibri", false, false), 10.0, "\u{6c34}") > 8.0);
    }

    #[test]
    fn pages_of_every_item_are_written() {
        let names = [
            name("Calibri", false, false),
            name("Arial", true, true),
            name("Segoe UI Symbol", true, true),
        ];
        let r = Rect::new(10.0, 10.0, 50.0, 20.0);
        let pen = |round| Pen {
            role: Role::Rgb(0x12_34_56),
            width: 1.0,
            dash: vec![2.0, 1.0],
            round,
        };
        let items = vec![
            Item::Fill {
                rect: r,
                role: Role::Rgb(0xff_cc_00),
            },
            Item::Fade {
                rect: r,
                role: Role::Rgb(0xff_cc_00),
                leftward: true,
            },
            Item::PushClip(r),
            text("cut", 0),
            Item::PushClip(Rect::new(500.0, 500.0, 5.0, 5.0)),
            text("never seen", 0),
            Item::PopClip,
            Item::PopClip,
            Item::PushRotate {
                x: 50.0,
                y: 50.0,
                degrees: 45.0,
            },
            text("turned \u{6c34}", 1),
            Item::PopClip,
            Item::PushFlip {
                x: 50.0,
                y: 50.0,
                h: true,
                v: false,
            },
            Item::Image {
                uri: "a".into(),
                rect: r,
            },
            Item::PopClip,
            Item::Group {
                x: 5.0,
                y: 5.0,
                sx: 0.5,
                sy: 0.5,
                items: vec![
                    Item::Path {
                        path: vec![
                            Seg::Move(0.0, 0.0),
                            Seg::Arc {
                                x: 10.0,
                                y: 10.0,
                                r: 8.0,
                                from: 0.0,
                                to: 6.0,
                            },
                            Seg::Close,
                            Seg::Rect([1.0, 1.0, 4.0, 4.0]),
                        ]
                        .into(),
                        fill: Some(Role::Rgb(0)),
                        line: Some(pen(true)),
                    },
                    text("\u{645}\u{631}\u{62d}\u{628}\u{627}", 2),
                ]
                .into(),
            },
            Item::Strokes {
                role: Role::CellText,
                width: 1.0,
                dash: &[3.0, 1.0],
                segments: vec![[0.0, 5.0, 100.0, 5.0]],
            },
        ];
        let bytes = write(&items, &names);
        assert!(bytes.starts_with(b"%PDF-"));
        let count = |what: &[u8]| bytes.windows(what.len()).filter(|w| *w == what).count();
        assert!(count(b"/MediaBox") >= 2);
        // What can't be seen isn't written: the same file without it.
        let mut fewer = items.clone();
        fewer.drain(4..7);
        assert_eq!(write(&fewer, &names).len(), bytes.len());
    }
}
