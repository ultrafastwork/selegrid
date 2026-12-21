//! Cell formatting: our own model of an .xlsx file's styles (`styles.xml`),
//! number formats and the colors they use.
//!
//! IronCalc's own style model loses much of what files hold (pattern and
//! gradient fills, half-point sizes, double underlines, indents, rotation,
//! protection, most border styles: `engine-gaps.md` #5), so the workbook's
//! styles live here ([`StyleBook`]) and are written back from here. IronCalc
//! keeps a mirror with the same indexes that only carries what calculation
//! needs (each style's number format and quote prefix); see `crate::mirror`.

pub mod numfmt;
mod palette;
pub(crate) mod parse;
mod write;

pub(crate) use write::esc as escape_xml;

use std::collections::HashMap;
use std::sync::Arc;

use numfmt::NumberFormat;
pub use palette::{DEFAULT_INDEXED, apply_tint};

/// A color as a file writes it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Color {
    /// `auto`: the system's color (black text, no fill).
    #[default]
    Auto,
    /// 0xAARRGGBB.
    Argb(u32),
    /// An entry of the workbook theme's colors, lightened or darkened.
    Theme { index: u32, tint: f64 },
    /// An entry of the indexed palette.
    Indexed(u32),
}

impl Color {
    /// An opaque 0xRRGGBB color.
    pub fn rgb(rgb: u32) -> Color {
        Color::Argb(0xFF00_0000 | (rgb & 0x00FF_FFFF))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    SingleAccounting,
    DoubleAccounting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VertAlign {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

/// A font (`<font>`).
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub name: String,
    /// Points; files may use halves (10.5).
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    pub vert_align: VertAlign,
    pub color: Option<Color>,
    pub family: Option<u32>,
    pub charset: Option<u32>,
    /// `minor` / `major`: the theme's body or heading font.
    pub scheme: Option<String>,
    pub outline: bool,
    pub shadow: bool,
    pub condense: bool,
    pub extend: bool,
}

impl Default for Font {
    /// Excel's default: Calibri 11.
    fn default() -> Self {
        Font {
            name: "Calibri".to_owned(),
            size: 11.0,
            bold: false,
            italic: false,
            underline: Underline::None,
            strike: false,
            vert_align: VertAlign::Baseline,
            color: Some(Color::Theme {
                index: 1,
                tint: 0.0,
            }),
            family: Some(2),
            charset: None,
            scheme: None,
            outline: false,
            shadow: false,
            condense: false,
            extend: false,
        }
    }
}

/// A fill (`<fill>`).
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    /// `patternType` as written (`none`, `solid`, `gray125`, `darkGrid`…).
    Pattern {
        pattern: String,
        fg: Option<Color>,
        bg: Option<Color>,
    },
    /// A gradient, kept as written; `colors` are its stops (for showing).
    Gradient { xml: String, colors: Vec<Color> },
}

impl Fill {
    pub fn none() -> Fill {
        Fill::Pattern {
            pattern: "none".to_owned(),
            fg: None,
            bg: None,
        }
    }

    pub fn solid(color: Color) -> Fill {
        Fill::Pattern {
            pattern: "solid".to_owned(),
            fg: Some(color),
            bg: Some(Color::Indexed(64)),
        }
    }
}

/// Excel's line styles for borders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Double,
    Hair,
    Dotted,
    Dashed,
    DashDot,
    DashDotDot,
    MediumDashed,
    MediumDashDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl LineStyle {
    pub(crate) const ALL: [(LineStyle, &'static str); 14] = [
        (LineStyle::None, "none"),
        (LineStyle::Thin, "thin"),
        (LineStyle::Medium, "medium"),
        (LineStyle::Thick, "thick"),
        (LineStyle::Double, "double"),
        (LineStyle::Hair, "hair"),
        (LineStyle::Dotted, "dotted"),
        (LineStyle::Dashed, "dashed"),
        (LineStyle::DashDot, "dashDot"),
        (LineStyle::DashDotDot, "dashDotDot"),
        (LineStyle::MediumDashed, "mediumDashed"),
        (LineStyle::MediumDashDot, "mediumDashDot"),
        (LineStyle::MediumDashDotDot, "mediumDashDotDot"),
        (LineStyle::SlantDashDot, "slantDashDot"),
    ];

    pub(crate) fn name(self) -> &'static str {
        LineStyle::ALL
            .iter()
            .find(|(s, _)| *s == self)
            .map_or("none", |(_, n)| n)
    }

    pub(crate) fn from_name(name: &str) -> LineStyle {
        LineStyle::ALL
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(name))
            .map_or(LineStyle::Thin, |(s, _)| *s)
    }
}

/// One side of a border.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edge {
    pub style: LineStyle,
    pub color: Option<Color>,
}

impl Edge {
    pub fn is_none(&self) -> bool {
        self.style == LineStyle::None
    }
}

/// A border (`<border>`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Border {
    pub left: Edge,
    pub right: Edge,
    pub top: Edge,
    pub bottom: Edge,
    pub diagonal: Edge,
    pub diagonal_up: bool,
    pub diagonal_down: bool,
    /// `<vertical>`/`<horizontal>` (only in table styles), kept.
    pub vertical: Edge,
    pub horizontal: Edge,
    pub outline: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterContinuous,
    Distributed,
}

impl HAlign {
    pub(crate) const ALL: [(HAlign, &'static str); 8] = [
        (HAlign::General, "general"),
        (HAlign::Left, "left"),
        (HAlign::Center, "center"),
        (HAlign::Right, "right"),
        (HAlign::Fill, "fill"),
        (HAlign::Justify, "justify"),
        (HAlign::CenterContinuous, "centerContinuous"),
        (HAlign::Distributed, "distributed"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
    Justify,
    Distributed,
}

impl VAlign {
    pub(crate) const ALL: [(VAlign, &'static str); 5] = [
        (VAlign::Top, "top"),
        (VAlign::Center, "center"),
        (VAlign::Bottom, "bottom"),
        (VAlign::Justify, "justify"),
        (VAlign::Distributed, "distributed"),
    ];
}

/// `<alignment>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Alignment {
    pub horizontal: HAlign,
    pub vertical: VAlign,
    pub wrap: bool,
    pub indent: u32,
    /// 0–90 counterclockwise, 91–180 clockwise (180 + x = -x), 255 stacked.
    pub rotation: u32,
    pub shrink: bool,
    pub reading_order: u32,
    pub justify_last_line: bool,
    pub relative_indent: i32,
}

impl Alignment {
    pub fn is_default(&self) -> bool {
        *self == Alignment::default()
    }
}

/// `<protection>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Protection {
    pub locked: Option<bool>,
    pub hidden: Option<bool>,
}

/// A format record (`<xf>` of `cellXfs` or `cellStyleXfs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Xf {
    pub num_fmt: u32,
    pub font: u32,
    pub fill: u32,
    pub border: u32,
    /// The cell style (`cellStyleXfs` index) it is based on.
    pub xf_id: Option<u32>,
    pub apply_number_format: Option<bool>,
    pub apply_font: Option<bool>,
    pub apply_fill: Option<bool>,
    pub apply_border: Option<bool>,
    pub apply_alignment: Option<bool>,
    pub apply_protection: Option<bool>,
    pub quote_prefix: bool,
    pub pivot_button: bool,
    pub alignment: Option<Alignment>,
    pub protection: Option<Protection>,
}

/// A cell style (`<cellStyle>`): Normal, Good, Heading 1…
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NamedStyle {
    pub name: String,
    pub xf_id: u32,
    pub builtin_id: Option<u32>,
    pub i_level: Option<u32>,
    pub hidden: Option<bool>,
    pub custom_builtin: Option<bool>,
    /// Child elements (`extLst`), kept as written.
    pub extra: String,
}

/// The workbook's theme colors (`dk1 lt1 dk2 lt2 accent1–6 hlink folHlink`).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeColors(pub [u32; 12]);

impl Default for ThemeColors {
    /// The Office theme (2013–2022).
    fn default() -> Self {
        ThemeColors([
            0x000000, 0xFFFFFF, 0x44546A, 0xE7E6E6, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000,
            0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72,
        ])
    }
}

impl ThemeColors {
    /// A `theme="n"` color: Excel swaps the first two pairs (0 is the light
    /// background, 1 the dark text).
    pub fn get(&self, index: u32) -> u32 {
        let slot = match index {
            0 => 1,
            1 => 0,
            2 => 3,
            3 => 2,
            n => n as usize,
        };
        self.0.get(slot).copied().unwrap_or(0)
    }
}

/// A differential format (`<dxf>`): what a conditional format changes, or
/// the color a filter looks for. Parts it doesn't set are `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dxf {
    /// As the file has it; [`StyleBook::add_dxf`] writes it anew.
    pub xml: String,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<Underline>,
    pub strike: Option<bool>,
    pub font_color: Option<Color>,
    /// The fill's color: `Some(None)` is "no fill".
    pub fill: Option<Option<Color>>,
    pub border: Option<Border>,
    pub num_fmt: Option<String>,
}

/// Everything of `styles.xml`, and the theme it uses.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleBook {
    /// Custom number formats: (id, code).
    pub num_fmts: Vec<(u32, String)>,
    pub fonts: Vec<Font>,
    pub fills: Vec<Fill>,
    pub borders: Vec<Border>,
    pub style_xfs: Vec<Xf>,
    pub cell_xfs: Vec<Xf>,
    pub named: Vec<NamedStyle>,
    /// Format records of conditional formats, filters and tables, which
    /// point at them by place: they only grow, too.
    pub(crate) dxfs: Vec<Dxf>,
    /// Parts written as they were read.
    pub(crate) table_styles: Option<String>,
    pub(crate) colors: Option<String>,
    pub(crate) ext_lst: Option<String>,
    /// `<styleSheet …>` as written (its namespaces).
    pub(crate) root: Option<String>,
    /// Attributes of `<fonts>` other than `count` (`x14ac:knownFonts`).
    pub(crate) fonts_attrs: String,
    /// The palette `<indexedColors>` replaces, if it does.
    pub indexed: Option<Vec<u32>>,
    pub theme: ThemeColors,
    /// `xl/theme/theme1.xml` as the file had it.
    pub theme_xml: Option<Arc<Vec<u8>>>,
    /// Parsed number formats by id.
    formats: HashMap<u32, Arc<NumberFormat>>,
}

impl Default for StyleBook {
    /// A new workbook's styles, as Excel makes them (Calibri 11).
    fn default() -> Self {
        // Excel's other cell styles (Good, Heading 1…) are added to the
        // file when first used ([`StyleBook::named_style`]).
        let mut book = StyleBook {
            num_fmts: Vec::new(),
            fonts: vec![Font {
                scheme: None,
                ..Font::default()
            }],
            fills: vec![
                Fill::none(),
                Fill::Pattern {
                    pattern: "gray125".to_owned(),
                    fg: None,
                    bg: None,
                },
            ],
            borders: vec![Border::default()],
            style_xfs: vec![Xf::default()],
            cell_xfs: vec![Xf {
                xf_id: Some(0),
                ..Xf::default()
            }],
            named: vec![NamedStyle {
                name: "Normal".to_owned(),
                xf_id: 0,
                builtin_id: Some(0),
                ..NamedStyle::default()
            }],
            dxfs: Vec::new(),
            table_styles: None,
            colors: None,
            ext_lst: None,
            root: None,
            fonts_attrs: String::new(),
            indexed: None,
            theme: ThemeColors::default(),
            theme_xml: None,
            formats: HashMap::new(),
        };
        book.index_formats();
        book
    }
}

/// A format change the user asks for, applied to each cell's format.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatChange {
    FontName(String),
    FontSize(f64),
    Bold(bool),
    Italic(bool),
    Underline(Underline),
    Strike(bool),
    VertAlign(VertAlign),
    FontColor(Color),
    /// `None`: no fill.
    Fill(Option<Color>),
    /// Sides to set (`None`: leave the side as it is).
    Edges {
        left: Option<Edge>,
        top: Option<Edge>,
        right: Option<Edge>,
        bottom: Option<Edge>,
    },
    /// Remove every side and diagonal.
    NoBorders,
    HAlign(HAlign),
    VAlign(VAlign),
    Wrap(bool),
    Indent(u32),
    Rotation(u32),
    Shrink(bool),
    NumberFormat(String),
    /// Apply a cell style ([`StyleBook::named`] index): the cell takes the
    /// style's whole format.
    NamedStyle(usize),
    /// Back to the Normal style (Clear Formats).
    Clear,
}

/// What a format looks like, colors resolved: what the grid and toolbar
/// need.
#[derive(Debug, Clone, PartialEq)]
pub struct CellLook {
    pub font: Font,
    /// 0xRRGGBB, `None` for automatic (black).
    pub font_color: Option<u32>,
    /// The fill's color, `None` for no fill. Patterns are shown as a blend.
    pub fill: Option<u32>,
    /// left, top, right, bottom, diagonal: style and 0xRRGGBB.
    pub edges: [(LineStyle, u32); 5],
    pub diagonal_up: bool,
    pub diagonal_down: bool,
    pub alignment: Alignment,
    pub number_format: Arc<NumberFormat>,
    pub number_format_code: String,
    pub locked: bool,
    pub hidden: bool,
}

impl CellLook {
    /// The color sorting and filtering by color go by: the fill, or
    /// (`font`) the text, where black is automatic.
    pub fn color_of(&self, font: bool) -> Option<u32> {
        if font {
            self.font_color.filter(|&rgb| rgb != 0)
        } else {
            self.fill
        }
    }
}

impl StyleBook {
    /// The number format code with `id`.
    pub fn code(&self, id: u32) -> String {
        if let Some((_, code)) = self.num_fmts.iter().find(|(i, _)| *i == id) {
            return code.clone();
        }
        numfmt::builtin_code(id).unwrap_or("General").to_owned()
    }

    /// The parsed number format with `id`.
    pub fn format(&self, id: u32) -> Arc<NumberFormat> {
        if let Some(f) = self.formats.get(&id) {
            return f.clone();
        }
        Arc::new(NumberFormat::parse(&self.code(id)))
    }

    /// Parses every number format once (after reading or adding).
    pub(crate) fn index_formats(&mut self) {
        let mut ids: Vec<u32> = self.num_fmts.iter().map(|(id, _)| *id).collect();
        ids.extend(0..=49);
        for id in ids {
            if !self.formats.contains_key(&id) {
                let parsed = Arc::new(NumberFormat::parse(&self.code(id)));
                self.formats.insert(id, parsed);
            }
        }
    }

    /// The id of number format `code`, added if new.
    pub fn num_fmt_id(&mut self, code: &str) -> u32 {
        if let Some((id, _)) = self.num_fmts.iter().find(|(_, c)| c == code) {
            return *id;
        }
        if let Some(id) = numfmt::builtin_id(code) {
            return id;
        }
        let id = self
            .num_fmts
            .iter()
            .map(|(id, _)| *id + 1)
            .max()
            .unwrap_or(164)
            .max(164);
        self.num_fmts.push((id, code.to_owned()));
        self.formats.insert(id, Arc::new(NumberFormat::parse(code)));
        id
    }

    /// The cell format at `index` (index 0 if out of range).
    pub fn xf(&self, index: u32) -> &Xf {
        self.cell_xfs
            .get(index as usize)
            .or_else(|| self.cell_xfs.first())
            .unwrap_or(&DEFAULT_XF)
    }

    pub fn font(&self, index: u32) -> &Font {
        self.fonts
            .get(index as usize)
            .or_else(|| self.fonts.first())
            .unwrap_or(&DEFAULT_FONT)
    }

    fn fill(&self, index: u32) -> Option<&Fill> {
        self.fills.get(index as usize)
    }

    fn border(&self, index: u32) -> Option<&Border> {
        self.borders.get(index as usize)
    }

    /// The default font (the Normal style's).
    pub fn default_font(&self) -> &Font {
        let xf = self.style_xfs.first().map_or(0, |x| x.font);
        self.font(xf)
    }

    /// 0xRRGGBB of `color`; `None` for automatic.
    pub fn resolve(&self, color: Color) -> Option<u32> {
        match color {
            Color::Auto => None,
            Color::Argb(argb) => Some(argb & 0x00FF_FFFF),
            Color::Theme { index, tint } => Some(apply_tint(self.theme.get(index), tint)),
            Color::Indexed(i) => {
                if i == 64 || i == 65 {
                    // System foreground / background.
                    return None;
                }
                let palette = self.indexed.as_deref().unwrap_or(&DEFAULT_INDEXED);
                palette.get(i as usize).copied()
            }
        }
    }

    /// The color a format's `[Red]`/`[ColorN]` names.
    pub fn format_color(&self, color: numfmt::FormatColor) -> u32 {
        match color {
            numfmt::FormatColor::Rgb(rgb) => rgb,
            numfmt::FormatColor::Indexed(i) => self.resolve(Color::Indexed(i)).unwrap_or(0),
        }
    }

    /// What cell format `index` looks like.
    pub fn look(&self, index: u32) -> CellLook {
        let xf = self.xf(index);
        let font = self.font(xf.font).clone();
        let font_color = font.color.and_then(|c| self.resolve(c));
        let fill = self.fill(xf.fill).and_then(|f| match f {
            Fill::Pattern { pattern, fg, bg } => match pattern.as_str() {
                "none" => None,
                "solid" => Some(fg.and_then(|c| self.resolve(c)).unwrap_or(0)),
                p => {
                    // A pattern shows as its two colors blended by how much
                    // of the cell the pattern covers.
                    let fg = fg.and_then(|c| self.resolve(c)).unwrap_or(0);
                    let bg = bg.and_then(|c| self.resolve(c)).unwrap_or(0xFF_FFFF);
                    Some(palette::blend(fg, bg, palette::pattern_coverage(p)))
                }
            },
            Fill::Gradient { colors, .. } => {
                let first = colors
                    .first()
                    .and_then(|c| self.resolve(*c))
                    .unwrap_or(0xFF_FFFF);
                let last = colors
                    .last()
                    .and_then(|c| self.resolve(*c))
                    .unwrap_or(first);
                Some(palette::blend(first, last, 0.5))
            }
        });
        let edge = |e: &Edge| (e.style, e.color.and_then(|c| self.resolve(c)).unwrap_or(0));
        let none = (LineStyle::None, 0);
        let edges = match self.border(xf.border) {
            Some(b) => [
                edge(&b.left),
                edge(&b.top),
                edge(&b.right),
                edge(&b.bottom),
                edge(&b.diagonal),
            ],
            None => [none; 5],
        };
        let (diagonal_up, diagonal_down) = self
            .border(xf.border)
            .map_or((false, false), |b| (b.diagonal_up, b.diagonal_down));
        let protection = xf.protection.unwrap_or_default();
        CellLook {
            font,
            font_color,
            fill,
            edges,
            diagonal_up,
            diagonal_down,
            alignment: xf.alignment.unwrap_or_default(),
            number_format: self.format(xf.num_fmt),
            number_format_code: self.code(xf.num_fmt),
            locked: protection.locked.unwrap_or(true),
            hidden: protection.hidden.unwrap_or(false),
        }
    }

    /// The color `<dxf>` number `index` fills with (`font`: writes in).
    pub(crate) fn dxf_color(&self, index: u32, font: bool) -> Option<u32> {
        let dxf = self.dxfs.get(index as usize)?;
        let color = if font { dxf.font_color } else { dxf.fill? };
        self.resolve(color?)
    }

    /// The index of `dxf`, added if new.
    pub fn add_dxf(&mut self, dxf: Dxf) -> u32 {
        let xml = write::dxf(&dxf);
        let at = match self.dxfs.iter().position(|d| d.xml == xml) {
            Some(at) => at,
            None => {
                self.dxfs.push(Dxf { xml, ..dxf });
                self.dxfs.len() - 1
            }
        };
        u32::try_from(at).unwrap_or(0)
    }

    /// The `<dxf>` a color filter needs for `color` (`None`: no fill, or
    /// automatic).
    pub fn color_dxf(&mut self, color: Option<u32>, font: bool) -> u32 {
        let color = color.map(Color::rgb);
        self.add_dxf(if font {
            Dxf {
                font_color: Some(color.unwrap_or(Color::Auto)),
                ..Dxf::default()
            }
        } else {
            Dxf {
                fill: Some(color),
                ..Dxf::default()
            }
        })
    }

    fn find_or_add<T: PartialEq + Clone>(list: &mut Vec<T>, item: T) -> u32 {
        if let Some(i) = list.iter().position(|x| *x == item) {
            return u32::try_from(i).unwrap_or(0);
        }
        list.push(item);
        u32::try_from(list.len() - 1).unwrap_or(0)
    }

    /// The index of cell format `xf`, added if new.
    pub fn add_xf(&mut self, xf: Xf) -> u32 {
        Self::find_or_add(&mut self.cell_xfs, xf)
    }

    /// Cell format `index` with `change` applied: its index, added if new.
    pub fn with_change(&mut self, index: u32, change: &FormatChange) -> u32 {
        let mut xf = self.xf(index).clone();
        match change {
            FormatChange::FontName(_)
            | FormatChange::FontSize(_)
            | FormatChange::Bold(_)
            | FormatChange::Italic(_)
            | FormatChange::Underline(_)
            | FormatChange::Strike(_)
            | FormatChange::VertAlign(_)
            | FormatChange::FontColor(_) => {
                let mut font = self.font(xf.font).clone();
                match change {
                    FormatChange::FontName(name) => {
                        font.name.clone_from(name);
                        // A chosen font is no longer the theme's.
                        font.scheme = None;
                    }
                    FormatChange::FontSize(size) => font.size = *size,
                    FormatChange::Bold(b) => font.bold = *b,
                    FormatChange::Italic(i) => font.italic = *i,
                    FormatChange::Underline(u) => font.underline = *u,
                    FormatChange::Strike(s) => font.strike = *s,
                    FormatChange::VertAlign(v) => font.vert_align = *v,
                    FormatChange::FontColor(c) => font.color = Some(*c),
                    _ => {}
                }
                xf.font = Self::find_or_add(&mut self.fonts, font);
                xf.apply_font = Some(true);
            }
            FormatChange::Fill(color) => {
                let fill = match color {
                    Some(c) => Fill::solid(*c),
                    None => Fill::none(),
                };
                xf.fill = if fill == Fill::none() {
                    0
                } else {
                    Self::find_or_add(&mut self.fills, fill)
                };
                xf.apply_fill = Some(true);
            }
            FormatChange::Edges {
                left,
                top,
                right,
                bottom,
            } => {
                let mut border = self.border(xf.border).cloned().unwrap_or_default();
                for (side, edge) in [
                    (&mut border.left, left),
                    (&mut border.top, top),
                    (&mut border.right, right),
                    (&mut border.bottom, bottom),
                ] {
                    if let Some(edge) = edge {
                        *side = *edge;
                    }
                }
                xf.border = Self::find_or_add(&mut self.borders, border);
                xf.apply_border = Some(true);
            }
            FormatChange::NoBorders => {
                xf.border = Self::find_or_add(&mut self.borders, Border::default());
                xf.apply_border = Some(true);
            }
            FormatChange::HAlign(_)
            | FormatChange::VAlign(_)
            | FormatChange::Wrap(_)
            | FormatChange::Indent(_)
            | FormatChange::Rotation(_)
            | FormatChange::Shrink(_) => {
                let mut a = xf.alignment.unwrap_or_default();
                match change {
                    FormatChange::HAlign(h) => {
                        a.horizontal = *h;
                        // Excel drops the indent for alignments without one.
                        if !matches!(h, HAlign::Left | HAlign::Right | HAlign::Distributed) {
                            a.indent = 0;
                        }
                    }
                    FormatChange::VAlign(v) => a.vertical = *v,
                    FormatChange::Wrap(w) => {
                        a.wrap = *w;
                        if *w {
                            a.shrink = false;
                        }
                    }
                    FormatChange::Indent(i) => {
                        a.indent = (*i).min(250);
                        if a.indent > 0
                            && !matches!(
                                a.horizontal,
                                HAlign::Left | HAlign::Right | HAlign::Distributed
                            )
                        {
                            a.horizontal = HAlign::Left;
                        }
                    }
                    FormatChange::Rotation(r) => a.rotation = *r,
                    FormatChange::Shrink(s) => {
                        a.shrink = *s;
                        if *s {
                            a.wrap = false;
                        }
                    }
                    _ => {}
                }
                xf.alignment = (!a.is_default()).then_some(a);
                xf.apply_alignment = Some(true);
            }
            FormatChange::NumberFormat(code) => {
                xf.num_fmt = self.num_fmt_id(code);
                xf.apply_number_format = Some(true);
            }
            FormatChange::NamedStyle(i) => {
                let Some(style) = self.named.get(*i).cloned() else {
                    return index;
                };
                let base = self
                    .style_xfs
                    .get(style.xf_id as usize)
                    .cloned()
                    .unwrap_or_default();
                xf = Xf {
                    xf_id: Some(style.xf_id),
                    apply_number_format: None,
                    apply_font: None,
                    apply_fill: None,
                    apply_border: None,
                    apply_alignment: None,
                    apply_protection: None,
                    quote_prefix: xf.quote_prefix,
                    ..base
                };
            }
            FormatChange::Clear => {
                let base = self.style_xfs.first().cloned().unwrap_or_default();
                xf = Xf {
                    xf_id: Some(0),
                    apply_number_format: None,
                    apply_font: None,
                    apply_fill: None,
                    apply_border: None,
                    apply_alignment: None,
                    apply_protection: None,
                    ..base
                };
            }
        }
        self.add_xf(xf)
    }

    /// Cell format `index` with number format `code` and quote prefix
    /// `quote` (as IronCalc set them while reading typed input).
    pub fn with_number_format(&mut self, index: u32, code: &str, quote: bool) -> u32 {
        let mut xf = self.xf(index).clone();
        let id = self.num_fmt_id(code);
        if xf.num_fmt == id && xf.quote_prefix == quote {
            return index;
        }
        if xf.num_fmt != id {
            xf.num_fmt = id;
            xf.apply_number_format = Some(true);
        }
        xf.quote_prefix = quote;
        self.add_xf(xf)
    }

    /// The cell style `name`, added from Excel's built-in styles if the
    /// workbook doesn't have it yet: its index in [`StyleBook::named`].
    pub fn named_style(&mut self, name: &str) -> Option<usize> {
        if let Some(i) = self
            .named
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
        {
            return Some(i);
        }
        let builtin = palette::BUILTIN_STYLES
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))?;
        let mut font = self.default_font().clone();
        if let Some(size) = builtin.size {
            font.size = size;
        }
        font.bold |= builtin.bold;
        font.italic |= builtin.italic;
        if let Some(color) = builtin.font_color {
            font.color = Some(color);
        }
        let font = Self::find_or_add(&mut self.fonts, font);
        let fill = match builtin.fill {
            Some(c) => Self::find_or_add(&mut self.fills, Fill::solid(c)),
            None => 0,
        };
        let border = match builtin.bottom {
            Some(edge) => Self::find_or_add(
                &mut self.borders,
                Border {
                    bottom: edge,
                    ..Border::default()
                },
            ),
            None => 0,
        };
        let num_fmt = match builtin.num_fmt {
            Some(code) => self.num_fmt_id(code),
            None => 0,
        };
        let xf = Xf {
            num_fmt,
            font,
            fill,
            border,
            xf_id: None,
            apply_number_format: Some(builtin.num_fmt.is_some()),
            apply_fill: Some(builtin.fill.is_some()),
            apply_border: Some(builtin.bottom.is_some()),
            apply_alignment: Some(false),
            apply_protection: Some(false),
            ..Xf::default()
        };
        self.style_xfs.push(xf);
        let xf_id = u32::try_from(self.style_xfs.len() - 1).unwrap_or(0);
        self.named.push(NamedStyle {
            name: builtin.name.to_owned(),
            xf_id,
            builtin_id: Some(builtin.builtin_id),
            ..NamedStyle::default()
        });
        Some(self.named.len() - 1)
    }

    /// The names of the cell styles to offer: the workbook's, then
    /// Excel's built-in ones it doesn't have yet.
    pub fn style_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .named
            .iter()
            .filter(|s| s.hidden != Some(true))
            .map(|s| s.name.clone())
            .collect();
        for b in palette::BUILTIN_STYLES {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(b.name)) {
                names.push(b.name.to_owned());
            }
        }
        names
    }

    /// Reads `styles.xml` (and the theme part, if any).
    pub fn read(styles: &[u8], theme: Option<Vec<u8>>) -> Result<StyleBook, String> {
        let mut book = parse::styles(styles)?;
        if let Some(theme) = theme {
            if let Some(colors) = parse::theme_colors(&theme) {
                book.theme = colors;
            }
            book.theme_xml = Some(Arc::new(theme));
        }
        book.index_formats();
        Ok(book)
    }

    /// `styles.xml` for this book; `dxfs` is IronCalc's `<dxfs>` element,
    /// used when the workbook has more of them than it was read with.
    pub fn to_xml(&self, dxfs: Option<&str>) -> String {
        write::styles(self, dxfs)
    }
}

static DEFAULT_XF: Xf = Xf {
    num_fmt: 0,
    font: 0,
    fill: 0,
    border: 0,
    xf_id: None,
    apply_number_format: None,
    apply_font: None,
    apply_fill: None,
    apply_border: None,
    apply_alignment: None,
    apply_protection: None,
    quote_prefix: false,
    pivot_button: false,
    alignment: None,
    protection: None,
};

static DEFAULT_FONT: std::sync::LazyLock<Font> = std::sync::LazyLock::new(Font::default);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_share_formats() {
        let mut book = StyleBook::default();
        book.index_formats();
        let bold = book.with_change(0, &FormatChange::Bold(true));
        assert_eq!(bold, 1);
        assert_eq!(book.with_change(0, &FormatChange::Bold(true)), bold);
        assert!(book.look(bold).font.bold);
        let back = book.with_change(bold, &FormatChange::Bold(false));
        // Same font as the default, but `applyFont` is set: a new record.
        assert_eq!(book.xf(back).font, 0);
        let pct = book.with_change(0, &FormatChange::NumberFormat("0.0%".to_owned()));
        assert_eq!(book.xf(pct).num_fmt, 164);
        assert_eq!(book.look(pct).number_format_code, "0.0%");
        let builtin = book.with_change(0, &FormatChange::NumberFormat("0.00%".to_owned()));
        assert_eq!(book.xf(builtin).num_fmt, 10);
    }

    #[test]
    fn resolves_colors() {
        let book = StyleBook::default();
        assert_eq!(
            book.resolve(Color::Theme {
                index: 1,
                tint: 0.0
            }),
            Some(0x000000)
        );
        assert_eq!(
            book.resolve(Color::Theme {
                index: 0,
                tint: 0.0
            }),
            Some(0xFFFFFF)
        );
        assert_eq!(
            book.resolve(Color::Theme {
                index: 0,
                tint: -0.5
            }),
            Some(0x808080)
        );
        assert_eq!(book.resolve(Color::Indexed(10)), Some(0xFF0000));
        assert_eq!(book.resolve(Color::Indexed(64)), None);
        assert_eq!(book.resolve(Color::rgb(0x123456)), Some(0x123456));
    }

    #[test]
    fn adds_builtin_cell_styles() {
        let mut book = StyleBook::default();
        let good = book.named_style("Good").unwrap_or(0);
        assert_eq!(book.named[good].name, "Good");
        let xf = book.with_change(0, &FormatChange::NamedStyle(good));
        let look = book.look(xf);
        assert_eq!(look.fill, Some(0xC6EFCE));
        assert_eq!(look.font_color, Some(0x006100));
        assert!(book.style_names().iter().any(|n| n == "Heading 1"));
    }
}
