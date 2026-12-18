//! The workbook: the engine plus what the app keeps about it.

use std::cell::RefCell;
use std::collections::HashMap;

use fs_calc::{CalcError, Engine, IronCalcEngine};

use crate::navigation::SheetData;

/// A workbook: the engine and caches of what is slow to ask it.
pub struct Workbook {
    engine: Box<dyn Engine>,
    /// Used extent per sheet, cleared on every change.
    extents: RefCell<HashMap<u32, Option<(u32, u32)>>>,
}

impl Workbook {
    /// A new workbook with one empty sheet.
    pub fn new_empty() -> Result<Self, CalcError> {
        Ok(Self::from_engine(Box::new(IronCalcEngine::new_empty()?)))
    }

    pub fn from_engine(engine: Box<dyn Engine>) -> Self {
        Self {
            engine,
            extents: RefCell::new(HashMap::new()),
        }
    }

    /// The engine, to read.
    pub fn engine(&self) -> &dyn Engine {
        self.engine.as_ref()
    }

    /// The engine, to change; forgets what was cached.
    pub fn engine_mut(&mut self) -> &mut dyn Engine {
        self.extents.get_mut().clear();
        self.engine.as_mut()
    }

    /// The last used row and column of `sheet` (cached), `None` when empty
    /// or unreadable (logged).
    pub fn used_extent(&self, sheet: u32) -> Option<(u32, u32)> {
        if let Some(extent) = self.extents.borrow().get(&sheet) {
            return *extent;
        }
        let extent = match self.engine.used_extent(sheet) {
            Ok(extent) => extent,
            Err(err) => {
                log::error!("could not read the used range of sheet {sheet}: {err}");
                None
            }
        };
        self.extents.borrow_mut().insert(sheet, extent);
        extent
    }

    /// `sheet` as navigation sees it.
    pub fn sheet(&self, sheet: u32) -> SheetView<'_> {
        SheetView {
            workbook: self,
            sheet,
        }
    }
}

/// One sheet of a workbook, for navigation.
pub struct SheetView<'a> {
    workbook: &'a Workbook,
    sheet: u32,
}

impl SheetData for SheetView<'_> {
    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.workbook
            .engine
            .is_blank(self.sheet, row, col)
            .unwrap_or(true)
    }

    fn used_extent(&self) -> Option<(u32, u32)> {
        self.workbook.used_extent(self.sheet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_the_extent_until_a_change() {
        let mut wb = match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(wb.used_extent(0), None);
        assert_eq!(wb.engine_mut().set_input(0, 4, 2, "x"), Ok(()));
        assert_eq!(wb.used_extent(0), Some((4, 2)));
        assert!(!wb.sheet(0).is_blank(4, 2));
        assert!(wb.sheet(0).is_blank(1, 1));
    }
}
