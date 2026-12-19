//! Cells from another program's clipboard (Excel, a web page, a text
//! editor), read by `fs-io` and pasted by `fs-core` (M5).
//!
//! Other programs hand over text, HTML and Excel's XML Spreadsheet; what
//! they hold is typed into the cells as a person would type it, and their
//! formats become [`FormatChange`]s. Formulas come in Excel's R1C1 notation
//! and are written in A1 notation for the cell they land in
//! ([`r1c1_to_a1`]), the way Excel pastes them.

use crate::CellArea;
use crate::style::FormatChange;

/// What goes into a pasted cell.
#[derive(Debug, Clone, PartialEq)]
pub enum ForeignInput {
    /// Nothing: the cell only takes a format.
    None,
    /// Typed into the cell as it is (numbers, dates, `TRUE`, `#N/A` and
    /// `=…` are read the way typing reads them; `'007` stays text).
    Typed(String),
    /// An Excel formula in R1C1 notation (`=RC[-1]*2`), and its result as
    /// it would be typed (for pasting values only).
    Formula { r1c1: String, value: String },
}

/// One cell from another program.
#[derive(Debug, Clone, PartialEq)]
pub struct ForeignCell {
    /// Offsets from the block's top-left corner.
    pub row: u32,
    pub col: u32,
    pub input: ForeignInput,
    /// Its format: an index of [`ForeignBlock::looks`].
    pub look: Option<usize>,
}

/// A block of cells from another program.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ForeignBlock {
    pub rows: u32,
    pub cols: u32,
    /// Row by row.
    pub cells: Vec<ForeignCell>,
    /// Formats, as the changes that make them from a plain cell.
    pub looks: Vec<Vec<FormatChange>>,
    /// Merged areas, as offsets.
    pub merges: Vec<CellArea>,
}

impl ForeignBlock {
    /// Whether it holds no cells at all.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.merges.is_empty()
    }
}

/// One coordinate of an R1C1 reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// `R`, `R[n]`: n away from the cell.
    Rel(i64),
    /// `Rn`.
    Abs(i64),
}

impl Part {
    fn at(self, base: u32) -> i64 {
        match self {
            Part::Rel(n) => i64::from(base) + n,
            Part::Abs(n) => n,
        }
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b >= 0x80
}

/// Reads `R`, `R[n]` or `Rn` (letter `letter`) at `i`; returns the part and
/// where it ends.
fn read_part(b: &[u8], i: usize, letter: u8) -> Option<(Part, usize)> {
    if b.get(i).map(u8::to_ascii_uppercase) != Some(letter) {
        return None;
    }
    let mut j = i + 1;
    if b.get(j) == Some(&b'[') {
        let start = j + 1;
        j = start;
        if matches!(b.get(j), Some(b'-' | b'+')) {
            j += 1;
        }
        while b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        if b.get(j) != Some(&b']') {
            return None;
        }
        let n: i64 = std::str::from_utf8(&b[start..j]).ok()?.parse().ok()?;
        return Some((Part::Rel(n), j + 1));
    }
    let start = j;
    while b.get(j).is_some_and(u8::is_ascii_digit) {
        j += 1;
    }
    if j == start {
        return Some((Part::Rel(0), j));
    }
    let n: i64 = std::str::from_utf8(&b[start..j]).ok()?.parse().ok()?;
    Some((Part::Abs(n), j))
}

/// A reference at `i`: a cell (`R1C[2]`), a whole row (`R2`) or a whole
/// column (`C[-1]`), and where it ends. Not a reference when a name or a
/// function goes on after it (`ROUND(`, `RCount`).
fn read_ref(b: &[u8], i: usize) -> Option<(Option<Part>, Option<Part>, usize)> {
    let (row, j) = match read_part(b, i, b'R') {
        Some((p, j)) => (Some(p), j),
        None => (None, i),
    };
    let (col, k) = match read_part(b, j, b'C') {
        Some((p, k)) => (Some(p), k),
        None => (None, j),
    };
    if row.is_none() && col.is_none() {
        return None;
    }
    if b.get(k)
        .is_some_and(|&c| is_word(c) || c == b'(' || c == b'!')
    {
        return None;
    }
    Some((row, col, k))
}

/// Column letters of column `n` (1-based).
fn letters(mut n: i64) -> String {
    let mut out = Vec::new();
    while n > 0 {
        let rem = u8::try_from((n - 1) % 26).unwrap_or(0);
        out.push(b'A' + rem);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

const MAX_ROW: i64 = 1_048_576;
const MAX_COL: i64 = 16_384;

fn row_text(p: Part, base: u32) -> Option<String> {
    let n = p.at(base);
    if !(1..=MAX_ROW).contains(&n) {
        return None;
    }
    Some(match p {
        Part::Abs(_) => format!("${n}"),
        Part::Rel(_) => n.to_string(),
    })
}

fn col_text(p: Part, base: u32) -> Option<String> {
    let n = p.at(base);
    if !(1..=MAX_COL).contains(&n) {
        return None;
    }
    Some(match p {
        Part::Abs(_) => format!("${}", letters(n)),
        Part::Rel(_) => letters(n),
    })
}

/// An Excel R1C1 formula (`=SUM(R2C2:RC[-2])`) in A1 notation for the cell
/// at `row`, `col` (1-based): `=SUM($B$2:B3)` in D3. References that fall
/// off the sheet become `#REF!`, as in Excel.
pub fn r1c1_to_a1(formula: &str, row: u32, col: u32) -> String {
    to_a1(formula, row, col, false)
}

/// [`r1c1_to_a1`] for a cell of a transposed paste: as in Excel, a
/// reference relative in both row and column swaps its distances
/// (`R[-1]C[2]` becomes `R[2]C[-1]`); the others are kept.
pub fn r1c1_to_a1_transposed(formula: &str, row: u32, col: u32) -> String {
    to_a1(formula, row, col, true)
}

fn to_a1(formula: &str, row: u32, col: u32, transpose: bool) -> String {
    let b = formula.as_bytes();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0;
    let mut copied = 0;
    let flush = |out: &mut String, from: usize, to: usize| {
        if let Some(s) = formula.get(from..to) {
            out.push_str(s);
        }
    };
    while i < b.len() {
        let c = b[i];
        // Text and quoted sheet names are copied as they are.
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == c {
                    if b.get(j + 1) == Some(&c) {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            i = (j + 1).min(b.len());
            continue;
        }
        let starts_word = i == 0 || !(is_word(b[i - 1]) || b[i - 1] == b'$');
        if !(starts_word && (c == b'R' || c == b'r' || c == b'C' || c == b'c')) {
            if is_word(c) {
                // Skip the whole word (a name, a function, a number).
                while i < b.len() && is_word(b[i]) {
                    i += 1;
                }
            } else {
                i += 1;
            }
            continue;
        }
        let Some((r, cc, end)) = read_ref(b, i) else {
            while i < b.len() && is_word(b[i]) {
                i += 1;
            }
            continue;
        };
        flush(&mut out, copied, i);
        let mut end = end;
        let text = match (r, cc) {
            (Some(Part::Rel(dr)), Some(Part::Rel(dc))) if transpose => {
                match (col_text(Part::Rel(dr), col), row_text(Part::Rel(dc), row)) {
                    (Some(a), Some(n)) => Some(format!("{a}{n}")),
                    _ => None,
                }
            }
            (Some(r), Some(cc)) => match (col_text(cc, col), row_text(r, row)) {
                (Some(a), Some(n)) => Some(format!("{a}{n}")),
                _ => None,
            },
            // Whole rows or columns: `R2` alone is `$2:$2`, `R2:R3` is `$2:$3`.
            (Some(r), None) => {
                let last = match (b.get(end), read_ref(b, end + 1)) {
                    (Some(b':'), Some((Some(r2), None, e))) => {
                        end = e;
                        r2
                    }
                    _ => r,
                };
                match (row_text(r, row), row_text(last, row)) {
                    (Some(a), Some(z)) => Some(format!("{a}:{z}")),
                    _ => None,
                }
            }
            (None, Some(cc)) => {
                let last = match (b.get(end), read_ref(b, end + 1)) {
                    (Some(b':'), Some((None, Some(c2), e))) => {
                        end = e;
                        c2
                    }
                    _ => cc,
                };
                match (col_text(cc, col), col_text(last, col)) {
                    (Some(a), Some(z)) => Some(format!("{a}:{z}")),
                    _ => None,
                }
            }
            (None, None) => None,
        };
        out.push_str(text.as_deref().unwrap_or("#REF!"));
        i = end;
        copied = end;
    }
    flush(&mut out, copied, b.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_excels_r1c1() {
        assert_eq!(r1c1_to_a1("=RC[-2]*2", 2, 4), "=B2*2");
        assert_eq!(r1c1_to_a1("=SUM(R2C2:RC[-2])", 3, 4), "=SUM($B$2:B3)");
        assert_eq!(r1c1_to_a1("=R[-1]C+R1C[1]", 5, 3), "=C4+D$1");
        assert_eq!(r1c1_to_a1("=R[-1]C", 1, 1), "=#REF!");
        // Whole columns and rows.
        assert_eq!(r1c1_to_a1("=SUM(C[-1])", 1, 3), "=SUM(B:B)");
        assert_eq!(r1c1_to_a1("=SUM(C2:C3)", 1, 1), "=SUM($B:$C)");
        assert_eq!(r1c1_to_a1("=SUM(R2:R[1])", 4, 1), "=SUM($2:5)");
        // Functions, names, text and sheet names stay.
        assert_eq!(
            r1c1_to_a1("=ROUND(RC[1],2)&\"RC\"&COUNT(Rate)", 1, 1),
            "=ROUND(B1,2)&\"RC\"&COUNT(Rate)"
        );
        assert_eq!(r1c1_to_a1("='R1C1 data'!R1C1", 9, 9), "='R1C1 data'!$A$1");
        assert_eq!(r1c1_to_a1("=Sheet2!RC", 2, 2), "=Sheet2!B2");
        assert_eq!(r1c1_to_a1("=1.5E+3+R1C1", 1, 1), "=1.5E+3+$A$1");
        // Transposed (Excel: B3 seen from C3 is K9 seen from K10).
        assert_eq!(
            r1c1_to_a1_transposed("=RC[-1]+R[2]C[1]+R1C1+SUM(R[-1]C[-1]:R[1]C[-1])", 10, 11),
            "=K9+M11+$A$1+SUM(J9:L9)"
        );
    }
}
