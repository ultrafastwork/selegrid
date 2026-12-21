//! The workbook model as the app sees it: cell addresses, selection and
//! keyboard navigation, the cell editor, and the undoable `Command`s every
//! user edit goes through.
//!
//! No UI dependencies: everything here is tested with `cargo test`.

pub mod address;
pub mod charts;
pub mod clipboard;
pub mod command;
pub mod edit;
pub mod fill;
pub mod filter;
pub mod find;
pub mod format;
pub mod navigation;
pub mod pictures;
pub mod rules;
pub mod selection;
pub mod sort;
pub mod structure;
pub mod workbook;

pub use address::{CellRef, ParseAddressError};
pub use command::{Command, Edit, EditDone, EditKind, History, SetCells};
pub use edit::{CellEditor, EditMode};
pub use selection::{Advance, CellRange, Selection};
pub use sg_calc::Exported;
pub use sg_calc::{MAX_COLS, MAX_ROWS};
pub use workbook::{Exporter, RecalcDone, RecalcJob, RecalcOutcome, RulesLeft, Task, Workbook};
