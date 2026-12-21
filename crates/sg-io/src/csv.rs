//! CSV files, our own code (IronCalc reads and writes none).
//!
//! Reading detects the encoding (UTF-8 with or without a byte-order mark,
//! UTF-16 as Excel's "Unicode Text" writes it, else Windows-1252) and the
//! delimiter (comma, semicolon or tab, whichever splits the first lines
//! most evenly), and types each field as if the user typed it, as Excel
//! does when it opens a .csv file. Writing puts the active sheet's values
//! as shown, quoting where needed, with the file's own encoding and
//! delimiter (new files: UTF-8 with a byte-order mark and commas, Excel's
//! "CSV UTF-8").

use sg_calc::Engine;

/// How a CSV file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvFormat {
    pub encoding: Encoding,
    pub delimiter: char,
}

impl Default for CsvFormat {
    /// Excel's "CSV UTF-8 (Comma delimited)".
    fn default() -> Self {
        Self {
            encoding: Encoding::Utf8Bom,
            delimiter: ',',
        }
    }
}

/// A text encoding of CSV files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Excel's "CSV (Comma delimited)" on Western Windows.
    Windows1252,
}

/// The characters of Windows-1252 bytes 0x80–0x9F (the rest are Latin-1).
const CP1252_HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// The text of `bytes` and the encoding it was in.
pub fn decode(bytes: &[u8]) -> (String, Encoding) {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return (
            String::from_utf8_lossy(rest).into_owned(),
            Encoding::Utf8Bom,
        );
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return (utf16(rest, u16::from_le_bytes), Encoding::Utf16Le);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return (utf16(rest, u16::from_be_bytes), Encoding::Utf16Be);
    }
    // UTF-16 without a mark: ASCII text has every other byte zero.
    if bytes.len() >= 4 {
        let sample = &bytes[..bytes.len().min(512) & !1];
        let zeros_odd = sample
            .iter()
            .skip(1)
            .step_by(2)
            .filter(|b| **b == 0)
            .count();
        let zeros_even = sample.iter().step_by(2).filter(|b| **b == 0).count();
        let half = sample.len() / 2;
        if zeros_odd * 10 >= half * 9 && zeros_even == 0 {
            return (utf16(bytes, u16::from_le_bytes), Encoding::Utf16Le);
        }
        if zeros_even * 10 >= half * 9 && zeros_odd == 0 {
            return (utf16(bytes, u16::from_be_bytes), Encoding::Utf16Be);
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), Encoding::Utf8),
        Err(_) => (
            bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => CP1252_HIGH[usize::from(b - 0x80)],
                    b => char::from(b),
                })
                .collect(),
            Encoding::Windows1252,
        ),
    }
}

fn utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> String {
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| word(pair))
        .collect();
    String::from_utf16_lossy(&words)
}

/// `text` in `encoding`. Characters Windows-1252 lacks become `?`, as
/// Excel's ANSI CSV does.
pub fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&b"\xEF\xBB\xBF"[..], text.as_bytes()].concat(),
        Encoding::Utf16Le => {
            let mut out = vec![0xFF, 0xFE];
            out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            out
        }
        Encoding::Utf16Be => {
            let mut out = vec![0xFE, 0xFF];
            out.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            out
        }
        Encoding::Windows1252 => text
            .chars()
            .map(|c| match u32::from(c) {
                n @ (0..=0x7F | 0xA0..=0xFF) => u8::try_from(n).unwrap_or(b'?'),
                _ => CP1252_HIGH
                    .iter()
                    .position(|&h| {
                        h == c && !matches!(h, '\u{81}' | '\u{8d}' | '\u{8f}' | '\u{90}' | '\u{9d}')
                    })
                    .and_then(|i| u8::try_from(i + 0x80).ok())
                    .unwrap_or(b'?'),
            })
            .collect(),
    }
}

/// The delimiter that splits the first lines of `text` most evenly:
/// comma, semicolon or tab (commas when undecided, as Excel in en-US).
pub fn detect_delimiter(text: &str) -> char {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(20).collect();
    let mut best = (',', 0usize);
    for delimiter in [',', ';', '\t'] {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| count_outside_quotes(line, delimiter))
            .collect();
        let Some(&first) = counts.first() else {
            continue;
        };
        // Lines that agree with the first, weighted by how many fields.
        let agreeing = counts.iter().filter(|&&c| c == first).count();
        let score = if first == 0 {
            0
        } else {
            agreeing * 1000 + first
        };
        if score > best.1 {
            best = (delimiter, score);
        }
    }
    best.0
}

fn count_outside_quotes(line: &str, delimiter: char) -> usize {
    let mut quoted = false;
    line.chars()
        .filter(|&c| {
            if c == '"' {
                quoted = !quoted;
            }
            c == delimiter && !quoted
        })
        .count()
}

/// The records of `text`, each a list of fields, as RFC 4180 and Excel
/// read them: quoted fields may hold delimiters, quotes (doubled) and line
/// breaks. `on_progress` hears the share of `text` read, now and then.
pub fn parse(text: &str, delimiter: char, mut on_progress: impl FnMut(f64)) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut at_start = true;
    let mut chars = text.char_indices().peekable();
    let total = text.len().max(1) as f64;
    let mut next_report = 1 << 20;
    while let Some((i, c)) = chars.next() {
        if i >= next_report {
            on_progress(i as f64 / total);
            next_report = i + (1 << 20);
        }
        if quoted {
            if c == '"' {
                if chars.peek().is_some_and(|&(_, n)| n == '"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            c if c == delimiter => {
                record.push(std::mem::take(&mut field));
                at_start = true;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
                    chars.next();
                }
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
                at_start = true;
            }
            c => {
                field.push(c);
                at_start = false;
            }
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records
}

/// Fills `sheet` of `engine` with `records` from A1, each field as if
/// typed (numbers, dates, `=` formulas), empty fields left empty. Fields
/// past Excel's last row or column are left out; the count of them is
/// returned.
pub fn fill(
    engine: &mut dyn Engine,
    sheet: u32,
    records: &[Vec<String>],
    mut on_progress: impl FnMut(f64),
) -> usize {
    let mut dropped = 0;
    let total = records.len().max(1) as f64;
    for (r, record) in records.iter().enumerate() {
        if r % 10_000 == 0 {
            on_progress(r as f64 / total);
        }
        let row = u32::try_from(r + 1).unwrap_or(u32::MAX);
        for (c, field) in record.iter().enumerate() {
            if field.is_empty() {
                continue;
            }
            let col = u32::try_from(c + 1).unwrap_or(u32::MAX);
            if row > sg_calc::MAX_ROWS || col > sg_calc::MAX_COLS {
                dropped += 1;
                continue;
            }
            if let Err(err) = engine.set_input(sheet, row, col, field) {
                log::warn!("CSV field R{row}C{col} {field:?}: {err}");
                dropped += 1;
            }
        }
    }
    dropped
}

/// `sheet` of `engine` as CSV text: every row from 1 to the last used one,
/// every column from A to the last used one, values as shown.
pub fn write(engine: &dyn Engine, sheet: u32, delimiter: char) -> Result<String, String> {
    let Some((rows, cols)) = engine.used_extent(sheet).map_err(|e| e.to_string())? else {
        return Ok(String::new());
    };
    let mut out = String::new();
    for row in 1..=rows {
        for col in 1..=cols {
            if col > 1 {
                out.push(delimiter);
            }
            let value = engine
                .display_value(sheet, row, col)
                .map_err(|e| e.to_string())?;
            push_field(&mut out, &value, delimiter);
        }
        out.push_str("\r\n");
    }
    Ok(out)
}

fn push_field(out: &mut String, value: &str, delimiter: char) {
    let needs_quotes = value.contains([delimiter, '"', '\r', '\n'])
        || value.starts_with(' ')
        || value.ends_with(' ');
    if needs_quotes {
        out.push('"');
        out.push_str(&value.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sg_calc::IronCalcEngine;

    #[test]
    fn decodes_and_encodes_the_usual_encodings() {
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            let text = "a,b\r\nkaffé,日本\r\n";
            assert_eq!(decode(&encode(text, encoding)), (text.to_owned(), encoding));
        }
        let latin = encode("café €5 – ok", Encoding::Windows1252);
        assert_eq!(latin, b"caf\xE9 \x805 \x96 ok");
        assert_eq!(
            decode(&latin),
            ("café €5 – ok".to_owned(), Encoding::Windows1252)
        );
        assert_eq!(encode("日", Encoding::Windows1252), b"?");
        // UTF-16 without a byte-order mark.
        let bare: Vec<u8> = "x,y\r\n1,2"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(&bare), ("x,y\r\n1,2".to_owned(), Encoding::Utf16Le));
    }

    #[test]
    fn detects_the_delimiter() {
        assert_eq!(detect_delimiter("a,b,c\n1,2,3\n"), ',');
        assert_eq!(detect_delimiter("a;b;c\n1,5;2,5;3\n"), ';');
        assert_eq!(detect_delimiter("a\tb\n1\t2\n"), '\t');
        assert_eq!(detect_delimiter("\"x,y\";z\n1;2\n"), ';');
        assert_eq!(detect_delimiter("single\ncolumn\n"), ',');
    }

    #[test]
    fn parses_quotes_and_line_breaks() {
        let text = "a,\"b,c\",\"say \"\"hi\"\"\"\r\n\"two\nlines\",,3\nlast";
        let records = parse(text, ',', |_| {});
        assert_eq!(
            records,
            vec![
                vec!["a", "b,c", "say \"hi\""],
                vec!["two\nlines", "", "3"],
                vec!["last"],
            ]
        );
        assert!(parse("", ',', |_| {}).is_empty());
        assert_eq!(parse("a,b\n", ',', |_| {}), vec![vec!["a", "b"]]);
        assert_eq!(parse("a,\n", ',', |_| {}), vec![vec!["a", ""]]);
    }

    #[test]
    fn fills_typed_values_and_writes_them_back() {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let records = parse(
            "Name,Qty,Price\nTea,3,1.5\n\"Milk, 1 l\",2,=B3*2\n",
            ',',
            |_| {},
        );
        assert_eq!(fill(&mut engine, 0, &records, |_| {}), 0);
        engine.evaluate();
        assert_eq!(engine.value_kind(0, 2, 2), Ok(sg_calc::ValueKind::Number));
        assert_eq!(engine.display_value(0, 3, 3), Ok("4".to_owned()));
        let written = write(&engine, 0, ',');
        assert_eq!(
            written.as_deref(),
            Ok("Name,Qty,Price\r\nTea,3,1.5\r\n\"Milk, 1 l\",2,4\r\n")
        );
        let empty = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(write(&empty, 0, ',').as_deref(), Ok(""));
    }
}
