//! A small XML tokenizer over bytes, for the parts that are nearly all of a
//! big file (a sheet's cells, the shared strings). It reads as quick-xml
//! does for those parts (which IronCalc's importer uses), at several times
//! its speed: no events for what isn't needed, no allocation per tag.
//!
//! Names are given without their namespace prefix; attribute keys as
//! written (IronCalc matches them that way). Text comes raw: [`unescape`]
//! resolves entities and line endings as an XML parser must.

use memchr::{memchr, memchr2, memmem};

/// One piece of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok<'a> {
    /// `<name attrs>`: the local name and the raw attribute text.
    Start(&'a [u8], &'a [u8]),
    /// `<name attrs/>`.
    Empty(&'a [u8], &'a [u8]),
    /// `</name>`.
    End(&'a [u8]),
    /// Text between tags, entities not resolved.
    Text(&'a [u8]),
    /// The inside of `<![CDATA[...]]>`, taken as it is.
    CData(&'a [u8]),
}

/// The tokens of `text` from `pos` on.
pub(crate) struct Tokens<'a> {
    text: &'a [u8],
    pos: usize,
}

fn bad(what: &str) -> String {
    format!("bad XML: {what}")
}

/// The local part of a qualified name (`c` for `x:c`).
#[inline]
pub(crate) fn local(name: &[u8]) -> &[u8] {
    match memchr(b':', name) {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

#[inline]
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a [u8]) -> Self {
        Self { text, pos: 0 }
    }

    /// Where the next token starts.
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// The next token, `None` at the end.
    #[inline]
    pub(crate) fn next(&mut self) -> Result<Option<Tok<'a>>, String> {
        let text = self.text;
        let start = self.pos;
        if start >= text.len() {
            return Ok(None);
        }
        if text[start] != b'<' {
            let end = memchr(b'<', &text[start..]).map_or(text.len(), |i| start + i);
            self.pos = end;
            return Ok(Some(Tok::Text(&text[start..end])));
        }
        let rest = &text[start + 1..];
        match rest.first() {
            Some(b'/') => {
                let close = memchr(b'>', rest).ok_or_else(|| bad("an end tag isn't closed"))?;
                let name = trim_end(&rest[1..close]);
                self.pos = start + 1 + close + 1;
                Ok(Some(Tok::End(local(name))))
            }
            Some(b'!') => {
                if rest.starts_with(b"![CDATA[") {
                    let body = &rest[8..];
                    let end = memmem::find(body, b"]]>").ok_or_else(|| bad("open CDATA"))?;
                    self.pos = start + 1 + 8 + end + 3;
                    Ok(Some(Tok::CData(&body[..end])))
                } else if rest.starts_with(b"!--") {
                    let end =
                        memmem::find(&rest[3..], b"-->").ok_or_else(|| bad("open comment"))?;
                    self.pos = start + 1 + 3 + end + 3;
                    self.next()
                } else {
                    let end = memchr(b'>', rest).ok_or_else(|| bad("open declaration"))?;
                    self.pos = start + 1 + end + 1;
                    self.next()
                }
            }
            Some(b'?') => {
                let end = memmem::find(rest, b"?>").ok_or_else(|| bad("open instruction"))?;
                self.pos = start + 1 + end + 2;
                self.next()
            }
            Some(_) => {
                // The name runs to a space, `/` or `>`.
                let mut i = 0;
                while i < rest.len() && !is_space(rest[i]) && rest[i] != b'/' && rest[i] != b'>' {
                    i += 1;
                }
                let name = &rest[..i];
                if name.is_empty() {
                    return Err(bad("a tag without a name"));
                }
                // Attributes: values may hold `>` or `/`, so quotes are
                // followed.
                let attrs_start = i;
                loop {
                    let Some(&b) = rest.get(i) else {
                        return Err(bad("a tag isn't closed"));
                    };
                    match b {
                        b'"' | b'\'' => {
                            let close = memchr(b, &rest[i + 1..])
                                .ok_or_else(|| bad("an attribute value isn't closed"))?;
                            i += close + 2;
                        }
                        b'>' => {
                            let empty = i > attrs_start && rest[i - 1] == b'/';
                            let attrs_end = if empty { i - 1 } else { i };
                            let attrs = &rest[attrs_start..attrs_end];
                            self.pos = start + 1 + i + 1;
                            let name = local(name);
                            return Ok(Some(if empty {
                                Tok::Empty(name, attrs)
                            } else {
                                Tok::Start(name, attrs)
                            }));
                        }
                        _ => i += 1,
                    }
                }
            }
            None => Err(bad("the document ends inside a tag")),
        }
    }
}

fn trim_end(name: &[u8]) -> &[u8] {
    let mut end = name.len();
    while end > 0 && is_space(name[end - 1]) {
        end -= 1;
    }
    &name[..end]
}

/// The attributes of a tag: (key as written, raw value).
pub(crate) struct Attrs<'a> {
    text: &'a [u8],
    pos: usize,
}

pub(crate) fn attrs(text: &[u8]) -> Attrs<'_> {
    Attrs { text, pos: 0 }
}

impl<'a> Iterator for Attrs<'a> {
    type Item = (&'a [u8], &'a [u8]);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let text = self.text;
        let mut i = self.pos;
        while i < text.len() && is_space(text[i]) {
            i += 1;
        }
        if i >= text.len() {
            return None;
        }
        let key_start = i;
        let eq = key_start + memchr(b'=', &text[key_start..])?;
        let key = trim_end(&text[key_start..eq]);
        let mut q = eq + 1;
        while q < text.len() && is_space(text[q]) {
            q += 1;
        }
        let quote = *text.get(q)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let close = q + 1 + memchr(quote, &text[q + 1..])?;
        self.pos = close + 1;
        Some((key, &text[q + 1..close]))
    }
}

/// Appends `raw` text to `out` with its entities resolved and line endings
/// made `\n` (as quick-xml's `xml_content`).
pub(crate) fn unescape_into(raw: &[u8], out: &mut String) -> Result<(), String> {
    if memchr2(b'&', b'\r', raw).is_none() {
        out.push_str(std::str::from_utf8(raw).map_err(|_| bad("text isn't UTF-8"))?);
        return Ok(());
    }
    let text = std::str::from_utf8(raw).map_err(|_| bad("text isn't UTF-8"))?;
    let bytes = text.as_bytes();
    let mut done = 0;
    let mut i = 0;
    while let Some(j) = memchr2(b'&', b'\r', &bytes[i..]) {
        let at = i + j;
        out.push_str(&text[done..at]);
        if bytes[at] == b'\r' {
            out.push('\n');
            i = if bytes.get(at + 1) == Some(&b'\n') {
                at + 2
            } else {
                at + 1
            };
        } else {
            let semi = memchr(b';', &bytes[at..]).ok_or_else(|| bad("an entity isn't closed"))?;
            let name = &text[at + 1..at + semi];
            out.push(entity(name)?);
            i = at + semi + 1;
        }
        done = i;
    }
    out.push_str(&text[done..]);
    Ok(())
}

/// An attribute's value: entities resolved, line breaks and tabs turned
/// into spaces (XML's attribute-value normalization, as IronCalc reads them).
pub(crate) fn attr_value(raw: &[u8]) -> Result<std::borrow::Cow<'_, str>, String> {
    if !raw
        .iter()
        .any(|b| matches!(b, b'&' | b'\r' | b'\n' | b'\t'))
    {
        return std::str::from_utf8(raw)
            .map(std::borrow::Cow::Borrowed)
            .map_err(|_| bad("an attribute isn't UTF-8"));
    }
    let mut text = String::with_capacity(raw.len());
    unescape_literal_spaces(raw, &mut text)?;
    Ok(std::borrow::Cow::Owned(text))
}

fn unescape_literal_spaces(raw: &[u8], out: &mut String) -> Result<(), String> {
    let text = std::str::from_utf8(raw).map_err(|_| bad("an attribute isn't UTF-8"))?;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '&' => {
                let semi = text[at..]
                    .find(';')
                    .ok_or_else(|| bad("an entity isn't closed"))?;
                out.push(entity(&text[at + 1..at + semi])?);
                while chars.peek().is_some_and(|(i, _)| *i <= at + semi) {
                    chars.next();
                }
            }
            '\r' => {
                if chars.peek().is_some_and(|(_, n)| *n == '\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    Ok(())
}

fn entity(name: &str) -> Result<char, String> {
    Ok(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "apos" => '\'',
        "quot" => '"',
        _ => {
            let code = if let Some(hex) = name.strip_prefix("#x") {
                u32::from_str_radix(hex, 16).ok()
            } else if let Some(dec) = name.strip_prefix('#') {
                dec.parse::<u32>().ok()
            } else {
                None
            };
            return code
                .and_then(char::from_u32)
                .ok_or_else(|| format!("Unknown entity: &{name};"));
        }
    })
}

/// Decodes Excel's `_xHHHH_` escapes (characters XML 1.0 can't hold), as
/// IronCalc's importer does for shared strings and `t="str"` values.
pub(crate) fn decode_xlsx_escapes(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_owned();
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut result = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        if i + 6 < len && bytes[i] == b'_' && bytes[i + 1] == b'x' && bytes[i + 6] == b'_' {
            let hex = &s[i + 2..i + 6];
            if hex.chars().all(|c| c.is_ascii_hexdigit())
                && let Ok(code) = u32::from_str_radix(hex, 16)
                && let Some(c) = char::from_u32(code)
            {
                result.push(c);
                i += 7;
                continue;
            }
        }
        match s[i..].chars().next() {
            Some(c) => {
                result.push(c);
                i += c.len_utf8();
            }
            None => break,
        }
    }
    result
}

/// Text written into XML the way IronCalc's exporter escapes it (special
/// characters, line breaks as character references, control characters as
/// `_xHHHH_`, and an underscore that would read as such an escape).
pub(crate) fn escape_into(s: &str, out: &mut Vec<u8>) {
    let bytes = s.as_bytes();
    let needs = bytes.iter().enumerate().any(|(i, &b)| {
        matches!(b, b'<' | b'>' | b'"' | b'\'' | b'&' | b'\n' | b'\r')
            || matches!(b, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F)
            || (b == b'_' && starts_escape(&bytes[i..]))
    });
    if !needs {
        out.extend_from_slice(bytes);
        return;
    }
    for (i, c) in s.char_indices() {
        match c {
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '"' => out.extend_from_slice(b"&quot;"),
            '\'' => out.extend_from_slice(b"&apos;"),
            '&' => out.extend_from_slice(b"&amp;"),
            '\n' => out.extend_from_slice(b"&#xA;"),
            '\r' => out.extend_from_slice(b"&#xD;"),
            c if matches!(c as u32, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F) => {
                out.extend_from_slice(format!("_x{:04X}_", c as u32).as_bytes());
            }
            '_' if starts_escape(&bytes[i..]) => out.extend_from_slice(b"_x005F_"),
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
}

fn starts_escape(bytes: &[u8]) -> bool {
    bytes.len() >= 7
        && bytes[0] == b'_'
        && bytes[1] == b'x'
        && bytes[6] == b'_'
        && bytes[2..6].iter().all(u8::is_ascii_hexdigit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<Tok<'_>> {
        let mut t = Tokens::new(text.as_bytes());
        let mut out = Vec::new();
        loop {
            match t.next() {
                Ok(Some(tok)) => out.push(tok),
                Ok(None) => return out,
                Err(e) => panic!("{e}"),
            }
        }
    }

    #[test]
    fn tokenizes_tags_text_and_skips_comments() {
        let toks =
            all(r#"<x:c r="A1" t='s'><v>1&amp;2</v><!-- no --><f a="1>2"/></x:c ><![CDATA[<a>]]>"#);
        assert_eq!(
            toks,
            vec![
                Tok::Start(b"c", br#" r="A1" t='s'"#),
                Tok::Start(b"v", b""),
                Tok::Text(b"1&amp;2"),
                Tok::End(b"v"),
                Tok::Empty(b"f", br#" a="1>2""#),
                Tok::End(b"c"),
                Tok::CData(b"<a>"),
            ]
        );
        let a: Vec<_> = attrs(br#" r="A1" t = 's'"#).collect();
        assert_eq!(a, vec![(&b"r"[..], &b"A1"[..]), (&b"t"[..], &b"s"[..])]);
        assert!(Tokens::new(b"<c r=\"A1").next().is_err());
    }

    #[test]
    fn unescapes_like_an_xml_parser() {
        let mut s = String::new();
        assert_eq!(unescape_into(b"a&lt;b&#65;&#x42;\r\nc\rd", &mut s), Ok(()));
        assert_eq!(s, "a<bAB\nc\nd");
        assert!(unescape_into(b"&nope;", &mut String::new()).is_err());
        assert_eq!(attr_value(b"a&amp;b\tc").as_deref(), Ok("a&b c"));
        assert_eq!(
            decode_xlsx_escapes("a_x0001_b_x005F_x0001_"),
            "a\u{1}b_x0001_"
        );
        let mut out = Vec::new();
        escape_into("a<\n_x0001_\u{1}", &mut out);
        assert_eq!(out, b"a&lt;&#xA;_x005F_x0001__x0001_");
    }
}
