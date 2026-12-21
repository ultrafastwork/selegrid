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

use sg_calc::{
    CalcError, CellArea, CellSnapshot, Engine, Exported, IronCalcEngine, SaveSnapshot, ValueKind,
};

use crate::command::{Edit, EditDone, EditKind};
use crate::find::{Search, Searched};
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

/// Takes what saving needs from the engine, on the worker thread, after
/// the recalculation the save needed; quick, so input waits little. The
/// error is for the user.
pub type Exporter = Box<dyn FnOnce(&dyn Engine) -> Result<Exported, String> + Send>;

/// Anything else to do with the engine on the worker thread (making pages
/// to print). It keeps what it makes itself.
pub type Task = Box<dyn FnOnce(&mut dyn Engine) + Send>;

/// What a recalculation found.
#[derive(Debug, PartialEq, Default)]
pub struct RecalcOutcome {
    /// A cell of a circular reference that the previous recalculation
    /// didn't have (Excel warns about it).
    pub new_circular: Option<SheetCell>,
    /// The engine failed (it panicked); the message is for the user.
    pub failed: Option<String>,
    /// What the job's [`Exporter`] made, if it had one.
    pub exported: Option<Result<Exported, String>>,
    /// The edit the job made first, for [`crate::History::finish`].
    pub edit: Option<EditDone>,
    /// What the job's search found (the error is for the user).
    pub searched: Option<Result<Searched, String>>,
    /// The job's [`Task`] ended: `Err` when it panicked.
    pub task: Option<Result<(), String>>,
    /// The formulas were calculated ([`Workbook::last_recalc`] is theirs).
    pub calculated: bool,
    /// The conditional formats couldn't be read: don't ask again.
    pub rules_failed: bool,
}

/// What conditional formats still need before every cell on screen shows
/// them ([`Workbook::ready_rules`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RulesLeft {
    #[default]
    Nothing,
    /// More cells for their formulas: ask again in the next frame.
    Cells,
    /// Their cells have to be read: work for [`Workbook::start_rules`].
    All,
}

/// Rules that take reading more cells than this are read on the worker.
const RULES_HERE: u64 = 50_000;
/// How long a frame may run rules' formulas.
const RULES_BUDGET: Duration = Duration::from_millis(4);

/// A recalculation to run on a worker thread: [`RecalcJob::run`], then
/// give the result to [`Workbook::finish_recalc`].
pub struct RecalcJob {
    engine: Box<dyn Engine>,
    /// Recalculate (a save of an unchanged workbook doesn't need to).
    evaluate: bool,
    export: Option<Exporter>,
    /// An edit to make first.
    edit: Option<Edit>,
    search: Option<Search>,
    task: Option<Task>,
    /// A sheet whose conditional formats to get ready to draw.
    rules: Option<u32>,
}

/// A finished [`RecalcJob`].
pub struct RecalcDone {
    engine: Box<dyn Engine>,
    /// `None` when the job didn't recalculate.
    circular: Option<Vec<SheetCell>>,
    took: Duration,
    panic: Option<String>,
    exported: Option<Result<Exported, String>>,
    edit: Option<EditDone>,
    searched: Option<Result<Searched, String>>,
    task: Option<Result<(), String>>,
    rules_failed: bool,
}

impl RecalcJob {
    /// Recalculates, then exports if asked. A panic in the engine or the
    /// exporter is caught, so the workbook always comes back.
    pub fn run(mut self) -> RecalcDone {
        let edit = self.edit.take().map(|Edit { mut command, kind }| {
            let engine = std::mem::replace(&mut self.engine, Box::new(Calculating));
            let mut wb = Workbook::from_engine(engine);
            let result = catch_unwind(AssertUnwindSafe(|| match kind {
                EditKind::Run | EditKind::Redo => command.apply(&mut wb),
                EditKind::Undo => command.revert(&mut wb),
            }))
            .unwrap_or_else(|payload| {
                Err(CalcError::from(format!(
                    "it failed: {}",
                    sg_calc::panic_message(payload.as_ref())
                )))
            });
            self.engine = wb.engine;
            EditDone {
                command,
                kind,
                result,
            }
        });
        let mut rules_failed = false;
        if let Some(sheet) = self.rules.take() {
            let ready = || self.engine.ready_conds(sheet);
            if let Err(payload) = catch_unwind(AssertUnwindSafe(ready)) {
                log::error!(
                    "reading the conditional formats failed: {}",
                    sg_calc::panic_message(payload.as_ref())
                );
                rules_failed = true;
            }
        }
        let started = Instant::now();
        let mut circular = None;
        let mut panic = None;
        if self.evaluate {
            match catch_unwind(AssertUnwindSafe(|| {
                self.engine.evaluate();
                self.engine.circular_cells()
            })) {
                Ok(cells) => circular = Some(cells),
                Err(payload) => panic = Some(sg_calc::panic_message(payload.as_ref())),
            }
        }
        let took = started.elapsed();
        let exported = self.export.take().map(|export| {
            if let Some(why) = &panic {
                return Err(format!("the workbook couldn't be recalculated: {why}"));
            }
            let engine = self.engine.as_ref();
            catch_unwind(AssertUnwindSafe(|| export(engine))).unwrap_or_else(|payload| {
                Err(format!(
                    "the file couldn't be written (it failed: {})",
                    sg_calc::panic_message(payload.as_ref())
                ))
            })
        });
        let searched = self.search.take().map(|search| {
            let engine = self.engine.as_mut();
            catch_unwind(AssertUnwindSafe(|| search(engine))).map_err(|payload| {
                format!(
                    "the search failed: {}",
                    sg_calc::panic_message(payload.as_ref())
                )
            })
        });
        let task = self.task.take().map(|task| {
            let engine = self.engine.as_mut();
            catch_unwind(AssertUnwindSafe(|| task(engine)))
                .map_err(|payload| sg_calc::panic_message(payload.as_ref()))
        });
        RecalcDone {
            task,
            engine: self.engine,
            circular,
            took,
            panic,
            exported,
            edit,
            searched,
            rules_failed,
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

    /// Asks for a recalculation as if a cell changed (a file that asks to
    /// be recalculated when opened).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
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
        self.start_job(true, None)
    }

    /// Takes the engine out to save it with `export` (recalculating first
    /// if something changed; a workbook just read from a file saves the
    /// values the file had); `None` when it is already out.
    pub fn start_export(&mut self, export: Exporter) -> Option<RecalcJob> {
        self.start_job(self.dirty, Some(export))
    }

    /// Takes the engine out to make `edit` and recalculate after it, on a
    /// worker thread; gives the edit back when the engine is already out.
    pub fn start_edit(&mut self, edit: Edit) -> Result<RecalcJob, Edit> {
        match self.start_job(true, None) {
            Some(mut job) => {
                job.edit = Some(edit);
                Ok(job)
            }
            None => Err(edit),
        }
    }

    /// Takes the engine out to run `search` on a worker thread (no
    /// recalculation); `None` when it is already out.
    pub fn start_search(&mut self, search: Search) -> Option<RecalcJob> {
        let mut job = self.start_job(false, None)?;
        job.search = Some(search);
        Some(job)
    }

    /// Takes the engine out for `task` (recalculating first if needed).
    /// `None` while it is already out.
    pub fn start_task(&mut self, task: Task) -> Option<RecalcJob> {
        let mut job = self.start_job(self.dirty, None)?;
        job.task = Some(task);
        Some(job)
    }

    /// Takes the engine out to get `sheet`'s conditional formats ready to
    /// draw on a worker thread.
    pub fn start_rules(&mut self, sheet: u32) -> Option<RecalcJob> {
        let mut job = self.start_job(false, None)?;
        job.rules = Some(sheet);
        Some(job)
    }

    /// Gets `sheet`'s conditional formats ready to draw on the cells of
    /// `rows` and `cols`; what is left to do after.
    pub fn ready_rules(
        &mut self,
        sheet: u32,
        rows: &[(u32, u32)],
        cols: &[(u32, u32)],
    ) -> RulesLeft {
        // Not `engine_mut`: no cell changes.
        let engine = self.engine.as_mut();
        if self.calculating || engine.cond_formats(sheet).is_none() {
            return RulesLeft::Nothing;
        }
        let pending = engine.conds_pending(sheet);
        if pending > RULES_HERE {
            return RulesLeft::All;
        }
        if pending > 0 {
            engine.ready_conds(sheet);
        }
        if engine.run_conds(sheet, rows, cols, Instant::now() + RULES_BUDGET) {
            RulesLeft::Nothing
        } else {
            RulesLeft::Cells
        }
    }

    fn start_job(&mut self, evaluate: bool, export: Option<Exporter>) -> Option<RecalcJob> {
        if self.calculating {
            return None;
        }
        self.calculating = true;
        if evaluate {
            self.dirty = false;
        }
        let engine = std::mem::replace(&mut self.engine, Box::new(Calculating));
        Some(RecalcJob {
            engine,
            evaluate,
            export,
            edit: None,
            search: None,
            task: None,
            rules: None,
        })
    }

    /// Puts the engine back after a [`RecalcJob`].
    pub fn finish_recalc(&mut self, done: RecalcDone) -> RecalcOutcome {
        self.engine = done.engine;
        self.calculating = false;
        self.extents.get_mut().clear();
        if let Some(panic) = done.panic {
            log::error!("recalculation failed: {panic}");
            // Values may be stale: try again on the next change.
            self.dirty = true;
            return RecalcOutcome {
                new_circular: None,
                failed: Some(format!("Recalculation failed: {panic}")),
                exported: done.exported,
                edit: done.edit,
                searched: done.searched,
                task: done.task.clone(),
                calculated: true,
                rules_failed: done.rules_failed,
            };
        }
        let Some(circular) = done.circular else {
            return RecalcOutcome {
                exported: done.exported,
                edit: done.edit,
                searched: done.searched,
                task: done.task.clone(),
                rules_failed: done.rules_failed,
                ..RecalcOutcome::default()
            };
        };
        self.last_recalc = done.took;
        let new_circular = circular
            .iter()
            .find(|cell| !self.circular.contains(cell))
            .copied();
        self.circular = circular;
        RecalcOutcome {
            new_circular,
            failed: None,
            exported: done.exported,
            edit: done.edit,
            searched: done.searched,
            task: done.task.clone(),
            calculated: true,
            rules_failed: done.rules_failed,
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

    fn merges(&self) -> Vec<crate::CellRange> {
        self.workbook.merges(self.sheet)
    }
}

impl Workbook {
    /// The merged areas of `sheet` (none while recalculating).
    pub fn merges(&self, sheet: u32) -> Vec<crate::CellRange> {
        if self.calculating {
            return Vec::new();
        }
        self.engine
            .merged_areas(sheet)
            .into_iter()
            .map(|a| crate::CellRange {
                top: a.top,
                left: a.left,
                bottom: a.bottom,
                right: a.right,
            })
            .collect()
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
    fn sheet_names(&self) -> Vec<String> {
        Vec::new()
    }
    fn rename_sheet(&mut self, _: u32, _: &str) -> Result<(), CalcError> {
        busy()
    }
    fn save_snapshot(&self) -> Result<SaveSnapshot, CalcError> {
        busy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calculated() -> RecalcOutcome {
        RecalcOutcome {
            calculated: true,
            ..RecalcOutcome::default()
        }
    }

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
        assert_eq!(wb.finish_recalc(done), calculated());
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
        assert_eq!(wb.recalculate(), calculated());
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
        fn sheet_names(&self) -> Vec<String> {
            self.0.sheet_names()
        }
        fn rename_sheet(&mut self, s: u32, n: &str) -> Result<(), CalcError> {
            self.0.rename_sheet(s, n)
        }
        fn save_snapshot(&self) -> Result<SaveSnapshot, CalcError> {
            self.0.save_snapshot()
        }
    }

    #[test]
    fn exports_on_the_worker_after_recalculating() {
        let mut wb = wb();
        assert_eq!(wb.set_input(0, 1, 1, "=6*7"), Ok(()));
        let job = match wb.start_export(Box::new(|e: &dyn Engine| {
            e.display_value(0, 1, 1)
                .map(|s| Exported::Bytes(s.into_bytes()))
                .map_err(|e| e.to_string())
        })) {
            Some(job) => job,
            None => panic!("not calculating yet"),
        };
        let outcome = wb.finish_recalc(job.run());
        assert_eq!(outcome.exported, Some(Ok(Exported::Bytes(b"42".to_vec()))));
        assert!(!wb.needs_recalc());
        // Nothing changed since: the next export doesn't recalculate.
        let job = wb.start_export(Box::new(|_: &dyn Engine| Err("full".to_owned())));
        let done = job.map(RecalcJob::run);
        assert!(done.as_ref().is_some_and(|d| d.circular.is_none()));
        let outcome = done.map(|d| wb.finish_recalc(d));
        assert_eq!(
            outcome.and_then(|o| o.exported),
            Some(Err("full".to_owned()))
        );
    }

    #[test]
    fn a_panicking_exporter_is_an_error() {
        let mut wb = wb();
        let job = wb.start_export(Box::new(|_: &dyn Engine| panic!("disk on fire")));
        let outcome = job.map(|j| wb.finish_recalc(j.run()));
        assert_eq!(
            outcome.and_then(|o| o.exported),
            Some(Err(
                "the file couldn't be written (it failed: disk on fire)".to_owned()
            ))
        );
        assert!(!wb.is_calculating());
    }

    #[test]
    fn a_loaded_workbook_saves_without_recalculating() {
        let engine = match IronCalcEngine::new_empty() {
            Ok(engine) => engine,
            Err(err) => panic!("{err}"),
        };
        let mut wb = Workbook::from_engine(Box::new(engine));
        let job = wb.start_export(Box::new(|e: &dyn Engine| {
            e.save_snapshot()
                .map(|s| Exported::Xlsx(Box::new(s)))
                .map_err(|e| e.to_string())
        }));
        assert!(job.as_ref().is_some_and(|j| !j.evaluate));
        let outcome = job.map(|j| wb.finish_recalc(j.run()));
        assert!(matches!(
            outcome.and_then(|o| o.exported),
            Some(Ok(Exported::Xlsx(_)))
        ));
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
