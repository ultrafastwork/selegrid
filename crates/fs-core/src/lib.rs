//! The workbook model as the app sees it: cell addresses, selection, and
//! (from M2) the undoable `Command`s every user edit goes through.
//!
//! No UI dependencies: everything here is tested with `cargo test`.

pub mod address;

pub use address::{CellRef, ParseAddressError};
pub use fs_calc::{MAX_COLS, MAX_ROWS};
