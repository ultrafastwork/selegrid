//! HTML on the clipboard (`HTML Format`): a table whose cells carry what
//! they show and CSS for their formats, the way Excel writes it. Browsers,
//! Word and Google Sheets write tables too; their cells are read the same
//! way.

use std::collections::HashMap;
use std::fmt::Write as _;

use fs_calc::style::{
    CellLook, Color, Edge, FormatChange, HAlign, LineStyle, Underline, VAlign, VertAlign,
};
use fs_calc::{BlockData, CellArea, CellValue, ForeignBlock, ForeignCell, ForeignInput};

use super::markup::{Piece, attr, decode_entities, escape_into, pieces};
use super::{covered, named_format, number_text, shown, used_size};

// ---------------------------------------------------------------------------
// Writing

/// A color as CSS writes it.
fn css_color(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFF_FFFF)
}

/// A number format code inside a CSS string.
fn css_string(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 8);
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push_str("\\0022");
                if chars
                    .peek()
                    .is_some_and(|n| n.is_ascii_hexdigit() || *n == ' ')
                {
                    out.push(' ');
                }
            }
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out
}

fn border_css(style: LineStyle, rgb: u32) -> String {
    let (width, line) = match style {
        LineStyle::None => return "none".to_owned(),
        LineStyle::Thin => (".5pt", "solid"),
        LineStyle::Medium => ("1.0pt", "solid"),
        LineStyle::Thick => ("1.5pt", "solid"),
        LineStyle::Double => ("2.0pt", "double"),
        LineStyle::Hair => (".5pt", "hairline"),
        LineStyle::Dotted => (".5pt", "dotted"),
        LineStyle::Dashed => (".5pt", "dashed"),
        LineStyle::MediumDashed => ("1.0pt", "dashed"),
        LineStyle::DashDot => (".5pt", "dot-dash"),
        LineStyle::MediumDashDot => ("1.0pt", "dot-dash"),
        LineStyle::DashDotDot => (".5pt", "dot-dot-dash"),
        LineStyle::MediumDashDotDot => ("1.0pt", "dot-dot-dash"),
        LineStyle::SlantDashDot => ("1.0pt", "dot-dash-slanted"),
    };
    format!("{width} {line} {}", css_color(rgb))
}

/// The CSS of a look, where it differs from the table's (`base`: font name
/// and size).
fn look_css(look: &CellLook, base: (&str, f64)) -> String {
    let mut css = String::new();
    let f = &look.font;
    if let Some(c) = look.font_color {
        let _ = write!(css, "color:{};", css_color(c));
    }
    if f.size != base.1 {
        let _ = write!(css, "font-size:{:.1}pt;", f.size);
    }
    if f.bold {
        css.push_str("font-weight:700;");
    }
    if f.italic {
        css.push_str("font-style:italic;");
    }
    match f.underline {
        Underline::None => {}
        Underline::Single | Underline::SingleAccounting => {
            css.push_str("text-decoration:underline;text-underline-style:single;");
        }
        Underline::Double | Underline::DoubleAccounting => {
            css.push_str("text-decoration:underline;text-underline-style:double;");
        }
    }
    if f.strike {
        css.push_str("text-decoration:line-through;");
    }
    match f.vert_align {
        VertAlign::Superscript => css.push_str("vertical-align:super;"),
        VertAlign::Subscript => css.push_str("vertical-align:sub;"),
        VertAlign::Baseline => {}
    }
    if f.name != base.0 {
        let _ = write!(css, "font-family:\"{}\";", f.name.replace('"', ""));
    }
    if !look.number_format_code.eq_ignore_ascii_case("general") {
        let _ = write!(
            css,
            "mso-number-format:\"{}\";",
            css_string(&look.number_format_code)
        );
    }
    let a = &look.alignment;
    let h = match a.horizontal {
        HAlign::General => None,
        HAlign::Left => Some("left"),
        HAlign::Center => Some("center"),
        HAlign::Right => Some("right"),
        HAlign::Fill => Some("fill"),
        HAlign::Justify => Some("justify"),
        HAlign::CenterContinuous => Some("center-across"),
        HAlign::Distributed => Some("distributed"),
    };
    if let Some(h) = h {
        let _ = write!(css, "text-align:{h};");
    }
    let v = match a.vertical {
        VAlign::Top => Some("top"),
        VAlign::Center => Some("middle"),
        VAlign::Bottom => None,
        VAlign::Justify => Some("justify"),
        VAlign::Distributed => Some("distributed"),
    };
    if let Some(v) = v {
        let _ = write!(css, "vertical-align:{v};");
    }
    if a.indent > 0 {
        let _ = write!(
            css,
            "padding-left:{}pt;mso-char-indent-count:{};",
            a.indent * 9,
            a.indent
        );
    }
    if a.wrap {
        css.push_str("white-space:normal;");
    }
    match a.rotation {
        0 => {}
        255 => css.push_str("layout-flow:vertical;"),
        r @ 1..=90 => {
            let _ = write!(css, "mso-rotate:{r};");
        }
        r => {
            let _ = write!(css, "mso-rotate:-{};", r.saturating_sub(90));
        }
    }
    for (name, (style, rgb)) in ["left", "top", "right", "bottom"]
        .iter()
        .zip(look.edges.iter())
    {
        if *style != LineStyle::None {
            let _ = write!(css, "border-{name}:{};", border_css(*style, *rgb));
        }
    }
    if let Some(fill) = look.fill {
        let _ = write!(css, "background:{};mso-pattern:auto none;", css_color(fill));
    }
    css
}

/// `html` wrapped as Windows' `HTML Format` (a header with byte offsets).
pub(crate) fn cf_html(html: &str) -> String {
    const HEADER: &str = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\n\
StartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    let start = HEADER.len();
    let frag = html
        .find("<!--StartFragment-->")
        .map_or(0, |n| n + "<!--StartFragment-->".len());
    let frag_end = html.find("<!--EndFragment-->").unwrap_or(html.len());
    let header = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
        start,
        start + html.len(),
        start + frag,
        start + frag_end
    );
    let mut out = String::with_capacity(header.len() + html.len());
    out.push_str(&header);
    out.push_str(html);
    out
}

/// The block as `HTML Format`.
pub fn write_html(data: &BlockData) -> String {
    let (rows, cols) = used_size(data);
    // The table's font: the one most cells use.
    let mut uses: HashMap<(&str, u64), usize> = HashMap::new();
    for c in &data.cells {
        if let Some(l) = data.looks.get(&c.style) {
            *uses
                .entry((l.font.name.as_str(), l.font.size.to_bits()))
                .or_default() += 1;
        }
    }
    let (base_name, base_size) = uses
        .iter()
        .max_by_key(|(k, n)| (**n, std::cmp::Reverse(k.0)))
        .map_or(("Calibri", 11.0), |((name, size), _)| {
            (*name, f64::from_bits(*size))
        });
    let mut out = String::with_capacity(data.cells.len() * 48 + 2048);
    out.push_str(
        "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"\r\n\
xmlns:x=\"urn:schemas-microsoft-com:office:excel\"\r\n\
xmlns=\"http://www.w3.org/TR/REC-html40\">\r\n<head>\r\n\
<meta http-equiv=Content-Type content=\"text/html; charset=utf-8\">\r\n\
<meta name=ProgId content=Excel.Sheet>\r\n\
<meta name=Generator content=\"",
    );
    out.push_str(crate::APP_NAME);
    out.push_str(
        "\">\r\n<style>\r\n<!--table\r\n\
\t{mso-displayed-decimal-separator:\"\\.\";\r\n\tmso-displayed-thousand-separator:\"\\,\";}\r\n\
br\r\n\t{mso-data-placement:same-cell;}\r\ntd\r\n\t{padding-top:1px;padding-right:1px;padding-left:1px;\
mso-ignore:padding;color:black;",
    );
    let _ = write!(
        out,
        "font-size:{base_size:.1}pt;font-weight:400;font-style:normal;text-decoration:none;\
font-family:\"{}\", sans-serif;mso-number-format:General;text-align:general;\
vertical-align:bottom;border:none;mso-background-source:auto;mso-pattern:auto;\
white-space:nowrap;mso-rotate:0;}}\r\n",
        base_name.replace('"', "")
    );
    let mut ids: Vec<u32> = data.looks.keys().copied().collect();
    ids.sort_unstable();
    let mut classes: HashMap<u32, bool> = HashMap::new();
    for id in ids {
        let Some(look) = data.looks.get(&id) else {
            continue;
        };
        let css = look_css(look, (base_name, base_size));
        if !css.is_empty() {
            let _ = write!(out, ".xl{id}\r\n\t{{{css}}}\r\n");
        }
        classes.insert(id, !css.is_empty());
    }
    out.push_str(
        "-->\r\n</style>\r\n</head>\r\n<body>\r\n\
<table border=0 cellpadding=0 cellspacing=0 style='border-collapse:collapse'>\r\n\
<!--StartFragment-->\r\n",
    );
    let mut at = data
        .cells
        .iter()
        .filter(|c| c.row < rows && c.col < cols)
        .peekable();
    for r in 0..rows {
        out.push_str(" <tr>\r\n");
        let mut c = 0;
        while c < cols {
            if covered(&data.merges, r, c) {
                c += 1;
                continue;
            }
            // Cells inside a merge come in order but are never written.
            while at
                .next_if(|d| d.row < r || (d.row == r && d.col < c))
                .is_some()
            {}
            let cell = at.next_if(|d| d.row == r && d.col == c);
            out.push_str("  <td");
            let merge = data.merges.iter().find(|m| m.top == r && m.left == c);
            if let Some(m) = merge {
                if m.right > m.left {
                    let _ = write!(out, " colspan={}", m.right - m.left + 1);
                }
                if m.bottom > m.top {
                    let _ = write!(out, " rowspan={}", m.bottom - m.top + 1);
                }
            }
            if let Some(d) = cell {
                if classes.get(&d.style).copied().unwrap_or(false) {
                    let _ = write!(out, " class=xl{}", d.style);
                }
                match &d.value {
                    CellValue::Number(v) => {
                        let _ = write!(out, " align=right x:num=\"{}\"", number_text(*v));
                    }
                    CellValue::Bool(b) => {
                        let _ = write!(
                            out,
                            " align=center x:bool=\"{}\"",
                            if *b { "TRUE" } else { "FALSE" }
                        );
                    }
                    CellValue::Error(_) => out.push_str(" align=center"),
                    // Text that would be read as a number stays text.
                    CellValue::Text(t) if super::reads_as_value(t) => {
                        out.push_str(" style='mso-number-format:\"\\@\"'");
                    }
                    CellValue::Text(_) | CellValue::Empty => {}
                }
                out.push('>');
                escape_into(&mut out, &shown(d, data.looks.get(&d.style)), "<br>");
            } else {
                out.push('>');
            }
            out.push_str("</td>\r\n");
            c += merge.map_or(1, |m| m.right - m.left + 1);
        }
        // Whatever is left on this row (inside a merge) is skipped.
        while at.next_if(|d| d.row == r).is_some() {}
        out.push_str(" </tr>\r\n");
    }
    out.push_str("<!--EndFragment-->\r\n</table>\r\n</body>\r\n</html>\r\n");
    cf_html(&out)
}

// ---------------------------------------------------------------------------
// Reading

type Rules = HashMap<String, Vec<(String, String)>>;

/// The rules of a style sheet, by selector (lowercase).
fn css_rules(css: &str, rules: &mut Rules) {
    let mut text = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        text.push_str(&rest[..at]);
        rest = rest[at + 2..]
            .find("*/")
            .map_or("", |e| &rest[at + 2 + e + 2..]);
    }
    text.push_str(rest);
    let text = text.replace("<!--", " ").replace("-->", " ");
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        let selectors = &rest[..open];
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let body = &rest[open + 1..open + close];
        let decls = declarations(body);
        for s in selectors.split(',') {
            let s = s.trim().to_ascii_lowercase();
            if !s.is_empty() && !s.starts_with('@') {
                rules.entry(s).or_default().extend(decls.iter().cloned());
            }
        }
        rest = &rest[open + close + 1..];
    }
}

/// `a:b; c:"d;e"` as pairs (names lowercase).
fn declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut parts = Vec::new();
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (c, quote) {
            ('\\', _) => escaped = true,
            ('"' | '\'', None) => quote = Some(c),
            (c, Some(q)) if c == q => quote = None,
            (';', None) => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    for p in parts {
        if let Some((k, v)) = p.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            if !k.is_empty() {
                out.push((k, v.trim().to_owned()));
            }
        }
    }
    out
}

/// A CSS string or word without quotes, escapes decoded.
fn css_text(value: &str) -> String {
    let v = value.trim();
    let v = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(v);
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.extend(chars.next());
        }
        if hex.is_empty() {
            out.extend(chars.next());
            continue;
        }
        if chars.peek() == Some(&' ') {
            chars.next();
        }
        out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
    }
    out
}

/// A CSS color: `#rgb`, `#rrggbb`, `rgb(…)` or a name.
fn parse_color(value: &str) -> Option<u32> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        let hex: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
        return match hex.len() {
            6 => u32::from_str_radix(&hex, 16).ok(),
            3 => {
                let n = u32::from_str_radix(&hex, 16).ok()?;
                let (r, g, b) = ((n >> 8) & 0xF, (n >> 4) & 0xF, n & 0xF);
                Some((r * 17) << 16 | (g * 17) << 8 | (b * 17))
            }
            _ => None,
        };
    }
    if let Some(args) = v.strip_prefix("rgb(").or_else(|| v.strip_prefix("rgba(")) {
        let mut n = args
            .trim_end_matches(')')
            .split(',')
            .map(|p| p.trim().parse::<f64>().ok());
        let r = n.next()??.clamp(0.0, 255.0) as u32;
        let g = n.next()??.clamp(0.0, 255.0) as u32;
        let b = n.next()??.clamp(0.0, 255.0) as u32;
        if let Some(Some(a)) = n.next()
            && a == 0.0
        {
            return None;
        }
        return Some(r << 16 | g << 8 | b);
    }
    Some(match v.as_str() {
        "black" | "windowtext" => 0x000000,
        "white" | "window" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "lime" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "aqua" | "cyan" => 0x00FFFF,
        "fuchsia" | "magenta" => 0xFF00FF,
        "silver" => 0xC0C0C0,
        "gray" | "grey" => 0x808080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "navy" => 0x000080,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "orange" => 0xFFA500,
        _ => return None,
    })
}

/// Points from `14.0pt`, `16px`, `1.2em` (of 11pt).
fn points(value: &str) -> Option<f64> {
    let v = value.trim().to_ascii_lowercase();
    let num = |s: &str| s.trim().parse::<f64>().ok();
    if let Some(n) = v.strip_suffix("pt") {
        num(n)
    } else if let Some(n) = v.strip_suffix("px") {
        num(n).map(|p| p * 0.75)
    } else if let Some(n) = v.strip_suffix("em") {
        num(n).map(|e| e * 11.0)
    } else {
        num(&v)
    }
}

fn first_family(value: &str) -> Option<String> {
    let first = value.split(',').next()?.trim();
    let name = css_text(first);
    let generic = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
    ];
    (!name.is_empty() && !generic.contains(&name.as_str())).then_some(name)
}

/// One side of a border: `1.0pt solid windowtext`.
fn parse_edge(value: &str) -> Option<Edge> {
    let mut width = 1.0;
    let mut line = "solid";
    let mut rgb = None;
    for part in value.split_whitespace() {
        let p = part.to_ascii_lowercase();
        match p.as_str() {
            "none" | "hidden" => return None,
            "solid" | "dashed" | "dotted" | "double" | "hairline" | "dot-dash" | "dot-dot-dash"
            | "dot-dash-slanted" | "groove" | "ridge" | "inset" | "outset" => {
                line = match p.as_str() {
                    "solid" => "solid",
                    "dashed" => "dashed",
                    "dotted" => "dotted",
                    "double" => "double",
                    "hairline" => "hairline",
                    "dot-dash" => "dot-dash",
                    "dot-dot-dash" => "dot-dot-dash",
                    "dot-dash-slanted" => "dot-dash-slanted",
                    _ => "solid",
                }
            }
            "thin" => width = 0.5,
            "medium" => width = 1.0,
            "thick" => width = 1.5,
            _ => {
                if let Some(w) = points(&p).filter(|_| p.ends_with("pt") || p.ends_with("px")) {
                    width = w;
                } else if let Some(c) = parse_color(&p) {
                    rgb = Some(c);
                }
            }
        }
    }
    if width <= 0.0 {
        return None;
    }
    let heavy = width > 0.75;
    let style = match line {
        "double" => LineStyle::Double,
        "hairline" => LineStyle::Hair,
        "dotted" => LineStyle::Dotted,
        "dashed" if heavy => LineStyle::MediumDashed,
        "dashed" => LineStyle::Dashed,
        "dot-dash" if heavy => LineStyle::MediumDashDot,
        "dot-dash" => LineStyle::DashDot,
        "dot-dot-dash" if heavy => LineStyle::MediumDashDotDot,
        "dot-dot-dash" => LineStyle::DashDotDot,
        "dot-dash-slanted" => LineStyle::SlantDashDot,
        _ if width > 1.25 => LineStyle::Thick,
        _ if heavy => LineStyle::Medium,
        _ => LineStyle::Thin,
    };
    Some(Edge {
        style,
        color: rgb.filter(|&c| c != 0).map(Color::rgb),
    })
}

/// A cell's format, as changes, from its CSS (`set`: properties set for
/// it; `base`: the table's defaults, which aren't changes).
fn css_changes(set: &[(String, String)], base: &HashMap<String, String>) -> Vec<FormatChange> {
    let mut props: Vec<(&str, &str)> = Vec::new();
    for (k, v) in set {
        match props.iter_mut().find(|(pk, _)| *pk == k) {
            Some(p) => p.1 = v,
            None => props.push((k, v)),
        }
    }
    let same = |k: &str, v: &str| base.get(k).is_some_and(|b| b.trim() == v.trim());
    let mut out = Vec::new();
    let mut edges: [Option<Edge>; 4] = [None; 4];
    let mut any_edge = false;
    for (k, v) in props {
        let lower = v.to_ascii_lowercase();
        match k {
            "color" if !same(k, v) => {
                if let Some(c) = parse_color(v) {
                    out.push(FormatChange::FontColor(Color::rgb(c)));
                }
            }
            "font-size" if !same(k, v) => {
                if let Some(p) = points(v).filter(|p| *p > 0.0) {
                    out.push(FormatChange::FontSize((p * 2.0).round() / 2.0));
                }
            }
            "font-weight" => {
                let bold = lower == "bold"
                    || lower == "bolder"
                    || lower.parse::<u32>().is_ok_and(|w| w >= 600);
                if bold {
                    out.push(FormatChange::Bold(true));
                }
            }
            "font-style" if lower == "italic" || lower == "oblique" => {
                out.push(FormatChange::Italic(true));
            }
            "text-decoration" | "text-decoration-line" => {
                if lower.contains("underline") {
                    out.push(FormatChange::Underline(Underline::Single));
                }
                if lower.contains("line-through") {
                    out.push(FormatChange::Strike(true));
                }
            }
            "text-underline-style" if lower.contains("double") => {
                out.push(FormatChange::Underline(Underline::Double));
            }
            "font-family" if !same(k, v) => {
                let name = first_family(v);
                let base_name = base.get(k).and_then(|b| first_family(b));
                if let Some(name) = name.filter(|n| Some(n) != base_name.as_ref()) {
                    out.push(FormatChange::FontName(name));
                }
            }
            "mso-number-format" if !same(k, v) => {
                let code = css_text(v);
                let code = named_format(&code).unwrap_or(code);
                if !code.is_empty() && !code.eq_ignore_ascii_case("general") {
                    out.push(FormatChange::NumberFormat(code));
                }
            }
            "text-align" => {
                let h = match lower.as_str() {
                    "left" | "start" => Some(HAlign::Left),
                    "center" => Some(HAlign::Center),
                    "right" | "end" => Some(HAlign::Right),
                    "justify" => Some(HAlign::Justify),
                    "fill" => Some(HAlign::Fill),
                    "center-across" => Some(HAlign::CenterContinuous),
                    "distributed" => Some(HAlign::Distributed),
                    _ => None,
                };
                if let Some(h) = h {
                    out.push(FormatChange::HAlign(h));
                }
            }
            "vertical-align" if !same(k, v) => match lower.as_str() {
                "top" => out.push(FormatChange::VAlign(VAlign::Top)),
                "middle" => out.push(FormatChange::VAlign(VAlign::Center)),
                "justify" => out.push(FormatChange::VAlign(VAlign::Justify)),
                "distributed" => out.push(FormatChange::VAlign(VAlign::Distributed)),
                "super" => out.push(FormatChange::VertAlign(VertAlign::Superscript)),
                "sub" => out.push(FormatChange::VertAlign(VertAlign::Subscript)),
                _ => {}
            },
            "white-space" if lower == "normal" || lower == "pre-wrap" => {
                out.push(FormatChange::Wrap(true));
            }
            "background" | "background-color" => {
                let c = v.split_whitespace().find_map(parse_color);
                if let Some(c) = c {
                    out.push(FormatChange::Fill(Some(Color::rgb(c))));
                }
            }
            "mso-char-indent-count" => {
                if let Some(n) = v.trim().parse::<f64>().ok().filter(|n| *n >= 1.0) {
                    out.push(FormatChange::Indent(n as u32));
                }
            }
            "mso-rotate" => {
                if let Some(r) = v.trim().parse::<i32>().ok().filter(|r| *r != 0) {
                    let r = if r > 0 { r.min(90) } else { 90 + (-r).min(90) };
                    out.push(FormatChange::Rotation(u32::try_from(r).unwrap_or(0)));
                }
            }
            "layout-flow" if lower == "vertical" => out.push(FormatChange::Rotation(255)),
            "border" => {
                let e = parse_edge(v);
                edges = [e; 4];
                any_edge = true;
            }
            "border-left" | "border-top" | "border-right" | "border-bottom" => {
                let i = match k {
                    "border-left" => 0,
                    "border-top" => 1,
                    "border-right" => 2,
                    _ => 3,
                };
                edges[i] = parse_edge(v);
                any_edge = true;
            }
            _ => {}
        }
    }
    if any_edge && edges.iter().any(Option::is_some) {
        out.push(FormatChange::Edges {
            left: edges[0],
            top: edges[1],
            right: edges[2],
            bottom: edges[3],
        });
    }
    out
}

/// Cell text as HTML shows it: runs of white space are one space, `<br>`
/// (`'\0'` here) breaks the line.
fn cell_text(raw: &str) -> String {
    let mut collapsed = String::with_capacity(raw.len());
    let mut space = false;
    for c in raw.chars() {
        if c.is_ascii_whitespace() {
            space = true;
            continue;
        }
        if space && !collapsed.is_empty() && c != '\0' && !collapsed.ends_with('\0') {
            collapsed.push(' ');
        }
        space = false;
        collapsed.push(c);
    }
    collapsed
        .split('\0')
        .map(|l| l.trim_matches(|c: char| c.is_ascii_whitespace()))
        .collect::<Vec<_>>()
        .join("\n")
        .replace('\u{a0}', " ")
}

/// A cell being read.
struct Reading {
    row: u32,
    col: u32,
    text: String,
    props: Vec<(String, String)>,
    base: &'static str,
    value: Option<String>,
}

/// The first table of an HTML page: its cells as typed input with their
/// formats. `None` when there's no table (the text is pasted instead).
pub fn read_html(html: &str) -> Option<ForeignBlock> {
    let pieces = pieces(html, true);
    let mut rules = Rules::new();
    for p in &pieces {
        if let Piece::Raw(css) = p {
            css_rules(css, &mut rules);
        }
    }
    let excel = pieces.iter().any(|p| {
        matches!(p, Piece::Open { name, attrs, .. }
            if name == "meta" && attr(attrs, "content").is_some_and(|c| c.starts_with("Excel.")))
    });
    let base_of = |tag: &str| -> HashMap<String, String> {
        let mut m = HashMap::new();
        for sel in ["table", "td", tag] {
            for (k, v) in rules.get(sel).into_iter().flatten() {
                m.insert(k.clone(), v.clone());
            }
        }
        m
    };
    let td_base = base_of("td");
    let th_base = base_of("th");

    let mut block = ForeignBlock::default();
    // Formats alike are kept once (keyed by how they print).
    let mut looks: HashMap<String, usize> = HashMap::new();
    let mut taken: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    let mut depth = 0u32;
    let mut seen_table = false;
    let mut row: Option<u32> = None;
    let mut col = 0u32;
    let mut reading: Option<Reading> = None;
    let mut next_row = 0u32;

    let mut finish = |block: &mut ForeignBlock, r: Reading| {
        let base = if r.base == "th" { &th_base } else { &td_base };
        let changes = css_changes(&r.props, base);
        let text = cell_text(&r.text);
        let text_format = changes
            .iter()
            .any(|c| matches!(c, FormatChange::NumberFormat(f) if f == "@"));
        let input = match r.value {
            Some(v) if !v.is_empty() => ForeignInput::Typed(v),
            _ if text.is_empty() => ForeignInput::None,
            _ if text_format => ForeignInput::Typed(format!("'{text}")),
            _ => ForeignInput::Typed(text),
        };
        let look = (!changes.is_empty()).then(|| {
            let n = block.looks.len();
            *looks.entry(format!("{changes:?}")).or_insert_with(|| {
                block.looks.push(changes);
                n
            })
        });
        if input == ForeignInput::None && look.is_none() {
            return;
        }
        block.cells.push(ForeignCell {
            row: r.row,
            col: r.col,
            input,
            look,
        });
    };

    for p in pieces {
        match p {
            Piece::Open { name, attrs, .. } => match name.as_str() {
                "table" => {
                    if depth == 0 && seen_table {
                        break;
                    }
                    depth += 1;
                    seen_table = true;
                }
                "tr" if depth == 1 => {
                    if let Some(r) = reading.take() {
                        finish(&mut block, r);
                    }
                    row = Some(next_row);
                    next_row += 1;
                    col = 0;
                    block.rows = block.rows.max(next_row);
                }
                "td" | "th" if depth == 1 => {
                    if let Some(r) = reading.take() {
                        finish(&mut block, r);
                    }
                    let r = match row {
                        Some(r) => r,
                        None => {
                            row = Some(next_row);
                            next_row += 1;
                            block.rows = block.rows.max(next_row);
                            next_row - 1
                        }
                    };
                    while taken.contains(&(r, col)) {
                        col += 1;
                    }
                    let span = |k: &str| {
                        attr(&attrs, k)
                            .and_then(|v| v.trim().parse::<u32>().ok())
                            .unwrap_or(1)
                            .clamp(1, 16_384)
                    };
                    let (cols, rows) = (span("colspan"), span("rowspan"));
                    let mut props: Vec<(String, String)> = Vec::new();
                    if name == "th" {
                        props.push(("font-weight".into(), "700".into()));
                    }
                    if !excel {
                        if let Some(a) = attr(&attrs, "align") {
                            props.push(("text-align".into(), a.to_owned()));
                        }
                        if let Some(c) = attr(&attrs, "bgcolor") {
                            props.push(("background".into(), c.to_owned()));
                        }
                    }
                    for class in attr(&attrs, "class").unwrap_or("").split_whitespace() {
                        let class = class.to_ascii_lowercase();
                        for sel in [format!(".{class}"), format!("{name}.{class}")] {
                            props.extend(rules.get(&sel).into_iter().flatten().cloned());
                        }
                    }
                    let inline = attr(&attrs, "style").map(declarations).unwrap_or_default();
                    // Excel lets long text run over empty cells with a
                    // colspan it marks to be ignored.
                    let spill = inline
                        .iter()
                        .any(|(k, v)| k == "mso-ignore" && v.contains("colspan"));
                    props.extend(inline);
                    let (cols, rows) = if spill { (1, rows) } else { (cols, rows) };
                    if cols > 1 || rows > 1 {
                        block.merges.push(CellArea {
                            top: r,
                            left: col,
                            bottom: r + rows - 1,
                            right: col + cols - 1,
                        });
                        for dr in 0..rows {
                            for dc in 0..cols {
                                taken.insert((r + dr, col + dc));
                            }
                        }
                        block.rows = block.rows.max(r + rows);
                    }
                    let value = attr(&attrs, "x:num")
                        .filter(|v| v.trim().parse::<f64>().is_ok())
                        .map(|v| v.trim().to_owned())
                        .or_else(|| attr(&attrs, "x:bool").map(str::to_owned));
                    reading = Some(Reading {
                        row: r,
                        col,
                        text: String::new(),
                        props,
                        base: if name == "th" { "th" } else { "td" },
                        value,
                    });
                    col += cols;
                    block.cols = block.cols.max(col);
                }
                "br" => {
                    if let Some(r) = reading.as_mut() {
                        r.text.push('\0');
                    }
                }
                "p" | "div" | "li" => {
                    if let Some(r) = reading.as_mut()
                        && !r.text.trim().is_empty()
                    {
                        r.text.push('\0');
                    }
                }
                "b" | "strong" => push_prop(&mut reading, "font-weight", "700"),
                "i" | "em" => push_prop(&mut reading, "font-style", "italic"),
                "u" => push_prop(&mut reading, "text-decoration", "underline"),
                "s" | "strike" | "del" => {
                    push_prop(&mut reading, "text-decoration", "line-through")
                }
                _ => {}
            },
            Piece::Close(name) => match name.as_str() {
                "table" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        if let Some(r) = reading.take() {
                            finish(&mut block, r);
                        }
                        break;
                    }
                }
                "td" | "th" if depth == 1 => {
                    if let Some(r) = reading.take() {
                        finish(&mut block, r);
                    }
                }
                "tr" if depth == 1 => {
                    if let Some(r) = reading.take() {
                        finish(&mut block, r);
                    }
                    row = None;
                }
                _ => {}
            },
            Piece::Text(t) => {
                if let Some(r) = reading.as_mut() {
                    r.text.push_str(&decode_entities(t));
                }
            }
            Piece::Raw(_) => {}
        }
    }
    if let Some(r) = reading.take() {
        finish(&mut block, r);
    }
    seen_table.then_some(block)
}

fn push_prop(reading: &mut Option<Reading>, k: &str, v: &str) {
    if let Some(r) = reading.as_mut() {
        r.props.push((k.to_owned(), v.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(block: &ForeignBlock, row: u32, col: u32) -> Option<&ForeignCell> {
        block.cells.iter().find(|c| c.row == row && c.col == col)
    }

    fn input(block: &ForeignBlock, row: u32, col: u32) -> ForeignInput {
        cell(block, row, col).map_or(ForeignInput::None, |c| c.input.clone())
    }

    fn look(block: &ForeignBlock, row: u32, col: u32) -> Vec<FormatChange> {
        cell(block, row, col)
            .and_then(|c| c.look)
            .and_then(|l| block.looks.get(l).cloned())
            .unwrap_or_default()
    }

    #[test]
    fn reads_excels_html() {
        let html = include_str!("../../tests/clipboard/excel/html.html");
        let block = read_html(html).unwrap_or_default();
        assert_eq!((block.rows, block.cols), (5, 4));
        assert_eq!(input(&block, 0, 0), ForeignInput::Typed("Name".into()));
        assert_eq!(
            look(&block, 0, 0),
            vec![
                FormatChange::Bold(true),
                FormatChange::Fill(Some(Color::rgb(0xFFFF00))),
                FormatChange::Edges {
                    left: None,
                    top: None,
                    right: None,
                    bottom: Some(Edge {
                        style: LineStyle::Medium,
                        color: None
                    })
                },
            ]
        );
        assert_eq!(input(&block, 1, 1), ForeignInput::Typed("1,234.50".into()));
        assert_eq!(
            look(&block, 1, 1),
            vec![FormatChange::NumberFormat("#,##0.00".into())]
        );
        assert_eq!(
            look(&block, 1, 2),
            vec![FormatChange::NumberFormat("m/d/yyyy".into())]
        );
        assert_eq!(
            input(&block, 2, 0),
            ForeignInput::Typed("Line one\nline two".into())
        );
        assert_eq!(look(&block, 2, 0), vec![FormatChange::Wrap(true)]);
        assert_eq!(
            look(&block, 2, 1),
            vec![
                FormatChange::FontColor(Color::rgb(0xFF0000)),
                FormatChange::NumberFormat("#,##0.00".into())
            ]
        );
        assert_eq!(
            look(&block, 2, 2),
            vec![FormatChange::NumberFormat("0%".into())]
        );
        assert_eq!(input(&block, 3, 3), ForeignInput::Typed("#DIV/0!".into()));
        assert_eq!(
            look(&block, 3, 1),
            vec![],
            "Excel's align=center is not a format"
        );
        assert_eq!(
            block.merges,
            vec![CellArea {
                top: 4,
                left: 0,
                bottom: 4,
                right: 2
            }]
        );
        assert_eq!(input(&block, 4, 3), ForeignInput::Typed("Big".into()));
        assert_eq!(
            look(&block, 4, 3),
            vec![
                FormatChange::FontSize(14.0),
                FormatChange::Italic(true),
                FormatChange::Underline(Underline::Single),
                FormatChange::FontName("Arial".into()),
            ]
        );
    }

    #[test]
    fn reads_web_tables() {
        let html = "<table><tr><th>Item</th><td style='color:#c00;background-color:rgb(255,255,0)'>\
            5 &amp; 6</td></tr><tr><td colspan=2 align=center><b>All</b></td></tr></table>";
        let block = read_html(html).unwrap_or_default();
        assert_eq!((block.rows, block.cols), (2, 2));
        assert_eq!(look(&block, 0, 0), vec![FormatChange::Bold(true)]);
        assert_eq!(input(&block, 0, 1), ForeignInput::Typed("5 & 6".into()));
        assert_eq!(
            look(&block, 0, 1),
            vec![
                FormatChange::FontColor(Color::rgb(0xCC0000)),
                FormatChange::Fill(Some(Color::rgb(0xFFFF00)))
            ]
        );
        assert_eq!(
            look(&block, 1, 0),
            vec![
                FormatChange::HAlign(HAlign::Center),
                FormatChange::Bold(true)
            ]
        );
        assert_eq!(block.merges.len(), 1);
        assert!(read_html("<p>no table</p>").is_none());
        assert_eq!(css_text("\"\\0022$\\0022 \\#\\,\\#\\#0\""), "\"$\"#,##0");
        assert_eq!(css_string("\"$\"#,##0"), "\\0022$\\0022#,##0");
    }
}
