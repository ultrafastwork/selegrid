//! The workbook: the engine plus what the app keeps about it.
//!
//! Recalculation can run away from the UI thread: [`Workbook::start_recalc`]
//! hands the engine to a [`RecalcJob`] (which is `Send`) and leaves a
//! stand-in that refuses every read and write; [`Workbook::finish_recalc`]
//! takes it back. Until then the app must not read cells (it keeps showing
//! what it drew last) and holds edits back.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use fs_calc::{CalcError, CellArea, CellSnapshot, Engine, IronCalcEngine, ValueKind};

use crate::navigation::SheetData;

/// A cell on a sheet: (sheet, row, column).
pub type SheetCell = (u32, u32, u32);

/// A workbook: the engine and caches of what is slow to ask it.
pub struct Workbook {
    engine: Box<dyn Engine>,
    /// Used extent per sheet, cleared on every change.
    extents: RefCell<HashMap<u32, Option<(u32, u32)>>>,
    /// A cell changed since the last recalculation.
    dirty: bool,
    /// The engine is out with a [`RecalcJob`].
    calculating: bool,
    /// The cells in circular references after the last recalculation.
    circular: Vec<SheetCell>,
    /// How long the last recalculation took.
    last_recalc: Duration,
}

/// What a recalculation found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecalcOutcome {
    /// A cell of a circular reference that the previous recalculation
    /// didn't have (Excel warns about it).
    pub new_circular: Option<SheetCell>,
    /// The engine failed (it panicked); the message is for the user.
    pub failed: Option<String>,
}

/// A recalculation to run on a worker thread: [`RecalcJob::run`], then
/// give the result to [`Workbook::finish_recalc`].
pub struct RecalcJob {
    engine: Box<dyn Engine>,
}

/// A finished [`RecalcJob`].
pub struct RecalcDone {
    engine: Box<dyn Engine>,
    circular: Vec<SheetCell>,
    took: Duration,
    panic: Option<String>,
}

impl RecalcJob {
    /// Recalculates. A panic in the engine is caught, so the workbook
    /// always comes back.
    pub fn run(mut self) -> RecalcDone {
        let started = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.engine.evaluate();
            self.engine.circular_cells()
        }));
        let took = started.elapsed();
        let (circular, panic) = match result {
            Ok(circular) => (circular, None),
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown error".to_owned());
                (Vec::new(), Some(message))
            }
        };
        RecalcDone {
            engine: self.engine,
            circular,
            took,
            panic,
        }
    }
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
            dirty: false,
            calculating: false,
            circular: Vec::new(),
            last_recalc: Duration::ZERO,
        }
    }

    /// The engine, to read.
    pub fn engine(&self) -> &dyn Engine {
        self.engine.as_ref()
    }

    /// The engine, to change; forgets what was cached. Cell edits go
    /// through [`Workbook::set_input`] and [`Workbook::restore`], which
    /// also mark the workbook for recalculation.
    pub fn engine_mut(&mut self) -> &mut dyn Engine {
        self.extents.get_mut().clear();
        self.engine.as_mut()
    }

    /// Sets a cell to what the user typed (see [`Engine::set_input`]).
    pub fn set_input(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        input: &str,
    ) -> Result<(), CalcError> {
        self.dirty = true;
        self.engine_mut().set_input(sheet, row, col, input)
    }

    /// Puts back a cell (see [`Engine::restore`]).
    pub fn restore(
        &mut self,
        sheet: u32,
        row: u32,
        col: u32,
        snapshot: &CellSnapshot,
    ) -> Result<(), CalcError> {
        self.dirty = true;
        self.engine_mut().restore(sheet, row, col, snapshot)
    }

    /// A cell changed since the last recalculation.
    pub fn needs_recalc(&self) -> bool {
        self.dirty
    }

    /// The engine is out recalculating: don't read cells.
    pub fn is_calculating(&self) -> bool {
        self.calculating
    }

    /// How long the last recalculation took.
    pub fn last_recalc(&self) -> Duration {
        self.last_recalc
    }

    /// The cells in circular references, as of the last recalculation.
    pub fn circular_references(&self) -> &[SheetCell] {
        &self.circular
    }

    /// Recalculates here and now.
    pub fn recalculate(&mut self) -> RecalcOutcome {
        match self.start_recalc() {
            Some(job) => self.finish_recalc(job.run()),
            None => RecalcOutcome::default(),
        }
    }

    /// Takes the engine out to recalculate elsewhere; `None` when it is
    /// already out.
    pub fn start_recalc(&mut self) -> Option<RecalcJob> {
        if self.calculating {
            return None;
        }
        self.calculating = true;
        self.dirty = false;
        let engine = std::mem::replace(&mut self.engine, Box::new(Calculating));
        Some(RecalcJob { engine })
    }

    /// Puts the engine back after a [`RecalcJob`].
    pub fn finish_recalc(&mut self, done: RecalcDone) -> RecalcOutcome {
        self.engine = done.engine;
        self.calculating = false;
        self.extents.get_mut().clear();
        self.last_recalc = done.took;
        if let Some(panic) = done.panic {
            log::error!("recalculation failed: {panic}");
            // Values may be stale: try again on the next change.
            self.dirty = true;
            return RecalcOutcome {
                new_circular: None,
                failed: Some(format!("Recalculation failed: {panic}")),
            };
        }
        let new_circular = done
            .circular
            .iter()
            .find(|cell| !self.circular.contains(cell))
            .copied();
        self.circular = done.circular;
        RecalcOutcome {
            new_circular,
            failed: None,
        }
    }

    /// The last used row and column of `sheet` (cached), `None` when empty
    /// or unreadable (logged).
    pub fn used_extent(&self, sheet: u32) -> Option<(u32, u32)> {
        if self.calculating {
            return None;
        }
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

/// Stands in for the engine while it recalculates: refuses everything.
struct Calculating;

fn busy<T>() -> Result<T, CalcError> {
    Err(CalcError::from(
        "The workbook is recalculating; try again in a moment.".to_owned(),
    ))
}

impl Engine for Calculating {
    fn set_input(&mut self, _: u32, _: u32, _: u32, _: &str) -> Result<(), CalcError> {
        busy()
    }
    fn content(&self, _: u32, _: u32, _: u32) -> Result<String, CalcError> {
        busy()
    }
    fn display_value(&self, _: u32, _: u32, _: u32) -> Result<String, CalcError> {
        busy()
    }
    fn evaluate(&mut self) {}
    fn value_kind(&self, _: u32, _: u32, _: u32) -> Result<ValueKind, CalcError> {
        busy()
    }
    fn is_blank(&self, _: u32, _: u32, _: u32) -> Result<bool, CalcError> {
        busy()
    }
    fn used_extent(&self, _: u32) -> Result<Option<(u32, u32)>, CalcError> {
        busy()
    }
    fn custom_row_heights(&self, _: u32) -> Result<Vec<(u32, f64)>, CalcError> {
        busy()
    }
    fn custom_column_widths(&self, _: u32) -> Result<Vec<(u32, f64)>, CalcError> {
        busy()
    }
    fn set_row_height(&mut self, _: u32, _: u32, _: f64) -> Result<(), CalcError> {
        busy()
    }
    fn set_column_width(&mut self, _: u32, _: u32, _: f64) -> Result<(), CalcError> {
        busy()
    }
    fn frozen_panes(&self, _: u32) -> Result<(u32, u32), CalcError> {
        busy()
    }
    fn set_frozen_panes(&mut self, _: u32, _: u32, _: u32) -> Result<(), CalcError> {
        busy()
    }
    fn snapshot(&self, _: u32, _: u32, _: u32) -> Result<CellSnapshot, CalcError> {
        busy()
    }
    fn restore(&mut self, _: u32, _: u32, _: u32, _: &CellSnapshot) -> Result<(), CalcError> {
        busy()
    }
    fn filled_cells(&self, _: u32, _: CellArea) -> Result<Vec<(u32, u32)>, CalcError> {
        busy()
    }
    fn circular_cells(&self) -> Vec<(u32, u32, u32)> {
        Vec::new()
    }
    fn formula_error(&self, _: u32, _: u32, _: u32, _: &str) -> Option<String> {
        None
    }
    fn shift_input(
        &mut self,
        _: u32,
        _: &str,
        _: (u32, u32),
        _: (u32, u32),
    ) -> Result<String, CalcError> {
        busy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wb() -> Workbook {
        match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        }
    }

    fn shown(wb: &Workbook, row: u32, col: u32) -> String {
        wb.engine().display_value(0, row, col).unwrap_or_default()
    }

    #[test]
    fn caches_the_extent_until_a_change() {
        let mut wb = wb();
        assert_eq!(wb.used_extent(0), None);
        assert_eq!(wb.set_input(0, 4, 2, "x"), Ok(()));
        assert_eq!(wb.used_extent(0), Some((4, 2)));
        assert!(!wb.sheet(0).is_blank(4, 2));
        assert!(wb.sheet(0).is_blank(1, 1));
    }

    #[test]
    fn recalculates_on_a_worker_thread() {
        let mut wb = wb();
        assert!(!wb.needs_recalc());
        assert_eq!(wb.set_input(0, 1, 1, "20"), Ok(()));
        assert_eq!(wb.set_input(0, 1, 2, "=A1+1"), Ok(()));
        assert!(wb.needs_recalc());
        let job = match wb.start_recalc() {
            Some(job) => job,
            None => panic!("not calculating yet"),
        };
        assert!(wb.is_calculating());
        assert!(wb.start_recalc().is_none(), "one job at a time");
        // While it is out, the workbook refuses reads and writes.
        assert!(wb.set_input(0, 1, 1, "1").is_err());
        assert!(wb.engine().display_value(0, 1, 1).is_err());
        assert_eq!(wb.used_extent(0), None);
        let done = match std::thread::spawn(move || job.run()).join() {
            Ok(done) => done,
            Err(_) => panic!("the job panicked"),
        };
        assert_eq!(wb.finish_recalc(done), RecalcOutcome::default());
        assert!(!wb.is_calculating());
        assert_eq!(shown(&wb, 1, 2), "21");
        assert_eq!(wb.used_extent(0), Some((1, 2)));
    }

    #[test]
    fn reports_new_circular_references_once() {
        let mut wb = wb();
        assert_eq!(wb.set_input(0, 1, 1, "=A1+1"), Ok(()));
        let outcome = wb.recalculate();
        assert_eq!(outcome.new_circular, Some((0, 1, 1)));
        assert_eq!(wb.circular_references(), &[(0, 1, 1)]);
        assert_eq!(shown(&wb, 1, 1), "0");
        assert_eq!(wb.set_input(0, 2, 1, "5"), Ok(()));
        assert_eq!(wb.recalculate().new_circular, None, "already known");
        assert_eq!(wb.set_input(0, 1, 1, "1"), Ok(()));
        assert_eq!(wb.recalculate(), RecalcOutcome::default());
        assert!(wb.circular_references().is_empty());
    }

    /// An engine whose evaluate panics.
    struct Panics(IronCalcEngine);

    impl Engine for Panics {
        fn set_input(&mut self, s: u32, r: u32, c: u32, i: &str) -> Result<(), CalcError> {
            self.0.set_input(s, r, c, i)
        }
        fn content(&self, s: u32, r: u32, c: u32) -> Result<String, CalcError> {
            self.0.content(s, r, c)
        }
        fn display_value(&self, s: u32, r: u32, c: u32) -> Result<String, CalcError> {
            self.0.display_value(s, r, c)
        }
        fn evaluate(&mut self) {
            panic!("boom");
        }
        fn value_kind(&self, s: u32, r: u32, c: u32) -> Result<ValueKind, CalcError> {
            self.0.value_kind(s, r, c)
        }
        fn is_blank(&self, s: u32, r: u32, c: u32) -> Result<bool, CalcError> {
            self.0.is_blank(s, r, c)
        }
        fn used_extent(&self, s: u32) -> Result<Option<(u32, u32)>, CalcError> {
            self.0.used_extent(s)
        }
        fn custom_row_heights(&self, s: u32) -> Result<Vec<(u32, f64)>, CalcError> {
            self.0.custom_row_heights(s)
        }
        fn custom_column_widths(&self, s: u32) -> Result<Vec<(u32, f64)>, CalcError> {
            self.0.custom_column_widths(s)
        }
        fn set_row_height(&mut self, s: u32, r: u32, pt: f64) -> Result<(), CalcError> {
            self.0.set_row_height(s, r, pt)
        }
        fn set_column_width(&mut self, s: u32, c: u32, w: f64) -> Result<(), CalcError> {
            self.0.set_column_width(s, c, w)
        }
        fn frozen_panes(&self, s: u32) -> Result<(u32, u32), CalcError> {
            self.0.frozen_panes(s)
        }
        fn set_frozen_panes(&mut self, s: u32, r: u32, c: u32) -> Result<(), CalcError> {
            self.0.set_frozen_panes(s, r, c)
        }
        fn snapshot(&self, s: u32, r: u32, c: u32) -> Result<CellSnapshot, CalcError> {
            self.0.snapshot(s, r, c)
        }
        fn restore(&mut self, s: u32, r: u32, c: u32, x: &CellSnapshot) -> Result<(), CalcError> {
            self.0.restore(s, r, c, x)
        }
        fn filled_cells(&self, s: u32, a: CellArea) -> Result<Vec<(u32, u32)>, CalcError> {
            self.0.filled_cells(s, a)
        }
        fn circular_cells(&self) -> Vec<(u32, u32, u32)> {
            self.0.circular_cells()
        }
        fn formula_error(&self, s: u32, r: u32, c: u32, f: &str) -> Option<String> {
            self.0.formula_error(s, r, c, f)
        }
        fn shift_input(
            &mut self,
            s: u32,
            i: &str,
            a: (u32, u32),
            b: (u32, u32),
        ) -> Result<String, CalcError> {
            self.0.shift_input(s, i, a, b)
        }
    }

    #[test]
    fn an_engine_panic_keeps_the_workbook() {
        let engine = match IronCalcEngine::new_empty() {
            Ok(engine) => engine,
            Err(err) => panic!("{err}"),
        };
        let mut wb = Workbook::from_engine(Box::new(Panics(engine)));
        assert_eq!(wb.set_input(0, 1, 1, "kept"), Ok(()));
        let outcome = wb.recalculate();
        assert_eq!(
            outcome.failed.as_deref(),
            Some("Recalculation failed: boom")
        );
        assert!(!wb.is_calculating());
        assert!(wb.needs_recalc(), "tries again later");
        assert_eq!(shown(&wb, 1, 1), "kept");
    }
}
