//! Editing cells and recalculating, on top of [`GridModel`]: every input
//! from the view comes through [`GridModel::input`], which holds it back
//! while the engine recalculates on a worker thread and replays it after,
//! in order; the cell editor's keys and commits; the name box; and the
//! dialogs to show. Plain Rust, tested without a window.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fs_calc::style::FormatChange;
use fs_calc::{CellArea, ForeignBlock};
use fs_core::clipboard::PasteRefused;
use fs_core::filter::visible_parts;
use fs_core::format::{FormatCells, Formatting, MergeKind};

use crate::clipboard::PasteSpecial;
use crate::formatting::FormatAction;
use crate::sheets::{FindAction, LineAction, SheetAction};
use crate::shortcuts::{QuickKey, SelectMode};
use crate::view::ViewAction;
use fs_core::find::FindOptions;
use fs_io::FileFormat;

use crate::chart_edit::{ChartAction, ChartPage};
use crate::data::DataAction;
use crate::document::{APP_NAME, Handoff, OpenedFile, WriteTarget};
use fs_core::navigation::{self, Direction, NavKey, SheetData};
use fs_core::{
    Advance, CellEditor, CellRange, CellRef, RecalcDone, RecalcJob, RecalcOutcome, SetCells,
};
use fs_render::Hit;
use fs_render::scene::{DEFAULT_FONT_SIZE, line_height};

use crate::model::{Drag, GridKey, GridModel, Mods, Shown};

/// Recalculations last measured faster than this run on the UI thread, so
/// no frame shows old values; slower ones go to a worker thread.
pub const INLINE_RECALC: Duration = Duration::from_millis(8);

/// The status bar says "Calculating..." once a recalculation takes this
/// long.
pub const CALCULATING_HINT: Duration = Duration::from_millis(200);

/// The most cells Ctrl+Enter fills: shifting a formula for each cell costs
/// about 6 µs on the UI thread, so 100,000 cells take 0.6 s (`fill_cost`).
pub const MAX_FILL_CELLS: u64 = 100_000;

/// The in-cell editor's text sits this far from the cell's left edge, as
/// the grid draws it.
const EDITOR_PADDING: f64 = 3.0;

/// The height of a line of text in the cell font.
pub const LINE_HEIGHT: f64 = 20.0;

/// Something the view heard.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// The grid's size.
    Resize(f64, f64),
    /// A wheel or touchpad scroll by (`dx`, `dy`) with the pointer at
    /// (`x`, `y`).
    Wheel {
        dx: f64,
        dy: f64,
        x: f64,
        y: f64,
    },
    Press {
        x: f64,
        y: f64,
        mods: Mods,
        clicks: u32,
    },
    DragTo(f64, f64),
    PointerLeft(f64, f64),
    Release(f64, f64),
    /// A frame of a drag's auto-scroll, `dt` seconds.
    AutoScroll(f64),
    Key(GridKey, Mods),
    ToggleFreeze,
    /// Zoom, gridlines, headings, ...
    View(ViewAction),
    /// Characters typed on the grid (not in a text box).
    Type(String),
    EditKey(EditKey),
    /// The text of the in-cell editor or the formula bar changed.
    EditorText {
        text: String,
    },
    /// Their selection moved (characters).
    EditorSelection {
        anchor: usize,
        caret: usize,
    },
    /// The keyboard focus went into the formula bar (true) or the in-cell
    /// editor.
    EditorFocus {
        formula_bar: bool,
    },
    /// Return in the name box.
    NameBox(String),
    /// Save to `path` (the view asked where and warned already).
    Save {
        path: PathBuf,
        format: FileFormat,
    },
    /// Make the AutoRecover copy if it is behind.
    Autosave,
    /// The view wrote an export (or failed to).
    Written {
        target: WriteTarget,
        format: FileFormat,
        result: Result<(), String>,
        changes: u64,
    },
    /// A file was read: it replaces the workbook.
    Opened(Handoff<OpenedFile>),
    /// Opening a file failed (the message is for the user).
    OpenFailed(String),
    /// File > New.
    NewWorkbook,
    /// A formatting button or shortcut.
    Format(FormatAction),
    /// A ribbon command with no older input of its own.
    Action(crate::actions::Action),
    /// Ctrl+C, or Ctrl+X (`cut`).
    Copy {
        cut: bool,
    },
    /// Ctrl+V or Paste Special; `ours`: the clipboard holds our last copy.
    Paste {
        special: PasteSpecial,
        ours: bool,
    },
    /// What another program copied, read off the clipboard.
    PasteForeign {
        block: Arc<ForeignBlock>,
        special: PasteSpecial,
    },
    /// Copy `id` is on the clipboard (its sequence number), or not.
    ClipboardWritten {
        id: u64,
        result: Result<u32, String>,
    },
    /// Images read by a worker, to put on the sheet.
    InsertPictures(Handoff<crate::pictures::Inserts>),
    /// A command for the selected pictures.
    Picture(crate::pictures::PictureAction),
    /// Inserts a chart, or a command for the selected one.
    Chart(crate::chart_edit::ChartAction),
    /// A sheet tab's command, or Ctrl+Page Up / Page Down.
    Sheet(SheetAction),
    /// Insert, delete, hide or unhide the selected rows or columns.
    Lines(LineAction),
    /// A command of the Data tab.
    Data(DataAction),
    /// One of Excel's keys that are no button.
    Quick(QuickKey),
    /// A command of the Page Layout tab, or the Page Setup window's OK.
    Page(crate::printing::setup::PageAction),
    /// Work for the engine on its worker (pages to print); what it finds
    /// out it hands over itself.
    Engine(Handoff<fs_core::Task>),
    /// Find and Replace.
    Find {
        options: FindOptions,
        action: FindAction,
    },
}

impl Input {
    /// Whether it ends the edit (the editor hides until it is replayed).
    fn ends_edit(&self) -> bool {
        matches!(
            self,
            Input::EditKey(EditKey::Commit(_) | EditKey::Fill | EditKey::Accept | EditKey::Cancel)
        )
    }

    /// Whether it goes through at once, even while the engine is out or
    /// input waits: it touches no cell, or must not wait behind input
    /// typed for the workbook it replaces.
    fn skips_the_queue(&self) -> bool {
        matches!(
            self,
            Input::Resize(..)
                | Input::Written { .. }
                | Input::Opened(_)
                | Input::OpenFailed(_)
                | Input::ClipboardWritten { .. }
        )
    }
}

/// A key while a cell is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    /// Enter, Shift+Enter, Tab, Shift+Tab: commits and moves.
    Commit(Advance),
    /// Ctrl+Enter: commits into every selected cell.
    Fill,
    /// The formula bar's check mark: commits and stays.
    Accept,
    /// Escape.
    Cancel,
    /// Alt+Enter: a line break.
    NewLine,
    /// An arrow (with Shift) in Enter or Point mode.
    Arrow(Direction, bool),
    /// F4.
    CycleReference,
    /// F2.
    ToggleMode,
    /// Ctrl+Delete: the selected text, or the rest of the line.
    DeleteToEnd,
}

/// A question and what each answer does.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub title: String,
    pub text: String,
    /// The answers' names; the last one is what Enter gives.
    pub answers: Vec<(&'static str, Input)>,
    /// The one Escape gives too.
    pub otherwise: (&'static str, Option<Input>),
}

/// A message for the view to show in a dialog, as Excel does.
#[derive(Debug, Clone, PartialEq)]
pub enum Alert {
    /// A formula that doesn't parse; editing goes on.
    FormulaProblem,
    /// The name box got something that is no reference.
    InvalidReference,
    /// A new circular reference.
    Circular,
    /// The engine failed.
    Failed(String),
    /// Saving failed.
    SaveFailed(String),
    /// Opening a file failed.
    OpenFailed(String),
    /// Merging would keep only the upper-left value: OK merges.
    MergeLosesValues(MergeKind),
    /// A paste or fill that can't be made.
    Paste(PasteRefused),
    /// Deleting a sheet with something on it: Delete deletes.
    DeleteSheet { index: u32, name: String },
    /// Something Excel refuses, in its words.
    Refused(String),
    /// A message (Find's).
    Info(String),
    /// One column selected beside data: sort all of it, or only that?
    /// `descending`: `None` for the Sort window.
    SortExpand {
        selected: CellRange,
        expanded: CellRange,
        descending: Option<bool>,
    },
    /// Data validation's questions.
    Ask(Box<Ask>),
}

impl Alert {
    /// The dialog's text (Excel's wording).
    pub fn text(&self) -> (String, String) {
        match self {
            Alert::FormulaProblem => (
                "There's a problem with this formula.".to_owned(),
                format!(
                    "Not trying to type a formula? When the first character is an equal (=) \
                     sign, {APP_NAME} thinks it is a formula. To get around this, type an \
                     apostrophe (') first."
                ),
            ),
            Alert::InvalidReference => ("Reference isn't valid.".to_owned(), String::new()),
            Alert::Circular => (
                "Circular reference".to_owned(),
                "There are one or more circular references where a formula refers to its own \
                 cell either directly or indirectly. This might cause them to calculate \
                 incorrectly. Try removing or changing these references, or moving the formulas \
                 to different cells."
                    .to_owned(),
            ),
            Alert::Failed(why) => (format!("{APP_NAME} couldn't recalculate"), why.clone()),
            Alert::SaveFailed(why) => (format!("{APP_NAME} couldn't save the file"), why.clone()),
            Alert::OpenFailed(why) => (format!("{APP_NAME} couldn't open the file"), why.clone()),
            Alert::MergeLosesValues(_) => (
                "Merging cells only keeps the upper-left value and discards other values."
                    .to_owned(),
                String::new(),
            ),
            Alert::Paste(why) => (why.message().to_owned(), String::new()),
            Alert::DeleteSheet { name, .. } => (
                "Delete sheet".to_owned(),
                format!(
                    "The sheet \"{name}\" and everything on it will be deleted. You can undo this with Ctrl+Z. Do you want to continue?"
                ),
            ),
            Alert::Refused(why) | Alert::Info(why) => (APP_NAME.to_owned(), why.clone()),
            // The view shows its own title.
            Alert::Ask(ask) => (String::new(), ask.text.clone()),
            Alert::SortExpand { .. } => (
                "Sort Warning".to_owned(),
                format!(
                    "{APP_NAME} found data next to your selection. Since you have not selected \
                     this data, it will not be sorted. What do you want to do?"
                ),
            ),
        }
    }
}

/// How a commit moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Commit {
    /// Enter, Tab and their Shift forms.
    Advance(Advance),
    /// An arrow in Enter mode: commits and moves (Shift: extends).
    Arrow(Direction, bool),
    /// Ctrl+Enter.
    Fill,
    /// A click elsewhere.
    Stay,
}

/// Where the in-cell editor goes, in grid view points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl GridModel {
    /// Takes in what the view heard. While the engine recalculates (or
    /// held input waits), input waits too, except a resize.
    pub fn input(&mut self, input: Input) {
        if !matches!(
            input,
            Input::Autosave | Input::Written { .. } | Input::Resize(..)
        ) {
            self.last_input = Instant::now();
        }
        if self.editor.is_none() {
            // The text boxes hold nothing while nothing is edited.
            self.box_seen.clear();
            self.box_behind = false;
        }
        if input.skips_the_queue() || !self.is_busy() {
            self.dispatch(input);
            return;
        }
        if input.ends_edit() {
            self.hide_editor = true;
        }
        if let (Input::DragTo(..), Some(last @ Input::DragTo(..))) = (&input, self.queue.back_mut())
        {
            *last = input;
            return;
        }
        self.queue.push_back(input);
    }

    /// Whether the mouse button is down on the grid, a press that waits
    /// included: its release must wait behind it, or the drag never ends.
    pub fn is_pressed(&self) -> bool {
        let waiting = self.queue.iter().rev().find_map(|i| match i {
            Input::Press { .. } => Some(true),
            Input::Release(..) => Some(false),
            _ => None,
        });
        waiting.unwrap_or(self.drag.is_some())
    }

    /// The engine is out recalculating, input waits for it, or a file is
    /// being opened.
    pub fn is_busy(&self) -> bool {
        self.workbook.is_calculating() || !self.queue.is_empty() || self.opening.is_some()
    }

    fn dispatch(&mut self, input: Input) {
        // A commit it makes may have to be checked on the worker first; then
        // it is taken in again after that. Keys that commit aren't: how they
        // go on is kept with the entry.
        let again = match &input {
            Input::EditKey(_) | Input::Key(..) => None,
            _ => self.editor.is_some().then(|| input.clone()),
        };
        self.take_in(input);
        if std::mem::take(&mut self.entry_out)
            && let Some(input) = again
        {
            self.queue.push_front(input);
        }
    }

    fn take_in(&mut self, input: Input) {
        self.remember_action(&input);
        match input {
            Input::Resize(w, h) => self.resize(w, h),
            Input::Wheel { dx, dy, x, y } => {
                if self.scroll_by(dx, dy) && self.drag.is_some() {
                    // A drag goes on extending under the pointer.
                    self.drag_to(x, y);
                }
            }
            Input::Press { x, y, mods, clicks } => self.press_cell(x, y, mods, clicks),
            Input::DragTo(x, y) => self.drag_to(x, y),
            Input::PointerLeft(x, y) => self.pointer_left(x, y),
            Input::Release(x, y) => self.release(x, y),
            Input::AutoScroll(dt) => {
                self.auto_scroll(dt);
            }
            Input::Key(key, mods) => {
                if self.editor.is_some() {
                    // Pressed on the grid while input waited, before the
                    // typing ahead of it had opened the editor (replay):
                    // it acts on the edit, as it would have.
                    self.key_while_editing(key, mods);
                } else {
                    self.key(key, mods);
                }
            }
            Input::ToggleFreeze => self.toggle_freeze(),
            Input::View(action) => self.view_action(action),
            Input::Format(action) => self.format_action(action),
            // Typing does nothing while a picture is selected, as in Excel.
            Input::Type(_) if self.has_picked_pictures() && self.editor.is_none() => {}
            Input::Type(text) => self.type_text(&text),
            Input::EditKey(key) => self.edit_key(key),
            Input::EditorText { text } => {
                let seen = std::mem::replace(&mut self.box_seen, text.clone());
                let behind = self.box_behind;
                // The box has caught up once it reports the editor's text or
                // a change of it; anything else is the box's own old text.
                self.box_behind = behind
                    && self
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.text() != text && inserted(e.text(), &text).is_none());
                // A text box echoing the text it was given changes nothing.
                if let Some(editor) = &mut self.editor
                    && editor.text() != text
                {
                    // The box took the keyboard before it was given what
                    // typing that waited for a recalculation opened the
                    // editor with: what it reports is its old text plus the
                    // new typing. Add that typing to the editor's text.
                    if behind
                        && inserted(editor.text(), &text).is_none()
                        && let Some(typed) = inserted(&seen, &text)
                    {
                        editor.insert(&typed);
                        self.push += 1;
                        return;
                    }
                    let (anchor, caret) = caret_after_change(editor.text(), &text);
                    editor.text_changed(&text, anchor, caret);
                }
            }
            Input::EditorSelection { anchor, caret } => {
                if let Some(editor) = &mut self.editor {
                    editor.selection_changed(anchor, caret);
                }
            }
            Input::EditorFocus { formula_bar } => match &mut self.editor {
                Some(editor) if editor.in_formula_bar() != formula_bar => {
                    editor.focus_moved(formula_bar);
                }
                Some(_) => {}
                None if formula_bar => self.start_edit(true),
                None => {}
            },
            Input::NameBox(text) => self.go_to(&text),
            Input::Save { path, format } => self.start_save(path, format),
            Input::Autosave => self.start_autosave(),
            Input::Written {
                target,
                format,
                result,
                changes,
            } => self.written(&target, format, result, changes),
            Input::Opened(file) => {
                let Some(file) = file.take() else { return };
                self.opening = None;
                if self.workbook.is_calculating() {
                    // In when the engine is back (`finish_recalc`).
                    self.pending_open = Some(file);
                } else {
                    self.open_file(file);
                }
            }
            Input::OpenFailed(why) => {
                self.opening = None;
                self.alerts.push_back(Alert::OpenFailed(why));
                self.replay_queue();
            }
            Input::NewWorkbook => self.new_workbook(),
            Input::Action(action) => self.action(action),
            Input::Copy { cut } => self.copy(cut),
            Input::Paste { special, ours } => self.paste(special, ours),
            Input::PasteForeign { block, special } => self.paste_foreign(&block, special),
            Input::ClipboardWritten { id, result } => self.clipboard_written(id, result),
            Input::InsertPictures(inserts) => self.insert_pictures(&inserts),
            Input::Picture(action) => self.picture_action(action),
            Input::Chart(action) => self.chart_action(action),
            Input::Sheet(action) => self.sheet_action(action),
            Input::Lines(action) => self.line_action(action),
            Input::Find { options, action } => self.find(&options, action),
            Input::Data(action) => self.data_action(action),
            Input::Quick(key) => self.quick_key(key),
            Input::Page(action) => self.page_action(action),
            Input::Engine(task) => {
                // An entry that is refused drops the task, which says so.
                let done = self.editor.is_none() || self.commit_for_save();
                if self.entry_out {
                    return;
                }
                if let Some(task) = task.take().filter(|_| done) {
                    self.freeze_view();
                    if let Some(job) = self.workbook.start_task(task) {
                        self.send_job(job);
                    }
                }
            }
        }
    }

    /// A grid key that reached an open editor: Enter/Tab commit, arrows
    /// commit or point, F2 switches mode, Backspace deletes. Keys an edit
    /// has no use for are dropped rather than applied behind it.
    fn key_while_editing(&mut self, key: GridKey, mods: Mods) {
        let edit = match key {
            GridKey::Advance(step) => Some(EditKey::Commit(step)),
            GridKey::Nav(NavKey::Arrow(dir)) if !mods.ctrl && !mods.alt => {
                Some(EditKey::Arrow(dir, mods.shift))
            }
            GridKey::StartEdit => Some(EditKey::ToggleMode),
            GridKey::Backspace => {
                if let Some(editor) = &mut self.editor {
                    let (anchor, caret) = editor.selection();
                    let (start, end) = (anchor.min(caret), anchor.max(caret));
                    let start = if start == end {
                        start.saturating_sub(1)
                    } else {
                        start
                    };
                    let text: String = editor
                        .text()
                        .chars()
                        .enumerate()
                        .filter(|(i, _)| *i < start || *i >= end)
                        .map(|(_, c)| c)
                        .collect();
                    editor.text_changed(&text, start, start);
                    self.push += 1;
                }
                None
            }
            _ => None,
        };
        if let Some(edit) = edit {
            self.edit_key(edit);
        }
    }

    /// Commits the edit in progress for a save. Whether it ended.
    pub(crate) fn commit_for_save(&mut self) -> bool {
        self.commit(Commit::Stay)
    }

    // ----- Recalculation -------------------------------------------------

    /// Recalculates: here when the last one was quick, else on a worker
    /// thread (the view takes the job with [`Self::take_job`]).
    pub(crate) fn recalc(&mut self) {
        if self.workbook.is_calculating() {
            // `finish_recalc` starts another for what changed meanwhile.
            return;
        }
        if self.recalc_measured && self.workbook.last_recalc() < INLINE_RECALC {
            let outcome = self.workbook.recalculate();
            self.recalculated(outcome);
            return;
        }
        self.freeze_view();
        if let Some(job) = self.workbook.start_recalc() {
            self.send_job(job);
        }
    }

    /// Keeps what the grid and the formula bar show, for while the engine
    /// is out. Call before taking it out.
    pub(crate) fn freeze_view(&mut self) {
        self.frozen_scene = Some(self.scene());
        self.frozen_content = self.formula_bar_text();
    }

    /// Hands `job` (the engine, out of the workbook) to the view to run on
    /// a worker thread; the grid shows the frozen view until it is back.
    pub(crate) fn send_job(&mut self, job: RecalcJob) {
        self.job = Some(job);
        self.calc_since = Some(Instant::now());
    }

    /// The recalculation for the view to run on a worker thread, if one
    /// is waiting.
    pub fn take_job(&mut self) -> Option<RecalcJob> {
        self.job.take()
    }

    /// A worker thread finished the recalculation: puts the engine back
    /// and replays the input that waited.
    pub fn finish_recalc(&mut self, done: RecalcDone) {
        self.recount();
        let mut outcome = self.workbook.finish_recalc(done);
        self.recalc_measured |= outcome.calculated;
        self.rules_off |= outcome.rules_failed;
        self.calc_since = None;
        self.frozen_scene = None;
        if let Some(edit) = outcome.edit.take() {
            self.edited(edit);
        }
        if let Some(exported) = outcome.exported.take() {
            self.exported(exported);
        }
        if let Some(searched) = outcome.searched.take() {
            self.searched_on_worker(searched);
        }
        self.recalculated(outcome);
        if let Some((cell, breaks)) = self.pending_fit.take() {
            self.after_typing(cell, breaks);
        }
        if let Some(file) = self.pending_open.take() {
            // Input typed for the old workbook goes with it.
            self.queue.clear();
            self.open_file(file);
            return;
        }
        self.replay_queue();
    }

    /// Replays the input that waited, until the engine goes out again.
    pub(crate) fn replay_queue(&mut self) {
        while !self.workbook.is_calculating() && self.opening.is_none() {
            let Some(input) = self.queue.pop_front() else {
                break;
            };
            let opens = self.editor.is_none() && matches!(input, Input::Type(_));
            self.dispatch(input);
            if opens && self.editor.is_some() {
                // Typing that waited opened the editor: its text box gets the
                // keyboard before it gets this text (see `EditorText`).
                self.box_behind = true;
            }
        }
        if self.queue.is_empty() && self.editor.is_none() {
            self.hide_editor = false;
        }
        if !self.workbook.is_calculating() && self.workbook.needs_recalc() {
            self.recalc();
        }
    }

    fn recalculated(&mut self, outcome: RecalcOutcome) {
        if let Some(why) = outcome.failed {
            self.alerts.push_back(Alert::Failed(why));
        }
        if outcome.new_circular.is_some() {
            self.alerts.push_back(Alert::Circular);
        }
    }

    // ----- Starting an edit ----------------------------------------------

    /// Characters typed on the grid: start typing over the active cell
    /// (Enter mode), or go on if the editor hasn't taken the keyboard yet.
    pub(crate) fn type_text(&mut self, text: &str) {
        self.message = None;
        self.navigator.end_mode = false;
        match &mut self.editor {
            Some(editor) => editor.insert(text),
            None => {
                // Typing ends copy mode, as in Excel.
                self.copied = None;
                self.select_mode = SelectMode::Normal;
                let cell = self.selection.active();
                self.editor = Some(CellEditor::typing(cell, text));
                self.reveal(cell);
            }
        }
        self.push += 1;
    }

    /// F2, a double-click, or a click in the formula bar: edits the active
    /// cell's content. F2 while editing switches between Edit and Enter.
    pub(crate) fn start_edit(&mut self, formula_bar: bool) {
        if let Some(editor) = &mut self.editor {
            if !formula_bar {
                editor.toggle_mode();
            }
            return;
        }
        self.message = None;
        self.navigator.end_mode = false;
        self.select_mode = SelectMode::Normal;
        self.unpick_pictures();
        let cell = self.selection.active();
        let content = match self
            .workbook
            .engine()
            .content(self.sheet, cell.row, cell.col)
        {
            Ok(content) => content,
            Err(err) => {
                self.message = Some(format!("Can't edit {cell}: {err}"));
                return;
            }
        };
        self.editor = Some(CellEditor::editing(cell, &content, formula_bar));
        if !formula_bar {
            // In the formula bar the click put the caret where it wanted.
            self.push += 1;
        }
        self.reveal(cell);
    }

    /// What the formula bar shows: the text being edited, else the active
    /// cell's content (as it was, while the engine is out recalculating).
    pub fn formula_bar_text(&self) -> String {
        if let Some(editor) = &self.editor {
            return editor.text().to_owned();
        }
        if self.workbook.is_calculating() {
            return self.frozen_content.clone();
        }
        let cell = self.selection.active();
        self.workbook
            .engine()
            .content(self.sheet, cell.row, cell.col)
            .unwrap_or_default()
    }

    // ----- While editing -------------------------------------------------

    fn edit_key(&mut self, key: EditKey) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match key {
            EditKey::Commit(step) => {
                self.commit(Commit::Advance(step));
            }
            EditKey::Fill => {
                self.commit(Commit::Fill);
            }
            EditKey::Accept => {
                self.commit(Commit::Stay);
            }
            EditKey::Cancel => {
                self.editor = None;
                self.hide_editor = false;
            }
            EditKey::NewLine => {
                editor.insert("\n");
                self.push += 1;
            }
            EditKey::Arrow(dir, shift) => {
                if editor.arrows_point() {
                    // Hidden rows and columns can't be pointed at.
                    let from = editor.pointed().map_or(editor.cell(), |p| p.focus);
                    let data = Shown {
                        sheet: self.workbook.sheet(self.sheet),
                        layout: &self.layout,
                    };
                    let to = navigation::page(from, dir, 1, &data);
                    let by = |to: u32, from: u32| i64::from(to) - i64::from(from);
                    editor.point_by(by(to.row, from.row), by(to.col, from.col), shift);
                    self.push += 1;
                    if let Some(p) = editor.pointed() {
                        self.reveal(p.focus);
                    }
                } else if editor.mode() == fs_core::EditMode::Enter {
                    self.commit(Commit::Arrow(dir, shift));
                }
            }
            EditKey::CycleReference => {
                editor.cycle_reference();
                self.push += 1;
            }
            EditKey::ToggleMode => editor.toggle_mode(),
            EditKey::DeleteToEnd => {
                let (anchor, caret) = editor.selection();
                let chars: Vec<char> = editor.text().chars().collect();
                let start = anchor.min(caret).min(chars.len());
                let end = if anchor == caret {
                    let line = chars[start..].iter().position(|&c| c == '\n');
                    line.map_or(chars.len(), |n| start + n)
                } else {
                    anchor.max(caret).min(chars.len())
                };
                let text: String = chars[..start].iter().chain(&chars[end..]).collect();
                editor.text_changed(&text, start, start);
                self.push += 1;
            }
        }
    }

    /// Puts the editor's text in the cell (or every selected cell) and
    /// moves on. A formula that doesn't parse stays in the editor, with
    /// Excel's message. Whether the edit ended.
    fn commit(&mut self, how: Commit) -> bool {
        let Some(editor) = &self.editor else {
            return true;
        };
        let input = editor.input();
        let cell = editor.cell();
        if editor.is_formula()
            && let Some(why) = self
                .workbook
                .engine()
                .formula_error(self.sheet, cell.row, cell.col, &input)
        {
            log::info!("formula {input:?} rejected: {why}");
            self.alerts.push_back(Alert::FormulaProblem);
            self.hide_editor = false;
            return false;
        }
        if !self.takes_entry(cell, &input, how) {
            return false;
        }
        self.enter(how);
        true
    }

    /// Enters the edit, which was checked, and moves on.
    pub(crate) fn enter(&mut self, how: Commit) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        let (input, cell) = (editor.input(), editor.cell());
        self.hide_editor = false;
        if how == Commit::Fill {
            self.fill(cell, &input);
        } else {
            let current = self
                .workbook
                .engine()
                .content(self.sheet, cell.row, cell.col);
            if current.as_deref() != Ok(input.as_str()) {
                let breaks = input.contains('\n');
                let before = self.history.changes();
                self.run(Box::new(SetCells::typing(
                    self.sheet, cell.row, cell.col, input,
                )));
                if self.history.changes() != before {
                    self.after_typing(cell, breaks);
                }
            }
        }
        match how {
            Commit::Advance(step) => self.advance(step),
            Commit::Arrow(dir, shift) => {
                self.tab_origin = None;
                let data = Shown {
                    sheet: self.workbook.sheet(self.sheet),
                    layout: &self.layout,
                };
                navigation::arrow(&mut self.selection, dir, shift, &data);
            }
            Commit::Fill | Commit::Stay => {}
        }
        let target = if matches!(how, Commit::Arrow(_, true)) {
            self.selection.focus()
        } else {
            self.selection.active()
        };
        self.reveal(target);
    }

    /// After typing into `cell`: text with line breaks (Alt+Enter) turns
    /// Wrap Text on, as in Excel, and the row fits its text unless it has
    /// a height of its own. Both are undone with the typing.
    pub(crate) fn after_typing(&mut self, cell: CellRef, breaks: bool) {
        if self.workbook.is_calculating() {
            self.pending_fit = Some((cell, breaks));
            return;
        }
        if breaks {
            let engine = self.workbook.engine();
            let wraps = engine
                .style_look(engine.style_index(self.sheet, cell.row, cell.col))
                .alignment
                .wrap;
            if !wraps {
                let wrap = FormatCells::new(
                    self.sheet,
                    vec![CellRange::cell(cell)],
                    Formatting::Change(FormatChange::Wrap(true)),
                );
                if let Err(err) = self.history.attach(&mut self.workbook, Box::new(wrap)) {
                    self.message = Some(format!("Wrap Text failed: {err}"));
                }
            }
        }
        self.refit_rows([cell.row]);
    }

    /// Ctrl+Enter: `input`, written for `from`, in every selected cell,
    /// its relative references shifted for each.
    fn fill(&mut self, from: CellRef, input: &str) {
        let ranges = visible_parts(&self.workbook, self.sheet, self.selection.ranges());
        let total: u64 = ranges.iter().map(|r| r.cell_count()).sum();
        if total > MAX_FILL_CELLS {
            self.message = Some(format!(
                "Ctrl+Enter fills at most {MAX_FILL_CELLS} cells; only {from} was filled."
            ));
            self.run(Box::new(SetCells::typing(
                self.sheet,
                from.row,
                from.col,
                input.to_owned(),
            )));
            return;
        }
        // Blocks may overlap: each cell once.
        let mut seen = HashSet::new();
        let mut cells = Vec::new();
        for r in &ranges {
            for row in r.top..=r.bottom {
                for col in r.left..=r.right {
                    if seen.insert((row, col)) {
                        cells.push((row, col));
                    }
                }
            }
        }
        let mut inputs = Vec::with_capacity(cells.len());
        for &(row, col) in &cells {
            let shifted = self.workbook.engine_mut().shift_input(
                self.sheet,
                input,
                (from.row, from.col),
                (row, col),
            );
            inputs.push(shifted.unwrap_or_else(|err| {
                log::warn!("could not shift {input:?} to R{row}C{col}: {err}");
                input.to_owned()
            }));
        }
        self.run(Box::new(SetCells::each(self.sheet, cells, inputs)));
    }

    /// Enter or Tab: the next cell inside the selection. After Tabs from a
    /// single cell, Enter goes to the next row of the column they started
    /// from.
    pub(crate) fn advance(&mut self, step: Advance) {
        let active = self.selection.active();
        let single = self.selection.ranges().len() == 1 && self.selection.last().is_single_cell();
        // Hidden rows are stepped over: typing must not go where it can't
        // be seen.
        let data = Shown {
            sheet: self.workbook.sheet(self.sheet),
            layout: &self.layout,
        };
        match step {
            Advance::Right | Advance::Left if single => {
                self.tab_origin.get_or_insert(active.col);
            }
            Advance::Down if single => {
                if let Some(col) = self.tab_origin.take() {
                    let down = navigation::page(active, Direction::Down, 1, &data);
                    let to = CellRef { col, ..down };
                    self.selection.go_to(to, false, &data.merges());
                    return;
                }
            }
            _ => self.tab_origin = None,
        }
        navigation::advance(&mut self.selection, step, &data);
    }

    /// Delete: clears the contents of the selected cells.
    pub(crate) fn clear_contents(&mut self) {
        let mut seen = HashSet::new();
        let mut cells = Vec::new();
        for r in visible_parts(&self.workbook, self.sheet, self.selection.ranges()) {
            let area = CellArea {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            };
            match self.workbook.engine().filled_cells(self.sheet, area) {
                Ok(found) => cells.extend(found.into_iter().filter(|&c| seen.insert(c))),
                Err(err) => {
                    self.message = Some(format!("Clear failed: {err}"));
                    return;
                }
            }
        }
        if !cells.is_empty() {
            self.run(Box::new(SetCells::clear(self.sheet, cells)));
        }
    }

    // ----- The pointer while editing -------------------------------------

    /// A press on the grid: points while a formula takes a reference,
    /// else commits the edit first; a double-click on a cell edits it.
    fn press_cell(&mut self, x: f64, y: f64, mods: Mods, clicks: u32) {
        let vp = self.fitted_viewport();
        let hit = self.layout.hit(&vp, x, y);
        if let Some(editor) = &mut self.editor {
            if let Hit::Cell { row, col } = hit
                && editor.can_point()
            {
                let cell = CellRef { row, col };
                match editor.pointed() {
                    Some(p) if mods.shift => editor.point_to(p.anchor, cell),
                    _ => editor.point_to(cell, cell),
                }
                self.pointer = (x, y);
                self.drag = Some(Drag::Point);
                self.push += 1;
                return;
            }
            if !self.commit(Commit::Stay) {
                return;
            }
        }
        let on_picture = self.is_on_picture(x, y);
        self.press(x, y, mods, clicks);
        if clicks >= 2 && on_picture && !mods.shift && !mods.ctrl && self.chart_is_editable() {
            self.give_up_picture_drag();
            self.chart_action(ChartAction::Edit(ChartPage::Titles));
        }
        if clicks >= 2
            && !on_picture
            && matches!(hit, Hit::Cell { .. })
            && !mods.shift
            && !mods.ctrl
        {
            self.drag = None;
            self.start_edit(false);
        }
    }

    /// A pointing drag reaches the cell under the pointer.
    pub(crate) fn point_to_pointer(&mut self) {
        let (row, col) = self.cell_at_pointer();
        if let Some(editor) = &mut self.editor
            && let Some(p) = editor.pointed()
        {
            let cell = CellRef { row, col };
            if p.focus != cell {
                editor.point_to(p.anchor, cell);
                self.push += 1;
            }
        }
    }

    // ----- The name box --------------------------------------------------

    /// Return in the name box: selects the cell or range typed.
    fn go_to(&mut self, text: &str) {
        self.go_to_reference(text);
    }

    // ----- Where the editor goes -----------------------------------------

    /// The font the in-cell editor writes with, the edited cell's own as in
    /// Excel: its name, and its size in view points.
    pub fn editor_font(&self) -> (String, f64) {
        let Some(cell) = self.editor.as_ref().map(|e| e.cell()) else {
            return ("Calibri".to_owned(), DEFAULT_FONT_SIZE);
        };
        let engine = self.workbook.engine();
        let look = engine.style_look(engine.style_index(self.sheet, cell.row, cell.col));
        (look.font.name, look.font.size * 4.0 / 3.0)
    }

    /// Where the in-cell editor shows: over the edited cell, wider as its
    /// text grows (up to the view's right edge) and taller with its lines.
    /// Off the view when the cell is scrolled away (it keeps the
    /// keyboard).
    pub fn editor_rect(&self) -> Option<EditorRect> {
        let editor = self.editor.as_ref()?;
        let cell = editor.cell();
        let vp = self.fitted_viewport();
        let shown = |lines: fs_render::Span, i: u32| lines.lines().find(|l| l.index == i).copied();
        let (Some(row), Some(col)) = (
            shown(self.layout.visible_rows(&vp), cell.row),
            shown(self.layout.visible_cols(&vp), cell.col),
        ) else {
            return Some(EditorRect {
                x: -10_000.0,
                y: -10_000.0,
                w: 100.0,
                h: LINE_HEIGHT,
            });
        };
        let (font, size) = self.editor_font();
        let css = format!("{size:.4}px {font:?}");
        let text_w = editor
            .text()
            .split('\n')
            .map(|line| (self.measure)(&css, line))
            .fold(0.0_f64, f64::max);
        let lines = editor.text().split('\n').count().max(1) as f64;
        let room = (vp.width - col.pos).max(col.size);
        let w = (text_w + 2.0 * EDITOR_PADDING + 8.0).clamp(col.size, room);
        let h = (lines * line_height(size))
            .max(row.size)
            .min((vp.height - row.pos).max(row.size));
        Some(EditorRect {
            x: col.pos,
            y: row.pos,
            w,
            h,
        })
    }
}

/// What was typed into `old` to make `new`, if that's all that changed.
fn inserted(old: &str, new: &str) -> Option<String> {
    let (o, n): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    if n.len() <= o.len() {
        return None;
    }
    let prefix = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let suffix = o[prefix..]
        .iter()
        .rev()
        .zip(n[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix + suffix == o.len()).then(|| n[prefix..n.len() - suffix].iter().collect())
}

/// Where the caret most likely is after the text box went from `old` to
/// `new` (typing, deleting, pasting): after what was inserted. The text
/// box reports the true selection right after.
fn caret_after_change(old: &str, new: &str) -> (usize, usize) {
    let old: Vec<char> = old.chars().collect();
    let new: Vec<char> = new.chars().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let caret = new.len() - suffix;
    (caret, caret)
}

/// Character offset `chars` of `text` in UTF-16 units (what text boxes
/// count in).
pub fn utf16_of(text: &str, chars: usize) -> u32 {
    let units: usize = text.chars().take(chars).map(char::len_utf16).sum();
    u32::try_from(units).unwrap_or(u32::MAX)
}

/// UTF-16 offset `units` of `text` in characters.
pub fn chars_of(text: &str, units: u32) -> usize {
    let mut seen = 0usize;
    let units = units as usize;
    for (i, c) in text.chars().enumerate() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::navigation::Direction;
    use fs_core::{EditMode, Workbook};

    /// Every character 7 points wide.
    fn fake_measure(_font: &str, text: &str) -> f64 {
        7.0 * text.chars().count() as f64
    }

    fn model(inputs: &[(u32, u32, &str)]) -> GridModel {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        let mut wb = Workbook::from_engine(Box::new(engine));
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, fake_measure);
        m.input(Input::Resize(1000.0, 600.0));
        m
    }

    /// Runs the waiting recalculations as the view would, on this thread.
    fn settle(m: &mut GridModel) {
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    fn shown(m: &GridModel, row: u32, col: u32) -> String {
        m.workbook
            .engine()
            .display_value(0, row, col)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn content(m: &GridModel, row: u32, col: u32) -> String {
        m.workbook
            .engine()
            .content(0, row, col)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn typed(m: &mut GridModel, text: &str) {
        m.input(Input::Type(text.to_owned()));
    }

    fn edit(m: &mut GridModel, k: EditKey) {
        m.input(Input::EditKey(k));
    }

    /// The middle of a cell in view points.
    fn at(m: &GridModel, row: u32, col: u32) -> (f64, f64) {
        let vp = m.fitted_viewport();
        let x = m.layout.col_pos(&vp, col) + 5.0;
        let y = m.layout.row_pos(&vp, row) + 5.0;
        (x, y)
    }

    fn click(m: &mut GridModel, row: u32, col: u32, clicks: u32) {
        let (x, y) = at(m, row, col);
        m.input(Input::Press {
            x,
            y,
            mods: Mods::default(),
            clicks,
        });
        m.input(Input::Release(x, y));
    }

    #[test]
    fn typing_commits_moves_down_and_recalculates() {
        let mut m = model(&[(1, 2, "=A1*3")]);
        typed(&mut m, "4");
        typed(&mut m, "2");
        assert_eq!(m.status(), "Enter");
        assert_eq!(m.formula_bar_text(), "42");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.editor.is_none());
        assert_eq!(m.selection.active(), c(2, 1));
        // The first recalculation goes to a worker; input waits for it.
        assert!(m.is_busy());
        typed(&mut m, "x");
        assert!(m.editor.is_none(), "held while the engine is out");
        settle(&mut m);
        assert_eq!(shown(&m, 1, 1), "42");
        assert_eq!(shown(&m, 1, 2), "126");
        // The held typing replayed: editing A2 now.
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("x"));
        assert_eq!(m.editor.as_ref().map(|e| e.cell()), Some(c(2, 1)));
        // Quick recalculations then run inline.
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(!m.is_busy());
        assert_eq!(shown(&m, 2, 1), "x");
    }

    /// Seen on screen (M8 check): a click while a sort was out went on
    /// selecting under the pointer, and typing filled all of it.
    #[test]
    fn a_click_that_waited_is_released() {
        let mut m = model(&[]);
        typed(&mut m, "1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.is_busy() && !m.is_pressed());
        let ((x, y), (dx, dy)) = (at(&m, 5, 3), at(&m, 7, 4));
        let press = |m: &mut GridModel| {
            m.input(Input::Press {
                x,
                y,
                mods: Mods::default(),
                clicks: 1,
            });
            assert!(m.is_pressed());
        };
        press(&mut m);
        m.input(Input::Release(x, y));
        assert!(!m.is_pressed(), "the view sends no drag after it");
        settle(&mut m);
        assert!(m.drag.is_none() && !m.is_pressed());
        assert_eq!(m.selection.last(), CellRange::cell(c(5, 3)));
        // A real drag that waited selects what it went over.
        let mut m = model(&[]);
        typed(&mut m, "1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.is_busy());
        press(&mut m);
        m.input(Input::DragTo(x + 1.0, y));
        m.input(Input::DragTo(dx, dy));
        assert_eq!(m.queue.len(), 2, "only the last place counts");
        m.input(Input::Release(dx, dy));
        settle(&mut m);
        assert!(m.drag.is_none());
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(5, 3), c(7, 4))
        );
    }

    /// Seen on screen (M3 check): `22` then Enter typed while a save's
    /// recalculation was out left the editor open and moved the selection.
    #[test]
    fn keys_held_behind_typing_act_on_the_edit() {
        let mut m = model(&[]);
        typed(&mut m, "1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.is_busy());
        // On the grid (no editor yet): typed, a Backspace, Enter, Tab.
        typed(&mut m, "2");
        typed(&mut m, "9");
        m.input(Input::Key(GridKey::Backspace, Mods::default()));
        typed(&mut m, "2");
        m.input(Input::Key(GridKey::Advance(Advance::Down), Mods::default()));
        typed(&mut m, "3");
        m.input(Input::Key(
            GridKey::Nav(NavKey::Arrow(Direction::Right)),
            Mods::default(),
        ));
        settle(&mut m);
        assert!(m.editor.is_none(), "every edit committed");
        assert_eq!(content(&m, 2, 1), "22");
        assert_eq!(content(&m, 3, 1), "3");
        assert_eq!(m.selection.active(), c(3, 2));
    }

    #[test]
    fn undo_and_redo_go_through_recalculation() {
        let mut m = model(&[(1, 2, "=A1+1")]);
        typed(&mut m, "5");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert_eq!(shown(&m, 1, 2), "6");
        m.input(Input::Key(GridKey::Undo, Mods::default()));
        settle(&mut m);
        assert_eq!(shown(&m, 1, 2), "1");
        m.input(Input::Key(GridKey::Redo, Mods::default()));
        settle(&mut m);
        assert_eq!(shown(&m, 1, 2), "6");
    }

    #[test]
    fn escape_cancels_and_f2_edits_the_content() {
        let mut m = model(&[(1, 1, "=1+2")]);
        typed(&mut m, "zz");
        edit(&mut m, EditKey::Cancel);
        assert!(m.editor.is_none());
        assert_eq!(content(&m, 1, 1), "=1+2");
        m.input(Input::Key(GridKey::StartEdit, Mods::default()));
        let editor = m.editor.as_ref().map(|e| (e.text().to_owned(), e.mode()));
        assert_eq!(editor, Some(("=1+2".to_owned(), EditMode::Edit)));
        assert_eq!(m.status(), "Edit");
        edit(&mut m, EditKey::ToggleMode);
        assert_eq!(m.status(), "Enter");
    }

    #[test]
    fn a_bad_formula_stays_in_the_editor() {
        let mut m = model(&[]);
        typed(&mut m, "=1+");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert_eq!(m.alerts.pop_front(), Some(Alert::FormulaProblem));
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=1+"));
        assert_eq!(m.selection.active(), c(1, 1));
        assert_eq!(content(&m, 1, 1), "");
        // Unclosed parentheses are closed, as Excel does.
        m.input(Input::EditorText {
            text: "=SUM(1,2".to_owned(),
        });
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert_eq!(content(&m, 1, 1), "=SUM(1,2)");
        assert_eq!(shown(&m, 1, 1), "3");
    }

    #[test]
    fn error_values_show() {
        let mut m = model(&[]);
        for (text, want) in [
            ("=1/0", "#DIV/0!"),
            ("=NOSUCH(1)", "#NAME?"),
            ("=SQRT(-1)", "#NUM!"),
            ("=1+\"a\"", "#VALUE!"),
            ("=INDEX(B1:B2,5)", "#REF!"),
        ] {
            typed(&mut m, text);
            edit(&mut m, EditKey::Commit(Advance::Up));
            settle(&mut m);
            assert_eq!(shown(&m, 1, 1), want, "{text}");
        }
    }

    #[test]
    fn a_circular_reference_warns_once_and_shows_in_the_status_bar() {
        let mut m = model(&[(1, 2, "=A1")]);
        typed(&mut m, "=B1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert_eq!(m.alerts.pop_front(), Some(Alert::Circular));
        assert_eq!(shown(&m, 1, 1), "0");
        assert!(
            m.status().contains("Circular References: "),
            "{}",
            m.status()
        );
        // Another edit elsewhere doesn't warn again.
        typed(&mut m, "7");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert!(m.alerts.is_empty());
    }

    #[test]
    fn fixing_a_circular_reference_clears_the_status_bar() {
        let mut m = model(&[(1, 2, "=A1")]);
        typed(&mut m, "=B1");
        edit(&mut m, EditKey::Commit(Advance::Up));
        settle(&mut m);
        assert_eq!(m.alerts.pop_front(), Some(Alert::Circular));
        assert!(m.status().contains("Circular References: "));
        typed(&mut m, "5");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert!(!m.status().contains("Circular"), "{}", m.status());
        assert_eq!(shown(&m, 1, 2), "5");
        assert!(m.alerts.is_empty());
    }

    #[test]
    fn after_a_typed_reference_a_click_commits_and_selects() {
        let mut m = model(&[(1, 1, "4")]);
        click(&mut m, 2, 2, 1);
        typed(&mut m, "=A1");
        click(&mut m, 5, 3, 1);
        settle(&mut m);
        assert!(m.editor.is_none());
        assert_eq!(content(&m, 2, 2), "=A1");
        assert_eq!(shown(&m, 2, 2), "4");
        assert_eq!(m.selection.active(), c(5, 3));
        // After `=A1+` the click points instead.
        click(&mut m, 2, 2, 1);
        typed(&mut m, "=A1+");
        click(&mut m, 5, 3, 1);
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=A1+C5"));
    }

    #[test]
    fn enter_walks_inside_a_selected_block() {
        let mut m = model(&[]);
        m.input(Input::NameBox("B2:C4".to_owned()));
        let mut walk = Vec::new();
        for _ in 0..7 {
            walk.push(m.selection.active());
            m.input(Input::Key(GridKey::Advance(Advance::Down), Mods::default()));
        }
        assert_eq!(
            walk,
            vec![
                c(2, 2),
                c(3, 2),
                c(4, 2),
                c(2, 3),
                c(3, 3),
                c(4, 3),
                c(2, 2)
            ]
        );
        // Typing in the block (now at B3) and pressing Enter keeps the block.
        assert_eq!(m.selection.active(), c(3, 2));
        typed(&mut m, "x");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert_eq!(content(&m, 3, 2), "x");
        assert_eq!(m.selection.active(), c(4, 2));
        assert_eq!(m.selection.last().cell_count(), 6);
        // Tab walks across the rows, then wraps to the top.
        m.input(Input::Key(
            GridKey::Advance(Advance::Right),
            Mods::default(),
        ));
        assert_eq!(m.selection.active(), c(4, 3));
        m.input(Input::Key(
            GridKey::Advance(Advance::Right),
            Mods::default(),
        ));
        assert_eq!(m.selection.active(), c(2, 2));
    }

    #[test]
    fn clicking_a_cell_while_typing_a_formula_points() {
        let mut m = model(&[(3, 2, "10")]);
        typed(&mut m, "=");
        click(&mut m, 3, 2, 1);
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=B3"));
        assert_eq!(m.status(), "Point");
        assert_eq!(m.selection.active(), c(1, 1), "the selection stays");
        // Dragging extends the reference.
        let (x, y) = at(&m, 3, 2);
        m.input(Input::Press {
            x,
            y,
            mods: Mods::default(),
            clicks: 1,
        });
        let (x, y) = at(&m, 4, 3);
        m.input(Input::DragTo(x, y));
        m.input(Input::Release(x, y));
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=B3:C4"));
        let refs = m.selection_view().refs;
        assert_eq!(refs.len(), 1);
        assert!(refs[0].pointed);
        // An operator ends pointing; a click now commits and selects.
        m.input(Input::EditorText {
            text: "=B3:C4)".to_owned(),
        });
        edit(&mut m, EditKey::ToggleMode);
        click(&mut m, 5, 5, 1);
        assert_eq!(m.alerts.pop_front(), Some(Alert::FormulaProblem));
        m.input(Input::EditorText {
            text: "=SUM(B3:C4)".to_owned(),
        });
        click(&mut m, 5, 5, 1);
        settle(&mut m);
        assert!(m.editor.is_none());
        assert_eq!(content(&m, 1, 1), "=SUM(B3:C4)");
        assert_eq!(shown(&m, 1, 1), "10");
        assert_eq!(m.selection.active(), c(5, 5));
    }

    #[test]
    fn arrows_point_in_enter_mode_and_f4_cycles() {
        let mut m = model(&[]);
        m.input(Input::Key(
            GridKey::Nav(fs_core::navigation::NavKey::Arrow(Direction::Down)),
            Mods::default(),
        ));
        typed(&mut m, "=");
        edit(&mut m, EditKey::Arrow(Direction::Up, false));
        edit(&mut m, EditKey::Arrow(Direction::Right, true));
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=A1:B1"));
        edit(&mut m, EditKey::CycleReference);
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("=$A$1:$B$1"));
        // In Enter mode without a formula, an arrow commits and moves.
        edit(&mut m, EditKey::Cancel);
        typed(&mut m, "hi");
        edit(&mut m, EditKey::Arrow(Direction::Right, false));
        settle(&mut m);
        assert_eq!(content(&m, 2, 1), "hi");
        assert_eq!(m.selection.active(), c(2, 2));
    }

    #[test]
    fn ctrl_enter_fills_the_selection_shifting_references() {
        let mut m = model(&[(1, 1, "1"), (2, 1, "2"), (3, 1, "3")]);
        click(&mut m, 1, 2, 1);
        m.input(Input::Key(
            GridKey::Nav(fs_core::navigation::NavKey::Arrow(Direction::Down)),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ));
        m.input(Input::Key(
            GridKey::Nav(fs_core::navigation::NavKey::Arrow(Direction::Down)),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ));
        typed(&mut m, "=A1*10");
        edit(&mut m, EditKey::Fill);
        settle(&mut m);
        assert_eq!(content(&m, 3, 2), "=A3*10");
        assert_eq!(
            (shown(&m, 1, 2), shown(&m, 2, 2), shown(&m, 3, 2)),
            ("10".to_owned(), "20".to_owned(), "30".to_owned())
        );
        // One undo takes the whole fill back.
        m.input(Input::Key(GridKey::Undo, Mods::default()));
        settle(&mut m);
        assert_eq!(content(&m, 3, 2), "");
    }

    #[test]
    fn enter_and_tab_move_like_excel() {
        let mut m = model(&[]);
        for text in ["a", "b"] {
            typed(&mut m, text);
            edit(&mut m, EditKey::Commit(Advance::Right));
        }
        typed(&mut m, "c");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        assert_eq!(content(&m, 1, 3), "c");
        // Back to the column the Tabs started from.
        assert_eq!(m.selection.active(), c(2, 1));
        edit(&mut m, EditKey::Commit(Advance::Up));
        m.input(Input::Key(GridKey::Advance(Advance::Up), Mods::default()));
        assert_eq!(m.selection.active(), c(1, 1));
    }

    #[test]
    fn typed_line_breaks_turn_on_wrap() {
        let mut m = model(&[]);
        let one_line = m.layout.rows.size(1);
        typed(&mut m, "one");
        edit(&mut m, EditKey::NewLine);
        typed(&mut m, "two");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        m.selection.select_cell(c(1, 1));
        assert!(m.active_look().alignment.wrap);
        assert_eq!(m.layout.rows.size(1), 2.0 * one_line);
        // One undo takes back the text, the wrap and the height.
        m.undo();
        assert!(!m.active_look().alignment.wrap);
        assert_eq!(m.layout.rows.size(1), one_line);
    }

    #[test]
    fn typing_that_waited_is_not_lost_to_a_late_text_box() {
        // Found on screen: "Hello world" typed right after Enter became
        // "llo world". The first recalculation is on a worker, so "H" and
        // "e" wait, then open the editor; the text box got the keyboard
        // before it got "He", and reported its own "l".
        let mut m = model(&[]);
        typed(&mut m, "1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.is_busy());
        m.input(Input::Type("H".to_owned()));
        m.input(Input::Type("e".to_owned()));
        settle(&mut m);
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("He"));
        m.input(Input::EditorText {
            text: "l".to_owned(),
        });
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("Hel"));
        // Once the box has the text, its reports apply as they are.
        m.input(Input::EditorText {
            text: "Hel".to_owned(),
        });
        m.input(Input::EditorText {
            text: "Hell".to_owned(),
        });
        m.input(Input::EditorText {
            text: "ell".to_owned(),
        });
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some("ell"));
    }

    #[test]
    fn text_typed_into_bold_cells_stays_left_and_adaptive() {
        // Found on screen: bold first, then typing.
        let mut m = model(&[]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(3, 1));
        m.input(Input::Format(crate::formatting::FormatAction::Bold));
        settle(&mut m);
        m.selection.select_cell(c(1, 1));
        typed(&mut m, "1234.5");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        typed(&mut m, "Hello world");
        edit(&mut m, EditKey::Commit(Advance::Down));
        settle(&mut m);
        let found = m.scene().items.iter().find_map(|i| match i {
            fs_render::scene::Item::Text {
                text, align, role, ..
            } if text.as_str() == "Hello world" => Some((*align, *role)),
            _ => None,
        });
        assert_eq!(
            found,
            Some((
                fs_render::scene::Align::Left,
                fs_render::scene::Role::CellText
            ))
        );
    }

    #[test]
    fn delete_and_backspace() {
        let mut m = model(&[(1, 1, "1"), (2, 1, "=A1+1"), (1, 2, "x")]);
        m.input(Input::NameBox("A1:B2".to_owned()));
        m.input(Input::Key(GridKey::Delete, Mods::default()));
        settle(&mut m);
        assert_eq!(
            (content(&m, 1, 1), content(&m, 2, 1)),
            (String::new(), String::new())
        );
        m.input(Input::Key(GridKey::Undo, Mods::default()));
        settle(&mut m);
        assert_eq!(shown(&m, 2, 1), "2");
        // Backspace edits the active cell from empty.
        m.input(Input::Key(GridKey::Backspace, Mods::default()));
        assert_eq!(m.editor.as_ref().map(|e| e.text()), Some(""));
        assert_eq!(m.status(), "Enter");
    }

    #[test]
    fn the_name_box_selects_or_complains() {
        let mut m = model(&[]);
        m.input(Input::NameBox("c5:d9".to_owned()));
        assert_eq!(m.selection.active(), c(5, 3));
        assert_eq!(m.selection.last().cell_count(), 10);
        assert_eq!(m.name_box(), "C5");
        m.input(Input::NameBox("nonsense!".to_owned()));
        assert_eq!(m.alerts.pop_front(), Some(Alert::InvalidReference));
    }

    #[test]
    fn the_formula_bar_edits_the_active_cell() {
        let mut m = model(&[(1, 1, "=2*3")]);
        assert_eq!(m.formula_bar_text(), "=2*3");
        let push = m.push;
        m.input(Input::EditorFocus { formula_bar: true });
        assert!(m.editor.as_ref().is_some_and(|e| e.in_formula_bar()));
        assert_eq!(m.push, push, "the click placed the caret");
        m.input(Input::EditorText {
            text: "=2*4".to_owned(),
        });
        edit(&mut m, EditKey::Accept);
        settle(&mut m);
        assert_eq!(shown(&m, 1, 1), "8");
        assert_eq!(m.selection.active(), c(1, 1), "the check mark stays");
    }

    #[test]
    fn the_editor_sits_on_its_cell_and_grows() {
        let mut m = model(&[]);
        click(&mut m, 2, 2, 2);
        let Some(r) = m.editor_rect() else {
            panic!("editing")
        };
        let vp = m.fitted_viewport();
        assert_eq!(
            (r.x, r.y),
            (m.layout.col_pos(&vp, 2), m.layout.row_pos(&vp, 2))
        );
        assert_eq!(r.w, m.layout.cols.size(2));
        m.input(Input::EditorText {
            text: "a much longer text than fits\nand a second line".to_owned(),
        });
        let Some(wider) = m.editor_rect() else {
            panic!("editing")
        };
        assert!(wider.w > r.w);
        assert_eq!(wider.h, 2.0 * LINE_HEIGHT);
    }

    #[test]
    fn the_editor_writes_in_the_cells_own_font() {
        let mut m = model(&[(2, 2, "two\nlines")]);
        click(&mut m, 2, 2, 1);
        m.format(Formatting::Change(FormatChange::FontSize(22.0)));
        m.format(Formatting::Change(FormatChange::FontName(
            "Arial".to_owned(),
        )));
        settle(&mut m);
        click(&mut m, 2, 2, 2);
        assert_eq!(m.editor_font(), ("Arial".to_owned(), 22.0 * 4.0 / 3.0));
        let Some(r) = m.editor_rect() else {
            panic!("editing")
        };
        assert_eq!(r.h, 4.0 * LINE_HEIGHT);
    }

    #[test]
    fn input_waits_in_order_while_recalculating() {
        let mut m = model(&[]);
        typed(&mut m, "1");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.workbook.is_calculating());
        // The view still shows the grid as it was.
        assert!(!m.scene().items.is_empty());
        typed(&mut m, "2");
        edit(&mut m, EditKey::Commit(Advance::Down));
        assert!(m.hide_editor);
        m.input(Input::Resize(800.0, 500.0));
        assert_eq!(m.viewport.width, 800.0, "a resize doesn't wait");
        settle(&mut m);
        assert!(!m.is_busy());
        assert!(!m.hide_editor);
        assert_eq!(
            (content(&m, 1, 1), content(&m, 2, 1)),
            ("1".to_owned(), "2".to_owned())
        );
        assert_eq!(m.selection.active(), c(3, 1));
    }

    /// The M2 target end to end: typing a new value into a cell 10,000
    /// formulas depend on, until the grid has the new values (under 100 ms).
    /// `cargo test -p fs-app --profile dev-release -- --ignored --nocapture edit_recalc_cost`
    #[test]
    #[ignore = "measurement"]
    fn edit_recalc_cost() {
        let mut m = model(&[(1, 1, "1")]);
        for row in 1..=10_000 {
            let input = format!("=$A$1*{row}");
            assert_eq!(m.workbook.set_input(0, row, 2, &input), Ok(()));
        }
        m.workbook.recalculate();
        let mut times = Vec::new();
        for value in 2..=12 {
            m.input(Input::NameBox("A1".to_owned()));
            let started = std::time::Instant::now();
            typed(&mut m, &value.to_string());
            edit(&mut m, EditKey::Commit(Advance::Down));
            settle(&mut m);
            times.push(started.elapsed());
            assert_eq!(shown(&m, 10_000, 2), (value * 10_000).to_string());
        }
        times.sort();
        println!(
            "edit + recalc, 10,000 dependents: median {:?} (min {:?}, max {:?}); last recalc {:?}",
            times[times.len() / 2],
            times[0],
            times[times.len() - 1],
            m.workbook.last_recalc()
        );
    }

    /// Ctrl+Enter of a formula into 100,000 cells (each shifted), plus the
    /// recalculation: `cargo test -p fs-app --profile dev-release -- --ignored --nocapture fill_cost`
    #[test]
    #[ignore = "measurement"]
    fn fill_cost() {
        let mut m = model(&[]);
        m.input(Input::NameBox("B1:B100000".to_owned()));
        let started = std::time::Instant::now();
        typed(&mut m, "=A1*2");
        edit(&mut m, EditKey::Fill);
        let filled = started.elapsed();
        settle(&mut m);
        println!(
            "Ctrl+Enter into 100,000 cells: fill {filled:?}, with recalc {:?}",
            started.elapsed()
        );
        assert_eq!(content(&m, 100_000, 2), "=A100000*2");
    }

    #[test]
    fn caret_follows_typing() {
        assert_eq!(caret_after_change("=A1", "=A1+"), (4, 4));
        assert_eq!(caret_after_change("=A1+B2", "=A1B2"), (3, 3));
        assert_eq!(caret_after_change("abc", "aXbc"), (2, 2));
        assert_eq!(utf16_of("a😀b", 2), 3);
        assert_eq!(chars_of("a😀b", 3), 2);
        assert_eq!(chars_of("ab", 9), 2);
    }
}
