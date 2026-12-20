//! Turns `fs-render`'s display list into an NSH canvas drawing, and its
//! color roles into colors for the current appearance.

use fs_render::scene::{Align, Item, Rect, Role, Scene, Seg};
use nsh_core::canvas::{CanvasGradient, CanvasTextAlign, CanvasTextBaseline, LineCap, LineJoin};
use nsh_core::geometry::{point, size};
use nsh_core::prelude::*;

pub use crate::model::CELL_FONT;

/// The length of a marching ant (and of the gap after it), in points.
pub const ANT_DASH: f32 = 4.0;

/// The color of `role` in light and dark appearance.
fn adaptive(role: Role) -> AdaptiveColor {
    match role {
        Role::Background => AdaptiveColor::rgb(0xffffff, DARK_CELLS),
        Role::Gridline => AdaptiveColor::rgb(0xe1e1e1, 0x3a3a3a),
        Role::CellText => AdaptiveColor::rgb(0x000000, 0xe8e8e8),
        Role::Header => AdaptiveColor::rgb(0xf5f5f5, 0x2b2b2b),
        Role::HeaderSelected => AdaptiveColor::rgb(0xd9ecdf, 0x2f4a3a),
        Role::HeaderFull => AdaptiveColor::rgb(0xa9d8bc, 0x3d6a51),
        Role::HeaderLine => AdaptiveColor::rgb(0xd4d4d4, 0x454545),
        Role::HeaderText => AdaptiveColor::rgb(0x444444, 0xbdbdbd),
        Role::HeaderTextSelected => AdaptiveColor::rgb(0x0e5c2f, 0xa8e4bf),
        Role::HeaderTextFiltered => AdaptiveColor::rgb(0x1f5fbf, 0x82b4ff),
        Role::Button => AdaptiveColor::rgb(0xf6f6f6, 0x333333),
        Role::ButtonFrame => AdaptiveColor::rgb(0xababab, 0x6a6a6a),
        Role::ButtonMark => AdaptiveColor::rgb(0x444444, 0xd0d0d0),
        Role::PictureFrame => AdaptiveColor::rgb(0x8a8a8a, 0xa8a8a8),
        Role::HeaderAccent | Role::SelectionBorder | Role::ResizeGuide => {
            AdaptiveColor::rgb(0x217346, 0x5dbb82)
        }
        Role::SelectionTint => AdaptiveColor::rgb(0x000000, 0xffffff).opacity(0.12),
        Role::FrozenLine => AdaptiveColor::rgb(0x9b9b9b, 0x6a6a6a),
        Role::PageBreak => AdaptiveColor::rgb(0x5a5a5a, 0xb0b0b0),
        Role::Reference(i) => {
            let (light, dark) = REFERENCE_COLORS[usize::from(i) % REFERENCE_COLORS.len()];
            AdaptiveColor::rgb(light, dark)
        }
        Role::Rgb(rgb) => AdaptiveColor::rgb(rgb, rgb),
        Role::FontRgb(rgb) => AdaptiveColor::rgb(rgb, readable_on_dark(rgb)),
        Role::Ink { rgb, turns, alpha } => {
            let dark = if turns { turned(rgb) } else { rgb };
            AdaptiveColor::rgb(rgb, dark).opacity(f32::from(alpha) / 255.0)
        }
    }
}

/// A gray of a chart in dark appearance: paper becomes the cells' color,
/// black their text's, and the grays between stay between.
fn turned(rgb: u32) -> u32 {
    let part = |shift: u32| {
        let c = (rgb >> shift) & 0xff;
        (0xe8 - (0xe8 - 0x1f) * c / 0xff) << shift
    };
    part(16) | part(8) | part(0)
}

/// The cells' background in dark appearance.
const DARK_CELLS: u32 = 0x1f_1f_1f;

/// How bright a color looks, 0 to 1 (WCAG's relative luminance).
fn luminance(rgb: u32) -> f64 {
    let part = |shift: u32| {
        let c = f64::from((rgb >> shift) & 0xff) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

/// `rgb` mixed with as little white as makes it readable on dark cells
/// (a contrast of 4.5, WCAG's for text).
fn readable_on_dark(rgb: u32) -> u32 {
    let enough = 4.5 * (luminance(DARK_CELLS) + 0.05) - 0.05;
    let mixed = |sixteenths: u32| {
        let part = |shift: u32| {
            let c = (rgb >> shift) & 0xff;
            (c + (0xff - c) * sixteenths / 16) << shift
        };
        part(16) | part(8) | part(0)
    };
    (0..16)
        .map(mixed)
        .find(|&c| luminance(c) >= enough)
        .unwrap_or(0xff_ff_ff)
}

/// The colors of a formula's references while it is edited, in Excel's
/// order (blue, red, purple, green, ...).
pub const REFERENCE_COLORS: [(u32, u32); 7] = [
    (0x4472c4, 0x7aa6ff),
    (0xc00000, 0xff7070),
    (0x7030a0, 0xc08ae6),
    (0x00a050, 0x4fd18b),
    (0xc65911, 0xf2a35e),
    (0x0090b0, 0x4cc9e6),
    (0xb08000, 0xe6c04c),
];

/// The colors of every role for one appearance.
pub struct Palette {
    dark: bool,
}

impl Palette {
    /// The palette of the current appearance (reading it subscribes the
    /// caller to appearance changes).
    pub fn current() -> Self {
        Self { dark: dark() }
    }

    /// The light one, as on paper.
    pub fn light() -> Self {
        Self { dark: false }
    }

    fn color(&self, role: Role) -> Hsla {
        let c = adaptive(role);
        if self.dark { c.dark } else { c.light }
    }
}

/// Puts edges and lines on whole device pixels, so they stay sharp at
/// every zoom and display scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    /// Points of the screen to a point of the sheet.
    pub zoom: f64,
    /// Device pixels to a point of the screen.
    pub ratio: f64,
}

impl Snap {
    /// How thick the thinnest line is, in points of the sheet.
    pub fn hair(&self) -> f64 {
        self.ratio.round().max(1.0) / self.scale()
    }

    fn scale(&self) -> f64 {
        (self.zoom * self.ratio).max(1e-6)
    }

    fn at(&self, v: f64) -> f64 {
        // Halves go one way whatever a sum's last digits are, or an edge
        // and the line along it could part.
        (v * self.scale() + 0.5 + 1e-6).floor() / self.scale()
    }

    /// A line's thickness: at least a pixel.
    fn width(&self, w: f64) -> f64 {
        (w * self.scale()).round().max(1.0) / self.scale()
    }

    /// The middle of a line `w` thick around `v`: its far edge is on a
    /// pixel's, and so is the near one.
    fn line(&self, v: f64, w: f64) -> f64 {
        self.at(v + w / 2.0) - self.width(w) / 2.0
    }

    fn segment(&self, [x0, y0, x1, y1]: [f64; 4], w: f64) -> [f64; 4] {
        if x0 == x1 {
            let x = self.line(x0, w);
            [x, self.at(y0), x, self.at(y1)]
        } else if y0 == y1 {
            let y = self.line(y0, w);
            [self.at(x0), y, self.at(x1), y]
        } else {
            [x0, y0, x1, y1]
        }
    }

    fn rect(&self, r: &Rect) -> Rect {
        let (x, y) = (self.at(r.x), self.at(r.y));
        Rect::new(x, y, self.at(r.right()) - x, self.at(r.bottom()) - y)
    }

    /// The middle of an outline `w` thick drawn inside `r`, and its width.
    fn outline(&self, r: &Rect, w: f64) -> (Rect, f64) {
        let (r, w) = (self.rect(r), self.width(w));
        (Rect::new(r.x + w / 2.0, r.y + w / 2.0, r.w - w, r.h - w), w)
    }
}

fn bounds(r: &Rect) -> Bounds<Points> {
    Bounds {
        origin: point(Points(r.x as f32), Points(r.y as f32)),
        size: size(Points(r.w.max(0.0) as f32), Points(r.h.max(0.0) as f32)),
    }
}

/// Records `scene` as a canvas drawing; `ants` moves the copied cells'
/// dashes (still without it); `font` gives the CSS font of a cell font key
/// at a size; `snap` is the zoom it is drawn at and the screen's scale.
pub fn painter(
    scene: &Scene,
    snap: Snap,
    palette: &Palette,
    ants: Option<&AnimatedValue>,
    font: &mut dyn FnMut(u32, f64) -> String,
) -> Painter {
    let p = Painter::new()
        .font(CELL_FONT)
        .text_baseline(CanvasTextBaseline::Bottom);
    let p = if snap.zoom == 1.0 {
        p
    } else {
        p.scale(snap.zoom as f32, snap.zoom as f32)
    };
    paint(p, &scene.items, snap, palette, ants, font)
}

/// Records the picture of a chart.
pub fn chart_painter(
    items: &[Item],
    palette: &Palette,
    font: &mut dyn FnMut(u32, f64) -> String,
) -> Painter {
    let p = Painter::new()
        .font(CELL_FONT)
        .text_baseline(CanvasTextBaseline::Bottom);
    let snap = Snap {
        zoom: 1.0,
        ratio: 1.0,
    };
    paint(p, items, snap, palette, None, font)
}

/// Adds the pieces of a path.
fn trace(mut p: Painter, path: &[Seg]) -> Painter {
    p = p.begin_path();
    for seg in path {
        p = match *seg {
            Seg::Move(x, y) => p.move_to(x, y),
            Seg::Line(x, y) => p.line_to(x, y),
            Seg::Curve([a, b, c, d, x, y]) => p.bezier_curve_to(
                point(Points(a), Points(b)),
                point(Points(c), Points(d)),
                point(Points(x), Points(y)),
            ),
            Seg::Arc { x, y, r, from, to } if to < from => {
                p.arc_counterclockwise(x, y, r, Radians(from), Radians(to))
            }
            Seg::Arc { x, y, r, from, to } => p.arc(x, y, r, Radians(from), Radians(to)),
            Seg::Rect([x, y, w, h]) => p.rect(Bounds {
                origin: point(Points(x), Points(y)),
                size: size(Points(w.max(0.0)), Points(h.max(0.0))),
            }),
            Seg::Close => p.close_path(),
        };
    }
    p
}

/// Draws `items` on `p`, whose font is [`CELL_FONT`].
fn paint(
    mut p: Painter,
    items: &[Item],
    snap: Snap,
    palette: &Palette,
    ants: Option<&AnimatedValue>,
    font: &mut dyn FnMut(u32, f64) -> String,
) -> Painter {
    // The fill color, text alignment and font last set, to skip repeats;
    // `None` after a `restore`, which may have changed them.
    let mut fill: Option<Role> = None;
    let mut align: Option<Align> = None;
    let mut current_font: Option<Option<(u32, f64)>> = Some(None);
    for item in grouped(items) {
        match item {
            Item::Path {
                path,
                fill: f,
                line,
            } => {
                p = trace(p, path);
                if let Some(role) = f {
                    p = p.fill_style(palette.color(*role)).fill();
                    fill = Some(*role);
                }
                if let Some(pen) = line {
                    p = p
                        .stroke_style(palette.color(pen.role))
                        .line_width(pen.width as f32);
                    if pen.round {
                        p = p.line_cap(LineCap::Round).line_join(LineJoin::Round);
                    }
                    if !pen.dash.is_empty() {
                        let dash: Vec<Points> =
                            pen.dash.iter().map(|d| Points(*d as f32)).collect();
                        p = p.line_dash(&dash);
                    }
                    p = p.stroke();
                    if !pen.dash.is_empty() {
                        p = p.line_dash(&[]);
                    }
                    if pen.round {
                        p = p.line_cap(LineCap::Butt).line_join(LineJoin::Miter);
                    }
                }
            }
            Item::Group {
                x,
                y,
                sx,
                sy,
                items,
            } => {
                p = p.save().translate(snap.at(*x) as f32, snap.at(*y) as f32);
                if (*sx, *sy) != (1.0, 1.0) {
                    p = p.scale(*sx as f32, *sy as f32);
                }
                p = p.font(CELL_FONT).text_align(CanvasTextAlign::Left);
                let inside = Snap {
                    zoom: snap.zoom * sx,
                    ratio: snap.ratio,
                };
                p = paint(p, items, inside, palette, ants, font).restore();
                fill = None;
                align = None;
                current_font = None;
            }
            Item::Fill { rect, role } => {
                if fill != Some(*role) {
                    p = p.fill_style(palette.color(*role));
                    fill = Some(*role);
                }
                let r = snap.rect(rect);
                p = p.fill_rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
            }
            Item::Fade {
                rect,
                role,
                leftward,
            } => {
                // Excel's bars end nearly white; fading out does the same on
                // any background.
                let color = palette.color(*role);
                let rect = snap.rect(rect);
                let (x0, x1) = (rect.x as f32, rect.right() as f32);
                let (x0, x1) = if *leftward { (x1, x0) } else { (x0, x1) };
                let y = Points(rect.y as f32);
                let gradient = CanvasGradient::linear(point(Points(x0), y), point(Points(x1), y))
                    .add_color_stop(Percentage(0.0), color)
                    .add_color_stop(Percentage(1.0), color.opacity(0.12));
                p = p.fill_style(gradient).fill_rect(
                    rect.x as f32,
                    rect.y as f32,
                    rect.w as f32,
                    rect.h as f32,
                );
                fill = None;
            }
            Item::Lines {
                role,
                width,
                segments,
            } => {
                p = p
                    .stroke_style(palette.color(*role))
                    .line_width(snap.width(*width) as f32)
                    .begin_path();
                for segment in segments {
                    let [x0, y0, x1, y1] = snap.segment(*segment, *width);
                    p = p
                        .move_to(x0 as f32, y0 as f32)
                        .line_to(x1 as f32, y1 as f32);
                }
                p = p.stroke();
            }
            Item::Outline { rect, role, width } => {
                let (inset, width) = snap.outline(rect, *width);
                p = p
                    .stroke_style(palette.color(*role))
                    .line_width(width as f32)
                    .stroke_rect(bounds(&inset));
            }
            Item::Strokes {
                role,
                width,
                dash,
                segments,
            } => {
                p = p
                    .stroke_style(palette.color(*role))
                    .line_width(snap.width(*width) as f32);
                if !dash.is_empty() {
                    let pattern: Vec<Points> = dash.iter().map(|d| Points(*d as f32)).collect();
                    p = p.line_dash(&pattern);
                }
                p = p.begin_path();
                for segment in segments {
                    let [x0, y0, x1, y1] = snap.segment(*segment, *width);
                    p = p
                        .move_to(x0 as f32, y0 as f32)
                        .line_to(x1 as f32, y1 as f32);
                }
                p = p.stroke();
                if !dash.is_empty() {
                    p = p.line_dash(&[]);
                }
            }
            Item::Text {
                text,
                x,
                y,
                align: a,
                role,
                font: f,
            } => {
                if fill != Some(*role) {
                    p = p.fill_style(palette.color(*role));
                    fill = Some(*role);
                }
                if align != Some(*a) {
                    p = p.text_align(match a {
                        Align::Left | Align::Fill => CanvasTextAlign::Left,
                        Align::Center => CanvasTextAlign::Center,
                        Align::Right => CanvasTextAlign::Right,
                    });
                    align = Some(*a);
                }
                if current_font != Some(*f) {
                    p = match f {
                        Some((key, size)) => p.font(&font(*key, *size)),
                        None => p.font(CELL_FONT),
                    };
                    current_font = Some(*f);
                }
                p = p.fill_text(text, *x as f32, snap.at(*y) as f32);
            }
            Item::Ants { rect } => {
                // Excel's marching ants: dashes of the selection color
                // moving round over a light line, as large at every zoom.
                let flat = Snap {
                    zoom: 1.0,
                    ratio: snap.ratio,
                };
                let z = snap.zoom;
                let on_screen = Rect::new(rect.x * z, rect.y * z, rect.w * z, rect.h * z);
                let (inset, width) = flat.outline(&on_screen, 2.0);
                p = p
                    .save()
                    .scale((1.0 / z) as f32, (1.0 / z) as f32)
                    .stroke_style(palette.color(Role::Background))
                    .line_width(width as f32)
                    .stroke_rect(bounds(&inset))
                    .stroke_style(palette.color(Role::SelectionBorder))
                    .line_dash(&[Points(ANT_DASH), Points(ANT_DASH)]);
                p = match ants {
                    Some(offset) => p.line_dash_offset(offset),
                    None => p.line_dash_offset(0.0),
                };
                p = p
                    .stroke_rect(bounds(&inset))
                    .line_dash(&[])
                    .line_dash_offset(0.0)
                    .restore();
                fill = None;
                align = None;
                current_font = None;
            }
            Item::PushClip(rect) => {
                p = p.save().begin_path().rect(bounds(&snap.rect(rect))).clip();
            }
            Item::PushRotate { x, y, degrees } => {
                // The canvas turns clockwise; Excel's angles go the other way.
                p = p
                    .save()
                    .translate(*x as f32, *y as f32)
                    .rotate(Radians(-(degrees.to_radians() as f32)))
                    .translate(-*x as f32, -*y as f32);
            }
            Item::PushFlip { x, y, h, v } => {
                let (x, y) = (*x as f32, *y as f32);
                let side = |flipped: bool| if flipped { -1.0_f32 } else { 1.0 };
                p = p
                    .save()
                    .translate(x, y)
                    .scale(side(*h), side(*v))
                    .translate(-x, -y);
            }
            Item::Image { uri, rect } => {
                p = p.draw_image(uri, bounds(rect));
            }
            Item::Handle { x, y, radius } => {
                // White in dark mode too, as on every picture.
                p = p
                    .fill_style(palette.color(Role::Rgb(0xff_ff_ff)))
                    .stroke_style(palette.color(Role::PictureFrame))
                    .line_width(snap.hair() as f32)
                    .begin_path()
                    .arc(
                        *x as f32,
                        *y as f32,
                        *radius as f32,
                        Radians(0.0),
                        Radians(std::f32::consts::TAU),
                    )
                    .fill()
                    .stroke();
                fill = None;
            }
            Item::PopClip => {
                p = p.restore();
                fill = None;
                align = None;
                current_font = None;
            }
        }
    }
    p
}

/// The items in drawing order, each run of texts grouped by font and color
/// so the canvas switches them as seldom as possible (a formatted sheet's
/// columns alternate fonts). Texts never overlap one another, so their
/// order within a run doesn't show.
fn grouped(items: &[Item]) -> Vec<&Item> {
    // Font first; then cell colors apart from the theme's roles.
    fn key(item: &Item) -> Option<(Option<(u32, u64)>, u64)> {
        match item {
            Item::Text { font, role, .. } => {
                let color = match role {
                    Role::Rgb(rgb) => u64::from(*rgb) + 1,
                    Role::FontRgb(rgb) => u64::from(*rgb) + (1 << 32),
                    Role::Ink { rgb, turns, alpha } => {
                        (u64::from(*rgb) + (2 << 32))
                            | u64::from(*alpha) << 40
                            | u64::from(*turns) << 48
                    }
                    _ => 0,
                };
                Some((font.map(|(k, s)| (k, s.to_bits())), color))
            }
            _ => None,
        }
    }
    let mut out: Vec<&Item> = Vec::with_capacity(items.len());
    let mut run_start = 0;
    for item in items {
        if key(item).is_some() {
            out.push(item);
            continue;
        }
        if out.len() - run_start > 1 {
            out[run_start..].sort_by_key(|i| key(i));
        }
        out.push(item);
        run_start = out.len();
    }
    if out.len() - run_start > 1 {
        out[run_start..].sort_by_key(|i| key(i));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_edges_fall_on_whole_pixels() {
        for zoom in [0.1, 0.5, 0.67, 1.0, 1.15, 2.0, 4.0] {
            for ratio in [1.0, 1.25, 1.5, 1.75, 2.0] {
                let s = Snap { zoom, ratio };
                let device = |v: f64| v * zoom * ratio;
                let whole = |v: f64| (device(v) - device(v).round()).abs() < 1e-6;
                let hair = s.hair();
                for end in [20.0, 64.0, 83.3, 1234.567] {
                    // A gridline ends where the cell's fill does.
                    let x = s.line(end - hair / 2.0, hair);
                    assert!(whole(x + hair / 2.0) && whole(x - hair / 2.0));
                    assert!((x + hair / 2.0 - s.at(end)).abs() < 1e-9, "{zoom} {ratio}");
                    // The fill that hides it covers just the line.
                    let r = s.rect(&Rect::new(end - hair, 0.0, hair, 20.0));
                    assert!((r.x - (x - hair / 2.0)).abs() < 1e-9);
                    assert!((r.w - hair).abs() < 1e-9);
                }
                // A thin border never vanishes.
                assert!(device(s.width(1.0)) >= 1.0 - 1e-9);
            }
        }
        // At 100% nothing moves.
        let s = Snap {
            zoom: 1.0,
            ratio: 1.0,
        };
        assert_eq!(
            s.segment([63.5, 0.0, 63.5, 20.0], 1.0),
            [63.5, 0.0, 63.5, 20.0]
        );
    }

    #[test]
    fn dark_font_colors_are_lightened_only_as_far_as_needed() {
        let contrast = |rgb| (luminance(rgb) + 0.05) / (luminance(DARK_CELLS) + 0.05);
        // The dark grays and blues of a list made for white paper.
        for rgb in [0x1f_29_37, 0x00_00_00, 0x001f_3864, 0xc0_00_00, 0x00_00_ff] {
            assert!(contrast(rgb) < 4.5, "{rgb:06x}");
            assert!(contrast(readable_on_dark(rgb)) >= 4.5, "{rgb:06x}");
        }
        // Colors that read already stay as they are.
        for rgb in [0xff_ff_ff, 0xff_c0_00, 0x92_d0_50] {
            assert_eq!(readable_on_dark(rgb), rgb);
        }
        // Blue stays blue.
        let blue = readable_on_dark(0x001f_3864);
        assert!(blue & 0xff > (blue >> 16) & 0xff);
    }
}
