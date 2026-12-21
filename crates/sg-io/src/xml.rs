//! Just enough XML for the package surgery in [`crate::keep`]: where an
//! element's top-level children are in the text, attributes, the
//! relationships and content-type parts. Text is handled as written (no
//! re-serialization), so what we copy stays byte for byte as Excel wrote it.

use std::collections::BTreeMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

/// The namespace of relationship ids (`r:id`) in OOXML parts.
pub const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The markup-compatibility namespace (`mc:Ignorable`, `mc:AlternateContent`).
pub const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// A direct child of the root element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    /// Its qualified name (`dataValidations`, `mc:AlternateContent`).
    pub name: String,
    /// Byte span in the text, end exclusive.
    pub start: usize,
    pub end: usize,
    /// The first element nested in it two levels down (`mc:Choice`'s
    /// child), which decides where an `mc:AlternateContent` goes.
    pub first_grandchild: Option<String>,
}

/// A document's root element and its direct children.
#[derive(Debug, Clone)]
pub struct Top {
    /// The root's start tag, end exclusive.
    pub root_tag: (usize, usize),
    /// Where the root's end tag starts.
    pub root_end: usize,
    /// The root's attributes, including namespace declarations.
    pub root_attrs: Vec<(String, String)>,
    pub children: Vec<Child>,
}

impl Top {
    /// The namespace `prefix` is bound to on the root (`""`: the default).
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        let key = if prefix.is_empty() {
            "xmlns".to_owned()
        } else {
            format!("xmlns:{prefix}")
        };
        self.root_attrs
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The prefixes bound to `uri` on the root.
    pub fn prefixes_of(&self, uri: &str) -> Vec<String> {
        self.root_attrs
            .iter()
            .filter(|(_, v)| v == uri)
            .filter_map(|(k, _)| k.strip_prefix("xmlns:").map(str::to_owned))
            .collect()
    }
}

fn err(e: impl std::fmt::Display) -> String {
    format!("bad XML: {e}")
}

/// The attributes of a start tag, unescaped.
pub fn attrs(tag: &BytesStart<'_>) -> Vec<(String, String)> {
    tag.attributes()
        .with_checks(false)
        .filter_map(Result::ok)
        .map(|a| {
            let value = quick_xml::escape::unescape(&a.value)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| a.value.clone().into_owned());
            (a.key.0.to_owned(), value)
        })
        .collect()
}

/// The value of attribute `name` (qualified as written).
pub fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// The local part of a qualified name.
pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, l)| l)
}

/// Where the inside of a sheet's `sheetData` is (after its start tag, up
/// to its end tag), found by searching the text: a sheet's cells are
/// nearly all of a big file, nothing in them is needed, and parsing them
/// costs seconds.
fn cells_span(text: &str) -> Option<(usize, usize)> {
    for (at, _) in text.match_indices("sheetData") {
        let after_name = text[at + "sheetData".len()..].chars().next()?;
        if !matches!(after_name, ' ' | '\t' | '\r' | '\n' | '>' | '/') {
            continue;
        }
        // Back over a prefix (`x:`) to the `<`.
        let head = &text[..at];
        let prefix_len = head
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
            .map(char::len_utf8)
            .sum::<usize>();
        let lt = at.checked_sub(prefix_len + 1)?;
        if text.as_bytes()[lt] != b'<' {
            continue;
        }
        let qname = &text[lt + 1..at + "sheetData".len()];
        let gt = at + text[at..].find('>')?;
        if text[..gt].ends_with('/') {
            return None;
        }
        let inner_start = gt + 1;
        let close = format!("</{qname}>");
        let inner_end = inner_start + text[inner_start..].find(&close)?;
        return Some((inner_start, inner_end));
    }
    None
}

/// The root element and its direct children's spans.
pub fn top(text: &str) -> Result<Top, String> {
    let Some((cut, cut_end)) = cells_span(text) else {
        return top_parsed(text);
    };
    let masked = format!("{}{}", &text[..cut], &text[cut_end..]);
    let mut top = top_parsed(&masked)?;
    let removed = cut_end - cut;
    let fix = |p: &mut usize| {
        if *p >= cut {
            *p += removed;
        }
    };
    fix(&mut top.root_tag.0);
    fix(&mut top.root_tag.1);
    fix(&mut top.root_end);
    for child in &mut top.children {
        fix(&mut child.start);
        fix(&mut child.end);
    }
    Ok(top)
}

fn top_parsed(text: &str) -> Result<Top, String> {
    let mut reader = Reader::from_str(text);
    let mut depth = 0usize;
    // The root's start tag span and attributes, once read.
    type Root = ((usize, usize), Vec<(String, String)>);
    let mut root: Option<Root> = None;
    let mut children = Vec::new();
    let mut open: Option<Child> = None;
    loop {
        let before = to_usize(reader.buffer_position());
        let event = reader.read_event().map_err(err)?;
        let after = to_usize(reader.buffer_position());
        match event {
            Event::Start(tag) => {
                depth += 1;
                match depth {
                    1 => root = Some(((before, after), attrs(&tag))),
                    2 => {
                        open = Some(Child {
                            name: tag.name().0.to_owned(),
                            start: before,
                            end: after,
                            first_grandchild: None,
                        });
                    }
                    4 => {
                        if let Some(child) = &mut open
                            && child.first_grandchild.is_none()
                        {
                            child.first_grandchild = Some(tag.name().0.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            Event::Empty(tag) => match depth {
                0 => {
                    return Ok(Top {
                        root_tag: (before, after),
                        root_end: after,
                        root_attrs: attrs(&tag),
                        children,
                    });
                }
                1 => children.push(Child {
                    name: tag.name().0.to_owned(),
                    start: before,
                    end: after,
                    first_grandchild: None,
                }),
                3 => {
                    if let Some(child) = &mut open
                        && child.first_grandchild.is_none()
                    {
                        child.first_grandchild = Some(tag.name().0.to_owned());
                    }
                }
                _ => {}
            },
            Event::End(_) => {
                match depth {
                    1 => {
                        let (root_tag, root_attrs) = root.ok_or_else(|| err("no root"))?;
                        return Ok(Top {
                            root_tag,
                            root_end: before,
                            root_attrs,
                            children,
                        });
                    }
                    2 => {
                        if let Some(mut child) = open.take() {
                            child.end = after;
                            children.push(child);
                        }
                    }
                    _ => {}
                }
                depth = depth.saturating_sub(1);
            }
            Event::Eof => return Err(err("the document ends early")),
            _ => {}
        }
    }
}

fn to_usize(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// One relationship of a `.rels` part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rel {
    pub id: String,
    pub rel_type: String,
    /// As written (a URI, relative to the source part's folder unless it
    /// starts with `/`).
    pub target: String,
    pub external: bool,
}

impl Rel {
    /// The last part of its type (`drawing`, `comments`, `hyperlink`).
    pub fn kind(&self) -> &str {
        self.rel_type.rsplit('/').next().unwrap_or("")
    }

    /// The `<Relationship>` element.
    pub fn to_xml(&self) -> String {
        format!(
            "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{}/>",
            escape(&self.id),
            escape(&self.rel_type),
            escape(&self.target),
            if self.external {
                " TargetMode=\"External\""
            } else {
                ""
            }
        )
    }
}

/// The relationships of a `.rels` part.
pub fn rels(text: &str) -> Result<Vec<Rel>, String> {
    let mut reader = Reader::from_str(text);
    let mut out = Vec::new();
    loop {
        match reader.read_event().map_err(err)? {
            Event::Start(tag) | Event::Empty(tag) if local(tag.name().0) == "Relationship" => {
                let a = attrs(&tag);
                out.push(Rel {
                    id: attr(&a, "Id").unwrap_or_default().to_owned(),
                    rel_type: attr(&a, "Type").unwrap_or_default().to_owned(),
                    target: attr(&a, "Target").unwrap_or_default().to_owned(),
                    external: attr(&a, "TargetMode") == Some("External"),
                });
            }
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

/// A `.rels` part holding `rels`.
pub fn rels_xml(rels: &[Rel]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for rel in rels {
        out.push_str(&rel.to_xml());
    }
    out.push_str("</Relationships>");
    out
}

/// `[Content_Types].xml`: content types by extension and by part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentTypes {
    /// Extension (lower case) → type.
    pub defaults: BTreeMap<String, String>,
    /// Part path (no leading `/`) → type.
    pub overrides: BTreeMap<String, String>,
}

impl ContentTypes {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut reader = Reader::from_str(text);
        let mut types = ContentTypes::default();
        loop {
            match reader.read_event().map_err(err)? {
                Event::Start(tag) | Event::Empty(tag) => {
                    let a = attrs(&tag);
                    match local(tag.name().0) {
                        "Default" => {
                            if let (Some(ext), Some(ct)) =
                                (attr(&a, "Extension"), attr(&a, "ContentType"))
                            {
                                types
                                    .defaults
                                    .insert(ext.to_ascii_lowercase(), ct.to_owned());
                            }
                        }
                        "Override" => {
                            if let (Some(part), Some(ct)) =
                                (attr(&a, "PartName"), attr(&a, "ContentType"))
                            {
                                types
                                    .overrides
                                    .insert(part.trim_start_matches('/').to_owned(), ct.to_owned());
                            }
                        }
                        _ => {}
                    }
                }
                Event::Eof => return Ok(types),
                _ => {}
            }
        }
    }

    /// The content type of part `path`.
    pub fn of(&self, path: &str) -> Option<&str> {
        if let Some(ct) = self.overrides.get(path) {
            return Some(ct);
        }
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        self.defaults.get(&ext).map(String::as_str)
    }

    pub fn to_xml(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
        );
        for (ext, ct) in &self.defaults {
            out.push_str(&format!(
                "<Default Extension=\"{}\" ContentType=\"{}\"/>",
                escape(ext),
                escape(ct)
            ));
        }
        for (part, ct) in &self.overrides {
            out.push_str(&format!(
                "<Override PartName=\"/{}\" ContentType=\"{}\"/>",
                escape(part),
                escape(ct)
            ));
        }
        out.push_str("</Types>");
        out
    }
}

/// `text` with XML's special characters escaped, for attribute values.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// The folder of part `path` (`xl/worksheets` for
/// `xl/worksheets/sheet1.xml`), empty at the root.
pub fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The `.rels` part of part `path`.
pub fn rels_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/_rels/{name}.rels"),
        None => format!("_rels/{path}.rels"),
    }
}

/// The part a relationship of a part in folder `base` points at: `target`
/// resolved against it, `%XX` decoded, `.` and `..` applied. `None` when it
/// climbs out of the package.
pub fn resolve(base: &str, target: &str) -> Option<String> {
    let target = percent_decode(target);
    let target = target.split(['#', '?']).next().unwrap_or("");
    let mut parts: Vec<&str> = Vec::new();
    let joined;
    let full = if let Some(absolute) = target.strip_prefix('/') {
        absolute
    } else {
        joined = if base.is_empty() {
            target.to_owned()
        } else {
            format!("{base}/{target}")
        };
        joined.as_str()
    };
    for piece in full.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_top_level_children() {
        let text = r#"<?xml version="1.0"?><w:worksheet xmlns:w="main" xmlns:r="rel"><a/><b x="1"><c><d/></c></b><mc:AlternateContent><mc:Choice><e/></mc:Choice></mc:AlternateContent></w:worksheet>"#;
        let top = match top(text) {
            Ok(t) => t,
            Err(e) => panic!("{e}"),
        };
        let names: Vec<&str> = top.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "mc:AlternateContent"]);
        assert_eq!(
            &text[top.children[1].start..top.children[1].end],
            r#"<b x="1"><c><d/></c></b>"#
        );
        assert_eq!(top.children[2].first_grandchild.as_deref(), Some("e"));
        assert_eq!(&text[top.root_end..], "</w:worksheet>");
        assert_eq!(top.namespace("r"), Some("rel"));
        assert_eq!(top.prefixes_of("main"), ["w"]);
        // Cells are skipped by their end tag, and what follows is found.
        let sheet = r#"<w:worksheet xmlns:w="m"><w:sheetData><w:row><w:c/></w:row></w:sheetData><w:drawing a="1"/></w:worksheet>"#;
        let top = match super::top(sheet) {
            Ok(t) => t,
            Err(e) => panic!("{e}"),
        };
        let spans: Vec<&str> = top
            .children
            .iter()
            .map(|c| &sheet[c.start..c.end])
            .collect();
        assert_eq!(
            spans,
            [
                "<w:sheetData><w:row><w:c/></w:row></w:sheetData>",
                r#"<w:drawing a="1"/>"#
            ]
        );
        assert_eq!(&sheet[top.root_end..], "</w:worksheet>");
    }

    #[test]
    fn resolves_targets() {
        assert_eq!(
            resolve("xl/worksheets", "../drawings/drawing1.xml").as_deref(),
            Some("xl/drawings/drawing1.xml")
        );
        assert_eq!(
            resolve("xl/worksheets", "/xl/media/a%20b.png").as_deref(),
            Some("xl/media/a b.png")
        );
        assert_eq!(
            resolve("", "xl/workbook.xml").as_deref(),
            Some("xl/workbook.xml")
        );
        assert_eq!(resolve("xl", "../../x"), None);
        assert_eq!(
            rels_path("xl/drawings/drawing1.xml"),
            "xl/drawings/_rels/drawing1.xml.rels"
        );
    }

    #[test]
    fn reads_and_writes_rels_and_content_types() {
        let text = r#"<Relationships xmlns="x"><Relationship Id="rId1" Type="http://a/drawing" Target="../drawings/d.xml"/><Relationship Id="rId2" Type="http://a/hyperlink" Target="https://e.com/?a=1&amp;b=2" TargetMode="External"/></Relationships>"#;
        let rels = match rels(text) {
            Ok(r) => r,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(rels.len(), 2);
        assert_eq!(rels[0].kind(), "drawing");
        assert!(rels[1].external);
        assert_eq!(rels[1].target, "https://e.com/?a=1&b=2");
        assert!(rels_xml(&rels).contains("a=1&amp;b=2"));
        let ct = r#"<Types><Default Extension="PNG" ContentType="image/png"/><Override PartName="/xl/a.xml" ContentType="t/a"/></Types>"#;
        let types = match ContentTypes::parse(ct) {
            Ok(t) => t,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(types.of("xl/media/i.png"), Some("image/png"));
        assert_eq!(types.of("xl/a.xml"), Some("t/a"));
        assert_eq!(types.of("xl/b.xml"), None);
        assert_eq!(ContentTypes::parse(&types.to_xml()), Ok(types));
    }
}
