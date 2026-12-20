//! FastSpreadsheet's own .xlsx reader and writer: IronCalc's importer and
//! exporter handle everything but the cells, which are read and written on
//! every core.

mod assemble;
mod cells;
mod names;
mod read;
pub(crate) mod tree;
mod write;
pub(crate) mod xml;
pub mod zip;

pub use assemble::{SharedGroup, SheetFormulas};
pub(crate) use read::SheetRules;
pub use read::{ReadWorkbook, read};
pub(crate) use read::{restore_names, rules_of};
pub(crate) use write::FILTER_NAME;
pub use write::{Body, OWN_ROW_HEIGHT, Package, SaveSnapshot, write};
