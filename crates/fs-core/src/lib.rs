//! The workbook model as the app sees it: cell addresses, selection and
//! keyboard navigation, and the undoable `Command`s every user edit goes
//! through.
//!
//! No UI dependencies: everything here is tested with `cargo test`.

pub mod address;
pub mod command;
pub mod navigation;
pub mod selection;
pub mod workbook;

pub use address::{CellRef, ParseAddressError};
pub use command::{Command, History};
pub use fs_calc::{MAX_COLS, MAX_ROWS};
pub use selection::{CellRange, Selection};
pub use workbook::Workbook;
