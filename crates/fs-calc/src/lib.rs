//! Thin adapter over the IronCalc formula engine.
//!
//! This is the only crate that imports IronCalc. Everything else talks to the
//! engine through the [`Engine`] trait, so the engine can be swapped or
//! extended by touching this crate alone.
//!
//! Rows and columns are 1-based, as in Excel and IronCalc. Sheets are 0-based
//! indexes in tab order.

use std::fmt;

/// Number of rows in a sheet, the same as Excel.
pub const MAX_ROWS: u32 = 1_048_576;
/// Number of columns in a sheet, the same as Excel (`A` to `XFD`).
pub const MAX_COLS: u32 = 16_384;

/// An error reported by the engine, with a message fit to show to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcError(String);

impl CalcError {
    /// The error's message.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CalcError {}

impl From<String> for CalcError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// What the rest of the app needs from a formula engine.
///
/// Kept small on purpose: methods are added as milestones need them.
pub trait Engine {
    /// Sets a cell to what the user typed: a number, text, or a formula
    /// starting with `=`. An empty string clears the cell's content.
    /// Does not recalculate; call [`Engine::evaluate`].
    fn set_input(&mut self, sheet: u32, row: u32, col: u32, input: &str) -> Result<(), CalcError>;

    /// What the user would see in the formula bar: the formula for formula
    /// cells, otherwise the value as typed. Empty for empty cells.
    fn content(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError>;

    /// The cell's value as the grid shows it, with its number format
    /// applied. Empty for empty cells.
    fn display_value(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError>;

    /// Recalculates the workbook.
    fn evaluate(&mut self);

    /// What kind of value the cell holds (decides its default alignment).
    fn value_kind(&self, sheet: u32, row: u32, col: u32) -> Result<ValueKind, CalcError>;

    /// Whether the cell holds nothing (no value, no formula). A formatted
    /// empty cell is blank.
    fn is_blank(&self, sheet: u32, row: u32, col: u32) -> Result<bool, CalcError>;

    /// The last row and column holding a cell (value, formula or format),
    /// or `None` for an empty sheet. Walks every cell: cache it.
    fn used_extent(&self, sheet: u32) -> Result<Option<(u32, u32)>, CalcError>;

    /// The rows with a height of their own, in typographic points, sorted.
    /// Hidden rows are listed with height 0.
    fn custom_row_heights(&self, sheet: u32) -> Result<Vec<(u32, f64)>, CalcError>;

    /// The columns with a width of their own, in Excel's file units
    /// (characters, padding included), sorted. Hidden columns are listed
    /// with width 0.
    fn custom_column_widths(&self, sheet: u32) -> Result<Vec<(u32, f64)>, CalcError>;

    /// Sets the height of a row, in typographic points.
    fn set_row_height(&mut self, sheet: u32, row: u32, pt: f64) -> Result<(), CalcError>;

    /// Sets the width of a column, in Excel's file units (characters).
    fn set_column_width(&mut self, sheet: u32, col: u32, chars: f64) -> Result<(), CalcError>;

    /// The frozen rows and columns (`(0, 0)`: none).
    fn frozen_panes(&self, sheet: u32) -> Result<(u32, u32), CalcError>;

    /// Freezes the first `rows` rows and `cols` columns (0 for none).
    fn set_frozen_panes(&mut self, sheet: u32, rows: u32, cols: u32) -> Result<(), CalcError>;
}

/// The kind of a cell's value (for a formula, of its result).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Empty,
    Number,
    Text,
    Boolean,
    Error,
}

/// IronCalc's API takes a column width `w` (Excel's characters, which it
/// stores) as `w * 9` "pixels" (`COLUMN_WIDTH_FACTOR` in its private
/// `constants.rs`; re-check when upgrading IronCalc).
const IRONCALC_COLUMN_FACTOR: f64 = 9.0;
/// IronCalc's API takes a row height `h` (points, which it stores) as
/// `h * 1.5625` "pixels" (`ROW_HEIGHT_FACTOR`).
const IRONCALC_ROW_FACTOR: f64 = 1.5625;
/// IronCalc treats a width of exactly its default (90 "pixels", 10
/// characters) as "not custom" and drops it on save; we store 10 characters
/// as this instead (the same 70 screen pixels).
const TEN_CHARS_NUDGED: f64 = 10.0 + 1.0 / 256.0;

/// The IronCalc engine.
pub struct IronCalcEngine {
    model: ironcalc::base::Model<'static>,
}

impl IronCalcEngine {
    /// A new workbook with one empty sheet, in US English and UTC.
    pub fn new_empty() -> Result<Self, CalcError> {
        // Locale, timezone and language become user settings later; IronCalc
        // needs them at creation. "en" matches Excel's en-US defaults.
        let model = ironcalc::base::Model::new_empty("Book1", "en", "UTC", "en")?;
        Ok(Self { model })
    }
}

/// Converts 1-based coordinates to IronCalc's, rejecting ones outside the sheet.
fn coords(row: u32, col: u32) -> Result<(i32, i32), CalcError> {
    if row == 0 || row > MAX_ROWS || col == 0 || col > MAX_COLS {
        return Err(CalcError(format!(
            "cell R{row}C{col} is outside the sheet ({MAX_ROWS} rows, {MAX_COLS} columns)"
        )));
    }
    // Both bounds are far below i32::MAX, so these casts are lossless.
    Ok((row as i32, col as i32))
}

impl Engine for IronCalcEngine {
    fn set_input(&mut self, sheet: u32, row: u32, col: u32, input: &str) -> Result<(), CalcError> {
        let (row, col) = coords(row, col)?;
        self.model
            .set_user_input(sheet, row, col, input.to_owned())
            .map_err(CalcError)
    }

    fn content(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError> {
        let (row, col) = coords(row, col)?;
        self.model
            .get_localized_cell_content(sheet, row, col)
            .map_err(CalcError)
    }

    fn display_value(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError> {
        let (row, col) = coords(row, col)?;
        self.model
            .get_formatted_cell_value(sheet, row, col)
            .map_err(CalcError)
    }

    fn evaluate(&mut self) {
        self.model.evaluate();
    }

    fn value_kind(&self, sheet: u32, row: u32, col: u32) -> Result<ValueKind, CalcError> {
        use ironcalc::base::types::CellType;
        if self.is_blank(sheet, row, col)? {
            return Ok(ValueKind::Empty);
        }
        let (row, col) = coords(row, col)?;
        Ok(match self.model.get_cell_type(sheet, row, col)? {
            CellType::Number => ValueKind::Number,
            CellType::LogicalValue => ValueKind::Boolean,
            CellType::ErrorValue => ValueKind::Error,
            CellType::Text | CellType::Array | CellType::CompoundData => ValueKind::Text,
        })
    }

    fn is_blank(&self, sheet: u32, row: u32, col: u32) -> Result<bool, CalcError> {
        let (row, col) = coords(row, col)?;
        Ok(self.model.is_empty_cell(sheet, row, col)?)
    }

    fn used_extent(&self, sheet: u32) -> Result<Option<(u32, u32)>, CalcError> {
        let worksheet = self.model.workbook.worksheet(sheet)?;
        if worksheet.sheet_data.is_empty() {
            return Ok(None);
        }
        let d = worksheet.dimension();
        Ok(Some((to_u32(d.max_row), to_u32(d.max_column))))
    }

    fn custom_row_heights(&self, sheet: u32) -> Result<Vec<(u32, f64)>, CalcError> {
        let worksheet = self.model.workbook.worksheet(sheet)?;
        let mut rows: Vec<(u32, f64)> = worksheet
            .rows
            .iter()
            .filter(|r| (r.custom_height || r.hidden) && r.r >= 1 && to_u32(r.r) <= MAX_ROWS)
            // IronCalc keeps a row's height in points (the file's unit).
            .map(|r| (to_u32(r.r), if r.hidden { 0.0 } else { r.height }))
            .collect();
        rows.sort_by_key(|&(r, _)| r);
        rows.dedup_by_key(|&mut (r, _)| r);
        Ok(rows)
    }

    fn custom_column_widths(&self, sheet: u32) -> Result<Vec<(u32, f64)>, CalcError> {
        let worksheet = self.model.workbook.worksheet(sheet)?;
        let mut cols = Vec::new();
        for c in worksheet.cols.iter().filter(|c| c.custom_width || c.hidden) {
            let (min, max) = (c.min.max(1), c.max.min(MAX_COLS as i32));
            // IronCalc keeps a column's width in characters (the file's unit).
            let width = if c.hidden { 0.0 } else { c.width };
            cols.extend((min..=max).map(|col| (to_u32(col), width)));
        }
        cols.sort_by_key(|&(c, _)| c);
        cols.dedup_by_key(|&mut (c, _)| c);
        Ok(cols)
    }

    fn set_row_height(&mut self, sheet: u32, row: u32, pt: f64) -> Result<(), CalcError> {
        let (row, _) = coords(row, 1)?;
        check_size(pt)?;
        Ok(self
            .model
            .set_row_height(sheet, row, pt * IRONCALC_ROW_FACTOR)?)
    }

    fn set_column_width(&mut self, sheet: u32, col: u32, chars: f64) -> Result<(), CalcError> {
        let (_, col) = coords(1, col)?;
        check_size(chars)?;
        let chars = if chars == 10.0 {
            TEN_CHARS_NUDGED
        } else {
            chars
        };
        Ok(self
            .model
            .set_column_width(sheet, col, chars * IRONCALC_COLUMN_FACTOR)?)
    }

    fn frozen_panes(&self, sheet: u32) -> Result<(u32, u32), CalcError> {
        let rows = self.model.get_frozen_rows_count(sheet)?;
        let cols = self.model.get_frozen_columns_count(sheet)?;
        Ok((to_u32(rows), to_u32(cols)))
    }

    fn set_frozen_panes(&mut self, sheet: u32, rows: u32, cols: u32) -> Result<(), CalcError> {
        if rows >= MAX_ROWS || cols >= MAX_COLS {
            return Err(CalcError(format!(
                "can't freeze {rows} rows and {cols} columns: the sheet would have no room to scroll"
            )));
        }
        // Bounded above, so the casts are lossless.
        self.model.set_frozen_rows(sheet, rows as i32)?;
        self.model.set_frozen_columns(sheet, cols as i32)?;
        Ok(())
    }
}

/// A non-negative IronCalc index as ours (negative ones, which IronCalc
/// never gives, become 0).
fn to_u32(n: i32) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

fn check_size(size: f64) -> Result<(), CalcError> {
    if size.is_finite() && size >= 0.0 {
        Ok(())
    } else {
        Err(CalcError(format!("{size} is not a valid size")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> IronCalcEngine {
        match IronCalcEngine::new_empty() {
            Ok(engine) => engine,
            Err(err) => panic!("could not create an empty workbook: {err}"),
        }
    }

    fn set(engine: &mut IronCalcEngine, row: u32, col: u32, input: &str) {
        if let Err(err) = engine.set_input(0, row, col, input) {
            panic!("set_input R{row}C{col} {input:?}: {err}");
        }
    }

    fn shown(engine: &IronCalcEngine, row: u32, col: u32) -> String {
        match engine.display_value(0, row, col) {
            Ok(value) => value,
            Err(err) => panic!("display_value R{row}C{col}: {err}"),
        }
    }

    #[test]
    fn evaluates_a_formula() {
        let mut e = engine();
        set(&mut e, 1, 1, "2");
        set(&mut e, 2, 1, "40");
        set(&mut e, 3, 1, "=SUM(A1:A2)");
        e.evaluate();
        assert_eq!(shown(&e, 3, 1), "42");
        assert_eq!(e.content(0, 3, 1), Ok("=SUM(A1:A2)".to_owned()));
    }

    #[test]
    fn recalculates_after_an_edit() {
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        set(&mut e, 1, 2, "=A1*10");
        e.evaluate();
        assert_eq!(shown(&e, 1, 2), "10");
        set(&mut e, 1, 1, "5");
        e.evaluate();
        assert_eq!(shown(&e, 1, 2), "50");
    }

    #[test]
    fn shows_excel_error_values() {
        let mut e = engine();
        set(&mut e, 1, 1, "=1/0");
        set(&mut e, 2, 1, "=NOSUCHFUNCTION(1)");
        e.evaluate();
        assert_eq!(shown(&e, 1, 1), "#DIV/0!");
        assert_eq!(shown(&e, 2, 1), "#NAME?");
    }

    #[test]
    fn empty_cells_are_empty() {
        let e = engine();
        assert_eq!(shown(&e, 10, 10), "");
        assert_eq!(e.content(0, 10, 10), Ok(String::new()));
    }

    #[test]
    fn value_kinds_and_blanks() {
        let mut e = engine();
        set(&mut e, 1, 1, "12");
        set(&mut e, 1, 2, "hello");
        set(&mut e, 1, 3, "TRUE");
        set(&mut e, 1, 4, "=1/0");
        set(&mut e, 1, 5, "=A1*2");
        e.evaluate();
        assert_eq!(e.value_kind(0, 1, 1), Ok(ValueKind::Number));
        assert_eq!(e.value_kind(0, 1, 2), Ok(ValueKind::Text));
        assert_eq!(e.value_kind(0, 1, 3), Ok(ValueKind::Boolean));
        assert_eq!(e.value_kind(0, 1, 4), Ok(ValueKind::Error));
        assert_eq!(e.value_kind(0, 1, 5), Ok(ValueKind::Number));
        assert_eq!(e.value_kind(0, 9, 9), Ok(ValueKind::Empty));
        assert_eq!(e.is_blank(0, 1, 1), Ok(false));
        assert_eq!(e.is_blank(0, 2, 1), Ok(true));
    }

    #[test]
    fn used_extent() {
        let mut e = engine();
        assert_eq!(e.used_extent(0), Ok(None));
        set(&mut e, 3, 2, "x");
        set(&mut e, 10, 1, "y");
        assert_eq!(e.used_extent(0), Ok(Some((10, 2))));
    }

    #[test]
    fn sizes_are_kept_in_excel_units() {
        let mut e = engine();
        assert_eq!(e.custom_row_heights(0), Ok(vec![]));
        assert_eq!(e.custom_column_widths(0), Ok(vec![]));
        assert_eq!(e.set_row_height(0, 5, 30.0), Ok(()));
        assert_eq!(e.set_column_width(0, 3, 20.5), Ok(()));
        assert_eq!(e.set_column_width(0, 2, 10.0), Ok(()));
        assert_eq!(e.custom_row_heights(0), Ok(vec![(5, 30.0)]));
        let widths = e.custom_column_widths(0).unwrap_or_default();
        assert_eq!(widths.len(), 2);
        assert_eq!(widths[1], (3, 20.5));
        // Exactly 10 characters is nudged so IronCalc keeps it.
        assert!((widths[0].1 - 10.0).abs() < 0.01 && widths[0].0 == 2);
        assert!(e.set_row_height(0, 0, 10.0).is_err());
        assert!(e.set_column_width(0, 1, f64::NAN).is_err());
        assert!(e.set_column_width(0, 1, -1.0).is_err());
    }

    #[test]
    fn frozen_panes() {
        let mut e = engine();
        assert_eq!(e.frozen_panes(0), Ok((0, 0)));
        assert_eq!(e.set_frozen_panes(0, 2, 1), Ok(()));
        assert_eq!(e.frozen_panes(0), Ok((2, 1)));
        assert!(e.set_frozen_panes(0, MAX_ROWS, 0).is_err());
    }

    #[test]
    fn accepts_the_last_cell_and_rejects_outside_the_sheet() {
        let mut e = engine();
        set(&mut e, MAX_ROWS, MAX_COLS, "last");
        assert_eq!(shown(&e, MAX_ROWS, MAX_COLS), "last");
        assert!(e.set_input(0, 0, 1, "x").is_err());
        assert!(e.set_input(0, MAX_ROWS + 1, 1, "x").is_err());
        assert!(e.set_input(0, 1, MAX_COLS + 1, "x").is_err());
        assert!(e.display_value(7, 1, 1).is_err(), "missing sheet");
    }
}
