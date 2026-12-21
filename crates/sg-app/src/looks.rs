//! Cell formats as the grid draws them, worked out once per format index
//! (a workbook's indexes never change meaning, so the cache lives as long
//! as the grid's workbook).

use std::collections::HashMap;

use sg_calc::style::{CellLook, HAlign, LineStyle, Underline, VAlign as XVAlign};
use sg_calc::{CondLook, Engine};
use sg_render::scene::{Align, DEFAULT_FONT_SIZE, Decor, LineKind, Stroke, TextLook, VAlign};

/// Excel's indent step, in view points (about three spaces of the default
/// font).
pub const INDENT_STEP: f64 = 9.0;

/// What the grid draws for one format.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellStyle {
    pub text: TextLook,
    /// `None`: General (by the value's kind).
    pub align: Option<Align>,
    pub decor: Decor,
}

/// A font face: family, bold, italic.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Face {
    pub name: String,
    pub bold: bool,
    pub italic: bool,
}

impl Face {
    /// Its CSS font at `size` view points. A family that isn't installed
    /// (Aptos, which new Office files name) shows in Calibri, whose widths
    /// are nearest to what Excel shows.
    pub fn css(&self, size: f64) -> String {
        let italic = if self.italic { "italic " } else { "" };
        let bold = if self.bold { "bold " } else { "" };
        let other = if self.name == "Calibri" {
            ""
        } else {
            ", Calibri"
        };
        format!("{italic}{bold}{size:.4}px {}{other}", self.name)
    }
}

/// The cache.
#[derive(Debug, Default)]
pub struct Looks {
    styles: Vec<Option<CellStyle>>,
    faces: Vec<Face>,
    keys: HashMap<Face, u32>,
    css: HashMap<(u32, u64), String>,
    /// The default format's text color: drawn as automatic text, which
    /// follows the light or dark appearance.
    auto_color: Option<u32>,
}

impl Looks {
    /// Face 0 is the workbook's default font, plain: the one drawn without
    /// measuring when its size is the default.
    pub fn new(engine: &dyn Engine) -> Self {
        let font = engine.default_font();
        let mut looks = Looks {
            auto_color: engine.style_look(0).font_color,
            ..Looks::default()
        };
        looks.face(&font.name, false, false);
        looks
    }

    /// The key of a face.
    pub fn face(&mut self, name: &str, bold: bool, italic: bool) -> u32 {
        let face = Face {
            name: name.to_owned(),
            bold,
            italic,
        };
        if let Some(&k) = self.keys.get(&face) {
            return k;
        }
        let k = u32::try_from(self.faces.len()).unwrap_or(u32::MAX);
        self.faces.push(face.clone());
        self.keys.insert(face, k);
        k
    }

    /// The faces, by key.
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Format `index` as drawn.
    pub fn get(&mut self, engine: &dyn Engine, index: u32) -> CellStyle {
        let i = usize::try_from(index).unwrap_or(usize::MAX);
        if let Some(Some(s)) = self.styles.get(i) {
            return *s;
        }
        let style = self.make(&engine.style_look(index));
        if i < 1_000_000 {
            if self.styles.len() <= i {
                self.styles.resize(i + 1, None);
            }
            self.styles[i] = Some(style);
        }
        style
    }

    fn make(&mut self, look: &CellLook) -> CellStyle {
        let a = &look.alignment;
        let font = self.face(&look.font.name, look.font.bold, look.font.italic);
        let rotation = match a.rotation {
            0..=90 => i32::try_from(a.rotation).unwrap_or(0),
            91..=180 => 90 - i32::try_from(a.rotation).unwrap_or(90),
            _ => 255,
        };
        let text = TextLook {
            font,
            size: look.font.size * 4.0 / 3.0,
            color: self.text_color(look),
            on_fill: look.fill.is_some(),
            underline: underlines(look.font.underline),
            strike: look.font.strike,
            v_align: match a.vertical {
                XVAlign::Top | XVAlign::Justify => VAlign::Top,
                XVAlign::Center | XVAlign::Distributed => VAlign::Center,
                XVAlign::Bottom => VAlign::Bottom,
            },
            wrap: a.wrap
                || matches!(a.horizontal, HAlign::Justify | HAlign::Distributed)
                || matches!(a.vertical, XVAlign::Justify | XVAlign::Distributed),
            indent: f64::from(a.indent) * INDENT_STEP,
            rotation,
            shrink: a.shrink,
        };
        let align = match a.horizontal {
            HAlign::General => None,
            HAlign::Left | HAlign::Justify | HAlign::Distributed => Some(Align::Left),
            HAlign::Center | HAlign::CenterContinuous => Some(Align::Center),
            HAlign::Right => Some(Align::Right),
            HAlign::Fill => Some(Align::Fill),
        };
        let stroke = |(style, rgb): (LineStyle, u32)| -> Option<Stroke> {
            let kind = line_kind(style)?;
            // Black follows the appearance, as automatic does, except on a
            // fill (light lines vanish on light fills in dark appearance).
            Some(Stroke {
                kind,
                rgb: (rgb != 0 || look.fill.is_some()).then_some(rgb),
            })
        };
        let e = look.edges;
        let decor = Decor {
            fill: look.fill,
            edges: [stroke(e[0]), stroke(e[1]), stroke(e[2]), stroke(e[3])],
            diagonal: stroke(e[4])
                .filter(|_| look.diagonal_up || look.diagonal_down)
                .map(|s| (s, look.diagonal_up, look.diagonal_down)),
        };
        CellStyle { text, align, decor }
    }

    /// `style` with what conditional formats change of it.
    pub fn with_cond(&mut self, mut style: CellStyle, cond: &CondLook) -> CellStyle {
        let auto = self.auto_color.unwrap_or(0);
        let text = &mut style.text;
        if let Some(fill) = cond.fill {
            style.decor.fill = fill;
            text.on_fill = fill.is_some();
            // Automatic text is dark on a fill, else follows the appearance.
            match fill {
                Some(_) if text.color.is_none() => text.color = Some(auto),
                None if text.color == Some(auto) => text.color = None,
                _ => {}
            }
        }
        if let Some(color) = cond.font_color {
            let plain = color.filter(|&c| c != 0 && c != auto);
            let filled = style.decor.fill.is_some();
            text.color = plain.or_else(|| filled.then_some(color.unwrap_or(auto)));
        }
        if cond.bold.is_some() || cond.italic.is_some() {
            let face = usize::try_from(text.font)
                .ok()
                .and_then(|i| self.faces.get(i).cloned());
            if let Some(f) = face {
                let (bold, italic) = (cond.bold.unwrap_or(f.bold), cond.italic.unwrap_or(f.italic));
                text.font = self.face(&f.name, bold, italic);
            }
        }
        if let Some(u) = cond.underline {
            text.underline = underlines(u);
        }
        if let Some(strike) = cond.strike {
            text.strike = strike;
        }
        for (edge, new) in style.decor.edges.iter_mut().zip(cond.edges) {
            if let Some((line, rgb)) = new
                && let Some(kind) = line_kind(line)
            {
                let rgb = (rgb != 0 || style.decor.fill.is_some()).then_some(rgb);
                *edge = Some(Stroke { kind, rgb });
            }
        }
        style
    }

    /// A format's text color; `None`: automatic (black, or the default
    /// format's color, follows the appearance; on a fill it stays dark).
    fn text_color(&self, look: &CellLook) -> Option<u32> {
        let color = look
            .font_color
            .filter(|&c| c != 0 && Some(c) != self.auto_color);
        match (color, look.fill) {
            (None, Some(_)) => Some(self.auto_color.unwrap_or(0)),
            (color, _) => color,
        }
    }

    /// The CSS font of face `font` at `size` view points.
    pub fn css(&mut self, font: u32, size: f64) -> &str {
        let faces = &self.faces;
        self.css.entry((font, size.to_bits())).or_insert_with(|| {
            let face = usize::try_from(font).ok().and_then(|i| faces.get(i));
            face.map_or_else(|| format!("{size:.4}px Calibri"), |f| f.css(size))
        })
    }

    /// The default font's CSS (face 0, default size).
    pub fn default_css(&mut self) -> String {
        self.css(0, DEFAULT_FONT_SIZE).to_owned()
    }
}

/// How many lines `u` draws.
fn underlines(u: Underline) -> u8 {
    match u {
        Underline::None => 0,
        Underline::Single | Underline::SingleAccounting => 1,
        Underline::Double | Underline::DoubleAccounting => 2,
    }
}

fn line_kind(style: LineStyle) -> Option<LineKind> {
    Some(match style {
        LineStyle::None => return None,
        LineStyle::Thin => LineKind::Thin,
        LineStyle::Medium => LineKind::Medium,
        LineStyle::Thick => LineKind::Thick,
        LineStyle::Double => LineKind::Double,
        LineStyle::Hair => LineKind::Hair,
        LineStyle::Dotted => LineKind::Dotted,
        LineStyle::Dashed => LineKind::Dashed,
        LineStyle::DashDot => LineKind::DashDot,
        LineStyle::DashDotDot => LineKind::DashDotDot,
        LineStyle::MediumDashed => LineKind::MediumDashed,
        LineStyle::MediumDashDot => LineKind::MediumDashDot,
        LineStyle::MediumDashDotDot => LineKind::MediumDashDotDot,
        LineStyle::SlantDashDot => LineKind::SlantDashDot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sg_calc::IronCalcEngine;
    use sg_calc::style::FormatChange;

    #[test]
    fn formats_become_looks() {
        let mut e = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let mut looks = Looks::new(&e);
        let plain = looks.get(&e, 0);
        assert_eq!(plain.text.font, 0);
        assert_eq!(plain.align, None);
        let mut s = 0;
        for change in [
            FormatChange::Bold(true),
            FormatChange::FontSize(14.0),
            FormatChange::HAlign(HAlign::Right),
            FormatChange::Indent(2),
            FormatChange::Rotation(135),
        ] {
            s = match e.style_with(s, &change) {
                Ok(s) => s,
                Err(err) => panic!("{err}"),
            };
        }
        let st = looks.get(&e, s);
        assert_eq!(st.text.font, 1, "bold is another face");
        assert_eq!(st.text.size, 14.0 * 4.0 / 3.0);
        assert_eq!(st.align, Some(Align::Right));
        assert_eq!(st.text.indent, 2.0 * INDENT_STEP);
        assert_eq!(st.text.rotation, -45);
        assert_eq!(looks.css(1, 20.0), "bold 20.0000px Calibri");
    }
}
