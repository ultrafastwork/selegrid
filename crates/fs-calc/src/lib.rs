//! Thin adapter over the IronCalc formula engine.
//!
//! This is the only crate that imports IronCalc. Everything else talks to the
//! engine through the [`Engine`] trait, so the engine can be swapped or
//! extended by touching this crate alone.
//!
//! Rows and columns are 1-based, as in Excel and IronCalc. Sheets are 0-based
//! indexes in tab order.

use std::fmt;

#[doc(hidden)]
pub mod xlsx;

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
/// `Send`, so recalculation can run on a worker thread.
pub trait Engine: Send {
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

    /// A copy of the cell (value or formula, and format), for undo.
    fn snapshot(&self, sheet: u32, row: u32, col: u32) -> Result<CellSnapshot, CalcError>;

    /// Puts back a cell copied with [`Engine::snapshot`]. Does not
    /// recalculate; call [`Engine::evaluate`].
    fn restore(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        snapshot: &CellSnapshot,
    ) -> Result<(), CalcError>;

    /// The cells holding a value or a formula in the range, row by row.
    /// Formatted empty cells are left out.
    fn filled_cells(&self, sheet: u32, range: CellArea) -> Result<Vec<(u32, u32)>, CalcError>;

    /// The cells (sheet, row, column) that are part of a circular reference,
    /// as of the last [`Engine::evaluate`]. Cells that only depend on one
    /// are left out.
    fn circular_cells(&self) -> Vec<(u32, u32, u32)>;

    /// Why a formula (with its leading `=`) can't be entered in the cell,
    /// or `None` if it parses.
    fn formula_error(&self, sheet: u32, row: u32, col: u32, formula: &str) -> Option<String>;

    /// `input` written for cell `from` as it reads in cell `to` of the same
    /// sheet: a formula's relative references shift by the distance, as
    /// when Excel copies it (Ctrl+Enter). Other input stays as it is.
    fn shift_input(
        &mut self,
        sheet: u32,
        input: &str,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<String, CalcError>;

    /// The sheets' names, in tab order.
    fn sheet_names(&self) -> Vec<String>;

    /// Renames a sheet. Excel's rules apply (at most 31 characters, none
    /// of `[]:*?/\`, unique).
    fn rename_sheet(&mut self, sheet: u32, name: &str) -> Result<(), CalcError>;

    /// The workbook as an .xlsx file. Every formula must have a value:
    /// call [`Engine::evaluate`] first after edits. A panic in the exporter
    /// comes back as an error.
    fn to_xlsx(&self) -> Result<Vec<u8>, CalcError>;
}

/// The message of a caught panic.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown error".to_owned())
}

/// A rectangle of cells, 1-based and inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellArea {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

/// A copy of one cell taken by [`Engine::snapshot`]. Opaque: only the
/// engine that made it can put it back.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSnapshot(Option<ironcalc::base::types::Cell>);

/// A reference written in a formula, with where it sits in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaRef {
    /// Character offsets in the formula (counting its leading `=`), end
    /// exclusive, without the whitespace the lexer may attach in front.
    pub start: usize,
    pub end: usize,
    /// The sheet named in the reference, if any.
    pub sheet: Option<String>,
    /// The cells it covers (a whole column runs from row 1 to the last).
    pub area: CellArea,
}

/// The references (`A1`, `$B$2:C5`, `D:D`, `Sheet2!A1`) in a formula that
/// starts with `=`, in order. Text inside strings is not read as references.
pub fn formula_references(formula: &str) -> Vec<FormulaRef> {
    use ironcalc::base::expressions::{lexer::util::get_tokens, token::TokenType};
    let Some(body) = formula.strip_prefix('=') else {
        return Vec::new();
    };
    let chars: Vec<char> = body.chars().collect();
    let mut refs = Vec::new();
    for marked in get_tokens(body) {
        let (sheet, area) = match marked.token {
            TokenType::Reference {
                sheet, row, column, ..
            } => {
                let (row, col) = (to_u32(row), to_u32(column));
                (
                    sheet,
                    CellArea {
                        top: row,
                        left: col,
                        bottom: row,
                        right: col,
                    },
                )
            }
            TokenType::Range { sheet, left, right } => (
                sheet,
                CellArea {
                    top: to_u32(left.row.min(right.row)),
                    left: to_u32(left.column.min(right.column)),
                    bottom: to_u32(left.row.max(right.row)),
                    right: to_u32(left.column.max(right.column)),
                },
            ),
            _ => continue,
        };
        if area.top == 0 || area.left == 0 {
            continue;
        }
        let token_start = usize::try_from(marked.start).unwrap_or(0);
        let end = usize::try_from(marked.end).unwrap_or(0).min(chars.len());
        let start = (token_start..end)
            .find(|&i| !chars[i].is_whitespace())
            .unwrap_or(end);
        refs.push(FormulaRef {
            // +1: positions count the leading '='.
            start: start + 1,
            end: end + 1,
            sheet,
            area: CellArea {
                bottom: area.bottom.min(MAX_ROWS),
                right: area.right.min(MAX_COLS),
                ..area
            },
        });
    }
    refs
}

/// Excel's F4 on a formula being edited: cycles the references the caret
/// or selection touches through `A1` → `$A$1` → `A$1` → `$A1` → `A1`.
/// `start` and `end` are character offsets in `text`. Returns the new text
/// and the new selection; unchanged when nothing is touched or `text` is
/// not a formula.
pub fn cycle_reference(text: &str, start: usize, end: usize) -> (String, usize, usize) {
    use ironcalc::base::{
        expressions::lexer::util::cycle_reference as cycle, language::get_default_language,
        locale::get_default_locale,
    };
    match cycle(
        text,
        start,
        end,
        get_default_locale(),
        get_default_language(),
    ) {
        Ok((text, start, end)) => {
            let (start, end) = (to_usize(start), to_usize(end));
            (text, start, end)
        }
        Err(_) => (text.to_owned(), start, end),
    }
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

    /// Reads the bytes of an .xlsx file; `name` is the workbook's name (the
    /// file name without its extension). Formulas keep the values saved in
    /// the file until the next [`Engine::evaluate`]. A panic in IronCalc's
    /// importer comes back as an error.
    pub fn from_xlsx(bytes: &[u8], name: &str) -> Result<Self, CalcError> {
        use ironcalc::error::XlsxError;
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let loaded = catch_unwind(AssertUnwindSafe(|| {
            let workbook = ironcalc::import::load_from_xlsx_bytes(bytes, name, "en", "UTC")
                .map_err(|err| match err {
                    XlsxError::Zip(why) => format!(
                        "The file isn't an Excel workbook (.xlsx), or it is damaged. ({why})"
                    ),
                    XlsxError::Xml(why) => {
                        format!("The workbook's contents couldn't be read: {why}")
                    }
                    XlsxError::NotImplemented(what) => {
                        format!(
                            "The workbook uses something FastSpreadsheet can't open yet: {what}"
                        )
                    }
                    other => other.to_string(),
                })?;
            ironcalc::base::Model::from_workbook(workbook, "en")
        }));
        match loaded {
            Ok(Ok(model)) => Ok(Self { model }),
            Ok(Err(why)) => Err(CalcError(why)),
            Err(payload) => Err(CalcError(format!(
                "The workbook couldn't be read (the engine failed: {}).",
                panic_message(payload.as_ref())
            ))),
        }
    }

    /// Whether the cell is a formula IronCalc evaluated to `#CIRC!` (part
    /// of a circular reference, or depending on one).
    fn is_circ(&self, sheet: u32, row: i32, col: i32) -> bool {
        use ironcalc::base::{
            expressions::token::Error,
            types::{Cell, FormulaValue},
        };
        let Ok(worksheet) = self.model.workbook.worksheet(sheet) else {
            return false;
        };
        matches!(
            worksheet.cell(row, col).as_deref(),
            Some(Cell::CellFormula {
                v: FormulaValue::Error {
                    ei: Error::CIRC,
                    ..
                },
                ..
            })
        )
    }
}

/// `A1`-style name of a cell, as IronCalc writes error origins
/// (`Sheet1!A1`).
fn origin_name(sheet: &str, row: i32, col: i32) -> String {
    let column = ironcalc::base::expressions::utils::number_to_column(col).unwrap_or_default();
    format!("{sheet}!{column}{row}")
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
        if self.is_circ(sheet, row, col) {
            // Excel keeps a circular formula's last value, 0 when it never
            // had one, instead of an error.
            return Ok("0".to_owned());
        }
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
        if self.is_circ(sheet, row, col) {
            return Ok(ValueKind::Number);
        }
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

    fn snapshot(&self, sheet: u32, row: u32, col: u32) -> Result<CellSnapshot, CalcError> {
        use ironcalc::base::types::Cell;
        let (row, col) = coords(row, col)?;
        let cell = self.model.workbook.worksheet(sheet)?.cell(row, col);
        // A spill cell belongs to its anchor's formula, which makes it again
        // when evaluated (IronCalc's own undo does the same).
        Ok(CellSnapshot(match cell.as_deref() {
            None | Some(Cell::SpillCell { .. }) => None,
            Some(cell) => Some(cell.clone()),
        }))
    }

    fn restore(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        snapshot: &CellSnapshot,
    ) -> Result<(), CalcError> {
        use ironcalc::base::types::{ArrayKind, Cell};
        let (row, col) = coords(row, col)?;
        let worksheet = self.model.workbook.worksheet_mut(sheet)?;
        // A dynamic array formula being replaced takes its spilled values
        // with it, as in IronCalc's undo; the next evaluate spills again.
        let spill = match worksheet.cell(row, col).as_deref() {
            Some(Cell::ArrayFormula {
                kind: ArrayKind::Dynamic,
                r,
                ..
            }) => Some(*r),
            _ => None,
        };
        if let Some((width, height)) = spill {
            for r in row..row.saturating_add(height) {
                for c in col..col.saturating_add(width) {
                    let spilled = matches!(
                        worksheet.cell(r, c).as_deref(),
                        Some(Cell::SpillCell { a, .. }) if *a == (row, col)
                    );
                    if spilled && (r, c) != (row, col) {
                        worksheet.sheet_data.remove_cell(r, c);
                    }
                }
            }
        }
        match &snapshot.0 {
            Some(cell) => {
                worksheet.sheet_data.set_cell(row, col, cell.clone());
            }
            None => {
                worksheet.sheet_data.remove_cell(row, col);
            }
        }
        Ok(())
    }

    fn filled_cells(&self, sheet: u32, range: CellArea) -> Result<Vec<(u32, u32)>, CalcError> {
        use ironcalc::base::types::Cell;
        let (top, left) = coords(range.top, range.left)?;
        let (bottom, right) = coords(range.bottom, range.right)?;
        let data = &self.model.workbook.worksheet(sheet)?.sheet_data;
        let mut cells = Vec::new();
        for row in data.rows() {
            if row < top || row > bottom {
                continue;
            }
            for (col, cell) in data.cells_in_row_between(row, left, right) {
                if !matches!(*cell, Cell::EmptyCell { .. } | Cell::SpillCell { .. }) {
                    cells.push((to_u32(row), to_u32(col)));
                }
            }
        }
        Ok(cells)
    }

    fn circular_cells(&self) -> Vec<(u32, u32, u32)> {
        use ironcalc::base::{
            expressions::token::Error,
            types::{Cell, FormulaValue},
        };
        let mut cells = Vec::new();
        for (index, worksheet) in self.model.workbook.worksheets.iter().enumerate() {
            let name = worksheet.get_name();
            for (row, col, cell) in worksheet.sheet_data.cells() {
                // A cell in the loop is the origin of its own #CIRC!; one
                // that only reads the loop carries another cell's.
                if let Cell::CellFormula {
                    v: FormulaValue::Error { ei: Error::CIRC, d },
                    ..
                } = &*cell
                    && d.o == origin_name(&name, row, col)
                {
                    let sheet = u32::try_from(index).unwrap_or(u32::MAX);
                    cells.push((sheet, to_u32(row), to_u32(col)));
                }
            }
        }
        cells
    }

    fn formula_error(&self, sheet: u32, row: u32, col: u32, formula: &str) -> Option<String> {
        use ironcalc::base::expressions::{
            parser::{Node, new_parser_english},
            types::CellReferenceRC,
        };
        let body = formula.strip_prefix('=')?;
        let workbook = &self.model.workbook;
        let names = workbook.worksheets.iter().map(|s| s.get_name()).collect();
        let context = CellReferenceRC {
            sheet: workbook.worksheet(sheet).ok()?.get_name(),
            row: i32::try_from(row).ok()?,
            column: i32::try_from(col).ok()?,
        };
        let mut parser = new_parser_english(
            names,
            workbook.get_defined_names_with_scope(),
            workbook.tables.clone(),
        );
        if let Node::ParseErrorKind { message, .. } = parser.parse(body, &context) {
            return Some(message);
        }
        // IronCalc's parser stops after the first whole expression and
        // ignores what follows (`=1)`, `=1 2`). A trailing `+` shows whether
        // it read to the end: if it did, the `+` lacks its operand.
        match parser.parse(&format!("{body}+"), &context) {
            Node::ParseErrorKind { .. } => None,
            _ => Some("Unexpected text after the end of the formula.".to_owned()),
        }
    }

    fn shift_input(
        &mut self,
        sheet: u32,
        input: &str,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<String, CalcError> {
        use ironcalc::base::expressions::types::CellReferenceIndex;
        if !input.starts_with('=') || from == to {
            return Ok(input.to_owned());
        }
        let (row, column) = coords(from.0, from.1)?;
        let source = CellReferenceIndex { sheet, row, column };
        let (row, column) = coords(to.0, to.1)?;
        let target = CellReferenceIndex { sheet, row, column };
        Ok(self.model.extend_copied_value(input, &source, &target)?)
    }

    fn sheet_names(&self) -> Vec<String> {
        self.model
            .workbook
            .worksheets
            .iter()
            .map(|s| s.get_name())
            .collect()
    }

    fn rename_sheet(&mut self, sheet: u32, name: &str) -> Result<(), CalcError> {
        Ok(self.model.rename_sheet_by_index(sheet, name)?)
    }

    fn to_xlsx(&self) -> Result<Vec<u8>, CalcError> {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let saved = catch_unwind(AssertUnwindSafe(|| {
            ironcalc::export::save_xlsx_to_writer(&self.model, std::io::Cursor::new(Vec::new()))
        }));
        match saved {
            Ok(Ok(cursor)) => Ok(cursor.into_inner()),
            Ok(Err(err)) => Err(CalcError(format!(
                "The workbook couldn't be written: {err}"
            ))),
            Err(payload) => Err(CalcError(format!(
                "The workbook couldn't be written (the engine failed: {}).",
                panic_message(payload.as_ref())
            ))),
        }
    }
}

fn to_usize(n: i32) -> usize {
    usize::try_from(n).unwrap_or(0)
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
    fn engine_is_send() {
        fn send<T: Send>() {}
        send::<IronCalcEngine>();
        send::<Box<dyn Engine>>();
    }

    #[test]
    fn snapshots_put_cells_back() {
        let mut e = engine();
        set(&mut e, 1, 1, "5");
        set(&mut e, 2, 1, "=A1*2");
        let value = e.snapshot(0, 1, 1).unwrap_or(CellSnapshot(None));
        let formula = e.snapshot(0, 2, 1).unwrap_or(CellSnapshot(None));
        let empty = e.snapshot(0, 3, 1).unwrap_or(CellSnapshot(Some(
            ironcalc::base::types::Cell::EmptyCell { s: 0 },
        )));
        assert_eq!(empty, CellSnapshot(None));
        set(&mut e, 1, 1, "hello");
        set(&mut e, 2, 1, "7");
        set(&mut e, 3, 1, "=1+1");
        for (row, snap) in [(1, &value), (2, &formula), (3, &empty)] {
            assert_eq!(e.restore(0, row, 1, snap), Ok(()));
        }
        e.evaluate();
        assert_eq!(shown(&e, 1, 1), "5");
        assert_eq!(shown(&e, 2, 1), "10");
        assert_eq!(e.content(0, 2, 1), Ok("=A1*2".to_owned()));
        assert_eq!(e.is_blank(0, 3, 1), Ok(true));
        assert_eq!(e.used_extent(0), Ok(Some((2, 1))));
    }

    #[test]
    fn restoring_over_a_spilling_formula_clears_its_spill() {
        let mut e = engine();
        let before = e.snapshot(0, 1, 1).unwrap_or(CellSnapshot(None));
        set(&mut e, 1, 1, "=SEQUENCE(3)");
        e.evaluate();
        assert_eq!(shown(&e, 3, 1), "3");
        assert_eq!(e.restore(0, 1, 1, &before), Ok(()));
        e.evaluate();
        assert_eq!(e.used_extent(0), Ok(None));
    }

    #[test]
    fn filled_cells_skip_empty_ones() {
        let mut e = engine();
        set(&mut e, 1, 1, "a");
        set(&mut e, 2, 3, "=1");
        set(&mut e, 5, 2, "b");
        set(&mut e, 2, 2, "x");
        set(&mut e, 2, 2, "");
        let area = CellArea {
            top: 1,
            left: 2,
            bottom: 4,
            right: 3,
        };
        assert_eq!(e.filled_cells(0, area), Ok(vec![(2, 3)]));
        let all = CellArea {
            top: 1,
            left: 1,
            bottom: MAX_ROWS,
            right: MAX_COLS,
        };
        assert_eq!(e.filled_cells(0, all), Ok(vec![(1, 1), (2, 3), (5, 2)]));
    }

    #[test]
    fn circular_references_show_zero_and_are_listed() {
        let mut e = engine();
        set(&mut e, 1, 1, "=B1+1");
        set(&mut e, 1, 2, "=A1+1");
        set(&mut e, 1, 3, "=A1*2");
        set(&mut e, 2, 1, "=A2");
        e.evaluate();
        assert_eq!(shown(&e, 1, 1), "0");
        assert_eq!(e.value_kind(0, 1, 1), Ok(ValueKind::Number));
        assert_eq!(shown(&e, 2, 1), "0");
        let mut cells = e.circular_cells();
        cells.sort_unstable();
        assert!(cells.contains(&(0, 2, 1)), "{cells:?}");
        assert!(
            cells.contains(&(0, 1, 1)) || cells.contains(&(0, 1, 2)),
            "{cells:?}"
        );
        assert!(!cells.contains(&(0, 1, 3)), "{cells:?}");
        set(&mut e, 1, 2, "1");
        set(&mut e, 2, 1, "");
        e.evaluate();
        assert_eq!(e.circular_cells(), vec![]);
        assert_eq!(shown(&e, 1, 1), "2");
    }

    #[test]
    fn formula_errors() {
        let e = engine();
        for bad in [
            "=1+", "=SUM(1,", "=1+*2", "=(1", "=\"abc", "=1)", "=*", "=1 2", "=SUM(1))", "=1,2",
        ] {
            assert!(e.formula_error(0, 1, 1, bad).is_some(), "{bad}");
        }
        for good in [
            "=1+2",
            "=SUM(A1:B2)",
            "=NOSUCHFUNCTION(1)",
            "=-A1%",
            "=\"a\"&B$3",
        ] {
            assert_eq!(e.formula_error(0, 1, 1, good), None, "{good}");
        }
        assert_eq!(e.formula_error(0, 1, 1, "plain text"), None);
    }

    #[test]
    fn references_in_a_formula() {
        let refs = formula_references("=A1+ $B$2:C3*SUM(D:D)&\"E5\"+Sheet2!F6");
        let spans: Vec<(usize, usize)> = refs.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(spans, vec![(1, 3), (5, 12), (17, 20), (27, 36)]);
        let a = |top, left, bottom, right| CellArea {
            top,
            left,
            bottom,
            right,
        };
        assert_eq!(refs[0].area, a(1, 1, 1, 1));
        assert_eq!(refs[1].area, a(2, 2, 3, 3));
        assert_eq!(refs[2].area, a(1, 4, MAX_ROWS, 4));
        assert_eq!(refs[3].sheet.as_deref(), Some("Sheet2"));
        assert_eq!(refs[3].area, a(6, 6, 6, 6));
        assert!(formula_references("A1+B2").is_empty(), "not a formula");
    }

    #[test]
    fn shifts_relative_references() {
        let mut e = engine();
        assert_eq!(
            e.shift_input(0, "=B1+$C$1+D$2", (1, 1), (3, 2)),
            Ok("=C3+$C$1+E$2".to_owned())
        );
        assert_eq!(
            e.shift_input(0, "text", (1, 1), (3, 2)),
            Ok("text".to_owned())
        );
        assert!(e.shift_input(0, "=A1", (1, 1), (0, 2)).is_err());
    }

    #[test]
    fn f4_cycles_references() {
        assert_eq!(
            cycle_reference("=A1+B2", 3, 3),
            ("=$A$1+B2".to_owned(), 5, 5)
        );
        assert_eq!(cycle_reference("=$A$1", 5, 5), ("=A$1".to_owned(), 4, 4));
        assert_eq!(cycle_reference("=1+2", 2, 2), ("=1+2".to_owned(), 2, 2));
        assert_eq!(cycle_reference("A1", 1, 1), ("A1".to_owned(), 1, 1));
    }

    /// Recalculation cost (the M2 target: under 100 ms after editing a cell
    /// 10,000 formulas depend on): `cargo test -p fs-calc --profile
    /// dev-release -- --ignored --nocapture recalc_cost`.
    #[test]
    #[ignore]
    fn recalc_cost() {
        use std::time::Instant;
        let time = |e: &mut IronCalcEngine, what: &str| {
            let mut runs = Vec::new();
            for n in 0..5 {
                set(e, 1, 1, &(n + 2).to_string());
                let started = Instant::now();
                e.evaluate();
                runs.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            runs.sort_by(f64::total_cmp);
            println!(
                "{what}: median {:.1} ms (min {:.1}, max {:.1})",
                runs[2], runs[0], runs[4]
            );
        };

        // 10,000 formulas reading A1 directly.
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        for row in 1..=10_000 {
            set(&mut e, row, 2, &format!("=$A$1*{row}+1"));
        }
        e.evaluate();
        time(&mut e, "10,000 direct dependents");

        // A chain of 10,000: each reads the one above.
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        set(&mut e, 1, 2, "=A1+1");
        for row in 2..=10_000 {
            set(&mut e, row, 2, &format!("=B{}+$A$1", row - 1));
        }
        e.evaluate();
        time(&mut e, "chain of 10,000");

        // 10,000 SUMs over 100-row windows of 10,000 values read by A1.
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        for row in 1..=10_000 {
            set(&mut e, row, 3, &format!("=$A$1+{row}"));
            set(&mut e, row, 4, &format!("=SUM(C{row}:C{})", row + 99));
        }
        e.evaluate();
        time(&mut e, "10,000 + 10,000 SUM(100 cells)");

        // The 10,000 direct dependents in a sheet that also holds 1,000,000
        // plain values (10 columns), which IronCalc walks on every evaluate.
        let mut e = engine();
        for row in 1..=100_000 {
            for col in 5..=14 {
                set(&mut e, row, col, &(row * col).to_string());
            }
        }
        set(&mut e, 1, 1, "1");
        for row in 1..=10_000 {
            set(&mut e, row, 2, &format!("=$A$1*{row}+1"));
        }
        e.evaluate();
        time(&mut e, "10,000 dependents + 1,000,000 values");

        // 100,000 formulas, all depending on A1.
        let mut e = engine();
        set(&mut e, 1, 1, "1");
        for row in 1..=100_000 {
            set(&mut e, row, 2, &format!("=$A$1*{row}+1"));
        }
        e.evaluate();
        time(&mut e, "100,000 direct dependents");
    }

    #[test]
    fn xlsx_round_trip() {
        let mut e = engine();
        set(&mut e, 1, 1, "2");
        set(&mut e, 2, 1, "=A1*21");
        set(&mut e, 3, 2, "text");
        assert_eq!(e.set_column_width(0, 2, 20.0), Ok(()));
        assert_eq!(e.set_frozen_panes(0, 1, 0), Ok(()));
        assert_eq!(e.rename_sheet(0, "Data"), Ok(()));
        e.evaluate();
        let bytes = match e.to_xlsx() {
            Ok(bytes) => bytes,
            Err(err) => panic!("{err}"),
        };
        let back = match IronCalcEngine::from_xlsx(&bytes, "Book") {
            Ok(back) => back,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(back.sheet_names(), vec!["Data".to_owned()]);
        assert_eq!(
            shown(&back, 2, 1),
            "42",
            "the saved value, before evaluating"
        );
        assert_eq!(back.content(0, 2, 1), Ok("=A1*21".to_owned()));
        assert_eq!(shown(&back, 3, 2), "text");
        assert_eq!(back.frozen_panes(0), Ok((1, 0)));
        assert_eq!(back.custom_column_widths(0), Ok(vec![(2, 20.0)]));
    }

    #[test]
    fn bad_files_and_unevaluated_formulas_are_errors() {
        for bytes in [&b""[..], b"not a zip", b"PK\x03\x04garbage"] {
            assert!(IronCalcEngine::from_xlsx(bytes, "x").is_err());
        }
        let mut e = engine();
        set(&mut e, 1, 1, "=1+1");
        // IronCalc's exporter panics on a formula without a value.
        assert!(e.to_xlsx().is_err());
        e.evaluate();
        assert!(e.to_xlsx().is_ok());
    }

    #[test]
    fn renames_sheets_by_excel_rules() {
        let mut e = engine();
        assert_eq!(e.sheet_names(), vec!["Sheet1".to_owned()]);
        assert!(e.rename_sheet(0, "a/b").is_err());
        assert_eq!(e.rename_sheet(0, "Sales 2026"), Ok(()));
        assert_eq!(e.sheet_names(), vec!["Sales 2026".to_owned()]);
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
