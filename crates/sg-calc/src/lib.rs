//! Thin adapter over the IronCalc formula engine.
//!
//! This is the only crate that imports IronCalc. Everything else talks to the
//! engine through the [`Engine`] trait, so the engine can be swapped or
//! extended by touching this crate alone.
//!
//! Rows and columns are 1-based, as in Excel and IronCalc. Sheets are 0-based
//! indexes in tab order.

/// The app's name as people see it: in messages, titles, files it writes and
/// its folders. Renaming the app starts here: the app's own `APP_NAME` and
/// `sg-io`'s are this one.
pub const APP_NAME: &str = "Selegrid";

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Instant;

pub mod chart;
pub mod clip;
pub mod cond;
pub mod cond_eval;
pub mod drawing;
pub mod filter;
pub mod foreign;
mod formats;
pub mod page;
mod rules;
pub mod sort;
pub mod structure;
pub mod style;
mod subtotal;
pub mod valid;
mod valid_eval;
pub mod view;
mod widths;
#[doc(hidden)]
pub mod xlsx;

pub use clip::column_letters;
pub use clip::{Block, BlockData, CellValue, DataCell, PasteOptions, PasteWhat, Tally};
pub use cond::{CondCopy, CondFormats, CondKind, CondRule};
pub use cond_eval::{BarLook, CondLook};
pub use filter::{AutoFilter, Criteria, FilterList, FilterUndo};
pub use foreign::{ForeignBlock, ForeignCell, ForeignInput, r1c1_to_a1, r1c1_to_a1_transposed};
pub use formats::{Shown, is_date_format, now_text};
pub use page::{HeaderFooter, Margins, PageSetup, PageUndo, Paper, PrintErrors};
pub use sort::{SortKey, SortOn, SortUndo};
use style::{CellLook, FormatChange, StyleBook};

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

    /// What tells the sheet from the others while it moves, is renamed, or
    /// is deleted and comes back.
    fn sheet_id(&self, _sheet: u32) -> Option<u32> {
        None
    }

    /// How the file shows the sheet.
    fn file_view(&self, _sheet: u32) -> SheetView {
        SheetView::default()
    }

    /// Renames a sheet. Excel's rules apply (at most 31 characters, none
    /// of `[]:*?/\`, unique).
    fn rename_sheet(&mut self, sheet: u32, name: &str) -> Result<(), CalcError>;

    /// A copy of the workbook to save from: quick (half a second for a
    /// million cells), so the engine can go back to work while
    /// [`SaveSnapshot::write`] writes the file on another thread.
    fn save_snapshot(&self) -> Result<SaveSnapshot, CalcError>;

    /// The workbook as an .xlsx file (what `sg-io` keeps from the original
    /// file is not in it). Formulas not calculated yet are saved without a
    /// value and the file asks to be recalculated when opened.
    fn to_xlsx(&self) -> Result<Vec<u8>, CalcError> {
        self.save_snapshot()?.write()?.to_bytes()
    }

    // Formatting (M4). Defaults suit an engine that is away (recalculating).

    /// The cell's value as its number format shows it, with the format's
    /// color and fill character.
    fn display(&self, sheet: u32, row: u32, col: u32) -> Result<Shown, CalcError> {
        self.display_value(sheet, row, col).map(Shown::plain)
    }

    /// The cell's format index: its own, else its row's, else its
    /// column's. Quick: called for every cell drawn.
    fn style_index(&self, _sheet: u32, _row: u32, _col: u32) -> u32 {
        0
    }

    /// A number shown in General in at most `chars` characters, as Excel
    /// shows it in a narrow column; `None` for other cells and formats.
    fn general_fit(&self, _sheet: u32, _row: u32, _col: u32, _chars: usize) -> Option<String> {
        None
    }

    /// The number in a cell, typed or a formula's.
    fn number_at(&self, _sheet: u32, _row: u32, _col: u32) -> Option<f64> {
        None
    }

    /// What format `index` looks like.
    fn style_look(&self, _index: u32) -> CellLook {
        StyleBook::default().look(0)
    }

    /// Format `index` with `change` applied: its index (added if new).
    fn style_with(&mut self, _index: u32, _change: &FormatChange) -> Result<u32, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Gives a cell format `index` (an empty cell becomes a formatted one).
    fn set_style_index(&mut self, _s: u32, _r: u32, _c: u32, _i: u32) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes away the cell if it is empty (undoing a format put on a cell
    /// that had nothing).
    fn drop_empty_cell(&mut self, _s: u32, _r: u32, _c: u32) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The cells that exist in `area` (value, formula or format), row by
    /// row, with their format index.
    fn existing_cells(
        &self,
        _sheet: u32,
        _area: CellArea,
    ) -> Result<Vec<(u32, u32, u32)>, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The rows with a format of their own: (row, format), sorted.
    fn row_formats(&self, _sheet: u32) -> Vec<(u32, u32)> {
        Vec::new()
    }

    /// Gives a row a format of its own (`None`: none).
    fn set_row_format(&mut self, _s: u32, _row: u32, _f: Option<u32>) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The columns with a format of their own: (first, last, format),
    /// sorted.
    fn column_formats(&self, _sheet: u32) -> Vec<(u32, u32, u32)> {
        Vec::new()
    }

    /// Gives columns `first..=last` a format of their own (`None`: none).
    fn set_column_format(
        &mut self,
        _sheet: u32,
        _first: u32,
        _last: u32,
        _format: Option<u32>,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The sheet's merged areas.
    fn merged_areas(&self, _sheet: u32) -> Vec<CellArea> {
        Vec::new()
    }

    /// Merges `area`, taking apart merged areas it overlaps. The cells it
    /// covers (all but the top-left) must be emptied first.
    fn merge(&mut self, _sheet: u32, _area: CellArea) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes apart the merged areas inside `area`.
    fn unmerge(&mut self, _sheet: u32, _area: CellArea) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The cell styles to offer (the workbook's, then Excel's others).
    fn cell_style_names(&self) -> Vec<String> {
        Vec::new()
    }

    /// 0xRRGGBB of `color` in the workbook's theme; `None` for automatic.
    fn color_rgb(&self, _color: style::Color) -> Option<u32> {
        None
    }

    /// What a chart takes from the workbook's theme.
    fn chart_theme(&self) -> chart::ChartTheme {
        chart::ChartTheme::default()
    }

    /// The cell style `name` as a [`FormatChange::NamedStyle`], added to
    /// the workbook from Excel's built-in ones if needed.
    fn named_style(&mut self, _name: &str) -> Option<FormatChange> {
        None
    }

    /// The workbook's default font (its Normal style's).
    fn default_font(&self) -> style::Font {
        style::Font::default()
    }

    /// Rows with a height Excel worked out (fitting their text), not one
    /// the user set: (row, points), sorted.
    fn auto_row_heights(&self, _sheet: u32) -> Vec<(u32, f64)> {
        Vec::new()
    }

    /// Gives a row without a height of its own the height that fits its
    /// text (`None`: the default). Rows with their own height are left.
    fn set_auto_row_height(
        &mut self,
        _s: u32,
        _row: u32,
        _pt: Option<f64>,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    // Clipboard and fill (M5).

    /// A copy of the cells of `area` (values, formulas, formats, merged
    /// areas inside it). `for_undo`: to put back with
    /// [`Engine::restore_block`] (spilled values are left out); else to
    /// paste (spilled values are copied as values, as Excel copies them).
    fn copy_block(
        &self,
        _sheet: u32,
        _area: CellArea,
        _for_undo: bool,
    ) -> Result<Block, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes away every cell of `area`: values, formulas and formats.
    fn clear_block(&mut self, _sheet: u32, _area: CellArea) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Empties every cell of `area`, keeping the formats.
    fn clear_values(&mut self, _sheet: u32, _area: CellArea) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Pastes `block` into `area` as Excel pastes copied cells (formulas'
    /// relative references shift), its top-left corner at (`top`, `left`)
    /// and repeated every block size across the area both ways (`top`,
    /// `left` may lie outside it: filling upwards). Merged areas are the
    /// caller's.
    fn paste_block(
        &mut self,
        _sheet: u32,
        _area: CellArea,
        _top: u32,
        _left: u32,
        _block: &Block,
        _options: PasteOptions,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Writes a cut `block` at (`top`, `left`) (clear where it was first):
    /// its formulas keep pointing at the same cells, which move with it
    /// when they are in it.
    fn move_block(
        &mut self,
        _sheet: u32,
        _top: u32,
        _left: u32,
        _block: &Block,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Puts a block taken with `for_undo` back where it came from, as it was.
    fn restore_block(&mut self, _block: &Block) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The formulas outside `area` that point into it, rewritten for a cut
    /// that moves it to (`top`, `left`) of sheet `to_sheet`: (sheet, row,
    /// column, formula).
    fn references_into(
        &self,
        _sheet: u32,
        _area: CellArea,
        _to_sheet: u32,
        _top: u32,
        _left: u32,
    ) -> Vec<(u32, u32, u32, String)> {
        Vec::new()
    }

    /// What `block` holds, in plain values, for other programs.
    fn block_data(&self, _block: &Block) -> Result<BlockData, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Sets a cell to a value as it is (no parsing: the text `1/2` stays
    /// text), keeping its format (a fill series).
    fn set_value(
        &mut self,
        _sheet: u32,
        _row: u32,
        _col: u32,
        _value: &CellValue,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    // Sheets and structure (M6).

    /// Inserts or deletes rows or columns of a sheet as Excel does
    /// (references everywhere follow; `#REF!` for deleted cells).
    fn shift_lines(&mut self, _sheet: u32, _shift: LineShift) -> Result<LinesUndo, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes back [`Engine::shift_lines`] (the last structure change made).
    fn unshift_lines(&mut self, _undo: LinesUndo) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The hidden rows or columns of a sheet, sorted.
    fn hidden_lines(&self, _sheet: u32, _axis: Axis) -> Vec<u32> {
        Vec::new()
    }

    /// Hides or shows the lines `(first, last)`; returns the runs of lines
    /// that changed.
    fn set_lines_hidden(
        &mut self,
        _sheet: u32,
        _axis: Axis,
        _lines: &[(u32, u32)],
        _hidden: bool,
    ) -> Result<Vec<(u32, u32)>, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Whether `name` can name sheet `except` (or a new sheet): Excel's
    /// rules and message.
    fn check_sheet_name(&self, _name: &str, _except: Option<u32>) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The name Excel gives a new sheet (`Sheet4`).
    fn new_sheet_name(&self) -> String {
        "Sheet1".to_owned()
    }

    /// Adds an empty sheet at place `index`; returns its place.
    fn add_sheet(&mut self, _index: u32, _name: &str) -> Result<u32, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Deletes a sheet; formulas pointing at it read `#REF!`.
    fn remove_sheet(&mut self, _index: u32) -> Result<SheetUndo, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes back [`Engine::remove_sheet`].
    fn restore_sheet(&mut self, _undo: SheetUndo) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Moves the sheet at `from` to place `to`.
    fn move_sheet(&mut self, _from: u32, _to: u32) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// A sheet's tab color.
    fn sheet_color(&self, _sheet: u32) -> Option<SheetColor> {
        None
    }

    /// How many cells sheet holds (values, formulas or formats): quicker
    /// than [`Engine::used_extent`] on a big sheet.
    fn cell_count(&self, sheet: u32) -> u64 {
        self.used_extent(sheet)
            .ok()
            .flatten()
            .map_or(0, |(r, c)| u64::from(r) * u64::from(c))
    }

    /// A sheet's tab color as 0xRRGGBB, its theme applied.
    fn sheet_color_rgb(&self, _sheet: u32) -> Option<u32> {
        None
    }

    fn set_sheet_color(
        &mut self,
        _sheet: u32,
        _color: Option<SheetColor>,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Whether a sheet is hidden.
    fn sheet_hidden(&self, _sheet: u32) -> bool {
        false
    }

    fn set_sheet_hidden(&mut self, _sheet: u32, _hidden: bool) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    // Data tools (M8).

    /// The visible rows of `area` in Excel's order by `keys`: the first one
    /// belongs in the first visible row, and so on.
    fn sort_order(
        &self,
        _sheet: u32,
        _area: CellArea,
        _keys: &[SortKey],
        _match_case: bool,
    ) -> Result<Vec<u32>, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Moves the cells of `area`'s visible rows into the order `rows`, as
    /// Excel's sort moves them.
    fn reorder_rows(
        &mut self,
        _sheet: u32,
        _area: CellArea,
        _rows: &[u32],
    ) -> Result<SortUndo, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Takes back [`Engine::reorder_rows`].
    fn unsort(&mut self, _undo: SortUndo) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    // ----- Filters (M8, `filter.rs`) ---------------------------------------

    /// The sheet's AutoFilter.
    fn filter(&self, _sheet: u32) -> Option<Arc<AutoFilter>> {
        None
    }

    /// Gives the sheet a filter (`None`: none) and hides the rows that
    /// don't pass it, showing the others; undone by
    /// [`Engine::undo_filter`].
    fn set_filter(
        &mut self,
        _sheet: u32,
        _filter: Option<AutoFilter>,
    ) -> Result<FilterUndo, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    fn undo_filter(&mut self, _undo: FilterUndo) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The values the filter button of column `col` offers.
    fn filter_list(&self, _sheet: u32, _col: u32) -> Result<FilterList, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The cells of the sheet's tables.
    fn table_areas(&self, _sheet: u32) -> Vec<CellArea> {
        Vec::new()
    }

    /// The cells a filter judges: not its header nor a total row.
    fn filter_data(&self, _sheet: u32) -> Option<CellArea> {
        None
    }

    /// The rows a filter hides, as (first, last) runs; none while no column
    /// filters.
    fn filtered_rows(&self, _sheet: u32) -> Vec<(u32, u32)> {
        Vec::new()
    }

    /// The cells of `area` in the rows not in `skip` ((first, last) runs),
    /// as copying a filtered range takes them: packed, formulas as values
    /// when those rows don't lie together.
    fn copy_visible(
        &self,
        _sheet: u32,
        _area: CellArea,
        _skip: &[(u32, u32)],
    ) -> Result<Block, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Adds the cells of `area` to `tally` (the status bar's sums).
    fn tally(&self, _sheet: u32, _area: CellArea, _tally: &mut Tally) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// `value` as a cell with format `style` shows it.
    fn format_number(&self, _style: u32, value: f64) -> String {
        value.to_string()
    }

    /// The format record a filter by `color` points at (`None`: no fill, or
    /// automatic), added if new.
    fn color_dxf(&mut self, _color: Option<u32>, _font: bool) -> u32 {
        0
    }

    // ----- Conditional formats (M8, `cond.rs`) -----------------------------

    /// The sheet's conditional formats.
    fn cond_formats(&self, _sheet: u32) -> Option<Arc<CondFormats>> {
        None
    }

    /// Gives the sheet other conditional formats.
    fn set_cond_formats(
        &mut self,
        _sheet: u32,
        _conds: Option<Arc<CondFormats>>,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Every sheet's conditional formats and validations, to put back when
    /// undoing.
    fn all_rules(&self) -> RuleSet {
        RuleSet::default()
    }

    fn put_rules(&mut self, _rules: &RuleSet) {}

    /// The rules on `area`, to paste elsewhere.
    fn copy_cond_formats(&self, _sheet: u32, _area: CellArea) -> CondCopy {
        CondCopy::default()
    }

    /// Pastes them over `target` in place of its own.
    fn paste_cond_formats(
        &mut self,
        _sheet: u32,
        _target: CellArea,
        _copy: &CondCopy,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Cut cells take their rules along (validations too), over those where
    /// they land.
    fn move_rules(
        &mut self,
        _sheet: u32,
        _from: CellArea,
        _to_sheet: u32,
        _by: (i64, i64),
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    // ----- Page setup (M11, `page.rs`) -------------------------------------

    /// How the sheet is printed.
    fn page_setup(&self, _sheet: u32) -> PageSetup {
        PageSetup::default()
    }

    /// Prints the sheet another way; what puts the old one back.
    fn set_page_setup(&mut self, _sheet: u32, _page: &PageSetup) -> Result<PageUndo, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    fn unset_page_setup(&mut self, _undo: PageUndo) {}

    // ----- Data validation (M8, `valid.rs`) --------------------------------

    /// What the sheet's cells accept.
    fn validations(&self, _sheet: u32) -> Option<Arc<Validations>> {
        None
    }

    /// Gives the sheet other validations.
    fn set_validations(
        &mut self,
        _sheet: u32,
        _valids: Option<Arc<Validations>>,
    ) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// Whether the cell's validation accepts `input`. The workbook is
    /// recalculated twice when [`Engine::input_calculates`].
    fn accepts_input(
        &mut self,
        _sheet: u32,
        _row: u32,
        _col: u32,
        _input: &str,
    ) -> Result<bool, CalcError> {
        Ok(true)
    }

    /// Whether only a calculation can tell if the cell accepts `input`.
    fn input_calculates(&self, _sheet: u32, _row: u32, _col: u32, _input: &str) -> bool {
        false
    }

    /// Whether the cell's list has to be worked out by a calculation.
    fn list_calculates(&self, _sheet: u32, _row: u32, _col: u32) -> bool {
        false
    }

    /// What is wrong with a validation someone asks for, if anything; it
    /// calculates its formulas.
    fn validation_problem(&mut self, _sheet: u32, _rule: &Validation) -> Option<ValidProblem> {
        None
    }

    /// Whether what the cell holds fits its validation.
    fn is_valid(&mut self, _sheet: u32, _row: u32, _col: u32) -> bool {
        true
    }

    /// What the cell's list offers; empty without one.
    fn list_items(&mut self, _sheet: u32, _row: u32, _col: u32) -> Vec<ListItem> {
        Vec::new()
    }

    // ----- Pictures and other objects (M9, `drawing.rs`) --------------------

    /// What lies over the sheet's cells, the lowest first.
    fn drawings(&self, _sheet: u32) -> Option<Drawings> {
        None
    }

    /// Gives the sheet other objects.
    fn set_drawings(&mut self, _sheet: u32, _drawn: Option<Drawings>) -> Result<(), CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// The sheet's default row height (points) and column width
    /// (characters), as its file gives them.
    fn default_sizes(&self, _sheet: u32) -> (f64, f64) {
        drawing::DEFAULT_SIZES
    }

    /// Pixels of the widest digit of the workbook's default font, which
    /// column widths are counted in.
    fn digit_width(&self) -> f64 {
        7.0
    }

    /// How its rows and columns come out on paper.
    fn paper_sizes(&self) -> PaperSizes {
        PaperSizes::default()
    }

    /// The sizes of its rows and columns, to place what lies over them.
    fn sizes(&self, _sheet: u32) -> Result<Sizes, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// What they change of a cell's look.
    fn cond_look(&self, _sheet: u32, _row: u32, _col: u32) -> Option<Arc<CondLook>> {
        None
    }

    /// How many cells must be read before the sheet's rules can be drawn
    /// (0: they are ready).
    fn conds_pending(&self, _sheet: u32) -> u64 {
        0
    }

    /// Reads them.
    fn ready_conds(&mut self, _sheet: u32) {}

    /// Runs the rules' formulas for the cells in `rows` and `cols` (first
    /// and last of each run), until `until`; whether it got through.
    fn run_conds(
        &mut self,
        _sheet: u32,
        _rows: &[(u32, u32)],
        _cols: &[(u32, u32)],
        _until: Instant,
    ) -> bool {
        true
    }

    /// The cell's value as number format `code` shows it.
    fn display_as(
        &self,
        _sheet: u32,
        _row: u32,
        _col: u32,
        _code: &str,
    ) -> Result<Shown, CalcError> {
        Err(CalcError::from(BUSY.to_owned()))
    }

    /// A format record of the workbook (`<dxf>`), by place.
    fn dxf(&self, _index: u32) -> Option<style::Dxf> {
        None
    }

    /// Its place, added if new.
    fn add_dxf(&mut self, _dxf: style::Dxf) -> u32 {
        0
    }

    /// Whether a formula's value depends on which rows are hidden
    /// (`SUBTOTAL`): hiding and filtering then recalculate.
    fn reads_hidden_rows(&self) -> bool {
        false
    }

    /// Reads cells of a chart until `until`; whether it got through them.
    fn read_chart(&self, _reading: &mut chart::Reading, _until: Instant) -> bool {
        false
    }

    /// The workbook's defined names: (name, the sheet it belongs to if
    /// any, what it refers to as A1 text without `=`).
    fn defined_names(&self) -> Vec<(String, Option<u32>, String)> {
        Vec::new()
    }
}

pub use drawing::{Anchor, Drawings, Drawn, Frame, Grid, Placement, Sizes};
pub use structure::{Axis, LineShift, LinesUndo, SheetChange, SheetColor, SheetUndo};

/// Excel's default row height (Calibri 11), in points.
const DEFAULT_ROW_PT: f64 = 15.0;
/// What IronCalc writes in a row record that has a format but no height (its
/// constant is private): such a row has its sheet's default height.
const NO_HEIGHT: f64 = 14.5;

/// A row record gives no height of its own.
pub(crate) fn no_height(row: &ironcalc::base::types::Row) -> bool {
    !row.custom_height && (row.height == NO_HEIGHT || row.height <= 0.0)
}

/// A workbook's defined names: name, the sheet it belongs to, what it is.
pub(crate) fn names_of(
    workbook: &ironcalc::base::types::Workbook,
) -> Vec<(String, Option<u32>, String)> {
    let sheets = &workbook.worksheets;
    let names = workbook.defined_names.iter().map(|n| {
        let scope = n.sheet_id.and_then(|id| {
            let at = sheets.iter().position(|w| w.sheet_id == id)?;
            u32::try_from(at).ok()
        });
        (n.name.clone(), scope, n.formula.clone())
    });
    names.collect()
}

const BUSY: &str = "The workbook is recalculating; try again in a moment.";

pub use valid::{AlertStyle, RuleSet, ValidCopy, ValidKind, Validation, Validations};
pub use valid_eval::{ListItem, ValidProblem};
pub use view::{SheetView, Views};
pub use widths::PaperSizes;
pub use xlsx::zip::{Deflated, RawPart, Streamed, ZipOut};
pub use xlsx::{Body, OWN_ROW_HEIGHT, Package, SaveSnapshot};

/// What saving takes from the engine while it is out (`sg-core`'s
/// exporter), to be written into a file once it is back.
#[derive(Debug)]
pub enum Exported {
    /// A file's bytes (CSV).
    Bytes(Vec<u8>),
    /// A copy of the workbook to write as .xlsx once the engine is back.
    Xlsx(Box<SaveSnapshot>),
}

/// Two copies of a workbook are never equal (only bytes compare).
impl PartialEq for Exported {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Exported::Bytes(a), Exported::Bytes(b)) => a == b,
            _ => false,
        }
    }
}

impl SaveSnapshot {
    /// Writes the workbook as the parts of an .xlsx file, on every core.
    /// A panic in the engine comes back as an error.
    pub fn write(self) -> Result<Package, CalcError> {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        match catch_unwind(AssertUnwindSafe(|| xlsx::write(self))) {
            Ok(Ok(package)) => Ok(package),
            Ok(Err(why)) => Err(CalcError(format!(
                "The workbook couldn't be written: {why}"
            ))),
            Err(payload) => Err(CalcError(format!(
                "The workbook couldn't be written (the engine failed: {}).",
                panic_message(payload.as_ref())
            ))),
        }
    }
}

impl Package {
    /// Adds every part to `zip`.
    pub fn write_to<W: std::io::Write>(&self, zip: &mut ZipOut<W>) -> std::io::Result<()> {
        for (name, body) in &self.parts {
            match body {
                Body::Plain(bytes) => zip.add(name, bytes, true)?,
                Body::Streamed(part) => zip.add_streamed(name, part)?,
            }
        }
        Ok(())
    }

    /// The .xlsx file's bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, CalcError> {
        let mut zip = ZipOut::new(std::io::Cursor::new(Vec::new()));
        self.write_to(&mut zip)
            .and_then(|()| zip.finish())
            .map(std::io::Cursor::into_inner)
            .map_err(|e| CalcError(format!("The workbook couldn't be written: {e}")))
    }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellArea {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

/// A copy of one cell taken by [`Engine::snapshot`]. Opaque: only the
/// engine that made it can put it back.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSnapshot {
    cell: Option<ironcalc::base::types::Cell>,
    /// Where it was taken.
    at: (u32, i32, i32),
    /// The cell had been edited since the file was opened (its formula
    /// is no longer the file's text).
    edited: bool,
}

impl CellSnapshot {
    /// The cell held nothing (formats included).
    pub fn is_empty(&self) -> bool {
        self.cell.is_none()
    }
}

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
    /// By sheet: formula texts as the file had them where IronCalc would
    /// write them differently, and its shared formulas, to save them back
    /// as they were (empty for a new workbook).
    formulas: Arc<Vec<xlsx::SheetFormulas>>,
    /// By sheet: the cells edited since the file was opened, which save
    /// IronCalc's text. Only kept for sheets with texts of their own.
    edited: Vec<HashSet<(i32, i32)>>,
    /// The workbook's formats (IronCalc's are a mirror: `formats.rs`).
    styles: StyleBook,
    /// By sheet: row and column formats, for quick lookups.
    lines: Vec<formats::LineStyles>,
    /// Inserted and deleted lines, renamed and deleted sheets since the
    /// file was opened, for what the file keeps by position (structure.rs).
    changes: Vec<structure::SheetChange>,
    /// By sheet id: what lies over its cells (`drawing.rs`).
    drawings: HashMap<u32, Drawings>,
    /// By sheet id: the default row height and column width its file gives.
    defaults: HashMap<u32, (f64, f64)>,
    /// By sheet id: how the file shows it (`view.rs`).
    file_views: HashMap<u32, Arc<xlsx::tree::Elem>>,
    /// The highest sheet id given out: ids of deleted sheets aren't reused.
    max_sheet_id: u32,
    /// By sheet id (`filter.rs`).
    filters: HashMap<u32, Arc<AutoFilter>>,
    /// By sheet id: the conditional formats (`cond.rs`), and what was
    /// worked out of them.
    conds: HashMap<u32, Arc<CondFormats>>,
    /// By sheet id: what its cells accept (`valid.rs`).
    valids: HashMap<u32, Arc<Validations>>,
    /// By sheet id: how it is printed (`page.rs`).
    pages: HashMap<u32, Arc<PageSetup>>,
    cond_cache: RefCell<HashMap<u32, cond_eval::CondCache>>,
    /// IronCalc worked out every formula itself since the model was made.
    evaluated: bool,
}

impl IronCalcEngine {
    fn from_model(model: ironcalc::base::Model<'static>, styles: Option<StyleBook>) -> Self {
        let styles = styles.unwrap_or_else(|| formats::fallback_styles(&model.workbook.styles));
        let mut engine = Self {
            model,
            formulas: Arc::new(Vec::new()),
            edited: Vec::new(),
            styles,
            lines: Vec::new(),
            changes: Vec::new(),
            drawings: HashMap::new(),
            defaults: HashMap::new(),
            file_views: HashMap::new(),
            max_sheet_id: 0,
            filters: HashMap::new(),
            conds: HashMap::new(),
            valids: HashMap::new(),
            pages: HashMap::new(),
            cond_cache: RefCell::default(),
            evaluated: false,
        };
        engine.mirror_styles();
        engine.index_lines();
        engine
    }

    /// Takes the rules read with the workbook, by sheet index.
    fn adopt_rules(&mut self, rules: Vec<xlsx::SheetRules>) {
        for (ws, rules) in self.model.workbook.worksheets.iter_mut().zip(rules) {
            // IronCalc's importer read them too.
            ws.conditional_formatting.clear();
            if let Some(f) = rules.filter {
                self.filters.insert(ws.sheet_id, Arc::new(f));
            }
            if let Some(c) = rules.conds {
                self.conds.insert(ws.sheet_id, Arc::new(c));
            }
            if let Some(v) = rules.valids {
                self.valids.insert(ws.sheet_id, Arc::new(v));
            }
            if let Some(p) = rules.page {
                self.pages.insert(ws.sheet_id, Arc::new(p));
            }
            if let Some(view) = rules.view {
                // IronCalc reads them of sheets with one view only.
                let (rows, cols) = view::frozen(&view);
                ws.frozen_rows = i32::try_from(rows).unwrap_or(0);
                ws.frozen_columns = i32::try_from(cols).unwrap_or(0);
                self.file_views.insert(ws.sheet_id, Arc::new(view));
            }
            let (height, width, base) = rules.defaults;
            let digit = widths::digit_width(self.styles.default_font());
            let defaults = (
                height.unwrap_or(drawing::DEFAULT_SIZES.0),
                width.unwrap_or_else(|| widths::default_width(base, digit)),
            );
            self.defaults.insert(ws.sheet_id, defaults);
        }
    }

    /// A new workbook with one empty sheet, in US English and UTC.
    pub fn new_empty() -> Result<Self, CalcError> {
        // Locale, timezone and language become user settings later; IronCalc
        // needs them at creation. "en" matches Excel's en-US defaults.
        let model = ironcalc::base::Model::new_empty("Book1", "en", "UTC", "en")?;
        Ok(Self::from_model(model, Some(StyleBook::default())))
    }

    /// The workbook's formats.
    pub fn styles(&self) -> &StyleBook {
        &self.styles
    }

    /// Reads the bytes of an .xlsx file; `name` is the workbook's name (the
    /// file name without its extension). Formulas keep the values saved in
    /// the file until the next [`Engine::evaluate`].
    pub fn from_xlsx(bytes: &[u8], name: &str) -> Result<Self, CalcError> {
        Self::read_xlsx(bytes, name, &mut |_| {})
    }

    /// [`IronCalcEngine::from_xlsx`], telling `progress` the share read.
    /// Reads the cells on every core; should that fail, IronCalc's own
    /// importer tries. A panic comes back as an error.
    pub fn read_xlsx(
        bytes: &[u8],
        name: &str,
        progress: &mut dyn FnMut(f64),
    ) -> Result<Self, CalcError> {
        Self::read_xlsx_from(&mut io::Cursor::new(bytes), name, progress)
    }

    /// [`IronCalcEngine::read_xlsx`] from `file`, read a part at a time:
    /// the file needn't be in memory (only if IronCalc's importer has to
    /// try).
    pub fn read_xlsx_from<R: io::Read + io::Seek>(
        file: &mut R,
        name: &str,
        progress: &mut dyn FnMut(f64),
    ) -> Result<Self, CalcError> {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let read = catch_unwind(AssertUnwindSafe(|| {
            let mut read = xlsx::read(&mut *file, name, true, progress)?;
            drop_filter_names(&mut read.workbook, &read.rules);
            let model = ironcalc::base::Model::from_workbook(read.workbook, "en")?;
            Ok::<_, String>((model, read.formulas, read.styles, read.rules))
        }));
        let why = match read {
            Ok(Ok((model, formulas, styles, rules))) => {
                let edited = vec![HashSet::new(); formulas.len()];
                let mut engine = Self::from_model(model, styles);
                engine.formulas = Arc::new(formulas);
                engine.edited = edited;
                engine.adopt_rules(rules);
                return Ok(engine);
            }
            Ok(Err(why)) => why,
            Err(payload) => panic_message(payload.as_ref()),
        };
        log::warn!("reading {name} on every core failed ({why}); trying IronCalc's importer");
        let mut bytes = Vec::new();
        file.seek(io::SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut bytes))
            .map_err(|e| CalcError(format!("The file couldn't be read: {e}")))?;
        Self::import(&bytes, name)
    }

    /// Reads an .xlsx file with IronCalc's importer (one core).
    fn import(bytes: &[u8], name: &str) -> Result<Self, CalcError> {
        use ironcalc::error::XlsxError;
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let loaded = catch_unwind(AssertUnwindSafe(|| {
            let mut workbook = ironcalc::import::load_from_xlsx_bytes(bytes, name, "en", "UTC")
                .map_err(|err| match err {
                    XlsxError::Zip(why) => format!(
                        "The file isn't an Excel workbook (.xlsx), or it is damaged. ({why})"
                    ),
                    XlsxError::Xml(why) => {
                        format!("The workbook's contents couldn't be read: {why}")
                    }
                    XlsxError::NotImplemented(what) => {
                        format!("The workbook uses something {APP_NAME} can't open yet: {what}")
                    }
                    other => other.to_string(),
                })?;
            xlsx::restore_names(&mut workbook, io::Cursor::new(bytes))?;
            let rules = xlsx::rules_of(io::Cursor::new(bytes))?;
            drop_filter_names(&mut workbook, &rules);
            ironcalc::base::Model::from_workbook(workbook, "en").map(|m| (m, rules))
        }));
        let styles = zip::ZipArchive::new(io::Cursor::new(bytes))
            .ok()
            .and_then(|mut zip| formats::read_styles(&mut zip));
        match loaded {
            Ok(Ok((model, rules))) => {
                let mut engine = Self::from_model(model, styles);
                engine.adopt_rules(rules);
                Ok(engine)
            }
            Ok(Err(why)) => Err(CalcError(why)),
            Err(payload) => Err(CalcError(format!(
                "The workbook couldn't be read (the engine failed: {}).",
                panic_message(payload.as_ref())
            ))),
        }
    }

    /// Whether a cell of `sheet` holds a formula text from the file.
    fn tracks_edits(&self, sheet: u32) -> bool {
        self.formulas
            .get(sheet as usize)
            .is_some_and(|f| !f.texts.is_empty() || !f.groups.is_empty())
    }

    /// Notes whether a cell was edited since the file was opened.
    fn set_edited(&mut self, sheet: u32, row: i32, col: i32, edited: bool) {
        if !self.tracks_edits(sheet) {
            return;
        }
        if let Some(cells) = self.edited.get_mut(sheet as usize) {
            if edited {
                cells.insert((row, col));
            } else {
                cells.remove(&(row, col));
            }
        }
    }

    fn is_edited(&self, sheet: u32, row: i32, col: i32) -> bool {
        self.edited
            .get(sheet as usize)
            .is_some_and(|cells| cells.contains(&(row, col)))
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

/// Drops the hidden names of the ranges the filters in `rules` cover (by sheet index):
/// saving writes them again for the filters there are then.
fn drop_filter_names(workbook: &mut ironcalc::base::types::Workbook, rules: &[xlsx::SheetRules]) {
    let ids: Vec<u32> = workbook
        .worksheets
        .iter()
        .zip(rules)
        .filter(|(_, r)| r.filter.is_some())
        .map(|(w, _)| w.sheet_id)
        .collect();
    workbook.defined_names.retain(|n| {
        !(n.name.eq_ignore_ascii_case(xlsx::FILTER_NAME)
            && n.sheet_id.is_some_and(|id| ids.contains(&id)))
    });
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
        let old_style = self.input_style(sheet, row, col);
        // IronCalc keeps a typed time as text.
        let time = self.time_input(sheet, row, col, input);
        let text = time.map_or_else(|| input.to_owned(), |(value, _)| value.to_string());
        let result = self
            .model
            .set_user_input(sheet, row, col, text)
            .map_err(CalcError);
        // Even refused input may have left styles behind.
        self.sync_input_style(sheet, row, col, old_style);
        result?;
        if let Some((_, Some(format))) = time {
            self.give_number_format(sheet, row, col, format);
        }
        self.set_edited(sheet, row, col, true);
        Ok(())
    }

    fn content(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError> {
        let (row, col) = coords(row, col)?;
        // Dates and times in full, whatever the format leaves out.
        if let Some(text) = self.moment_content(sheet, row, col) {
            return Ok(text);
        }
        self.model
            .get_localized_cell_content(sheet, row, col)
            .map_err(CalcError)
    }

    fn display_value(&self, sheet: u32, row: u32, col: u32) -> Result<String, CalcError> {
        self.display(sheet, row, col).map(|shown| {
            if shown.hashes {
                "#".repeat(shown.text.len().max(1))
            } else {
                shown.text
            }
        })
    }

    fn evaluate(&mut self) {
        self.recalculate();
        self.evaluated = true;
        self.refresh_conds();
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
        // IronCalc's `dimension` walks every cell; a look past the last
        // column found so far in each row is enough.
        let data = &self.model.workbook.worksheet(sheet)?.sheet_data;
        let (mut last_row, mut last_col) = (0, 0);
        for row in data.rows() {
            let mut further = data.cells_in_row_between(row, last_col + 1, i32::MAX);
            if let Some((col, _)) = further.next() {
                last_col = further.last().map_or(col, |(col, _)| col);
                last_row = row;
            } else if data.cells_in_row_between(row, 1, last_col).next().is_some() {
                last_row = row;
            }
        }
        Ok((last_row > 0).then(|| (to_u32(last_row), to_u32(last_col))))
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
        Ok(CellSnapshot {
            cell: match cell.as_deref() {
                None | Some(Cell::SpillCell { .. }) => None,
                Some(cell) => Some(cell.clone()),
            },
            at: (sheet, row, col),
            edited: self.is_edited(sheet, row, col),
        })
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
        match &snapshot.cell {
            Some(cell) => {
                worksheet.sheet_data.set_cell(row, col, cell.clone());
            }
            None => {
                worksheet.sheet_data.remove_cell(row, col);
            }
        }
        // Back as it was in the file only if it is that cell's own copy.
        let unchanged = snapshot.at == (sheet, row, col) && !snapshot.edited;
        self.set_edited(sheet, row, col, !unchanged);
        Ok(())
    }

    fn filled_cells(&self, sheet: u32, range: CellArea) -> Result<Vec<(u32, u32)>, CalcError> {
        use ironcalc::base::types::Cell;
        let (top, left) = coords(range.top, range.left)?;
        let (bottom, right) = coords(range.bottom, range.right)?;
        let ws = self.model.workbook.worksheet(sheet)?;
        let mut cells = Vec::new();
        for row in clip::rows_between(ws, top, bottom) {
            for (col, cell) in ws.sheet_data.cells_in_row_between(row, left, right) {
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

    fn sheet_id(&self, sheet: u32) -> Option<u32> {
        self.sheet_key(sheet)
    }

    fn file_view(&self, sheet: u32) -> SheetView {
        let file = self
            .sheet_key(sheet)
            .and_then(|id| self.file_views.get(&id));
        file.map(|e| SheetView::from_xml(e)).unwrap_or_default()
    }

    fn rename_sheet(&mut self, sheet: u32, name: &str) -> Result<(), CalcError> {
        self.rename_sheet_to(sheet, name).map(|_| ())
    }

    fn shift_lines(&mut self, sheet: u32, shift: LineShift) -> Result<LinesUndo, CalcError> {
        IronCalcEngine::shift_lines(self, sheet, shift)
    }

    fn unshift_lines(&mut self, undo: LinesUndo) -> Result<(), CalcError> {
        IronCalcEngine::unshift_lines(self, undo)
    }

    fn hidden_lines(&self, sheet: u32, axis: Axis) -> Vec<u32> {
        IronCalcEngine::hidden_lines(self, sheet, axis)
    }

    fn set_lines_hidden(
        &mut self,
        sheet: u32,
        axis: Axis,
        lines: &[(u32, u32)],
        hidden: bool,
    ) -> Result<Vec<(u32, u32)>, CalcError> {
        IronCalcEngine::set_lines_hidden(self, sheet, axis, lines, hidden)
    }

    fn check_sheet_name(&self, name: &str, except: Option<u32>) -> Result<(), CalcError> {
        IronCalcEngine::check_sheet_name(self, name, except)
    }

    fn new_sheet_name(&self) -> String {
        IronCalcEngine::new_sheet_name(self)
    }

    fn add_sheet(&mut self, index: u32, name: &str) -> Result<u32, CalcError> {
        IronCalcEngine::add_sheet(self, index, name)
    }

    fn remove_sheet(&mut self, index: u32) -> Result<SheetUndo, CalcError> {
        IronCalcEngine::remove_sheet(self, index)
    }

    fn restore_sheet(&mut self, undo: SheetUndo) -> Result<(), CalcError> {
        IronCalcEngine::restore_sheet(self, undo)
    }

    fn move_sheet(&mut self, from: u32, to: u32) -> Result<(), CalcError> {
        self.move_sheet_to(from, to)
    }

    fn sheet_color(&self, sheet: u32) -> Option<SheetColor> {
        IronCalcEngine::sheet_color(self, sheet)
    }

    fn cell_count(&self, sheet: u32) -> u64 {
        // About: the rows times the widest of the first rows (counting
        // every cell would take as long as the used extent).
        self.model.workbook.worksheet(sheet).map_or(0, |w| {
            let rows = w.sheet_data.rows();
            let wide = rows
                .iter()
                .take(16)
                .map(|&r| w.sheet_data.columns_in_row(r).len())
                .max()
                .unwrap_or(0);
            u64::try_from(rows.len().saturating_mul(wide.max(1))).unwrap_or(u64::MAX)
        })
    }

    fn sheet_color_rgb(&self, sheet: u32) -> Option<u32> {
        match IronCalcEngine::sheet_color(self, sheet)? {
            SheetColor::Rgb(hex) => {
                let hex = hex.trim_start_matches('#');
                let hex = if hex.len() == 8 { &hex[2..] } else { hex };
                u32::from_str_radix(hex, 16).ok()
            }
            SheetColor::Theme(index, tint) => self.styles.resolve(style::Color::Theme {
                index: u32::try_from(index).ok()?,
                tint,
            }),
        }
    }

    fn set_sheet_color(&mut self, sheet: u32, color: Option<SheetColor>) -> Result<(), CalcError> {
        IronCalcEngine::set_sheet_color(self, sheet, color)
    }

    fn sheet_hidden(&self, sheet: u32) -> bool {
        IronCalcEngine::sheet_hidden(self, sheet)
    }

    fn set_sheet_hidden(&mut self, sheet: u32, hidden: bool) -> Result<(), CalcError> {
        IronCalcEngine::set_sheet_hidden(self, sheet, hidden)
    }

    fn sort_order(
        &self,
        sheet: u32,
        area: CellArea,
        keys: &[SortKey],
        match_case: bool,
    ) -> Result<Vec<u32>, CalcError> {
        self.sort_rows(sheet, area, keys, match_case)
    }

    fn reorder_rows(
        &mut self,
        sheet: u32,
        area: CellArea,
        rows: &[u32],
    ) -> Result<SortUndo, CalcError> {
        IronCalcEngine::reorder_rows(self, sheet, area, rows)
    }

    fn unsort(&mut self, undo: SortUndo) -> Result<(), CalcError> {
        IronCalcEngine::unsort(self, undo)
    }

    fn cond_formats(&self, sheet: u32) -> Option<Arc<CondFormats>> {
        self.cond_formats_of(sheet)
    }

    fn set_cond_formats(
        &mut self,
        sheet: u32,
        conds: Option<Arc<CondFormats>>,
    ) -> Result<(), CalcError> {
        self.model.workbook.worksheet(sheet)?;
        self.put_conds(sheet, conds);
        Ok(())
    }

    fn all_rules(&self) -> RuleSet {
        self.rule_set()
    }

    fn put_rules(&mut self, rules: &RuleSet) {
        self.put_rule_set(rules.clone());
    }

    fn page_setup(&self, sheet: u32) -> PageSetup {
        self.page_setup_of(sheet)
    }

    fn set_page_setup(&mut self, sheet: u32, page: &PageSetup) -> Result<PageUndo, CalcError> {
        let undo = self.page_undo(sheet)?;
        self.put_page_setup(sheet, page)?;
        Ok(undo)
    }

    fn unset_page_setup(&mut self, undo: PageUndo) {
        self.take_back_page(undo);
    }

    fn validations(&self, sheet: u32) -> Option<Arc<Validations>> {
        self.validations_of(sheet)
    }

    fn set_validations(
        &mut self,
        sheet: u32,
        valids: Option<Arc<Validations>>,
    ) -> Result<(), CalcError> {
        self.model.workbook.worksheet(sheet)?;
        self.put_validations(sheet, valids);
        Ok(())
    }

    fn accepts_input(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        input: &str,
    ) -> Result<bool, CalcError> {
        self.input_is_valid((sheet, row, col), input)
    }

    fn input_calculates(&self, sheet: u32, row: u32, col: u32, input: &str) -> bool {
        self.input_takes_calculating((sheet, row, col), input)
    }

    fn list_calculates(&self, sheet: u32, row: u32, col: u32) -> bool {
        self.items_take_calculating(sheet, row, col)
    }

    fn validation_problem(&mut self, sheet: u32, rule: &Validation) -> Option<ValidProblem> {
        self.rule_problem(sheet, rule)
    }

    fn is_valid(&mut self, sheet: u32, row: u32, col: u32) -> bool {
        self.cell_is_valid(sheet, row, col)
    }

    fn list_items(&mut self, sheet: u32, row: u32, col: u32) -> Vec<ListItem> {
        self.items_of(sheet, row, col)
    }

    fn copy_cond_formats(&self, sheet: u32, area: CellArea) -> CondCopy {
        CondCopy {
            area,
            rules: self
                .cond_formats_of(sheet)
                .map(|c| rules::RuleList::within(&*c, &area))
                .unwrap_or_default(),
            transpose: false,
        }
    }

    fn paste_cond_formats(
        &mut self,
        sheet: u32,
        target: CellArea,
        copy: &CondCopy,
    ) -> Result<(), CalcError> {
        self.model.workbook.worksheet(sheet)?;
        self.paste_cond_copy(sheet, &target, (target.top, target.left), copy, false);
        Ok(())
    }

    fn move_rules(
        &mut self,
        sheet: u32,
        from: CellArea,
        to_sheet: u32,
        by: (i64, i64),
    ) -> Result<(), CalcError> {
        self.move_rules_of(sheet, &from, to_sheet, by);
        self.move_drawings(sheet, &from, to_sheet, by)
    }

    fn drawings(&self, sheet: u32) -> Option<Drawings> {
        self.drawings_of(sheet)
    }

    fn set_drawings(&mut self, sheet: u32, drawn: Option<Drawings>) -> Result<(), CalcError> {
        self.model.workbook.worksheet(sheet)?;
        self.put_drawings(sheet, drawn);
        Ok(())
    }

    fn default_sizes(&self, sheet: u32) -> (f64, f64) {
        self.default_sizes_of(sheet)
    }

    fn digit_width(&self) -> f64 {
        self.digit()
    }

    fn paper_sizes(&self) -> PaperSizes {
        widths::on_paper(self.styles.default_font())
    }

    fn sizes(&self, sheet: u32) -> Result<Sizes, CalcError> {
        self.sizes_of(sheet)
    }

    fn cond_look(&self, sheet: u32, row: u32, col: u32) -> Option<Arc<CondLook>> {
        self.cond_look_at(sheet, row, col)
    }

    fn conds_pending(&self, sheet: u32) -> u64 {
        IronCalcEngine::conds_pending(self, sheet)
    }

    fn ready_conds(&mut self, sheet: u32) {
        IronCalcEngine::ready_conds(self, sheet);
    }

    fn run_conds(
        &mut self,
        sheet: u32,
        rows: &[(u32, u32)],
        cols: &[(u32, u32)],
        until: Instant,
    ) -> bool {
        IronCalcEngine::run_conds(self, sheet, rows, cols, until)
    }

    fn display_as(&self, sheet: u32, row: u32, col: u32, code: &str) -> Result<Shown, CalcError> {
        let (row, col) = coords(row, col)?;
        self.shown_as(sheet, row, col, Some(code))
    }

    fn dxf(&self, index: u32) -> Option<style::Dxf> {
        self.styles.dxfs.get(index as usize).cloned()
    }

    fn add_dxf(&mut self, dxf: style::Dxf) -> u32 {
        self.styles.add_dxf(dxf)
    }

    fn filter(&self, sheet: u32) -> Option<Arc<AutoFilter>> {
        self.filter_of(sheet)
    }

    fn set_filter(
        &mut self,
        sheet: u32,
        filter: Option<AutoFilter>,
    ) -> Result<FilterUndo, CalcError> {
        self.put_filter(sheet, filter)
    }

    fn undo_filter(&mut self, undo: FilterUndo) -> Result<(), CalcError> {
        self.take_back_filter(undo)
    }

    fn filter_list(&self, sheet: u32, col: u32) -> Result<FilterList, CalcError> {
        self.filter_values(sheet, col)
    }

    fn table_areas(&self, sheet: u32) -> Vec<CellArea> {
        self.tables_of(sheet)
    }

    fn filter_data(&self, sheet: u32) -> Option<CellArea> {
        self.judged(sheet)
    }

    fn filtered_rows(&self, sheet: u32) -> Vec<(u32, u32)> {
        self.filtered_out(sheet)
    }

    fn reads_hidden_rows(&self) -> bool {
        self.has_subtotals()
    }

    fn read_chart(&self, reading: &mut chart::Reading, until: Instant) -> bool {
        self.read_chart_cells(reading, until)
    }

    fn copy_visible(
        &self,
        sheet: u32,
        area: CellArea,
        skip: &[(u32, u32)],
    ) -> Result<Block, CalcError> {
        self.copy_rows(sheet, area, skip)
    }

    fn tally(&self, sheet: u32, area: CellArea, tally: &mut Tally) -> Result<(), CalcError> {
        self.tally_cells(sheet, area, tally)
    }

    fn format_number(&self, style: u32, value: f64) -> String {
        let code = self.styles.look(style).number_format_code;
        style::numfmt::NumberFormat::parse(&code)
            .format_number(value)
            .text
    }

    fn color_dxf(&mut self, color: Option<u32>, font: bool) -> u32 {
        self.styles.color_dxf(color, font)
    }

    fn defined_names(&self) -> Vec<(String, Option<u32>, String)> {
        names_of(&self.model.workbook)
    }

    fn save_snapshot(&self) -> Result<SaveSnapshot, CalcError> {
        Ok(SaveSnapshot::new(
            &self.model,
            self.formulas.clone(),
            self.edited.clone(),
            self.styles.clone(),
            self.changes.clone(),
            self.filters.clone(),
            self.rule_set(),
            self.defaults.clone(),
            self.digit(),
            self.file_views.clone(),
        ))
    }

    fn display(&self, sheet: u32, row: u32, col: u32) -> Result<Shown, CalcError> {
        // Excel keeps a circular formula's last value, 0 when it never had
        // one, instead of an error (`shown` formats it).
        let (row, col) = coords(row, col)?;
        self.shown(sheet, row, col)
    }

    fn style_index(&self, sheet: u32, row: u32, col: u32) -> u32 {
        match coords(row, col) {
            Ok((row, col)) => self.style_at(sheet, row, col),
            Err(_) => 0,
        }
    }

    fn style_look(&self, index: u32) -> CellLook {
        self.styles.look(index)
    }

    fn general_fit(&self, sheet: u32, row: u32, col: u32, chars: usize) -> Option<String> {
        let (row, col) = coords(row, col).ok()?;
        self.general_fit_at(sheet, row, col, chars)
    }

    fn number_at(&self, sheet: u32, row: u32, col: u32) -> Option<f64> {
        let (row, col) = coords(row, col).ok()?;
        self.number_in(sheet, row, col)
    }

    fn style_with(&mut self, index: u32, change: &FormatChange) -> Result<u32, CalcError> {
        if let FormatChange::NumberFormat(code) = change {
            style::numfmt::NumberFormat::check(code).map_err(CalcError)?;
        }
        let new = self.styles.with_change(index, change);
        self.mirror_new_styles();
        Ok(new)
    }

    fn set_style_index(&mut self, s: u32, r: u32, c: u32, i: u32) -> Result<(), CalcError> {
        self.put_style(s, r, c, i)
    }

    fn drop_empty_cell(&mut self, s: u32, r: u32, c: u32) -> Result<(), CalcError> {
        self.drop_empty(s, r, c)
    }

    fn existing_cells(
        &self,
        sheet: u32,
        area: CellArea,
    ) -> Result<Vec<(u32, u32, u32)>, CalcError> {
        self.cells_in(sheet, area)
    }

    fn row_formats(&self, sheet: u32) -> Vec<(u32, u32)> {
        IronCalcEngine::row_formats(self, sheet)
    }

    fn set_row_format(&mut self, s: u32, row: u32, f: Option<u32>) -> Result<(), CalcError> {
        self.put_row_format(s, row, f)
    }

    fn column_formats(&self, sheet: u32) -> Vec<(u32, u32, u32)> {
        IronCalcEngine::column_formats(self, sheet)
    }

    fn set_column_format(
        &mut self,
        sheet: u32,
        first: u32,
        last: u32,
        format: Option<u32>,
    ) -> Result<(), CalcError> {
        self.put_column_format(sheet, first, last, format)
    }

    fn merged_areas(&self, sheet: u32) -> Vec<CellArea> {
        self.merges(sheet)
    }

    fn merge(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        self.merge_area(sheet, area)
    }

    fn unmerge(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        self.unmerge_area(sheet, area)
    }

    fn cell_style_names(&self) -> Vec<String> {
        self.styles.style_names()
    }

    fn color_rgb(&self, color: style::Color) -> Option<u32> {
        self.styles.resolve(color)
    }

    fn chart_theme(&self) -> chart::ChartTheme {
        chart::ChartTheme::of(&self.styles)
    }

    fn named_style(&mut self, name: &str) -> Option<FormatChange> {
        self.styles.named_style(name).map(FormatChange::NamedStyle)
    }

    fn default_font(&self) -> style::Font {
        self.styles.default_font().clone()
    }

    fn auto_row_heights(&self, sheet: u32) -> Vec<(u32, f64)> {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return Vec::new();
        };
        let default = self.default_sizes_of(sheet).0;
        let mut rows: Vec<(u32, f64)> = ws
            .rows
            .iter()
            .filter(|r| !r.custom_height && !r.hidden && r.r >= 1 && to_u32(r.r) <= MAX_ROWS)
            .filter(|r| !no_height(r) && (r.height - default).abs() > 0.01)
            .map(|r| (to_u32(r.r), r.height))
            .collect();
        rows.sort_by_key(|&(r, _)| r);
        rows.dedup_by_key(|&mut (r, _)| r);
        rows
    }

    fn set_auto_row_height(
        &mut self,
        sheet: u32,
        row: u32,
        pt: Option<f64>,
    ) -> Result<(), CalcError> {
        let (row, _) = coords(row, 1)?;
        if let Some(pt) = pt {
            check_size(pt)?;
        }
        let default = self.default_sizes_of(sheet).0;
        let ws = self.model.workbook.worksheet_mut(sheet)?;
        match ws.rows.iter_mut().find(|r| r.r == row) {
            Some(r) if r.custom_height || r.hidden => {}
            Some(r) => r.height = pt.unwrap_or(default),
            None => {
                if let Some(pt) = pt {
                    ws.rows.push(ironcalc::base::types::Row {
                        r: row,
                        height: pt,
                        custom_format: false,
                        custom_height: false,
                        s: 0,
                        hidden: false,
                    });
                    ws.rows.sort_by_key(|r| r.r);
                }
            }
        }
        Ok(())
    }

    fn copy_block(&self, sheet: u32, area: CellArea, for_undo: bool) -> Result<Block, CalcError> {
        self.copy_cells(sheet, area, for_undo)
    }

    fn clear_block(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        self.clear_cells(sheet, area)
    }

    fn clear_values(&mut self, sheet: u32, area: CellArea) -> Result<(), CalcError> {
        self.clear_contents(sheet, area)
    }

    fn paste_block(
        &mut self,
        sheet: u32,
        area: CellArea,
        top: u32,
        left: u32,
        block: &Block,
        options: PasteOptions,
    ) -> Result<(), CalcError> {
        self.paste_cells(sheet, area, (top, left), block, options)
    }

    fn move_block(
        &mut self,
        sheet: u32,
        top: u32,
        left: u32,
        block: &Block,
    ) -> Result<(), CalcError> {
        self.move_cells(sheet, top, left, block)
    }

    fn restore_block(&mut self, block: &Block) -> Result<(), CalcError> {
        self.restore_cells(block)
    }

    fn references_into(
        &self,
        sheet: u32,
        area: CellArea,
        to_sheet: u32,
        top: u32,
        left: u32,
    ) -> Vec<(u32, u32, u32, String)> {
        IronCalcEngine::references_into(self, sheet, area, to_sheet, top, left)
    }

    fn block_data(&self, block: &Block) -> Result<BlockData, CalcError> {
        Ok(self.block_values(block))
    }

    fn set_value(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        value: &CellValue,
    ) -> Result<(), CalcError> {
        self.put_value(sheet, row, col, value)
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
        let snap = |e: &IronCalcEngine, row| match e.snapshot(0, row, 1) {
            Ok(s) => s,
            Err(err) => panic!("{err}"),
        };
        let value = snap(&e, 1);
        let formula = snap(&e, 2);
        let empty = snap(&e, 3);
        assert!(empty.is_empty());
        assert!(!value.is_empty());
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
        let before = match e.snapshot(0, 1, 1) {
            Ok(s) => s,
            Err(err) => panic!("{err}"),
        };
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
    /// 10,000 formulas depend on): `cargo test -p sg-calc --profile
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
    fn bad_files_are_errors() {
        for bytes in [&b""[..], b"not a zip", b"PK\x03\x04garbage"] {
            assert!(IronCalcEngine::from_xlsx(bytes, "x").is_err());
        }
    }

    fn package(e: &IronCalcEngine) -> Package {
        match e.save_snapshot().and_then(SaveSnapshot::write) {
            Ok(p) => p,
            Err(err) => panic!("{err}"),
        }
    }

    /// A part of a package as text (deflated pieces inflated).
    fn part(p: &Package, name: &str) -> String {
        use std::io::Read;
        let bytes = match p.to_bytes() {
            Ok(b) => b,
            Err(err) => panic!("{err}"),
        };
        let mut zip = match ::zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
            Ok(z) => z,
            Err(err) => panic!("{err}"),
        };
        let mut text = String::new();
        match zip.by_name(name) {
            Ok(mut f) => {
                let _ = f.read_to_string(&mut text);
            }
            Err(err) => panic!("{name}: {err}"),
        }
        text
    }

    #[test]
    fn unevaluated_formulas_save_without_a_value_and_ask_for_a_recalculation() {
        let mut e = engine();
        set(&mut e, 1, 1, "=1+1");
        let p = package(&e);
        assert!(p.recalc_on_load);
        assert!(part(&p, "xl/worksheets/sheet1.xml").contains("<c r=\"A1\"><f>1+1</f></c>"));
        assert!(part(&p, "xl/workbook.xml").contains("<calcPr fullCalcOnLoad=\"1\"/>"));
        e.evaluate();
        let p = package(&e);
        assert!(!p.recalc_on_load);
        assert!(part(&p, "xl/worksheets/sheet1.xml").contains("<f>1+1</f><v>2</v>"));
    }

    #[test]
    fn circular_values_save_as_excel_values() {
        let mut e = engine();
        set(&mut e, 1, 1, "=A1+1");
        e.evaluate();
        let p = package(&e);
        assert!(p.recalc_on_load);
        let sheet = part(&p, "xl/worksheets/sheet1.xml");
        assert!(
            sheet.contains("<c r=\"A1\"><f>A1+1</f><v>0</v></c>"),
            "{sheet}"
        );
    }

    /// `e` saved, with sheet 1's cells replaced by `rows` (XML).
    fn file_with_rows(e: &IronCalcEngine, rows: &str) -> Vec<u8> {
        use std::io::Read;
        let bytes = e.to_xlsx().unwrap_or_default();
        let mut zip = match ::zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
            Ok(z) => z,
            Err(err) => panic!("{err}"),
        };
        let mut out = ZipOut::new(std::io::Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let Ok(mut f) = zip.by_index(i) else { continue };
            if f.is_dir() {
                continue;
            }
            let name = f.name().map(|n| n.into_owned()).unwrap_or_default();
            let mut text = Vec::new();
            let _ = f.read_to_end(&mut text);
            if name == "xl/worksheets/sheet1.xml" {
                let s = String::from_utf8_lossy(&text).into_owned();
                let (Some(a), Some(b)) = (s.find("<sheetData>"), s.find("</sheetData>")) else {
                    panic!("no sheetData");
                };
                text = format!("{}<sheetData>{rows}{}", &s[..a], &s[b..]).into_bytes();
            }
            assert!(out.add(&name, &text, true).is_ok());
        }
        out.finish()
            .map(std::io::Cursor::into_inner)
            .unwrap_or_default()
    }

    #[test]
    fn formulas_keep_the_files_text_until_edited() {
        let rows = r#"<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f>(7*14)+A1</f><v>100</v></c></row><row r="2"><c r="A2"><f t="shared" ref="A2:A4" si="0">A1*2</f><v>4</v></c></row><row r="3"><c r="A3"><f t="shared" si="0"/><v>8</v></c></row><row r="4"><c r="A4"><f t="shared" si="0"/><v>16</v></c></row>"#;
        let bytes = file_with_rows(&engine(), rows);
        let mut e = match IronCalcEngine::from_xlsx(&bytes, "Book") {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let sheet = part(&package(&e), "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<f>(7*14)+A1</f>"), "{sheet}");
        assert!(
            sheet.contains(r#"<c r="A2"><f t="shared" ref="A2:A4" si="0">A1*2</f><v>4</v></c>"#),
            "{sheet}"
        );
        assert!(
            sheet.contains(r#"<c r="A4"><f t="shared" si="0"/><v>16</v></c>"#),
            "{sheet}"
        );

        // Edited cells save IronCalc's text; the rest of the group stays.
        let old_b1 = e.snapshot(0, 1, 2);
        let old_a3 = e.snapshot(0, 3, 1);
        set(&mut e, 1, 2, "=(7*14)+A1+0");
        set(&mut e, 3, 1, "=A2*3");
        e.evaluate();
        let sheet = part(&package(&e), "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<f>7*14+A1+0</f>"), "{sheet}");
        assert!(sheet.contains(r#"<c r="A3"><f>A2*3</f>"#), "{sheet}");
        assert!(
            sheet.contains(r#"<f t="shared" ref="A2:A4" si="0">A1*2</f>"#),
            "{sheet}"
        );
        assert!(
            sheet.contains(r#"<c r="A4"><f t="shared" si="0"/>"#),
            "{sheet}"
        );

        // Undo puts the file's text back.
        for (row, col, old) in [(1, 2, old_b1), (3, 1, old_a3)] {
            match old {
                Ok(old) => assert_eq!(e.restore(0, row, col, &old), Ok(())),
                Err(err) => panic!("{err}"),
            }
        }
        e.evaluate();
        let sheet = part(&package(&e), "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<f>(7*14)+A1</f>"), "{sheet}");
        assert!(
            sheet.contains(r#"<c r="A3"><f t="shared" si="0"/>"#),
            "{sheet}"
        );

        // Editing the cell holding a shared formula's text ends the group.
        set(&mut e, 2, 1, "=A1*5");
        e.evaluate();
        let sheet = part(&package(&e), "xl/worksheets/sheet1.xml");
        assert!(!sheet.contains("t=\"shared\""), "{sheet}");
        assert!(sheet.contains(r#"<c r="A3"><f>A2*2</f>"#), "{sheet}");

        // Renaming a sheet renames it in the texts too: they stay.
        assert_eq!(e.rename_sheet(0, "Data"), Ok(()));
        let sheet = part(&package(&e), "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<f>(7*14)+A1</f>"), "{sheet}");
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

    fn with(e: &mut IronCalcEngine, index: u32, change: FormatChange) -> u32 {
        match e.style_with(index, &change) {
            Ok(i) => i,
            Err(err) => panic!("{err}"),
        }
    }

    #[test]
    fn typed_formats_keep_the_rest_of_the_format() {
        let mut e = engine();
        let bold = with(&mut e, 0, FormatChange::Bold(true));
        assert_eq!(e.set_style_index(0, 1, 1, bold), Ok(()));
        set(&mut e, 1, 1, "5%");
        assert_eq!(shown(&e, 1, 1), "5%");
        let s = e.style_index(0, 1, 1);
        let look = e.style_look(s);
        assert!(look.font.bold, "typing kept the bold");
        assert_eq!(look.number_format_code, "0%");
        set(&mut e, 2, 1, "1/2/2024");
        assert_eq!(shown(&e, 2, 1), "1/2/2024");
        set(&mut e, 3, 1, "'0123");
        assert_eq!(shown(&e, 3, 1), "0123");
        assert!(e.styles().xf(e.style_index(0, 3, 1)).quote_prefix);
        set(&mut e, 4, 1, "$1,234.5");
        assert_eq!(shown(&e, 4, 1), "$1,234.50");
        // IronCalc's own copies stay in step with ours.
        assert_eq!(
            e.model.workbook.styles.cell_xfs.len(),
            e.styles().cell_xfs.len()
        );
    }

    #[test]
    fn number_formats_show_as_excel() {
        let mut e = engine();
        set(&mut e, 1, 1, "0.25");
        let f = with(
            &mut e,
            0,
            FormatChange::NumberFormat("#,##0.0_);[Red](#,##0.0)".to_owned()),
        );
        assert_eq!(e.set_style_index(0, 1, 1, f), Ok(()));
        assert_eq!(shown(&e, 1, 1), "0.3 ");
        set(&mut e, 1, 1, "-1234.56");
        let d = e.display(0, 1, 1).unwrap_or_default();
        assert_eq!(d.text, "(1,234.6)");
        assert_eq!(d.color, Some(0xFF0000));
        assert!(
            e.style_with(0, &FormatChange::NumberFormat("0;0;0;0;0".to_owned()))
                .is_err()
        );
    }

    #[test]
    fn rows_and_columns_have_formats() {
        let mut e = engine();
        let fill = with(
            &mut e,
            0,
            FormatChange::Fill(Some(style::Color::rgb(0xFFFF00))),
        );
        assert_eq!(e.set_column_format(0, 2, 4, Some(fill)), Ok(()));
        assert_eq!(e.style_index(0, 100, 3), fill);
        assert_eq!(e.style_index(0, 100, 5), 0);
        assert_eq!(e.column_formats(0), vec![(2, 4, fill)]);
        assert_eq!(e.set_column_format(0, 3, 3, None), Ok(()));
        assert_eq!(e.column_formats(0), vec![(2, 2, fill), (4, 4, fill)]);
        assert_eq!(e.set_row_format(0, 7, Some(fill)), Ok(()));
        assert_eq!(e.style_index(0, 7, 9), fill);
        assert_eq!(e.row_formats(0), vec![(7, fill)]);
        assert_eq!(e.set_row_format(0, 7, None), Ok(()));
        assert_eq!(e.style_index(0, 7, 9), 0);
    }

    #[test]
    fn formats_and_merges_survive_saving() {
        let mut e = engine();
        set(&mut e, 1, 1, "Title");
        set(&mut e, 2, 2, "1234.5");
        let mut s = with(&mut e, 0, FormatChange::FontSize(10.5));
        s = with(&mut e, s, FormatChange::Underline(style::Underline::Double));
        s = with(&mut e, s, FormatChange::HAlign(style::HAlign::Center));
        s = with(&mut e, s, FormatChange::Rotation(45));
        let edge = style::Edge {
            style: style::LineStyle::DashDot,
            color: Some(style::Color::rgb(0x00AA00)),
        };
        s = with(
            &mut e,
            s,
            FormatChange::Edges {
                left: Some(edge),
                top: None,
                right: None,
                bottom: Some(edge),
            },
        );
        assert_eq!(e.set_style_index(0, 1, 1, s), Ok(()));
        let money = with(
            &mut e,
            0,
            FormatChange::NumberFormat("\"€\"#,##0.00".to_owned()),
        );
        assert_eq!(e.set_style_index(0, 2, 2, money), Ok(()));
        assert_eq!(
            e.set_style_index(0, 5, 5, s),
            Ok(()),
            "an empty formatted cell"
        );
        let area = CellArea {
            top: 1,
            left: 1,
            bottom: 1,
            right: 3,
        };
        assert_eq!(e.merge(0, area), Ok(()));
        let bytes = match e.to_xlsx() {
            Ok(b) => b,
            Err(err) => panic!("{err}"),
        };
        let back = match IronCalcEngine::from_xlsx(&bytes, "Book1") {
            Ok(b) => b,
            Err(err) => panic!("{err}"),
        };
        let look = back.style_look(back.style_index(0, 1, 1));
        assert_eq!(look.font.size, 10.5);
        assert_eq!(look.font.underline, style::Underline::Double);
        assert_eq!(look.alignment.horizontal, style::HAlign::Center);
        assert_eq!(look.alignment.rotation, 45);
        assert_eq!(look.edges[0], (style::LineStyle::DashDot, 0x00AA00));
        assert_eq!(look.edges[3], (style::LineStyle::DashDot, 0x00AA00));
        assert_eq!(back.display_value(0, 2, 2), Ok("€1,234.50".to_owned()));
        assert_eq!(back.style_index(0, 5, 5), back.style_index(0, 1, 1));
        assert_eq!(back.merged_areas(0), vec![area]);
    }
}
