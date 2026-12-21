//! The file behind the grid: its name and path, its format, what saving
//! must put back or will lose, and whether there are unsaved changes. Plus
//! the model's side of New, Open, Save and AutoRecover: the view asks the
//! questions (dialogs are async) and runs the file work on worker threads;
//! the decisions and the state live here, tested without a window.

use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fs_core::{Exported, Workbook};
use fs_io::{FileFormat, Kept, Opened, Source};

use crate::editing::Alert;
use crate::model::GridModel;

/// The app's name, in the title bar after the workbook's and in every
/// message that names the app (`fs-calc`'s, the one place to change it).
pub const APP_NAME: &str = fs_calc::APP_NAME;

/// An AutoRecover copy waits for this long without input.
pub const AUTOSAVE_PAUSE: Duration = Duration::from_secs(5);
/// Or this long, when the last export took over [`SLOW_EXPORT`].
pub const AUTOSAVE_PAUSE_SLOW: Duration = Duration::from_secs(30);
pub const SLOW_EXPORT: Duration = Duration::from_secs(2);

/// The file a workbook came from or goes to.
#[derive(Debug, Clone)]
pub struct Document {
    /// Where it was opened from or last saved; `None` for a new workbook
    /// (and a recovered one, which Excel saves with Save As).
    pub path: Option<PathBuf>,
    /// The name in the title bar (`Book1`, `Budget`).
    pub name: String,
    pub format: FileFormat,
    /// What saving as .xlsx puts back, and what it loses.
    pub kept: Arc<Kept>,
    /// The .xlsx file held open, which the kept parts are copied from
    /// (`None`: they are in `kept`).
    pub source: Option<Arc<Source>>,
    /// The history's change count when it was last saved or opened.
    pub saved_changes: u64,
    /// The change count of the last AutoRecover copy.
    pub autosaved_changes: u64,
    /// Opened from an AutoRecover copy: unsaved until saved.
    pub recovered: bool,
    /// The user agreed to save without what `kept.lost` lists.
    pub lost_accepted: bool,
    /// The user agreed to save this workbook as CSV.
    pub csv_accepted: bool,
}

impl Document {
    /// A new, empty workbook.
    pub fn new_book() -> Document {
        Document {
            path: None,
            name: "Book1".to_owned(),
            format: FileFormat::Xlsx,
            kept: Arc::new(Kept::default()),
            source: None,
            saved_changes: 0,
            autosaved_changes: 0,
            recovered: false,
            lost_accepted: false,
            csv_accepted: false,
        }
    }
}

/// Where a finished export goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    /// The user's file.
    File(PathBuf),
    /// The AutoRecover copy.
    Recovery,
}

/// What the engine exported, for the view to write on a worker thread
/// and answer with [`crate::editing::Input::Written`].
#[derive(Debug)]
pub struct FileTask {
    pub target: WriteTarget,
    pub format: FileFormat,
    pub exported: Exported,
    pub kept: Arc<Kept>,
    pub source: Option<Arc<Source>>,
    /// The change count the bytes hold.
    pub changes: u64,
}

/// An export the engine is doing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Exporting {
    target: WriteTarget,
    format: FileFormat,
    changes: u64,
    started: Instant,
}

/// How the last save went, for the view's Save flows to wait on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SaveState {
    #[default]
    Idle,
    Running,
    /// `Err("")`: stopped without a message of its own (the edit in
    /// progress didn't commit; that showed its own dialog).
    Done(Result<(), String>),
}

/// What Save needs before it can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveTarget {
    /// Ask with the save dialog, suggesting this file name (and folder).
    Ask {
        file_name: String,
        folder: Option<PathBuf>,
    },
    /// Save to the file it came from.
    Path(PathBuf, FileFormat),
}

/// A file read on a worker thread, for [`crate::editing::Input::Opened`].
pub struct OpenedFile {
    pub opened: Opened,
    pub path: PathBuf,
    /// Opened from an AutoRecover copy of this workbook.
    pub recovered_name: Option<String>,
}

impl fmt::Debug for OpenedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenedFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// A value handed through [`crate::editing::Input`], which must be
/// `Clone` and `PartialEq`: the first to take it gets it.
pub struct Handoff<T>(Rc<RefCell<Option<T>>>);

impl<T> Handoff<T> {
    pub fn new(value: T) -> Self {
        Self(Rc::new(RefCell::new(Some(value))))
    }

    pub fn take(&self) -> Option<T> {
        self.0.borrow_mut().take()
    }
}

impl<T> Clone for Handoff<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Handoff<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> fmt::Debug for Handoff<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Handoff(..)")
    }
}

impl GridModel {
    /// The window's title: "Budget - Selegrid".
    pub fn title(&self) -> String {
        format!("{} - {APP_NAME}", self.doc.name)
    }

    /// Whether closing would lose changes.
    pub fn is_dirty(&self) -> bool {
        self.doc.recovered || self.changes() != self.doc.saved_changes
    }

    /// Whether the AutoRecover copy is behind the workbook, and the user
    /// has paused long enough for it: input waits while the engine
    /// exports, which takes seconds on a big workbook (then the pause must
    /// be longer).
    pub fn needs_autosave(&self) -> bool {
        let pause = if self.slow_export {
            AUTOSAVE_PAUSE_SLOW
        } else {
            AUTOSAVE_PAUSE
        };
        self.is_dirty()
            && self.changes() != self.doc.autosaved_changes
            && self.editor.is_none()
            && !self.is_busy()
            && self.last_input.elapsed() >= pause
    }

    /// Where Save (`save_as`: Save As) writes.
    pub fn save_target(&self, save_as: bool) -> SaveTarget {
        match &self.doc.path {
            Some(path) if !save_as => SaveTarget::Path(path.clone(), self.doc.format),
            path => SaveTarget::Ask {
                file_name: format!(
                    "{}.{}",
                    self.doc.name,
                    if save_as {
                        self.doc.format.extension()
                    } else {
                        "xlsx"
                    }
                ),
                folder: path.as_ref().and_then(|p| p.parent()).map(Path::to_owned),
            },
        }
    }

    /// The format to write `path` in: by its extension; the file's own
    /// CSV encoding and delimiter when it is the CSV file it came from.
    pub fn format_for(&self, path: &Path) -> FileFormat {
        let by_name = FileFormat::from_path(path).unwrap_or(FileFormat::Xlsx);
        match (by_name, self.doc.format) {
            (FileFormat::Csv(_), own @ FileFormat::Csv(_)) => own,
            (format, _) => format,
        }
    }

    /// What saving as `format` loses that the user hasn't agreed to yet:
    /// for .xlsx, what IronCalc can't keep; for CSV, everything but the
    /// active sheet's values. Empty: save without asking.
    pub fn save_warnings(&self, format: FileFormat) -> Vec<String> {
        match format {
            FileFormat::Xlsx if !self.doc.lost_accepted => self.doc.kept.lost.clone(),
            FileFormat::Csv(_) if !self.doc.csv_accepted => {
                vec![
                    "Only the active sheet's values are saved: formulas, formatting, column widths, pictures and other sheets are lost."
                        .to_owned(),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// The user agreed to lose what [`Self::save_warnings`] listed.
    pub fn accept_warnings(&mut self, format: FileFormat) {
        match format {
            FileFormat::Xlsx => self.doc.lost_accepted = true,
            FileFormat::Csv(_) => self.doc.csv_accepted = true,
        }
    }

    /// Save: commits the edit in progress, then has the engine export
    /// (with a recalculation first if needed) on a worker thread.
    pub(crate) fn start_save(&mut self, path: PathBuf, format: FileFormat) {
        if self.editor.is_some() && !self.commit_for_save() {
            self.save_state = SaveState::Done(Err(String::new()));
            return;
        }
        self.saving = Some(display_name(&path));
        if self.workbook.is_calculating() {
            // The commit started a recalculation: save once it is back.
            self.queue
                .push_front(crate::editing::Input::Save { path, format });
            return;
        }
        self.start_export(WriteTarget::File(path), format);
    }

    /// An AutoRecover copy (as .xlsx, with what was kept), if one is due.
    pub(crate) fn start_autosave(&mut self) {
        if self.needs_autosave() {
            self.start_export(WriteTarget::Recovery, FileFormat::Xlsx);
        }
    }

    /// The app is being ended (Windows shuts down, an installer closes it):
    /// what to write as the recovery copy, made here and now. `None` when the
    /// last copy is up to date or the engine is out (that one then stays).
    pub fn last_copy(&mut self) -> Option<FileTask> {
        if !self.is_dirty() || self.changes() == self.doc.autosaved_changes || self.is_busy() {
            return None;
        }
        self.start_export(WriteTarget::Recovery, FileFormat::Xlsx);
        let done = self.take_job()?.run();
        self.finish_recalc(done);
        self.take_file_task()
    }

    fn start_export(&mut self, target: WriteTarget, format: FileFormat) {
        let exporter = fs_io::exporter_showing(format, self.views_to_save());
        self.freeze_view();
        let Some(job) = self.workbook.start_export(Box::new(exporter)) else {
            let busy = Err("The workbook is busy; try saving again in a moment.".to_owned());
            let changes = self.changes();
            self.written(&target, format, busy, changes);
            return;
        };
        self.exporting = Some(Exporting {
            target,
            format,
            changes: self.changes(),
            started: Instant::now(),
        });
        self.send_job(job);
    }

    /// The engine finished an export: the view writes it.
    pub(crate) fn exported(&mut self, result: Result<Exported, String>) {
        let Some(export) = self.exporting.take() else {
            return;
        };
        self.slow_export = export.started.elapsed() > SLOW_EXPORT;
        match result {
            Ok(exported) => {
                self.file_task = Some(FileTask {
                    target: export.target,
                    format: export.format,
                    exported,
                    kept: self.doc.kept.clone(),
                    source: self.doc.source.clone(),
                    changes: export.changes,
                });
            }
            Err(why) => self.written(&export.target, export.format, Err(why), export.changes),
        }
    }

    /// The bytes for the view to write, if an export finished.
    pub fn take_file_task(&mut self) -> Option<FileTask> {
        self.file_task.take()
    }

    /// The view wrote (or failed to write) a [`FileTask`].
    pub(crate) fn written(
        &mut self,
        target: &WriteTarget,
        format: FileFormat,
        result: Result<(), String>,
        changes: u64,
    ) {
        match target {
            WriteTarget::Recovery => match result {
                Ok(()) => self.doc.autosaved_changes = changes,
                Err(why) => log::warn!("AutoRecover failed: {why}"),
            },
            WriteTarget::File(path) => {
                self.saving = None;
                if let Err(why) = &result {
                    self.alerts.push_back(Alert::SaveFailed(why.clone()));
                } else {
                    let had_kept_lost = matches!(format, FileFormat::Xlsx);
                    self.doc.path = Some(path.clone());
                    self.doc.name = fs_io::workbook_name(path);
                    self.doc.format = format;
                    self.doc.saved_changes = changes;
                    self.doc.recovered = false;
                    if had_kept_lost {
                        // What was lost is gone from the file now.
                        let mut kept = (*self.doc.kept).clone();
                        kept.lost.clear();
                        self.doc.kept = Arc::new(kept);
                    }
                }
                self.save_state = SaveState::Done(result);
            }
        }
    }

    /// Replaces the workbook with a file read on a worker thread.
    pub(crate) fn open_file(&mut self, file: OpenedFile) {
        let OpenedFile {
            opened,
            path,
            recovered_name,
        } = file;
        let Opened {
            engine,
            format,
            kept,
            active_sheet,
            notes,
            source,
        } = opened;
        let recalc = kept.recalc_on_load;
        self.replace(Workbook::from_engine(Box::new(engine)), active_sheet);
        self.doc = match recovered_name {
            Some(name) => Document {
                name,
                recovered: true,
                kept: Arc::new(kept),
                source: source.map(Arc::new),
                ..Document::new_book()
            },
            None => Document {
                name: fs_io::workbook_name(&path),
                path: Some(path),
                format,
                kept: Arc::new(kept),
                source: source.map(Arc::new),
                ..Document::new_book()
            },
        };
        if !notes.is_empty() {
            self.message = Some(notes.join(" "));
        }
        if recalc {
            self.workbook.mark_dirty();
            self.recalc();
        }
    }

    /// File > New: an empty workbook in place of this one.
    pub(crate) fn new_workbook(&mut self) {
        match Workbook::new_empty() {
            Ok(workbook) => {
                self.replace(workbook, 0);
                self.doc = Document::new_book();
            }
            Err(err) => self.alerts.push_back(Alert::Failed(err.to_string())),
        }
    }

    /// Starts over on `workbook`, keeping the view's size and measurer.
    fn replace(&mut self, workbook: Workbook, sheet: u32) {
        let ((width, height), ratio) = (self.screen, self.ratio);
        let stats = self.stats.take();
        let alerts = std::mem::take(&mut self.alerts);
        let pictures = self.pictures.shown;
        *self = GridModel::new(workbook, sheet, self.measure);
        self.ratio = ratio;
        self.resize(width, height);
        self.stats = stats;
        self.alerts = alerts;
        self.pictures.shown = pictures;
    }

    /// The status bar's word on file work: "Saving Budget.xlsx...".
    pub(crate) fn file_status(&self) -> Option<String> {
        self.saving.as_ref().map(|name| format!("Saving {name}..."))
    }
}

/// The file name of `path`, as dialogs and the status bar show it.
pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::{EditKey, Input};
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::Advance;

    fn fake_measure(_font: &str, text: &str) -> f64 {
        7.0 * text.chars().count() as f64
    }

    fn model() -> GridModel {
        let wb = match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        };
        let mut m = GridModel::new(wb, 0, fake_measure);
        m.input(Input::Resize(800.0, 600.0));
        m
    }

    fn settle(m: &mut GridModel) {
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn typed(m: &mut GridModel, text: &str) {
        m.input(Input::Type(text.to_owned()));
        m.input(Input::EditKey(EditKey::Commit(Advance::Down)));
        settle(m);
    }

    /// The bytes of an exported file (as the view would write them).
    fn bytes_of(task: FileTask) -> Vec<u8> {
        match task.exported {
            Exported::Bytes(bytes) => bytes,
            exported => match fs_io::xlsx_bytes(exported, &task.kept, None) {
                Ok(bytes) => bytes,
                Err(err) => panic!("{err}"),
            },
        }
    }

    /// Runs the save the view would: export, then "write" (keeping bytes).
    fn save(m: &mut GridModel, path: &str) -> Vec<u8> {
        let path = PathBuf::from(path);
        let format = m.format_for(&path);
        m.input(Input::Save { path, format });
        settle(m);
        let Some(task) = m.take_file_task() else {
            panic!("no file task: {:?}", m.save_state);
        };
        m.input(Input::Written {
            target: task.target.clone(),
            format: task.format,
            result: Ok(()),
            changes: task.changes,
        });
        bytes_of(task)
    }

    #[test]
    fn a_new_book_saves_as_xlsx_and_stops_being_dirty() {
        let mut m = model();
        assert_eq!(m.title(), "Book1 - Selegrid");
        assert!(!m.is_dirty());
        typed(&mut m, "=6*7");
        assert!(m.is_dirty());
        assert_eq!(
            m.save_target(false),
            SaveTarget::Ask {
                file_name: "Book1.xlsx".to_owned(),
                folder: None
            }
        );
        let bytes = save(&mut m, r"C:\files\Budget.xlsx");
        assert_eq!(m.save_state, SaveState::Done(Ok(())));
        assert!(!m.is_dirty());
        assert_eq!(m.title(), "Budget - Selegrid");
        assert_eq!(
            m.save_target(false),
            SaveTarget::Path(PathBuf::from(r"C:\files\Budget.xlsx"), FileFormat::Xlsx)
        );
        let back = match IronCalcEngine::from_xlsx(&bytes, "Budget") {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(back.display_value(0, 1, 1), Ok("42".to_owned()));
        // Undo after saving is a change again.
        m.input(Input::Key(
            crate::model::GridKey::Undo,
            crate::model::Mods::default(),
        ));
        settle(&mut m);
        assert!(m.is_dirty());
    }

    #[test]
    fn save_commits_the_edit_in_progress() {
        let mut m = model();
        m.input(Input::Type("typed".to_owned()));
        let bytes = save(&mut m, r"C:\x\a.csv");
        assert_eq!(String::from_utf8_lossy(&bytes), "\u{feff}typed\r\n");
        assert!(m.editor.is_none());
        // A formula that doesn't parse stops the save, with its own dialog.
        m.input(Input::Type("=1+".to_owned()));
        m.input(Input::Save {
            path: PathBuf::from(r"C:\x\a.xlsx"),
            format: FileFormat::Xlsx,
        });
        assert_eq!(m.save_state, SaveState::Done(Err(String::new())));
        assert_eq!(m.alerts.pop_front(), Some(Alert::FormulaProblem));
        assert!(m.take_file_task().is_none());
    }

    #[test]
    fn warns_once_about_what_a_format_loses() {
        let mut m = model();
        let csv = m.format_for(Path::new("a.csv"));
        assert_eq!(m.save_warnings(csv).len(), 1);
        m.accept_warnings(csv);
        assert!(m.save_warnings(csv).is_empty());
        assert!(m.save_warnings(FileFormat::Xlsx).is_empty(), "nothing lost");
        let mut kept = Kept::default();
        kept.lost.push("PivotTables".to_owned());
        m.doc.kept = Arc::new(kept);
        assert_eq!(
            m.save_warnings(FileFormat::Xlsx),
            vec!["PivotTables".to_owned()]
        );
        m.accept_warnings(FileFormat::Xlsx);
        assert!(m.save_warnings(FileFormat::Xlsx).is_empty());
    }

    #[test]
    fn a_failed_write_keeps_the_workbook_dirty() {
        let mut m = model();
        typed(&mut m, "1");
        m.input(Input::Save {
            path: PathBuf::from(r"C:\x\a.xlsx"),
            format: FileFormat::Xlsx,
        });
        settle(&mut m);
        let task = m.take_file_task();
        assert!(task.is_some());
        assert_eq!(m.file_status().as_deref(), Some("Saving a.xlsx..."));
        m.input(Input::Written {
            target: WriteTarget::File(PathBuf::from(r"C:\x\a.xlsx")),
            format: FileFormat::Xlsx,
            result: Err("disk full".to_owned()),
            changes: 1,
        });
        assert!(m.is_dirty());
        assert_eq!(
            m.alerts.pop_front(),
            Some(Alert::SaveFailed("disk full".to_owned()))
        );
        assert_eq!(m.title(), "Book1 - Selegrid");
        assert_eq!(m.file_status(), None);
    }

    #[test]
    fn edits_during_a_save_stay_unsaved() {
        let mut m = model();
        typed(&mut m, "1");
        m.input(Input::Save {
            path: PathBuf::from(r"C:\x\a.xlsx"),
            format: FileFormat::Xlsx,
        });
        settle(&mut m);
        let task = m.take_file_task();
        typed(&mut m, "2");
        if let Some(task) = task {
            m.input(Input::Written {
                target: task.target,
                format: task.format,
                result: Ok(()),
                changes: task.changes,
            });
        }
        assert!(m.is_dirty());
    }

    #[test]
    fn being_ended_leaves_a_copy_of_what_is_unsaved() {
        let mut m = model();
        assert!(m.last_copy().is_none(), "nothing to lose");
        typed(&mut m, "1");
        let Some(task) = m.last_copy() else {
            panic!("no copy");
        };
        assert_eq!(task.target, WriteTarget::Recovery);
        assert!(!bytes_of(task).is_empty());
        assert!(m.is_dirty());
    }

    #[test]
    fn autosave_only_when_behind() {
        let mut m = model();
        assert!(!m.needs_autosave());
        typed(&mut m, "1");
        assert!(!m.needs_autosave(), "the user is still typing");
        let ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs));
        m.last_input = ago(10).unwrap_or_else(Instant::now);
        assert!(m.needs_autosave());
        // After a slow export, a longer pause.
        m.slow_export = true;
        assert!(!m.needs_autosave());
        m.last_input = ago(60).unwrap_or_else(Instant::now);
        assert!(m.needs_autosave());
        m.input(Input::Autosave);
        settle(&mut m);
        let Some(task) = m.take_file_task() else {
            panic!("no AutoRecover copy");
        };
        assert_eq!(task.target, WriteTarget::Recovery);
        m.input(Input::Written {
            target: task.target,
            format: task.format,
            result: Ok(()),
            changes: task.changes,
        });
        assert!(!m.needs_autosave());
        assert!(m.is_dirty(), "a recovery copy isn't a save");
    }

    #[test]
    fn opening_replaces_the_workbook_and_new_starts_over() {
        let mut m = model();
        typed(&mut m, "old");
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(engine.set_input(0, 1, 1, "=2+3"), Ok(()));
        let mut kept = Kept::default();
        kept.recalc_on_load = true;
        let file = OpenedFile {
            opened: Opened {
                engine,
                format: FileFormat::Xlsx,
                kept,
                active_sheet: 0,
                notes: vec!["3 values were left out.".to_owned()],
                source: None,
            },
            path: PathBuf::from(r"C:\x\Sales.xlsx"),
            recovered_name: None,
        };
        m.input(Input::Opened(Handoff::new(file)));
        settle(&mut m);
        assert_eq!(m.title(), "Sales - Selegrid");
        assert!(!m.is_dirty());
        assert_eq!(m.history.undo_label(), None);
        assert_eq!(
            m.workbook.engine().display_value(0, 1, 1),
            Ok("5".to_owned()),
            "recalculated on load"
        );
        assert!(m.status().contains("3 values were left out."));
        m.input(Input::NewWorkbook);
        assert_eq!(m.title(), "Book1 - Selegrid");
        assert_eq!(
            m.workbook.engine().display_value(0, 1, 1),
            Ok(String::new())
        );
    }

    #[test]
    fn a_recovered_workbook_is_unsaved_and_asks_where_to_save() {
        let mut m = model();
        let engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let file = OpenedFile {
            opened: Opened {
                engine,
                format: FileFormat::Xlsx,
                kept: Kept::default(),
                active_sheet: 0,
                notes: Vec::new(),
                source: None,
            },
            path: PathBuf::from(r"C:\recovery\1.xlsx"),
            recovered_name: Some("Budget".to_owned()),
        };
        m.input(Input::Opened(Handoff::new(file)));
        assert!(m.is_dirty());
        assert_eq!(m.title(), "Budget - Selegrid");
        assert!(matches!(m.save_target(false), SaveTarget::Ask { .. }));
    }

    #[test]
    fn opening_waits_for_a_running_recalculation() {
        let mut m = model();
        typed(&mut m, "1");
        m.input(Input::Type("=A1+1".to_owned()));
        m.input(Input::EditKey(EditKey::Commit(Advance::Down)));
        // The engine may be out: the opened file waits for it.
        let job = m.take_job();
        let engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let file = OpenedFile {
            opened: Opened {
                engine,
                format: FileFormat::Xlsx,
                kept: Kept::default(),
                active_sheet: 0,
                notes: Vec::new(),
                source: None,
            },
            path: PathBuf::from(r"C:\x\B.xlsx"),
            recovered_name: None,
        };
        m.input(Input::Opened(Handoff::new(file)));
        if let Some(job) = job {
            assert_eq!(m.title(), "Book1 - Selegrid", "still waiting");
            m.finish_recalc(job.run());
        }
        settle(&mut m);
        assert_eq!(m.title(), "B - Selegrid");
        assert!(!m.workbook.is_calculating());
    }
}
