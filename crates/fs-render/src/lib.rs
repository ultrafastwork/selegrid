//! Grid layout math: the visible range, row and column offsets, hit-testing
//! and the text-measurement cache. Plain numbers only, no NSH types, so all
//! of it is tested with `cargo test`.
//!
//! Sizes are points (DIPs); see [`units`] for Excel's units.

pub mod axis;
pub mod pdf;
pub mod pictures;
pub mod print;
pub mod scene;
pub mod text_cache;
pub mod units;
pub mod viewport;

pub use axis::Axis;
pub use text_cache::TextWidthCache;
pub use viewport::{Hit, Line, RESIZE_GRIP, SheetLayout, Span, Viewport};
