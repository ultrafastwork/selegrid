//! Headers and footers as people type them: three parts, with `&[Page]`
//! and the like where the file has codes (`&L&P`).

use crate::printing::setup::Parts;

/// What a header can hold: its button's name, as shown, and its code.
pub const FIELDS: [(&str, &str, char); 7] = [
    ("Page Number", "&[Page]", 'P'),
    ("Number of Pages", "&[Pages]", 'N'),
    ("Date", "&[Date]", 'D'),
    ("Time", "&[Time]", 'T'),
    ("File Path", "&[Path]", 'Z'),
    ("File Name", "&[File]", 'F'),
    ("Sheet Name", "&[Tab]", 'A'),
];

/// A picture in a header: kept, not offered.
const PICTURE: (&str, char) = ("&[Picture]", 'G');

/// The most a header holds, all parts and codes together.
const MOST: usize = 255;

/// Ready-made headers, as Excel lists them: name and codes.
pub const PRESETS: [(&str, &str); 8] = [
    ("(none)", ""),
    ("Page 1", "&CPage &P"),
    ("Page 1 of ?", "&CPage &P of &N"),
    ("Sheet name", "&C&A"),
    ("Sheet name, Page 1", "&C&A&RPage &P"),
    ("File name", "&C&F"),
    ("File name, Page 1", "&C&F&RPage &P"),
    ("Sheet name, Date, Page 1", "&L&A&C&D&RPage &P"),
];

/// Goes through `code`: what each `&` starts comes whole.
fn tokens(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = code;
    while let Some(c) = rest.chars().next() {
        let length = if c == '&' {
            match rest[1..].chars().next() {
                Some('"') => rest[2..].find('"').map_or(rest.len(), |i| i + 3),
                Some(next) => 1 + next.len_utf8(),
                None => 1,
            }
        } else {
            c.len_utf8()
        };
        out.push(&rest[..length]);
        rest = &rest[length..];
    }
    out
}

/// The left, middle and right part of a header's codes, as shown.
pub fn split(code: &str) -> Parts {
    let mut parts = Parts::default();
    // Text before any part's code is in the middle.
    let mut at = 1;
    for token in tokens(code) {
        let letter = token
            .strip_prefix('&')
            .filter(|t| t.len() == 1)
            .and_then(|t| t.chars().next())
            .map(|c| c.to_ascii_uppercase());
        match letter {
            Some('L') => at = 0,
            Some('C') => at = 1,
            Some('R') => at = 2,
            Some(c) => {
                let named = FIELDS.iter().map(|f| (f.1, f.2)).chain([PICTURE]);
                let shown = named.into_iter().find(|f| f.1 == c).map(|f| f.0);
                parts[at].push_str(shown.unwrap_or(token));
            }
            None => parts[at].push_str(token),
        }
    }
    parts
}

/// The codes for `parts`.
pub fn join(parts: &Parts) -> Result<String, String> {
    let mut out = String::new();
    for (part, start) in parts.iter().zip(["&L", "&C", "&R"]) {
        if part.is_empty() {
            continue;
        }
        out.push_str(start);
        let mut rest = part.as_str();
        'text: while let Some(c) = rest.chars().next() {
            for (shown, letter) in FIELDS.iter().map(|f| (f.1, f.2)).chain([PICTURE]) {
                let found = rest
                    .get(..shown.len())
                    .is_some_and(|t| t.eq_ignore_ascii_case(shown));
                if found {
                    out.push('&');
                    out.push(letter);
                    rest = &rest[shown.len()..];
                    continue 'text;
                }
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if out.chars().count() > MOST {
        return Err(format!(
            "The text string you entered is too long. Reduce the number of characters used: a header or footer holds {MOST}."
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_become_parts_and_back() {
        for code in [
            "&L&A&C&\"Arial,Bold Lining\"&14Total && more&RPage &P of &N",
            "&C&D &T&R&Z&F",
            "&L&G",
            "",
        ] {
            assert_eq!(join(&split(code)), Ok(code.to_owned()));
        }
        let s = split("Plain &p&L&\"Courier,Regular\"left");
        assert_eq!(
            s,
            ["&\"Courier,Regular\"left", "Plain &[Page]", ""].map(str::to_owned)
        );
        // A font's name that reads like a part isn't one.
        assert_eq!(split("&\"L&Co,Bold\"x")[1], "&\"L&Co,Bold\"x");
        assert_eq!(split("R && D &")[1], "R && D &");
        let typed = [
            "".to_owned(),
            "é &[page] of &[PAGES]".to_owned(),
            String::new(),
        ];
        assert_eq!(join(&typed), Ok("&Cé &P of &N".to_owned()));
        assert!(join(&["x".repeat(254), String::new(), String::new()]).is_err());
    }
}
