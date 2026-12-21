//! Writing `styles.xml` from a [`StyleBook`], in the order Excel's schema
//! asks for.

use std::fmt::Write as _;

use super::{
    Border, Color, Dxf, Edge, Fill, Font, HAlign, StyleBook, Underline, VAlign, VertAlign, Xf,
};

pub(crate) fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

fn color_attrs(c: Color, out: &mut String) {
    match c {
        Color::Auto => out.push_str(" auto=\"1\""),
        Color::Argb(v) => {
            let _ = write!(out, " rgb=\"{v:08X}\"");
        }
        Color::Theme { index, tint } => {
            let _ = write!(out, " theme=\"{index}\"");
            if tint != 0.0 {
                let _ = write!(out, " tint=\"{tint}\"");
            }
        }
        Color::Indexed(i) => {
            let _ = write!(out, " indexed=\"{i}\"");
        }
    }
}

fn color_el(name: &str, c: Option<Color>, out: &mut String) {
    if let Some(c) = c {
        let _ = write!(out, "<{name}");
        color_attrs(c, out);
        out.push_str("/>");
    }
}

fn font(f: &Font, out: &mut String) {
    out.push_str("<font>");
    for (on, tag) in [
        (f.bold, "<b/>"),
        (f.italic, "<i/>"),
        (f.strike, "<strike/>"),
        (f.condense, "<condense/>"),
        (f.extend, "<extend/>"),
        (f.outline, "<outline/>"),
        (f.shadow, "<shadow/>"),
    ] {
        if on {
            out.push_str(tag);
        }
    }
    match f.underline {
        Underline::None => {}
        Underline::Single => out.push_str("<u/>"),
        Underline::Double => out.push_str("<u val=\"double\"/>"),
        Underline::SingleAccounting => out.push_str("<u val=\"singleAccounting\"/>"),
        Underline::DoubleAccounting => out.push_str("<u val=\"doubleAccounting\"/>"),
    }
    match f.vert_align {
        VertAlign::Baseline => {}
        VertAlign::Superscript => out.push_str("<vertAlign val=\"superscript\"/>"),
        VertAlign::Subscript => out.push_str("<vertAlign val=\"subscript\"/>"),
    }
    let _ = write!(out, "<sz val=\"{}\"/>", f.size);
    color_el("color", f.color, out);
    if !f.name.is_empty() {
        out.push_str("<name val=\"");
        esc(&f.name, out);
        out.push_str("\"/>");
    }
    if let Some(family) = f.family {
        let _ = write!(out, "<family val=\"{family}\"/>");
    }
    if let Some(charset) = f.charset {
        let _ = write!(out, "<charset val=\"{charset}\"/>");
    }
    if let Some(scheme) = &f.scheme {
        out.push_str("<scheme val=\"");
        esc(scheme, out);
        out.push_str("\"/>");
    }
    out.push_str("</font>");
}

fn fill(f: &Fill, out: &mut String) {
    out.push_str("<fill>");
    match f {
        Fill::Pattern { pattern, fg, bg } => {
            out.push_str("<patternFill patternType=\"");
            esc(pattern, out);
            out.push('"');
            if fg.is_none() && bg.is_none() {
                out.push_str("/>");
            } else {
                out.push('>');
                color_el("fgColor", *fg, out);
                color_el("bgColor", *bg, out);
                out.push_str("</patternFill>");
            }
        }
        Fill::Gradient { xml, .. } => out.push_str(xml),
    }
    out.push_str("</fill>");
}

fn edge(name: &str, e: &Edge, out: &mut String) {
    if e.is_none() && e.color.is_none() {
        let _ = write!(out, "<{name}/>");
        return;
    }
    let _ = write!(out, "<{name}");
    if !e.is_none() {
        let _ = write!(out, " style=\"{}\"", e.style.name());
    }
    match e.color {
        Some(c) => {
            out.push('>');
            color_el("color", Some(c), out);
            let _ = write!(out, "</{name}>");
        }
        None => out.push_str("/>"),
    }
}

fn border(b: &Border, out: &mut String) {
    out.push_str("<border");
    if b.diagonal_up {
        out.push_str(" diagonalUp=\"1\"");
    }
    if b.diagonal_down {
        out.push_str(" diagonalDown=\"1\"");
    }
    if let Some(o) = b.outline {
        let _ = write!(out, " outline=\"{}\"", u8::from(o));
    }
    out.push('>');
    edge("left", &b.left, out);
    edge("right", &b.right, out);
    edge("top", &b.top, out);
    edge("bottom", &b.bottom, out);
    edge("diagonal", &b.diagonal, out);
    if !b.vertical.is_none() || b.vertical.color.is_some() {
        edge("vertical", &b.vertical, out);
    }
    if !b.horizontal.is_none() || b.horizontal.color.is_some() {
        edge("horizontal", &b.horizontal, out);
    }
    out.push_str("</border>");
}

fn xf(x: &Xf, cell: bool, out: &mut String) {
    let _ = write!(
        out,
        "<xf numFmtId=\"{}\" fontId=\"{}\" fillId=\"{}\" borderId=\"{}\"",
        x.num_fmt, x.font, x.fill, x.border
    );
    if cell {
        let _ = write!(out, " xfId=\"{}\"", x.xf_id.unwrap_or(0));
    }
    for (value, name) in [
        (x.quote_prefix.then_some(true), "quotePrefix"),
        (x.pivot_button.then_some(true), "pivotButton"),
        (x.apply_number_format, "applyNumberFormat"),
        (x.apply_font, "applyFont"),
        (x.apply_fill, "applyFill"),
        (x.apply_border, "applyBorder"),
        (x.apply_alignment, "applyAlignment"),
        (x.apply_protection, "applyProtection"),
    ] {
        if let Some(v) = value {
            let _ = write!(out, " {name}=\"{}\"", u8::from(v));
        }
    }
    if x.alignment.is_none() && x.protection.is_none() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    if let Some(a) = &x.alignment {
        out.push_str("<alignment");
        if a.horizontal != HAlign::General {
            let name = HAlign::ALL
                .iter()
                .find(|(h, _)| *h == a.horizontal)
                .map_or("general", |(_, n)| n);
            let _ = write!(out, " horizontal=\"{name}\"");
        }
        if a.vertical != VAlign::Bottom {
            let name = VAlign::ALL
                .iter()
                .find(|(v, _)| *v == a.vertical)
                .map_or("bottom", |(_, n)| n);
            let _ = write!(out, " vertical=\"{name}\"");
        }
        if a.rotation != 0 {
            let _ = write!(out, " textRotation=\"{}\"", a.rotation);
        }
        if a.wrap {
            out.push_str(" wrapText=\"1\"");
        }
        if a.indent != 0 {
            let _ = write!(out, " indent=\"{}\"", a.indent);
        }
        if a.relative_indent != 0 {
            let _ = write!(out, " relativeIndent=\"{}\"", a.relative_indent);
        }
        if a.justify_last_line {
            out.push_str(" justifyLastLine=\"1\"");
        }
        if a.shrink {
            out.push_str(" shrinkToFit=\"1\"");
        }
        if a.reading_order != 0 {
            let _ = write!(out, " readingOrder=\"{}\"", a.reading_order);
        }
        out.push_str("/>");
    }
    if let Some(p) = &x.protection {
        out.push_str("<protection");
        if let Some(l) = p.locked {
            let _ = write!(out, " locked=\"{}\"", u8::from(l));
        }
        if let Some(h) = p.hidden {
            let _ = write!(out, " hidden=\"{}\"", u8::from(h));
        }
        out.push_str("/>");
    }
    out.push_str("</xf>");
}

/// `<dxf>` for `d`, from its parts (a record read from a file keeps its own
/// text).
pub(crate) fn dxf(d: &Dxf) -> String {
    let mut out = String::from("<dxf>");
    let fonts = [(d.bold, "b"), (d.italic, "i"), (d.strike, "strike")];
    if fonts.iter().any(|(v, _)| v.is_some()) || d.underline.is_some() || d.font_color.is_some() {
        out.push_str("<font>");
        for (value, tag) in fonts {
            match value {
                Some(true) => {
                    let _ = write!(out, "<{tag}/>");
                }
                Some(false) => {
                    let _ = write!(out, "<{tag} val=\"0\"/>");
                }
                None => {}
            }
        }
        match d.underline {
            Some(Underline::None) => out.push_str("<u val=\"none\"/>"),
            Some(Underline::Double) => out.push_str("<u val=\"double\"/>"),
            Some(_) => out.push_str("<u/>"),
            None => {}
        }
        color_el("color", d.font_color, &mut out);
        out.push_str("</font>");
    }
    if let Some(code) = &d.num_fmt {
        out.push_str("<numFmt numFmtId=\"199\" formatCode=\"");
        esc(code, &mut out);
        out.push_str("\"/>");
    }
    match d.fill {
        Some(Some(c)) => {
            out.push_str("<fill><patternFill patternType=\"solid\">");
            color_el("fgColor", Some(c), &mut out);
            color_el("bgColor", Some(c), &mut out);
            out.push_str("</patternFill></fill>");
        }
        Some(None) => out.push_str(
            "<fill><patternFill patternType=\"none\"><fgColor indexed=\"64\"/><bgColor auto=\"1\"/></patternFill></fill>",
        ),
        None => {}
    }
    if let Some(b) = &d.border {
        border(b, &mut out);
    }
    out.push_str("</dxf>");
    out
}

/// The `dxfs` element's count (`<dxfs count="n"`), 0 when not found.
fn dxf_count(xml: &str) -> usize {
    xml.split_once("count=\"")
        .and_then(|(_, rest)| rest.split('"').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

pub(crate) fn styles(book: &StyleBook, engine_dxfs: Option<&str>) -> String {
    let mut out = String::with_capacity(4096 + book.cell_xfs.len() * 80);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    match &book.root {
        Some(root) => {
            out.push_str(root);
            out.push('>');
        }
        None => out.push_str(
            "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        ),
    }
    if !book.num_fmts.is_empty() {
        let _ = write!(out, "<numFmts count=\"{}\">", book.num_fmts.len());
        for (id, code) in &book.num_fmts {
            let _ = write!(out, "<numFmt numFmtId=\"{id}\" formatCode=\"");
            esc(code, &mut out);
            out.push_str("\"/>");
        }
        out.push_str("</numFmts>");
    }
    let _ = write!(
        out,
        "<fonts count=\"{}\"{}>",
        book.fonts.len(),
        book.fonts_attrs
    );
    for f in &book.fonts {
        font(f, &mut out);
    }
    let _ = write!(out, "</fonts><fills count=\"{}\">", book.fills.len());
    for f in &book.fills {
        fill(f, &mut out);
    }
    let _ = write!(out, "</fills><borders count=\"{}\">", book.borders.len());
    for b in &book.borders {
        border(b, &mut out);
    }
    let _ = write!(
        out,
        "</borders><cellStyleXfs count=\"{}\">",
        book.style_xfs.len()
    );
    for x in &book.style_xfs {
        xf(x, false, &mut out);
    }
    let _ = write!(
        out,
        "</cellStyleXfs><cellXfs count=\"{}\">",
        book.cell_xfs.len()
    );
    for x in &book.cell_xfs {
        xf(x, true, &mut out);
    }
    let _ = write!(out, "</cellXfs><cellStyles count=\"{}\">", book.named.len());
    for s in &book.named {
        out.push_str("<cellStyle name=\"");
        esc(&s.name, &mut out);
        let _ = write!(out, "\" xfId=\"{}\"", s.xf_id);
        if let Some(b) = s.builtin_id {
            let _ = write!(out, " builtinId=\"{b}\"");
        }
        if let Some(l) = s.i_level {
            let _ = write!(out, " iLevel=\"{l}\"");
        }
        if let Some(h) = s.hidden {
            let _ = write!(out, " hidden=\"{}\"", u8::from(h));
        }
        if let Some(c) = s.custom_builtin {
            let _ = write!(out, " customBuiltin=\"{}\"", u8::from(c));
        }
        if s.extra.is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            out.push_str(&s.extra);
            out.push_str("</cellStyle>");
        }
    }
    out.push_str("</cellStyles>");
    // Ours, unless the styles couldn't be read and IronCalc's stand in.
    match engine_dxfs {
        Some(engine) if dxf_count(engine) > book.dxfs.len() => out.push_str(engine),
        _ => {
            let _ = write!(out, "<dxfs count=\"{}\"", book.dxfs.len());
            out.push_str(if book.dxfs.is_empty() { "/>" } else { ">" });
            for d in &book.dxfs {
                out.push_str(&d.xml);
            }
            if !book.dxfs.is_empty() {
                out.push_str("</dxfs>");
            }
        }
    }
    out.push_str(book.table_styles.as_deref().unwrap_or(
        "<tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\"/>",
    ));
    if let Some(colors) = &book.colors {
        out.push_str(colors);
    }
    if let Some(ext) = &book.ext_lst {
        out.push_str(ext);
    }
    out.push_str("</styleSheet>");
    out
}

#[cfg(test)]
mod tests {
    use crate::style::{
        Alignment, Color, Edge, Fill, FormatChange, HAlign, LineStyle, StyleBook, Underline,
    };

    const EXCEL: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac x16r2" xmlns:x14ac="http://schemas.microsoft.com/office/spreadsheetml/2009/9/ac" xmlns:x16r2="http://schemas.microsoft.com/office/spreadsheetml/2015/02/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="&quot;€&quot;#,##0.00"/></numFmts><fonts count="2" x14ac:knownFonts="1"><font><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font><font><b/><i/><u val="double"/><vertAlign val="superscript"/><sz val="10.5"/><color rgb="FFFF0000"/><name val="Arial"/><family val="2"/></font></fonts><fills count="4"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="darkGrid"><fgColor theme="4" tint="0.39997558519241921"/><bgColor indexed="64"/></patternFill></fill><fill><gradientFill degree="90"><stop position="0"><color theme="0"/></stop><stop position="1"><color theme="4"/></stop></gradientFill></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border diagonalUp="1"><left style="hair"><color indexed="64"/></left><right style="dashDotDot"><color auto="1"/></right><top/><bottom style="double"><color rgb="FF0000FF"/></bottom><diagonal style="thin"/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="164" fontId="1" fillId="2" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1" applyProtection="1"><alignment horizontal="left" vertical="top" textRotation="45" wrapText="1" indent="2"/><protection locked="0" hidden="1"/></xf><xf numFmtId="0" fontId="0" fillId="3" borderId="0" xfId="0" quotePrefix="1" applyFill="1"><alignment shrinkToFit="1"/></xf></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles><dxfs count="1"><dxf><font><color rgb="FF9C0006"/></font></dxf></dxfs><tableStyles count="0" defaultTableStyle="TableStyleMedium2" defaultPivotStyle="PivotStyleLight16"/><colors><mruColors><color rgb="FF00B050"/></mruColors></colors><extLst><ext uri="{EB79DEF2-80B8-43e5-95BD-54CBDDF9020C}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:slicerStyles defaultSlicerStyle="SlicerStyleLight1"/></ext></extLst></styleSheet>"#;

    fn read(xml: &str) -> StyleBook {
        match StyleBook::read(xml.as_bytes(), None) {
            Ok(book) => book,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn reads_what_excel_writes() {
        let book = read(EXCEL);
        assert_eq!(book.num_fmts, vec![(164, "\"€\"#,##0.00".to_owned())]);
        assert_eq!(book.fonts.len(), 2);
        let f = &book.fonts[1];
        assert!(f.bold && f.italic);
        assert_eq!(f.underline, Underline::Double);
        assert_eq!(f.size, 10.5);
        assert_eq!(f.color, Some(Color::Argb(0xFFFF_0000)));
        assert!(matches!(&book.fills[2], Fill::Pattern { pattern, .. } if pattern == "darkGrid"));
        assert!(matches!(&book.fills[3], Fill::Gradient { colors, .. } if colors.len() == 2));
        let b = &book.borders[1];
        assert_eq!(b.left.style, LineStyle::Hair);
        assert_eq!(b.right.style, LineStyle::DashDotDot);
        assert_eq!(b.bottom.style, LineStyle::Double);
        assert!(b.diagonal_up);
        let xf = &book.cell_xfs[1];
        let a = xf.alignment.unwrap_or_default();
        assert_eq!(
            a,
            Alignment {
                horizontal: HAlign::Left,
                vertical: crate::style::VAlign::Top,
                rotation: 45,
                wrap: true,
                indent: 2,
                ..Alignment::default()
            }
        );
        assert_eq!(xf.protection.and_then(|p| p.locked), Some(false));
        assert!(book.cell_xfs[2].quote_prefix);
        assert!(book.cell_xfs[2].alignment.is_some_and(|a| a.shrink));
        let look = book.look(1);
        assert_eq!(look.font_color, Some(0xFF0000));
        assert_eq!(look.edges[3], (LineStyle::Double, 0x0000FF));
        assert_eq!(look.number_format_code, "\"€\"#,##0.00");
    }

    #[test]
    fn writes_back_what_it_read() {
        let book = read(EXCEL);
        let xml = book.to_xml(None);
        let again = read(&xml);
        assert_eq!(again, book);
        // What is kept as written stays so.
        assert!(xml.contains("x14ac:knownFonts=\"1\""));
        assert!(xml.contains("<gradientFill degree=\"90\">"));
        assert!(xml.contains("<mruColors>"));
        assert!(xml.contains("defaultSlicerStyle"));
        assert!(xml.contains("<dxfs count=\"1\"><dxf><font><color rgb=\"FF9C0006\"/>"));
        assert!(xml.starts_with("<?xml"));
        assert!(xml.contains("mc:Ignorable=\"x14ac x16r2\""));
    }

    #[test]
    fn edits_are_written() {
        let mut book = read(EXCEL);
        let xf = book.with_change(
            0,
            &FormatChange::Edges {
                left: None,
                top: Some(Edge {
                    style: LineStyle::MediumDashed,
                    color: Some(Color::rgb(0x00FF00)),
                }),
                right: None,
                bottom: None,
            },
        );
        let xf = book.with_change(xf, &FormatChange::Fill(Some(Color::rgb(0xFFFF00))));
        let xml = book.to_xml(None);
        let again = read(&xml);
        let look = again.look(xf);
        assert_eq!(look.edges[1], (LineStyle::MediumDashed, 0x00FF00));
        assert_eq!(look.fill, Some(0xFFFF00));
    }

    #[test]
    fn a_new_book_is_excels() {
        let book = StyleBook::default();
        let xml = book.to_xml(None);
        assert!(xml.contains("<name val=\"Calibri\"/>"));
        assert!(xml.contains("<cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/>"));
        assert_eq!(read(&xml).fonts, book.fonts);
    }
}
