//! FastSpreadsheet's own .xlsx reader and writer: IronCalc's importer and
//! exporter handle everything but the cells, which are read and written on
//! every core.

mod assemble;
mod cells;
mod read;
mod write;
pub(crate) mod xml;
pub mod zip;

pub use assemble::{SharedGroup, SheetFormulas};
pub use read::{ReadWorkbook, read};
pub use write::{Body, Package, SaveSnapshot, write};
