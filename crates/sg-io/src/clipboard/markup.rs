//! A forgiving scanner for HTML and Excel's XML Spreadsheet on the
//! clipboard: tags with their attributes and the text between them.
//! Clipboard HTML is rarely valid (bare attributes, unclosed tags), so
//! nothing here fails: what can't be read is passed over.

/// A piece of markup.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Piece<'a> {
    /// `<name a=b>`; `closed` for `<name/>`. Names are lowercase.
    Open {
        name: String,
        attrs: Vec<(String, String)>,
        closed: bool,
    },
    /// `</name>`.
    Close(String),
    /// Text, entities still in it.
    Text(&'a str),
    /// What a `<style>` or `<script>` element holds, as written.
    Raw(&'a str),
}

/// The pieces of `text`, in order; `html`: `<style>` and `<script>` hold
/// raw text.
pub(crate) fn pieces(text: &str, html: bool) -> Vec<Piece<'_>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            let end = memchr::memchr(b'<', &b[i..]).map_or(b.len(), |n| i + n);
            if let Some(t) = text.get(i..end) {
                out.push(Piece::Text(t));
            }
            i = end;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = find(b, i + 4, b"-->").map_or(b.len(), |n| n + 3);
            continue;
        }
        if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
            i = memchr::memchr(b'>', rest).map_or(b.len(), |n| i + n + 1);
            continue;
        }
        let Some((piece, end)) = tag(text, i) else {
            // A lone `<` is text.
            out.push(Piece::Text(text.get(i..i + 1).unwrap_or("<")));
            i += 1;
            continue;
        };
        i = end;
        if let Piece::Open {
            name,
            closed: false,
            ..
        } = &piece
            && html
            && (name == "style" || name == "script")
        {
            let close = format!("</{name}");
            let stop = find_ignore_case(b, i, close.as_bytes()).unwrap_or(b.len());
            let raw = text.get(i..stop).unwrap_or("");
            let name = name.clone();
            out.push(piece);
            out.push(Piece::Raw(raw));
            out.push(Piece::Close(name));
            i = memchr::memchr(b'>', &b[stop..]).map_or(b.len(), |n| stop + n + 1);
            continue;
        }
        out.push(piece);
    }
    out
}

fn find(b: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    memchr::memmem::find(b.get(from..)?, what).map(|n| from + n)
}

fn find_ignore_case(b: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let hay = b.get(from..)?;
    hay.windows(what.len())
        .position(|w| w.eq_ignore_ascii_case(what))
        .map(|n| from + n)
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b':' | b'_' | b'-' | b'.') || c >= 0x80
}

/// The tag starting at `i` (a `<`), and where it ends.
fn tag(text: &str, i: usize) -> Option<(Piece<'_>, usize)> {
    let b = text.as_bytes();
    let mut j = i + 1;
    let close = b.get(j) == Some(&b'/');
    if close {
        j += 1;
    }
    let start = j;
    while j < b.len() && is_name_byte(b[j]) {
        j += 1;
    }
    if j == start {
        return None;
    }
    let name = text.get(start..j)?.to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut closed = false;
    loop {
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        match b.get(j) {
            None => return None,
            Some(b'>') => {
                j += 1;
                break;
            }
            Some(b'/') => {
                closed = true;
                j += 1;
                continue;
            }
            _ => {}
        }
        let key_start = j;
        while j < b.len() && !b[j].is_ascii_whitespace() && !matches!(b[j], b'=' | b'>' | b'/') {
            j += 1;
        }
        let key = text.get(key_start..j)?.to_ascii_lowercase();
        if key.is_empty() {
            j += 1;
            continue;
        }
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = String::new();
        if b.get(j) == Some(&b'=') {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            match b.get(j) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = memchr::memchr(q, &b[j + 1..]).map_or(b.len(), |n| j + 1 + n);
                    value = decode_entities(text.get(j + 1..end).unwrap_or(""));
                    j = (end + 1).min(b.len());
                }
                _ => {
                    let v_start = j;
                    while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                        j += 1;
                    }
                    value = decode_entities(text.get(v_start..j).unwrap_or(""));
                }
            }
        }
        attrs.push((key, value));
    }
    let piece = if close {
        Piece::Close(name)
    } else {
        Piece::Open {
            name,
            attrs,
            closed,
        }
    };
    Some((piece, j))
}

/// An attribute's value by its name, or by its name without a prefix
/// (`ss:Index` answers to `index`).
pub(crate) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name || k.rsplit(':').next() == Some(name))
        .map(|(_, v)| v.as_str())
}

/// The local part of a name (`ss:data` → `data`).
pub(crate) fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Text with `&amp;`, `&#10;`, `&#x41;` and HTML's usual names decoded;
/// `&nbsp;` becomes U+00A0. Unknown entities stay as written.
pub(crate) fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest
            .bytes()
            .take(12)
            .position(|c| c == b';')
            .filter(|&n| n > 1);
        let Some(end) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let c = if let Some(num) = name.strip_prefix('#') {
            let n = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => num.parse().ok(),
            };
            n.and_then(char::from_u32)
        } else {
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "euro" => Some('€'),
                "pound" => Some('£'),
                "yen" => Some('¥'),
                "cent" => Some('¢'),
                "deg" => Some('°'),
                "ndash" => Some('–'),
                "mdash" => Some('—'),
                "hellip" => Some('…'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "times" => Some('×'),
                _ => None,
            }
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` safe inside XML or HTML text and attribute values.
pub(crate) fn escape_into(out: &mut String, text: &str, newline: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str(newline),
            '\r' => {}
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_loose_html() {
        let p = pieces(
            "<td class=xl65 align=right>1&amp;2<br />x</td><!-- c --><style>a{b:c}</style>",
            true,
        );
        assert_eq!(
            p[0],
            Piece::Open {
                name: "td".into(),
                attrs: vec![
                    ("class".into(), "xl65".into()),
                    ("align".into(), "right".into())
                ],
                closed: false
            }
        );
        assert_eq!(p[1], Piece::Text("1&amp;2"));
        assert!(matches!(&p[2], Piece::Open { name, closed: true, .. } if name == "br"));
        assert_eq!(p[4], Piece::Close("td".into()));
        assert_eq!(p[6], Piece::Raw("a{b:c}"));
        assert_eq!(
            decode_entities("a&lt;b&#10;&#x41;&nbsp;&bogus;"),
            "a<b\nA\u{a0}&bogus;"
        );
    }
}
