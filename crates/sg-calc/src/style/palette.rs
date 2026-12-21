//! Excel's color palette, tints and built-in cell styles.

use super::{Color, Edge, LineStyle};

/// Excel's default indexed palette (`indexed="n"`), 0xRRGGBB.
pub static DEFAULT_INDEXED: [u32; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, //
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, //
    0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, //
    0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, //
    0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, //
    0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, //
    0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, //
    0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

/// `rgb` lightened (tint > 0) or darkened (tint < 0) as Excel does: in
/// HSL, the lightness moves toward white or black by the tint.
pub fn apply_tint(rgb: u32, tint: f64) -> u32 {
    if tint == 0.0 || !tint.is_finite() {
        return rgb;
    }
    let (h, s, l) = to_hsl(rgb);
    let l = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    };
    from_hsl(h, s, l.clamp(0.0, 1.0))
}

fn channel(rgb: u32, shift: u32) -> f64 {
    f64::from((rgb >> shift) & 0xFF) / 255.0
}

fn to_hsl(rgb: u32) -> (f64, f64, f64) {
    let (r, g, b) = (channel(rgb, 16), channel(rgb, 8), channel(rgb, 0));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> u32 {
    let to_byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u32;
    if s == 0.0 {
        let v = to_byte(l);
        return (v << 16) | (v << 8) | v;
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (to_byte(hue(h + 1.0 / 3.0)) << 16) | (to_byte(hue(h)) << 8) | to_byte(hue(h - 1.0 / 3.0))
}

/// `a` over `b` covering `share` (0–1) of the area.
pub(crate) fn blend(a: u32, b: u32, share: f64) -> u32 {
    let mix = |shift: u32| {
        let x = channel(a, shift) * share + channel(b, shift) * (1.0 - share);
        ((x * 255.0).round().clamp(0.0, 255.0) as u32) << shift
    };
    mix(16) | mix(8) | mix(0)
}

/// How much of a cell a fill pattern's foreground covers.
pub(crate) fn pattern_coverage(pattern: &str) -> f64 {
    match pattern {
        "darkGray" => 0.75,
        "mediumGray" => 0.5,
        "lightGray" => 0.25,
        "gray125" => 0.125,
        "gray0625" => 0.0625,
        "darkHorizontal" | "darkVertical" | "darkDown" | "darkUp" | "darkGrid" | "darkTrellis" => {
            0.5
        }
        _ => 0.25,
    }
}

/// One of Excel's built-in cell styles.
pub(crate) struct BuiltinStyle {
    pub name: &'static str,
    pub builtin_id: u32,
    pub size: Option<f64>,
    pub bold: bool,
    pub italic: bool,
    pub font_color: Option<Color>,
    pub fill: Option<Color>,
    pub bottom: Option<Edge>,
    pub num_fmt: Option<&'static str>,
}

const fn rgb(c: u32) -> Option<Color> {
    Some(Color::Argb(0xFF00_0000 | c))
}

const fn theme(index: u32, tint: f64) -> Option<Color> {
    Some(Color::Theme { index, tint })
}

const fn edge(style: LineStyle, color: Option<Color>) -> Option<Edge> {
    Some(Edge { style, color })
}

const PLAIN: BuiltinStyle = BuiltinStyle {
    name: "",
    builtin_id: 0,
    size: None,
    bold: false,
    italic: false,
    font_color: None,
    fill: None,
    bottom: None,
    num_fmt: None,
};

/// Excel's built-in cell styles (Office theme), as the Cell Styles gallery
/// offers them.
pub(crate) static BUILTIN_STYLES: &[BuiltinStyle] = &[
    BuiltinStyle {
        name: "Good",
        builtin_id: 26,
        font_color: rgb(0x006100),
        fill: rgb(0xC6EFCE),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Bad",
        builtin_id: 27,
        font_color: rgb(0x9C0006),
        fill: rgb(0xFFC7CE),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Neutral",
        builtin_id: 28,
        font_color: rgb(0x9C5700),
        fill: rgb(0xFFEB9C),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Title",
        builtin_id: 15,
        size: Some(18.0),
        font_color: theme(3, 0.0),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Heading 1",
        builtin_id: 16,
        size: Some(15.0),
        bold: true,
        font_color: theme(3, 0.0),
        bottom: edge(LineStyle::Thick, theme(4, 0.0)),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Heading 2",
        builtin_id: 17,
        size: Some(13.0),
        bold: true,
        font_color: theme(3, 0.0),
        bottom: edge(LineStyle::Thick, theme(4, 0.499_984_740_745_262_3)),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Heading 3",
        builtin_id: 18,
        bold: true,
        font_color: theme(3, 0.0),
        bottom: edge(LineStyle::Medium, theme(4, 0.399_975_585_192_419_2)),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Heading 4",
        builtin_id: 19,
        bold: true,
        font_color: theme(3, 0.0),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Total",
        builtin_id: 25,
        bold: true,
        font_color: theme(1, 0.0),
        bottom: edge(LineStyle::Double, theme(4, 0.0)),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Note",
        builtin_id: 10,
        fill: rgb(0xFFFFCC),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Warning Text",
        builtin_id: 11,
        font_color: rgb(0xFF0000),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Explanatory Text",
        builtin_id: 53,
        italic: true,
        font_color: rgb(0x7F7F7F),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Input",
        builtin_id: 20,
        font_color: rgb(0x3F3F76),
        fill: rgb(0xFFCC99),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Output",
        builtin_id: 21,
        bold: true,
        font_color: rgb(0x3F3F3F),
        fill: rgb(0xF2F2F2),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Calculation",
        builtin_id: 22,
        bold: true,
        font_color: rgb(0xFA7D00),
        fill: rgb(0xF2F2F2),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Check Cell",
        builtin_id: 23,
        bold: true,
        font_color: theme(0, 0.0),
        fill: rgb(0xA5A5A5),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Linked Cell",
        builtin_id: 24,
        font_color: rgb(0xFA7D00),
        bottom: edge(LineStyle::Double, rgb(0xFF8001)),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Comma",
        builtin_id: 3,
        num_fmt: Some("_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)"),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Comma [0]",
        builtin_id: 6,
        num_fmt: Some("_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Currency",
        builtin_id: 4,
        num_fmt: Some("_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)"),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Currency [0]",
        builtin_id: 7,
        num_fmt: Some("_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)"),
        ..PLAIN
    },
    BuiltinStyle {
        name: "Percent",
        builtin_id: 5,
        num_fmt: Some("0%"),
        ..PLAIN
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tints_like_excel() {
        // White darkened 5%, 15%, 25%: Excel's F2F2F2, D9D9D9, BFBFBF.
        assert_eq!(apply_tint(0xFFFFFF, -0.049_989_318_521_683_4), 0xF2F2F2);
        assert_eq!(apply_tint(0xFFFFFF, -0.149_998_474_074_526_2), 0xD9D9D9);
        assert_eq!(apply_tint(0xFFFFFF, -0.249_977_111_117_893), 0xBFBFBF);
        // Accent 1 (4472C4) lighter 80%: DAE3F3.
        assert_eq!(apply_tint(0x4472C4, 0.799_981_688_894_314_4), 0xDAE3F3);
        assert_eq!(apply_tint(0x123456, 0.0), 0x123456);
    }
}
