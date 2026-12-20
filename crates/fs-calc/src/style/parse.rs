//! Reading `styles.xml` and a theme's colors.

use std::collections::HashMap;

use super::{
    Alignment, Border, Color, Dxf, Edge, Fill, Font, HAlign, LineStyle, NamedStyle, Protection,
    StyleBook, ThemeColors, Underline, VAlign, VertAlign, Xf,
};
use crate::xlsx::xml::{Tok, Tokens, attr_value, attrs};

type Attrs = HashMap<String, String>;

fn read_attrs(raw: &[u8]) -> Result<Attrs, String> {
    let mut map = HashMap::new();
    for (k, v) in attrs(raw) {
        let key = String::from_utf8_lossy(k).into_owned();
        map.insert(key, attr_value(v)?.into_owned());
    }
    Ok(map)
}

fn flag(a: &Attrs, key: &str) -> Option<bool> {
    a.get(key).map(|v| matches!(v.as_str(), "1" | "true"))
}

fn num<T: std::str::FromStr>(a: &Attrs, key: &str) -> Option<T> {
    a.get(key).and_then(|v| v.trim().parse().ok())
}

/// `<b/>`, `<b val="0"/>`: on unless `val` says off.
fn on(a: &Attrs) -> bool {
    !matches!(a.get("val").map(String::as_str), Some("0" | "false"))
}

pub(crate) fn color(a: &Attrs) -> Option<Color> {
    if flag(a, "auto") == Some(true) {
        return Some(Color::Auto);
    }
    if let Some(rgb) = a.get("rgb") {
        let hex = rgb.trim();
        let value = u32::from_str_radix(hex, 16).ok()?;
        return Some(if hex.len() <= 6 {
            Color::Argb(0xFF00_0000 | value)
        } else {
            Color::Argb(value)
        });
    }
    if let Some(index) = num::<u32>(a, "theme") {
        return Some(Color::Theme {
            index,
            tint: num(a, "tint").unwrap_or(0.0),
        });
    }
    num::<u32>(a, "indexed").map(Color::Indexed)
}

/// The text of the element starting at `start` whose start token was just
/// read (`empty`: it was `<x/>`), and moves past it.
fn raw_element<'a>(
    text: &'a [u8],
    tokens: &mut Tokens<'a>,
    name: &[u8],
    start: usize,
    empty: bool,
) -> Result<&'a str, String> {
    if !empty {
        let mut depth = 1;
        while let Some(tok) = tokens.next()? {
            match tok {
                Tok::Start(n, _) if n == name => depth += 1,
                Tok::End(n) if n == name => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    std::str::from_utf8(&text[start..tokens.pos()]).map_err(|_| "styles aren't UTF-8".to_owned())
}

/// Skips to the end of the element just started.
fn skip(tokens: &mut Tokens<'_>, name: &[u8]) -> Result<(), String> {
    let mut depth = 1;
    while let Some(tok) = tokens.next()? {
        match tok {
            Tok::Start(n, _) if n == name => depth += 1,
            Tok::End(n) if n == name => {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn font(tokens: &mut Tokens<'_>) -> Result<Font, String> {
    let mut f = Font {
        name: String::new(),
        size: 11.0,
        color: None,
        family: None,
        ..Font::default()
    };
    while let Some(tok) = tokens.next()? {
        let (name, raw, empty) = match tok {
            Tok::End(b"font") => break,
            Tok::Start(n, a) => (n, a, false),
            Tok::Empty(n, a) => (n, a, true),
            _ => continue,
        };
        let a = read_attrs(raw)?;
        match name {
            b"b" => f.bold = on(&a),
            b"i" => f.italic = on(&a),
            b"strike" => f.strike = on(&a),
            b"outline" => f.outline = on(&a),
            b"shadow" => f.shadow = on(&a),
            b"condense" => f.condense = on(&a),
            b"extend" => f.extend = on(&a),
            b"u" => {
                f.underline = match a.get("val").map(String::as_str) {
                    None | Some("single") => Underline::Single,
                    Some("double") => Underline::Double,
                    Some("singleAccounting") => Underline::SingleAccounting,
                    Some("doubleAccounting") => Underline::DoubleAccounting,
                    _ => Underline::None,
                }
            }
            b"vertAlign" => {
                f.vert_align = match a.get("val").map(String::as_str) {
                    Some("superscript") => VertAlign::Superscript,
                    Some("subscript") => VertAlign::Subscript,
                    _ => VertAlign::Baseline,
                }
            }
            b"sz" => f.size = num(&a, "val").unwrap_or(11.0),
            b"color" => f.color = color(&a),
            b"name" | b"rFont" => f.name = a.get("val").cloned().unwrap_or_default(),
            b"family" => f.family = num(&a, "val"),
            b"charset" => f.charset = num(&a, "val"),
            b"scheme" => f.scheme = a.get("val").cloned(),
            _ => {}
        }
        if !empty {
            skip(tokens, name)?;
        }
    }
    Ok(f)
}

fn fill<'a>(text: &'a [u8], tokens: &mut Tokens<'a>) -> Result<Fill, String> {
    let mut result = Fill::none();
    loop {
        let before = tokens.pos();
        let Some(tok) = tokens.next()? else { break };
        match tok {
            Tok::End(b"fill") => break,
            Tok::Start(b"patternFill", raw) | Tok::Empty(b"patternFill", raw) => {
                let a = read_attrs(raw)?;
                let (mut fg, mut bg) = (None, None);
                if matches!(tok, Tok::Start(..)) {
                    while let Some(t) = tokens.next()? {
                        match t {
                            Tok::End(b"patternFill") => break,
                            Tok::Start(b"fgColor", c) | Tok::Empty(b"fgColor", c) => {
                                fg = color(&read_attrs(c)?);
                            }
                            Tok::Start(b"bgColor", c) | Tok::Empty(b"bgColor", c) => {
                                bg = color(&read_attrs(c)?);
                            }
                            _ => {}
                        }
                    }
                }
                // No pattern type with colors: Excel reads it as none.
                let pattern = a
                    .get("patternType")
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                result = Fill::Pattern { pattern, fg, bg };
            }
            Tok::Start(b"gradientFill", _) | Tok::Empty(b"gradientFill", _) => {
                let empty = matches!(tok, Tok::Empty(..));
                let xml = raw_element(text, tokens, b"gradientFill", before, empty)?.to_owned();
                let mut colors = Vec::new();
                let mut inner = Tokens::new(xml.as_bytes());
                while let Some(t) = inner.next()? {
                    if let Tok::Start(b"color", c) | Tok::Empty(b"color", c) = t
                        && let Some(c) = color(&read_attrs(c)?)
                    {
                        colors.push(c);
                    }
                }
                result = Fill::Gradient { xml, colors };
            }
            _ => {}
        }
    }
    Ok(result)
}

fn border(raw: &[u8], tokens: &mut Tokens<'_>, empty: bool) -> Result<Border, String> {
    let a = read_attrs(raw)?;
    let mut b = Border {
        diagonal_up: flag(&a, "diagonalUp").unwrap_or(false),
        diagonal_down: flag(&a, "diagonalDown").unwrap_or(false),
        outline: flag(&a, "outline"),
        ..Border::default()
    };
    if empty {
        return Ok(b);
    }
    while let Some(tok) = tokens.next()? {
        let (name, raw, empty) = match tok {
            Tok::End(b"border") => break,
            Tok::Start(n, a) => (n, a, false),
            Tok::Empty(n, a) => (n, a, true),
            _ => continue,
        };
        let a = read_attrs(raw)?;
        let mut edge = Edge {
            style: a
                .get("style")
                .map_or(LineStyle::None, |s| LineStyle::from_name(s)),
            color: None,
        };
        if !empty {
            while let Some(t) = tokens.next()? {
                match t {
                    Tok::End(n) if n == name => break,
                    Tok::Start(b"color", c) | Tok::Empty(b"color", c) => {
                        edge.color = color(&read_attrs(c)?);
                    }
                    _ => {}
                }
            }
        }
        match name {
            b"left" | b"start" => b.left = edge,
            b"right" | b"end" => b.right = edge,
            b"top" => b.top = edge,
            b"bottom" => b.bottom = edge,
            b"diagonal" => b.diagonal = edge,
            b"vertical" => b.vertical = edge,
            b"horizontal" => b.horizontal = edge,
            _ => {}
        }
    }
    Ok(b)
}

fn xf(raw: &[u8], tokens: &mut Tokens<'_>, empty: bool) -> Result<Xf, String> {
    let a = read_attrs(raw)?;
    let mut x = Xf {
        num_fmt: num(&a, "numFmtId").unwrap_or(0),
        font: num(&a, "fontId").unwrap_or(0),
        fill: num(&a, "fillId").unwrap_or(0),
        border: num(&a, "borderId").unwrap_or(0),
        xf_id: num(&a, "xfId"),
        apply_number_format: flag(&a, "applyNumberFormat"),
        apply_font: flag(&a, "applyFont"),
        apply_fill: flag(&a, "applyFill"),
        apply_border: flag(&a, "applyBorder"),
        apply_alignment: flag(&a, "applyAlignment"),
        apply_protection: flag(&a, "applyProtection"),
        quote_prefix: flag(&a, "quotePrefix").unwrap_or(false),
        pivot_button: flag(&a, "pivotButton").unwrap_or(false),
        alignment: None,
        protection: None,
    };
    if empty {
        return Ok(x);
    }
    while let Some(tok) = tokens.next()? {
        let (name, raw, empty) = match tok {
            Tok::End(b"xf") => break,
            Tok::Start(n, a) => (n, a, false),
            Tok::Empty(n, a) => (n, a, true),
            _ => continue,
        };
        let a = read_attrs(raw)?;
        match name {
            b"alignment" => {
                let pick = |key: &str| a.get(key).map(String::as_str);
                x.alignment = Some(Alignment {
                    horizontal: pick("horizontal")
                        .and_then(|h| HAlign::ALL.iter().find(|(_, n)| *n == h))
                        .map_or(HAlign::General, |(v, _)| *v),
                    vertical: pick("vertical")
                        .and_then(|v| VAlign::ALL.iter().find(|(_, n)| *n == v))
                        .map_or(VAlign::Bottom, |(v, _)| *v),
                    wrap: flag(&a, "wrapText").unwrap_or(false),
                    indent: num(&a, "indent").unwrap_or(0),
                    rotation: num(&a, "textRotation").unwrap_or(0),
                    shrink: flag(&a, "shrinkToFit").unwrap_or(false),
                    reading_order: num(&a, "readingOrder").unwrap_or(0),
                    justify_last_line: flag(&a, "justifyLastLine").unwrap_or(false),
                    relative_indent: num(&a, "relativeIndent").unwrap_or(0),
                });
            }
            b"protection" => {
                x.protection = Some(Protection {
                    locked: flag(&a, "locked"),
                    hidden: flag(&a, "hidden"),
                });
            }
            _ => {}
        }
        if !empty {
            skip(tokens, name)?;
        }
    }
    Ok(x)
}

/// Parses `styles.xml`.
pub(crate) fn styles(text: &[u8]) -> Result<StyleBook, String> {
    let mut book = StyleBook {
        fonts: Vec::new(),
        fills: Vec::new(),
        borders: Vec::new(),
        style_xfs: Vec::new(),
        cell_xfs: Vec::new(),
        named: Vec::new(),
        ..StyleBook::default()
    };
    let mut tokens = Tokens::new(text);
    let mut section: Vec<u8> = Vec::new();
    loop {
        let before = tokens.pos();
        let Some(tok) = tokens.next()? else { break };
        let (name, raw, empty) = match tok {
            Tok::Start(n, a) => (n, a, false),
            Tok::Empty(n, a) => (n, a, true),
            Tok::End(n) => {
                if n == section.as_slice() {
                    section.clear();
                }
                continue;
            }
            _ => continue,
        };
        match (section.as_slice(), name) {
            (_, b"styleSheet") => {
                let tag = std::str::from_utf8(&text[before..tokens.pos()])
                    .map_err(|_| "styles aren't UTF-8".to_owned())?;
                book.root = Some(tag.trim_end_matches("/>").trim_end_matches('>').to_owned());
            }
            (
                b"",
                b"numFmts" | b"fonts" | b"fills" | b"borders" | b"cellStyleXfs" | b"cellXfs"
                | b"cellStyles",
            ) => {
                if name == b"fonts" {
                    let mut extra = String::new();
                    for (k, v) in attrs(raw) {
                        if k != b"count" {
                            extra.push(' ');
                            extra.push_str(&String::from_utf8_lossy(k));
                            extra.push_str("=\"");
                            extra.push_str(&String::from_utf8_lossy(v));
                            extra.push('"');
                        }
                    }
                    book.fonts_attrs = extra;
                }
                if !empty {
                    section = name.to_vec();
                }
            }
            (b"", b"dxfs" | b"tableStyles" | b"colors" | b"extLst") => {
                let xml = raw_element(text, &mut tokens, name, before, empty)?.to_owned();
                match name {
                    b"dxfs" => book.dxfs = dxfs(&xml)?,
                    b"tableStyles" => book.table_styles = Some(xml),
                    b"colors" => {
                        book.indexed = indexed_colors(&xml)?;
                        book.colors = Some(xml);
                    }
                    _ => book.ext_lst = Some(xml),
                }
            }
            (b"numFmts", b"numFmt") => {
                let a = read_attrs(raw)?;
                if let (Some(id), Some(code)) = (num::<u32>(&a, "numFmtId"), a.get("formatCode")) {
                    book.num_fmts.push((id, code.clone()));
                }
                if !empty {
                    skip(&mut tokens, name)?;
                }
            }
            (b"fonts", b"font") => {
                book.fonts.push(if empty {
                    Font {
                        name: String::new(),
                        color: None,
                        family: None,
                        ..Font::default()
                    }
                } else {
                    font(&mut tokens)?
                });
            }
            (b"fills", b"fill") => {
                book.fills.push(if empty {
                    Fill::none()
                } else {
                    fill(text, &mut tokens)?
                });
            }
            (b"borders", b"border") => book.borders.push(border(raw, &mut tokens, empty)?),
            (b"cellStyleXfs", b"xf") => book.style_xfs.push(xf(raw, &mut tokens, empty)?),
            (b"cellXfs", b"xf") => book.cell_xfs.push(xf(raw, &mut tokens, empty)?),
            (b"cellStyles", b"cellStyle") => {
                let a = read_attrs(raw)?;
                let extra = if empty {
                    String::new()
                } else {
                    let inner_start = tokens.pos();
                    skip(&mut tokens, name)?;
                    let end = tokens.pos();
                    let inner = std::str::from_utf8(&text[inner_start..end])
                        .map_err(|_| "styles aren't UTF-8".to_owned())?;
                    inner
                        .rfind("</")
                        .map_or(inner, |at| &inner[..at])
                        .to_owned()
                };
                book.named.push(NamedStyle {
                    name: a.get("name").cloned().unwrap_or_default(),
                    xf_id: num(&a, "xfId").unwrap_or(0),
                    builtin_id: num(&a, "builtinId"),
                    i_level: num(&a, "iLevel"),
                    hidden: flag(&a, "hidden"),
                    custom_builtin: flag(&a, "customBuiltin"),
                    extra,
                });
            }
            _ => {
                if !empty && !section.is_empty() {
                    skip(&mut tokens, name)?;
                }
            }
        }
    }
    // Excel needs these; a file without them still opens.
    if book.fonts.is_empty() {
        book.fonts.push(Font::default());
    }
    if book.fills.is_empty() {
        book.fills.push(Fill::none());
    }
    if book.fills.len() < 2 {
        book.fills.push(Fill::Pattern {
            pattern: "gray125".to_owned(),
            fg: None,
            bg: None,
        });
    }
    if book.borders.is_empty() {
        book.borders.push(Border::default());
    }
    if book.style_xfs.is_empty() {
        book.style_xfs.push(Xf::default());
    }
    if book.cell_xfs.is_empty() {
        book.cell_xfs.push(Xf {
            xf_id: Some(0),
            ..Xf::default()
        });
    }
    if book.named.is_empty() {
        book.named.push(NamedStyle {
            name: "Normal".to_owned(),
            xf_id: 0,
            builtin_id: Some(0),
            ..NamedStyle::default()
        });
    }
    Ok(book)
}

/// The records of `<dxfs>`.
fn dxfs(xml: &str) -> Result<Vec<Dxf>, String> {
    let text = xml.as_bytes();
    let mut tokens = Tokens::new(text);
    let mut out = Vec::new();
    loop {
        let before = tokens.pos();
        let Some(tok) = tokens.next()? else { break };
        let empty = match tok {
            Tok::Start(b"dxf", _) => false,
            Tok::Empty(b"dxf", _) => true,
            _ => continue,
        };
        let xml = raw_element(text, &mut tokens, b"dxf", before, empty)?;
        out.push(dxf(xml)?);
    }
    Ok(out)
}

pub(crate) fn dxf(xml: &str) -> Result<Dxf, String> {
    let text = xml.as_bytes();
    let mut tokens = Tokens::new(text);
    let mut d = Dxf {
        xml: xml.trim().to_owned(),
        ..Dxf::default()
    };
    // Which part of the font a tag sets: `font` can't tell "not bold" from
    // "doesn't say".
    let mut in_font = false;
    loop {
        let mut look = Tokens::new(&text[tokens.pos()..]);
        let Some(tok) = look.next()? else { break };
        match tok {
            Tok::Start(b"font", _) => in_font = true,
            Tok::End(b"font") => in_font = false,
            Tok::Start(n, raw) | Tok::Empty(n, raw) if in_font => {
                let a = read_attrs(raw)?;
                match n {
                    b"b" => d.bold = Some(on(&a)),
                    b"i" => d.italic = Some(on(&a)),
                    b"strike" => d.strike = Some(on(&a)),
                    b"u" => {
                        d.underline = Some(match a.get("val").map(String::as_str) {
                            None | Some("single" | "singleAccounting") => Underline::Single,
                            Some("double" | "doubleAccounting") => Underline::Double,
                            _ => Underline::None,
                        });
                    }
                    b"color" => d.font_color = color(&a),
                    _ => {}
                }
            }
            Tok::Start(b"fill", _) => {
                tokens.next()?;
                // Excel fills with `bgColor` here (a solid pattern's type is
                // often left out), and writes both for filters.
                let mut none = false;
                let (mut fg, mut bg) = (None, None);
                while let Some(t) = tokens.next()? {
                    match t {
                        Tok::End(b"fill") => break,
                        Tok::Start(b"patternFill", raw) | Tok::Empty(b"patternFill", raw) => {
                            none = read_attrs(raw)?
                                .get("patternType")
                                .is_some_and(|p| p == "none");
                        }
                        Tok::Start(b"fgColor", raw) | Tok::Empty(b"fgColor", raw) => {
                            fg = color(&read_attrs(raw)?);
                        }
                        Tok::Start(b"bgColor" | b"color", raw)
                        | Tok::Empty(b"bgColor" | b"color", raw) => {
                            bg = bg.or(color(&read_attrs(raw)?));
                        }
                        _ => {}
                    }
                }
                d.fill = if none {
                    Some(None)
                } else {
                    bg.or(fg).map(Some)
                };
                continue;
            }
            Tok::Start(b"border", _) | Tok::Empty(b"border", _) => {
                let empty = matches!(tok, Tok::Empty(..));
                let raw = match tok {
                    Tok::Start(_, raw) | Tok::Empty(_, raw) => raw,
                    _ => b"",
                };
                tokens.next()?;
                d.border = Some(border(raw, &mut tokens, empty)?);
                continue;
            }
            Tok::Start(b"numFmt", raw) | Tok::Empty(b"numFmt", raw) => {
                d.num_fmt = read_attrs(raw)?.get("formatCode").cloned();
            }
            _ => {}
        }
        tokens.next()?;
    }
    Ok(d)
}

/// The palette in `<colors><indexedColors>`, if any.
fn indexed_colors(xml: &str) -> Result<Option<Vec<u32>>, String> {
    let mut tokens = Tokens::new(xml.as_bytes());
    let mut inside = false;
    let mut colors = Vec::new();
    while let Some(tok) = tokens.next()? {
        match tok {
            Tok::Start(b"indexedColors", _) => inside = true,
            Tok::End(b"indexedColors") => inside = false,
            Tok::Empty(b"rgbColor", a) | Tok::Start(b"rgbColor", a) if inside => {
                let a = read_attrs(a)?;
                let rgb = a
                    .get("rgb")
                    .and_then(|v| u32::from_str_radix(v.trim(), 16).ok())
                    .unwrap_or(0);
                colors.push(rgb & 0x00FF_FFFF);
            }
            _ => {}
        }
    }
    Ok((!colors.is_empty()).then_some(colors))
}

/// The colors of a theme part's `<a:clrScheme>`.
pub(crate) fn theme_colors(xml: &[u8]) -> Option<ThemeColors> {
    const SLOTS: [&[u8]; 12] = [
        b"dk1",
        b"lt1",
        b"dk2",
        b"lt2",
        b"accent1",
        b"accent2",
        b"accent3",
        b"accent4",
        b"accent5",
        b"accent6",
        b"hlink",
        b"folHlink",
    ];
    let mut colors = ThemeColors::default();
    let mut tokens = Tokens::new(xml);
    let mut slot: Option<usize> = None;
    let mut in_scheme = false;
    let mut found = 0;
    while let Ok(Some(tok)) = tokens.next() {
        match tok {
            Tok::Start(b"clrScheme", _) => in_scheme = true,
            Tok::End(b"clrScheme") => break,
            Tok::Start(name, _) if in_scheme => {
                slot = SLOTS.iter().position(|s| *s == name).or(slot);
            }
            Tok::Empty(b"srgbClr", a) | Tok::Start(b"srgbClr", a) if in_scheme => {
                if let (Some(i), Ok(a)) = (slot, read_attrs(a))
                    && let Some(v) = a.get("val").and_then(|v| u32::from_str_radix(v, 16).ok())
                {
                    colors.0[i] = v;
                    found += 1;
                }
            }
            Tok::Empty(b"sysClr", a) | Tok::Start(b"sysClr", a) if in_scheme => {
                if let (Some(i), Ok(a)) = (slot, read_attrs(a)) {
                    let value = a
                        .get("lastClr")
                        .and_then(|v| u32::from_str_radix(v, 16).ok());
                    let value = value.or(match a.get("val").map(String::as_str) {
                        Some("windowText") => Some(0x000000),
                        Some("window") => Some(0xFFFFFF),
                        _ => None,
                    });
                    if let Some(v) = value {
                        colors.0[i] = v;
                        found += 1;
                    }
                }
            }
            _ => {}
        }
    }
    (found > 0).then_some(colors)
}
