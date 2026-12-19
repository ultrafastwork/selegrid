//! The clipboard formats other programs read and write (M5): tab-separated
//! text, HTML (`HTML Format`, as Excel writes it) and Excel's XML
//! Spreadsheet, which carries formulas.
//!
//! Writing starts from a [`BlockData`] (plain values and looks, made on the
//! UI thread) and runs anywhere; reading gives a [`ForeignBlock`] that
//! `fs-core` pastes. Both follow what Excel puts on and takes from the
//! clipboard (`tests/clipboard/excel` holds a real copy).

mod html;
mod markup;
mod text;
mod xmlss;

use fs_calc::style::CellLook;
use fs_calc::{BlockData, CellArea, CellValue, DataCell};

pub use html::{read_html, write_html};
pub use text::{read_text, write_text};
pub use xmlss::{read_xml, write_xml};

/// Clipboard format names, as Windows registers them.
pub const HTML_FORMAT: &str = "HTML Format";
pub const XML_FORMAT: &str = "XML Spreadsheet";

/// What one copy puts on the clipboard.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Formats {
    pub text: String,
    /// `None` when the block is too big for it (see [`RICH_LIMIT`]).
    pub html: Option<String>,
    pub xml: Option<String>,
}

/// Above this many cells a copy puts only text on the clipboard: HTML and
/// XML Spreadsheet take about ten times the room and time, and Excel itself
/// would turn them down.
pub const RICH_LIMIT: usize = 1_000_000;

/// Everything for the clipboard, the three formats side by side on their
/// own threads.
pub fn write_all(data: &BlockData) -> Formats {
    let rich = data.cells.len() <= RICH_LIMIT;
    std::thread::scope(|s| {
        let html = s.spawn(|| rich.then(|| write_html(data)));
        let xml = s.spawn(|| rich.then(|| write_xml(data)));
        let text = write_text(data);
        Formats {
            text,
            html: html.join().unwrap_or(None),
            xml: xml.join().unwrap_or(None),
        }
    })
}

/// The rows and columns that hold something (a whole column copied holds
/// a million rows, most of them empty): Excel puts only these on the
/// clipboard.
pub(crate) fn used_size(data: &BlockData) -> (u32, u32) {
    let mut rows = 0;
    let mut cols = 0;
    for c in &data.cells {
        rows = rows.max(c.row + 1);
        cols = cols.max(c.col + 1);
    }
    for m in &data.merges {
        rows = rows.max(m.bottom + 1);
        cols = cols.max(m.right + 1);
    }
    (rows.min(data.rows), cols.min(data.cols))
}

/// The cell text as the cell shows it.
pub(crate) fn shown(cell: &DataCell, look: Option<&CellLook>) -> String {
    match &cell.value {
        CellValue::Empty => String::new(),
        CellValue::Number(v) => match look {
            Some(l) => {
                let f = l.number_format.format_number(*v);
                if f.hashes {
                    fs_calc::style::numfmt::general(*v).text
                } else {
                    f.text
                }
            }
            None => fs_calc::style::numfmt::general(*v).text,
        },
        CellValue::Text(t) => look
            .and_then(|l| l.number_format.format_text(t))
            .map_or_else(|| t.clone(), |f| f.text),
        CellValue::Bool(true) => "TRUE".to_owned(),
        CellValue::Bool(false) => "FALSE".to_owned(),
        CellValue::Error(e) => e.clone(),
    }
}

/// A merged area that covers (`row`, `col`) without starting there.
pub(crate) fn covered(merges: &[CellArea], row: u32, col: u32) -> bool {
    merges.iter().any(|m| {
        (m.top..=m.bottom).contains(&row)
            && (m.left..=m.right).contains(&col)
            && !(m.top == row && m.left == col)
    })
}

/// Excel's named number formats (XML Spreadsheet and HTML use them).
pub(crate) fn named_format(name: &str) -> Option<String> {
    let id = match name.to_ascii_lowercase().as_str() {
        "general" | "general number" => 0,
        "fixed" => 2,
        "standard" => 4,
        "percent" => 10,
        "scientific" => 11,
        "short date" => 14,
        "medium date" => 15,
        "medium time" => 18,
        "long time" => 19,
        "short time" => 20,
        "general date" => 22,
        "currency" => 8,
        "long date" => return Some("[$-F800]dddd\\,\\ mmmm\\ dd\\,\\ yyyy".to_owned()),
        "yes/no" => return Some("\"Yes\";\"Yes\";\"No\"".to_owned()),
        "true/false" => return Some("\"True\";\"True\";\"False\"".to_owned()),
        "on/off" => return Some("\"On\";\"On\";\"Off\"".to_owned()),
        "euro currency" => return Some("[$€-2]\\ #,##0.00".to_owned()),
        _ => return None,
    };
    fs_calc::style::numfmt::builtin_code(id).map(str::to_owned)
}

/// Days from 1899-12-30 (Excel's day 0 in practice) to `y-m-d`.
pub(crate) fn date_serial(y: i64, m: i64, d: i64) -> i64 {
    fn days(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }
    days(y, m, d) - days(1899, 12, 30)
}

/// What a string typed into a cell would be read as other than text.
pub(crate) fn reads_as_value(text: &str) -> bool {
    let t = text.trim_start();
    let Some(first) = t.chars().next() else {
        return false;
    };
    "=+-0123456789.$(#'€£¥%".contains(first)
        || t.eq_ignore_ascii_case("true")
        || t.eq_ignore_ascii_case("false")
}

/// Shortest text that reads back as `v`.
pub(crate) fn number_text(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers() {
        assert_eq!(date_serial(2026, 1, 31), 46053);
        assert_eq!(date_serial(1900, 3, 1), 61);
        assert_eq!(number_text(2469.0), "2469");
        assert_eq!(number_text(-0.25), "-0.25");
        assert_eq!(named_format("Standard").as_deref(), Some("#,##0.00"));
    }
}
