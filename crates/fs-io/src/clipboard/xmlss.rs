//! Excel's XML Spreadsheet (Office 2003 XML) on the clipboard: values with
//! their types, formulas in R1C1 notation, styles and merged cells. Excel
//! puts it on the clipboard with every copy and pastes formulas from it.

use std::collections::HashMap;
use std::fmt::Write as _;

use fs_calc::style::{
    CellLook, Color, Edge, FormatChange, HAlign, LineStyle, Underline, VAlign, VertAlign,
};
use fs_calc::{BlockData, CellArea, CellValue, ForeignBlock, ForeignCell, ForeignInput};

use super::markup::{Piece, attr, decode_entities, escape_into, local, pieces};
use super::{covered, date_serial, named_format, number_text, used_size};

/// XML Spreadsheet for the block.
pub fn write_xml(data: &BlockData) -> String {
    let (rows, cols) = used_size(data);
    let mut out = String::with_capacity(data.cells.len() * 64 + 1024);
    out.push_str(
        "<?xml version=\"1.0\"?>\r\n<?mso-application progid=\"Excel.Sheet\"?>\r\n\
<Workbook xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\"\r\n \
xmlns:o=\"urn:schemas-microsoft-com:office:office\"\r\n \
xmlns:x=\"urn:schemas-microsoft-com:office:excel\"\r\n \
xmlns:ss=\"urn:schemas-microsoft-com:office:spreadsheet\"\r\n \
xmlns:html=\"http://www.w3.org/TR/REC-html40\">\r\n <Styles>\r\n",
    );
    let mut ids: Vec<u32> = data.looks.keys().copied().collect();
    ids.sort_unstable();
    for id in &ids {
        if let Some(look) = data.looks.get(id) {
            write_style(&mut out, *id, look);
        }
    }
    out.push_str(" </Styles>\r\n <Worksheet ss:Name=\"Sheet1\">\r\n");
    let _ = write!(
        out,
        "  <Table ss:ExpandedColumnCount=\"{}\" ss:ExpandedRowCount=\"{}\">\r\n",
        cols.max(1),
        rows.max(1)
    );
    let mut cells = data
        .cells
        .iter()
        .filter(|c| c.row < rows && c.col < cols)
        .peekable();
    let mut last_row: Option<u32> = None;
    while let Some(first) = cells.peek() {
        let row = first.row;
        if last_row.map_or(row == 0, |r| r + 1 == row) {
            out.push_str("   <Row>\r\n");
        } else {
            let _ = write!(out, "   <Row ss:Index=\"{}\">\r\n", row + 1);
        }
        let mut last_col: Option<u32> = None;
        while let Some(cell) = cells.next_if(|c| c.row == row) {
            if covered(&data.merges, cell.row, cell.col) {
                continue;
            }
            out.push_str("    <Cell");
            if !last_col.map_or(cell.col == 0, |c| c + 1 == cell.col) {
                let _ = write!(out, " ss:Index=\"{}\"", cell.col + 1);
            }
            let mut next = cell.col;
            if let Some(m) = data
                .merges
                .iter()
                .find(|m| m.top == cell.row && m.left == cell.col)
            {
                if m.right > m.left {
                    let _ = write!(out, " ss:MergeAcross=\"{}\"", m.right - m.left);
                    next = m.right;
                }
                if m.bottom > m.top {
                    let _ = write!(out, " ss:MergeDown=\"{}\"", m.bottom - m.top);
                }
            }
            last_col = Some(next);
            let _ = write!(out, " ss:StyleID=\"s{}\"", cell.style);
            if let Some(f) = &cell.formula {
                out.push_str(" ss:Formula=\"");
                escape_into(&mut out, f, "&#10;");
                out.push('"');
            }
            let (kind, text) = match &cell.value {
                CellValue::Empty => {
                    out.push_str("/>\r\n");
                    continue;
                }
                CellValue::Number(v) => ("Number", number_text(*v)),
                CellValue::Text(t) => ("String", t.clone()),
                CellValue::Bool(b) => ("Boolean", if *b { "1" } else { "0" }.to_owned()),
                CellValue::Error(e) => ("Error", e.clone()),
            };
            let _ = write!(out, "><Data ss:Type=\"{kind}\">");
            escape_into(&mut out, &text, "&#10;");
            out.push_str("</Data></Cell>\r\n");
        }
        out.push_str("   </Row>\r\n");
        last_row = Some(row);
    }
    out.push_str("  </Table>\r\n </Worksheet>\r\n</Workbook>\r\n");
    out
}

fn hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFF_FFFF)
}

fn write_style(out: &mut String, id: u32, look: &CellLook) {
    let _ = write!(out, "  <Style ss:ID=\"s{id}\">\r\n");
    let a = &look.alignment;
    let mut align = String::new();
    let h = match a.horizontal {
        HAlign::General => None,
        HAlign::Left => Some("Left"),
        HAlign::Center => Some("Center"),
        HAlign::Right => Some("Right"),
        HAlign::Fill => Some("Fill"),
        HAlign::Justify => Some("Justify"),
        HAlign::CenterContinuous => Some("CenterAcrossSelection"),
        HAlign::Distributed => Some("Distributed"),
    };
    if let Some(h) = h {
        let _ = write!(align, " ss:Horizontal=\"{h}\"");
    }
    let v = match a.vertical {
        VAlign::Top => "Top",
        VAlign::Center => "Center",
        VAlign::Bottom => "Bottom",
        VAlign::Justify => "Justify",
        VAlign::Distributed => "Distributed",
    };
    let _ = write!(align, " ss:Vertical=\"{v}\"");
    if a.indent > 0 {
        let _ = write!(align, " ss:Indent=\"{}\"", a.indent);
    }
    match a.rotation {
        0 => {}
        255 => align.push_str(" ss:VerticalText=\"1\""),
        r @ 1..=90 => {
            let _ = write!(align, " ss:Rotate=\"{r}\"");
        }
        r => {
            let _ = write!(align, " ss:Rotate=\"-{}\"", r.saturating_sub(90));
        }
    }
    if a.shrink {
        align.push_str(" ss:ShrinkToFit=\"1\"");
    }
    if a.wrap {
        align.push_str(" ss:WrapText=\"1\"");
    }
    let _ = write!(out, "   <Alignment{align}/>\r\n");
    let names = ["Left", "Top", "Right", "Bottom"];
    let edges: Vec<String> = names
        .iter()
        .zip(look.edges.iter())
        .filter(|(_, (s, _))| *s != LineStyle::None)
        .map(|(pos, (style, color))| {
            let (line, weight) = match style {
                LineStyle::Hair => ("Continuous", 0),
                LineStyle::Medium => ("Continuous", 2),
                LineStyle::Thick => ("Continuous", 3),
                LineStyle::Double => ("Double", 3),
                LineStyle::Dotted => ("Dot", 1),
                LineStyle::Dashed => ("Dash", 1),
                LineStyle::MediumDashed => ("Dash", 2),
                LineStyle::DashDot => ("DashDot", 1),
                LineStyle::MediumDashDot => ("DashDot", 2),
                LineStyle::DashDotDot => ("DashDotDot", 1),
                LineStyle::MediumDashDotDot => ("DashDotDot", 2),
                LineStyle::SlantDashDot => ("SlantDashDot", 2),
                LineStyle::Thin | LineStyle::None => ("Continuous", 1),
            };
            format!(
                "    <Border ss:Position=\"{pos}\" ss:LineStyle=\"{line}\" ss:Weight=\"{weight}\" ss:Color=\"{}\"/>\r\n",
                hex(*color)
            )
        })
        .collect();
    if !edges.is_empty() {
        out.push_str("   <Borders>\r\n");
        for e in edges {
            out.push_str(&e);
        }
        out.push_str("   </Borders>\r\n");
    }
    let f = &look.font;
    out.push_str("   <Font ss:FontName=\"");
    escape_into(out, &f.name, " ");
    let _ = write!(out, "\" ss:Size=\"{}\"", f.size);
    if let Some(c) = look.font_color {
        let _ = write!(out, " ss:Color=\"{}\"", hex(c));
    }
    if f.bold {
        out.push_str(" ss:Bold=\"1\"");
    }
    if f.italic {
        out.push_str(" ss:Italic=\"1\"");
    }
    let underline = match f.underline {
        Underline::None => None,
        Underline::Single => Some("Single"),
        Underline::Double => Some("Double"),
        Underline::SingleAccounting => Some("SingleAccounting"),
        Underline::DoubleAccounting => Some("DoubleAccounting"),
    };
    if let Some(u) = underline {
        let _ = write!(out, " ss:Underline=\"{u}\"");
    }
    if f.strike {
        out.push_str(" ss:StrikeThrough=\"1\"");
    }
    match f.vert_align {
        VertAlign::Superscript => out.push_str(" ss:VerticalAlign=\"Superscript\""),
        VertAlign::Subscript => out.push_str(" ss:VerticalAlign=\"Subscript\""),
        VertAlign::Baseline => {}
    }
    out.push_str("/>\r\n");
    if let Some(fill) = look.fill {
        let _ = write!(
            out,
            "   <Interior ss:Color=\"{}\" ss:Pattern=\"Solid\"/>\r\n",
            hex(fill)
        );
    }
    if !look.number_format_code.eq_ignore_ascii_case("general") {
        out.push_str("   <NumberFormat ss:Format=\"");
        escape_into(out, &look.number_format_code, " ");
        out.push_str("\"/>\r\n");
    }
    if !look.locked || look.hidden {
        let _ = write!(
            out,
            "   <Protection ss:Protected=\"{}\" x:HideFormula=\"{}\"/>\r\n",
            u8::from(look.locked),
            u8::from(look.hidden)
        );
    }
    out.push_str("  </Style>\r\n");
}

/// A style as read: the parent it builds on and what it sets.
#[derive(Debug, Default, Clone)]
struct XmlStyle {
    parent: Option<String>,
    changes: Vec<FormatChange>,
    font: Option<(Option<String>, Option<f64>, Option<u32>)>,
}

fn color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
            Some((r * 17) << 16 | (g * 17) << 8 | (b * 17))
        }
        _ => None,
    }
}

fn on(attrs: &[(String, String)], name: &str) -> bool {
    attr(attrs, name).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Reads one element inside `<Style>`.
fn style_part(name: &str, attrs: &[(String, String)], style: &mut XmlStyle) {
    let changes = &mut style.changes;
    match name {
        "alignment" => {
            let h = match attr(attrs, "horizontal").unwrap_or("") {
                "Left" => Some(HAlign::Left),
                "Center" => Some(HAlign::Center),
                "Right" => Some(HAlign::Right),
                "Fill" => Some(HAlign::Fill),
                "Justify" => Some(HAlign::Justify),
                "CenterAcrossSelection" => Some(HAlign::CenterContinuous),
                "Distributed" | "JustifyDistributed" => Some(HAlign::Distributed),
                _ => None,
            };
            if let Some(h) = h {
                changes.push(FormatChange::HAlign(h));
            }
            let v = match attr(attrs, "vertical").unwrap_or("") {
                "Top" => Some(VAlign::Top),
                "Center" => Some(VAlign::Center),
                "Justify" => Some(VAlign::Justify),
                "Distributed" | "JustifyDistributed" => Some(VAlign::Distributed),
                _ => None,
            };
            if let Some(v) = v {
                changes.push(FormatChange::VAlign(v));
            }
            if on(attrs, "wraptext") {
                changes.push(FormatChange::Wrap(true));
            }
            if on(attrs, "shrinktofit") {
                changes.push(FormatChange::Shrink(true));
            }
            if let Some(n) = attr(attrs, "indent").and_then(|v| v.parse::<u32>().ok())
                && n > 0
            {
                changes.push(FormatChange::Indent(n));
            }
            if on(attrs, "verticaltext") {
                changes.push(FormatChange::Rotation(255));
            } else if let Some(r) = attr(attrs, "rotate").and_then(|v| v.parse::<f64>().ok()) {
                let r = r.round().clamp(-90.0, 90.0) as i32;
                if r != 0 {
                    let r = if r > 0 { r } else { 90 - r };
                    changes.push(FormatChange::Rotation(u32::try_from(r).unwrap_or(0)));
                }
            }
        }
        "border" => {
            let weight = attr(attrs, "weight")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(1.0)
                .round() as i32;
            let line = match (attr(attrs, "linestyle").unwrap_or("Continuous"), weight) {
                ("None", _) => return,
                ("Continuous", 0) => LineStyle::Hair,
                ("Continuous", 2) => LineStyle::Medium,
                ("Continuous", w) if w >= 3 => LineStyle::Thick,
                ("Double", _) => LineStyle::Double,
                ("Dot", _) => LineStyle::Dotted,
                ("Dash", w) if w >= 2 => LineStyle::MediumDashed,
                ("Dash", _) => LineStyle::Dashed,
                ("DashDot", w) if w >= 2 => LineStyle::MediumDashDot,
                ("DashDot", _) => LineStyle::DashDot,
                ("DashDotDot", w) if w >= 2 => LineStyle::MediumDashDotDot,
                ("DashDotDot", _) => LineStyle::DashDotDot,
                ("SlantDashDot", _) => LineStyle::SlantDashDot,
                _ => LineStyle::Thin,
            };
            let edge = Some(Edge {
                style: line,
                color: attr(attrs, "color").and_then(color).map(Color::rgb),
            });
            let (mut left, mut top, mut right, mut bottom) = (None, None, None, None);
            match attr(attrs, "position").unwrap_or("") {
                "Left" => left = edge,
                "Top" => top = edge,
                "Right" => right = edge,
                "Bottom" => bottom = edge,
                _ => return,
            }
            changes.push(FormatChange::Edges {
                left,
                top,
                right,
                bottom,
            });
        }
        "font" => {
            let name = attr(attrs, "fontname").map(str::to_owned);
            let size = attr(attrs, "size").and_then(|v| v.parse::<f64>().ok());
            let rgb = attr(attrs, "color").and_then(color);
            style.font = Some((name, size, rgb));
            if on(attrs, "bold") {
                changes.push(FormatChange::Bold(true));
            }
            if on(attrs, "italic") {
                changes.push(FormatChange::Italic(true));
            }
            if on(attrs, "strikethrough") {
                changes.push(FormatChange::Strike(true));
            }
            let u = match attr(attrs, "underline").unwrap_or("") {
                "Single" => Some(Underline::Single),
                "Double" => Some(Underline::Double),
                "SingleAccounting" => Some(Underline::SingleAccounting),
                "DoubleAccounting" => Some(Underline::DoubleAccounting),
                _ => None,
            };
            if let Some(u) = u {
                changes.push(FormatChange::Underline(u));
            }
            match attr(attrs, "verticalalign").unwrap_or("") {
                "Superscript" => changes.push(FormatChange::VertAlign(VertAlign::Superscript)),
                "Subscript" => changes.push(FormatChange::VertAlign(VertAlign::Subscript)),
                _ => {}
            }
        }
        "interior" => {
            let pattern = attr(attrs, "pattern").unwrap_or("Solid");
            if let Some(rgb) = attr(attrs, "color").and_then(color)
                && pattern != "None"
            {
                changes.push(FormatChange::Fill(Some(Color::rgb(rgb))));
            }
        }
        "numberformat" => {
            if let Some(f) = attr(attrs, "format").filter(|f| !f.is_empty()) {
                let code = named_format(f).unwrap_or_else(|| f.to_owned());
                if !code.eq_ignore_ascii_case("general") {
                    changes.push(FormatChange::NumberFormat(code));
                }
            }
        }
        _ => {}
    }
}

/// The changes of style `id`, its parents' first; the font's name, size
/// and color only where they differ from `base` (the Normal style).
fn resolve(
    styles: &HashMap<String, XmlStyle>,
    id: &str,
    base: &(Option<String>, Option<f64>, Option<u32>),
    depth: u32,
) -> Vec<FormatChange> {
    let Some(style) = styles.get(id) else {
        return Vec::new();
    };
    let mut out = match &style.parent {
        Some(p) if depth < 8 => resolve(styles, p, base, depth + 1),
        _ => Vec::new(),
    };
    if let Some((name, size, rgb)) = &style.font {
        if let Some(name) = name
            && base.0.as_deref() != Some(name.as_str())
        {
            out.push(FormatChange::FontName(name.clone()));
        }
        if let Some(size) = size
            && base.1 != Some(*size)
        {
            out.push(FormatChange::FontSize(*size));
        }
        if let Some(rgb) = rgb
            && base.2.unwrap_or(0) != *rgb
        {
            out.push(FormatChange::FontColor(Color::rgb(*rgb)));
        }
    }
    out.extend(style.changes.iter().cloned());
    out
}

/// `2026-01-31T12:30:00.000` as an Excel date serial.
fn date_time(text: &str) -> Option<f64> {
    let (date, time) = text.split_once('T').unwrap_or((text, ""));
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let mut serial = date_serial(y, m, day) as f64;
    // Excel's 1900-02-29 that never was.
    if serial < 61.0 && y == 1899 && m == 12 && day == 31 {
        serial = 0.0;
    }
    let mut t = time.split(':');
    let h: f64 = t.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let min: f64 = t.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let s: f64 = t.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    Some(serial + (h * 3600.0 + min * 60.0 + s) / 86_400.0)
}

/// Excel's XML Spreadsheet: the first worksheet's cells. `None` when the
/// text isn't one.
pub fn read_xml(xml: &str) -> Option<ForeignBlock> {
    let pieces = pieces(xml, false);
    let mut styles: HashMap<String, XmlStyle> = HashMap::new();
    let mut current_style: Option<(String, XmlStyle)> = None;
    let mut block = ForeignBlock::default();
    let mut looks: HashMap<String, Option<usize>> = HashMap::new();
    let mut base = (None, None, None);
    let mut in_table = false;
    let mut seen_table = false;
    let (mut row, mut col) = (0u32, 0u32);
    // The cell being read: its column, formula, style, data type, and
    // whether it is ticked text.
    #[allow(clippy::type_complexity)]
    let mut cell: Option<(u32, Option<String>, Option<String>, String, bool)> = None;
    let mut data: Option<String> = None;
    let mut found = false;
    let mut first_row = true;
    for p in pieces {
        match p {
            Piece::Open {
                name,
                attrs,
                closed,
            } => {
                let name = local(&name).to_ascii_lowercase();
                match name.as_str() {
                    "workbook" => found = true,
                    "style" if !in_table => {
                        let id = attr(&attrs, "id").unwrap_or("").to_owned();
                        let style = XmlStyle {
                            parent: attr(&attrs, "parent").map(str::to_owned),
                            ..XmlStyle::default()
                        };
                        if closed {
                            styles.insert(id, style);
                        } else {
                            current_style = Some((id, style));
                        }
                    }
                    "table" if !seen_table => {
                        in_table = true;
                        seen_table = true;
                        if let Some(base_style) = styles.get("Default") {
                            base = base_style.font.clone().unwrap_or((None, None, None));
                        }
                    }
                    "row" if in_table => {
                        if let Some(i) = attr(&attrs, "index").and_then(|v| v.parse::<u32>().ok()) {
                            row = i.saturating_sub(1);
                        } else if !first_row {
                            row += 1;
                        }
                        first_row = false;
                        col = 0;
                        block.rows = block.rows.max(row + 1);
                    }
                    "cell" if in_table => {
                        if let Some(i) = attr(&attrs, "index").and_then(|v| v.parse::<u32>().ok()) {
                            col = i.saturating_sub(1);
                        }
                        let across: u32 = attr(&attrs, "mergeacross")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        let down: u32 = attr(&attrs, "mergedown")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        if across > 0 || down > 0 {
                            block.merges.push(CellArea {
                                top: row,
                                left: col,
                                bottom: row + down,
                                right: col + across,
                            });
                            block.rows = block.rows.max(row + down + 1);
                        }
                        block.cols = block.cols.max(col + across + 1);
                        let formula = attr(&attrs, "formula").map(str::to_owned);
                        let style = attr(&attrs, "styleid").map(str::to_owned);
                        if closed {
                            push_cell(
                                &mut block,
                                &mut looks,
                                &styles,
                                &base,
                                (row, col),
                                formula,
                                style,
                                None,
                            );
                        } else {
                            cell = Some((col, formula, style, String::new(), false));
                        }
                        col += across + 1;
                    }
                    "data" if cell.is_some() => {
                        if let Some(c) = cell.as_mut() {
                            c.3 = attr(&attrs, "type").unwrap_or("String").to_owned();
                            c.4 = on(&attrs, "ticked");
                        }
                        data = Some(String::new());
                    }
                    "br" => {
                        if let Some(d) = data.as_mut() {
                            d.push('\n');
                        }
                    }
                    _ => {
                        if let Some((_, style)) = current_style.as_mut() {
                            style_part(&name, &attrs, style);
                        }
                    }
                }
            }
            Piece::Close(name) => match local(&name).to_ascii_lowercase().as_str() {
                "style" => {
                    if let Some((id, style)) = current_style.take() {
                        styles.insert(id, style);
                    }
                }
                "table" => in_table = false,
                "cell" => {
                    if let Some((at, formula, style, kind, ticked)) = cell.take() {
                        let value = data.take().map(|text| (kind, text, ticked));
                        push_cell(
                            &mut block,
                            &mut looks,
                            &styles,
                            &base,
                            (row, at),
                            formula,
                            style,
                            value,
                        );
                    }
                }
                _ => {}
            },
            Piece::Text(t) => {
                if let Some(d) = data.as_mut() {
                    d.push_str(&decode_entities(t));
                }
            }
            Piece::Raw(_) => {}
        }
    }
    (found && seen_table).then_some(block)
}

#[allow(clippy::too_many_arguments)]
fn push_cell(
    block: &mut ForeignBlock,
    looks: &mut HashMap<String, Option<usize>>,
    styles: &HashMap<String, XmlStyle>,
    base: &(Option<String>, Option<f64>, Option<u32>),
    (row, col): (u32, u32),
    formula: Option<String>,
    style: Option<String>,
    value: Option<(String, String, bool)>,
) {
    let look = style.and_then(|id| {
        if let Some(&l) = looks.get(&id) {
            return l;
        }
        let changes = resolve(styles, &id, base, 0);
        let l = (!changes.is_empty()).then(|| {
            block.looks.push(changes);
            block.looks.len() - 1
        });
        looks.insert(id, l);
        l
    });
    let typed = value.map(|(kind, text, ticked)| typed_value(&kind, text, ticked));
    let input = match (formula, typed) {
        (Some(r1c1), typed) => ForeignInput::Formula {
            r1c1,
            value: match typed {
                Some(ForeignInput::Typed(v)) => v,
                _ => String::new(),
            },
        },
        (None, Some(typed)) => typed,
        (None, None) => ForeignInput::None,
    };
    if input == ForeignInput::None && look.is_none() {
        return;
    }
    block.cells.push(ForeignCell {
        row,
        col,
        input,
        look,
    });
}

/// A `<Data>` value as it is typed into a cell.
fn typed_value(kind: &str, text: String, ticked: bool) -> ForeignInput {
    {
        match kind.trim() {
            "Number" => ForeignInput::Typed(text.trim().to_owned()),
            "DateTime" => match date_time(text.trim()) {
                Some(v) => ForeignInput::Typed(number_text(v)),
                None => ForeignInput::Typed(text),
            },
            "Boolean" => ForeignInput::Typed(
                if text.trim() == "1" || text.trim().eq_ignore_ascii_case("true") {
                    "TRUE"
                } else {
                    "FALSE"
                }
                .to_owned(),
            ),
            "Error" => ForeignInput::Typed(text.trim().to_owned()),
            _ if text.is_empty() => ForeignInput::None,
            _ if ticked || super::reads_as_value(&text) => ForeignInput::Typed(format!("'{text}")),
            _ => ForeignInput::Typed(text),
        }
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
    fn reads_excels_xml_spreadsheet() {
        let xml = include_str!("../../tests/clipboard/excel/xmlss.xml");
        let block = read_xml(xml).unwrap_or_default();
        assert_eq!((block.rows, block.cols), (5, 4));
        assert_eq!(input(&block, 0, 0), ForeignInput::Typed("Name".into()));
        assert_eq!(
            look(&block, 0, 0),
            vec![
                FormatChange::Edges {
                    left: None,
                    top: None,
                    right: None,
                    bottom: Some(Edge {
                        style: LineStyle::Medium,
                        color: None
                    })
                },
                FormatChange::Bold(true),
                FormatChange::Fill(Some(Color::rgb(0xFFFF00))),
            ]
        );
        assert_eq!(input(&block, 1, 1), ForeignInput::Typed("1234.5".into()));
        assert_eq!(
            look(&block, 1, 1),
            vec![FormatChange::NumberFormat("#,##0.00".into())]
        );
        assert_eq!(
            input(&block, 1, 2),
            ForeignInput::Formula {
                r1c1: "=DATE(2026,1,31)".into(),
                value: "46053".into()
            }
        );
        assert_eq!(
            look(&block, 1, 2),
            vec![FormatChange::NumberFormat("m/d/yyyy".into())]
        );
        assert_eq!(
            input(&block, 2, 3),
            ForeignInput::Formula {
                r1c1: "=SUM(R2C2:RC[-2])".into(),
                value: "1227.5".into()
            }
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
        assert_eq!(input(&block, 3, 1), ForeignInput::Typed("TRUE".into()));
        assert_eq!(input(&block, 3, 2), ForeignInput::Typed("'007".into()));
        assert_eq!(
            input(&block, 3, 3),
            ForeignInput::Formula {
                r1c1: "=1/0".into(),
                value: "#DIV/0!".into()
            }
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
                FormatChange::FontName("Arial".into()),
                FormatChange::FontSize(14.0),
                FormatChange::Italic(true),
                FormatChange::Underline(Underline::Single),
            ]
        );
        assert_eq!(date_time("2026-01-31T12:00:00.000"), Some(46053.5));
    }
}
