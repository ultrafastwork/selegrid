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
}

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
