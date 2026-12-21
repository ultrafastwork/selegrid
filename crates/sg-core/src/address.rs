//! A1-style cell addresses: column letters, parsing and formatting.

use std::fmt;
use std::str::FromStr;

use crate::{MAX_COLS, MAX_ROWS};

/// A cell on a sheet, 1-based as in Excel: `A1` is row 1, column 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellRef {
    pub row: u32,
    pub col: u32,
}

impl CellRef {
    /// The cell at `row`, `col`, or `None` when it is outside the sheet.
    pub fn new(row: u32, col: u32) -> Option<Self> {
        ((1..=MAX_ROWS).contains(&row) && (1..=MAX_COLS).contains(&col))
            .then_some(Self { row, col })
    }
}

impl fmt::Display for CellRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", column_name(self.col), self.row)
    }
}

/// Why a string is not a cell address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseAddressError(String);

impl ParseAddressError {
    pub(crate) fn new(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl fmt::Display for ParseAddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\" is not a valid cell reference", self.0)
    }
}

impl std::error::Error for ParseAddressError {}

impl FromStr for CellRef {
    type Err = ParseAddressError;

    /// Parses `B7`, `xfd1048576` or `$C$3` (case and `$` ignored, as in
    /// Excel's name box).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseAddressError(s.to_owned());
        let rest = s.trim().strip_prefix('$').unwrap_or(s.trim());
        let split = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .ok_or_else(err)?;
        let (letters, digits) = rest.split_at(split);
        let digits = digits.strip_prefix('$').unwrap_or(digits);
        if letters.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err());
        }
        let col = column_number(letters).ok_or_else(err)?;
        let row = digits.parse::<u32>().map_err(|_| err())?;
        CellRef::new(row, col).ok_or_else(err)
    }
}

/// The letters of a 1-based column number: 1 → `A`, 27 → `AA`, 16384 → `XFD`.
pub fn column_name(mut col: u32) -> String {
    let mut letters = Vec::with_capacity(3);
    while col > 0 {
        let rem = (col - 1) % 26;
        // rem < 26, so this stays within 'A'..='Z'.
        letters.push(b'A' + rem as u8);
        col = (col - 1) / 26;
    }
    letters.reverse();
    String::from_utf8_lossy(&letters).into_owned()
}

/// The 1-based number of a column's letters (any case), or `None` when they
/// are not letters or name a column past `XFD`.
pub fn column_number(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut col: u32 = 0;
    for b in letters.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        col = col * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1);
    }
    (col <= MAX_COLS).then_some(col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names() {
        assert_eq!(column_name(1), "A");
        assert_eq!(column_name(26), "Z");
        assert_eq!(column_name(27), "AA");
        assert_eq!(column_name(52), "AZ");
        assert_eq!(column_name(703), "AAA");
        assert_eq!(column_name(MAX_COLS), "XFD");
    }

    #[test]
    fn column_numbers_round_trip() {
        for col in 1..=MAX_COLS {
            assert_eq!(column_number(&column_name(col)), Some(col));
        }
        assert_eq!(column_number("xfd"), Some(MAX_COLS));
        assert_eq!(column_number("XFE"), None);
        assert_eq!(column_number(""), None);
        assert_eq!(column_number("A1"), None);
    }

    #[test]
    fn parses_addresses() {
        assert_eq!("A1".parse(), Ok(CellRef { row: 1, col: 1 }));
        assert_eq!("b7".parse(), Ok(CellRef { row: 7, col: 2 }));
        assert_eq!("$C$3".parse(), Ok(CellRef { row: 3, col: 3 }));
        assert_eq!(
            "XFD1048576".parse(),
            Ok(CellRef {
                row: MAX_ROWS,
                col: MAX_COLS
            })
        );
    }

    #[test]
    fn rejects_bad_addresses() {
        for bad in [
            "", "A", "1", "A0", "XFE1", "A1048577", "A1B", "1A", "A-1", "ÄB1",
        ] {
            assert!(bad.parse::<CellRef>().is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn displays_as_a1() {
        let cell = CellRef { row: 42, col: 28 };
        assert_eq!(cell.to_string(), "AB42");
        assert_eq!(cell.to_string().parse(), Ok(cell));
    }
}
