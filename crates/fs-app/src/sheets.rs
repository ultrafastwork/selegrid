//! Sheets and structure on top of [`GridModel`]: the sheet tabs and
//! switching between sheets (each keeps its own selection and scroll),
//! adding, deleting, renaming, moving, coloring and hiding sheets;
//! inserting, deleting, hiding and unhiding rows and columns; Find and
//! Replace; Go To. Every change is one undoable command, as in the rest of
//! the model. Plain Rust, tested without a window.

use fs_calc::{Axis, Engine, SheetColor};
use fs_core::command::{Batch, Command};
use fs_core::filter::visible_parts;
use fs_core::find::{self, FindOptions, LookIn, Search, Searched};
use fs_core::structure::{
    AddSheet, DeleteSheet, HideLines, HideSheet, MoveSheet, RenameSheet, SetTabColor, ShiftLines,
    next_visible_sheet,
};
use fs_core::{CellRange, CellRef, Selection, SetCells};
use fs_render::Hit;

use crate::editing::Alert;
use crate::model::GridModel;

/// A sheet as its tab shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetTab {
    pub index: u32,
    pub name: String,
    /// The tab color, 0xRRGGBB.
    pub color: Option<u32>,
    pub hidden: bool,
}

/// What a sheet showed when the user left it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SheetView {
    selection: Selection,
    scroll: (f64, f64),
}

/// The sheet tabs' commands (and Ctrl+Page Up / Page Down).
#[derive(Debug, Clone, PartialEq)]
pub enum SheetAction {
    /// Shows sheet `index`.
    Activate(u32),
    /// Ctrl+Page Down (1) or Ctrl+Page Up (-1).
    Step(i32),
    /// Shift+F11: a new sheet before the active one.
    InsertBefore,
    /// The + button: a new sheet after the active one.
    InsertAfter,
    /// Delete, after Excel's warning when the sheet has anything on it.
    AskDelete(u32),
    /// Delete, confirmed.
    Delete(u32),
    Rename(u32, String),
    /// Drags sheet `from` to position `to`.
    Move {
        from: u32,
        to: u32,
    },
    Color(u32, Option<SheetColor>),
    Hide(u32),
    Unhide(u32),
}

/// Rows or columns: insert, delete, hide, unhide (the selection's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineAction {
    Insert(Axis),
    Delete(Axis),
    Hide(Axis),
    Unhide(Axis),
}

/// What Find and Replace does.
#[derive(Debug, Clone, PartialEq)]
pub enum FindAction {
    /// Find Next (`backwards`: Shift+Find Next).
    Next {
        backwards: bool,
    },
    /// Replace: the active cell if it matches, then the next match.
    Replace(String),
    ReplaceAll(String),
}

/// What a right-click hit, for the menu it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextKind {
    Rows,
    Cols,
    Cells,
    /// The selected pictures.
    Pictures,
    Nothing,
}

/// The most cells a search reads on the UI thread; bigger ones go to the
/// worker (input waits, as for a recalculation). Reading a cell for Find
/// takes about 1 µs (`structure_cost`).
const SEARCH_HERE: u64 = 100_000;

/// The labels of structure commands and sorts, whose refusals Excel shows in a
/// dialog.
const STRUCTURE_LABELS: [&str; 6] = [
    "Insert Rows",
    "Insert Columns",
    "Delete Rows",
    "Delete Columns",
    "Sort",
    "Filter",
];

/// Whether a failed command's message goes into a dialog.
pub(crate) fn is_structure(label: &str) -> bool {
    STRUCTURE_LABELS.contains(&label)
}

/// The tabs of the workbook in `engine`.
pub(crate) fn tabs_of(engine: &dyn Engine) -> Vec<SheetTab> {
    engine
        .sheet_names()
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let index = u32::try_from(i).unwrap_or(u32::MAX);
            SheetTab {
                index,
                name,
                color: engine.sheet_color_rgb(index),
                hidden: engine.sheet_hidden(index),
            }
        })
        .collect()
}

/// The blocks of lines (first, last) of `ranges` along `axis`, merged and
/// sorted from the last one up.
fn line_blocks(ranges: &[CellRange], axis: Axis) -> Vec<(u32, u32)> {
    let mut blocks: Vec<(u32, u32)> = ranges
        .iter()
        .map(|r| match axis {
            Axis::Rows => (r.top, r.bottom),
            Axis::Cols => (r.left, r.right),
        })
        .collect();
    blocks.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in blocks {
        match merged.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged.reverse();
    merged
}

fn name_key(name: &str) -> String {
    name.to_lowercase()
}

impl GridModel {
    // ----- Sheets --------------------------------------------------------

    /// The sheets' tabs (as of the last change; kept while the engine is
    /// out).
    pub fn tabs(&self) -> &[SheetTab] {
        &self.tabs
    }

    /// After a change: the tabs again, and the active sheet followed by its
    /// name (a move, or an undo, may have shifted it); a sheet that went
    /// away leaves the one at its place showing, or the nearest visible.
    pub(crate) fn sync_sheets(&mut self) {
        if self.workbook.is_calculating() {
            return;
        }
        self.tabs = tabs_of(self.workbook.engine());
        let count = u32::try_from(self.tabs.len()).unwrap_or(0);
        if count == 0 {
            return;
        }
        let key = name_key(&self.active_name);
        let found = self
            .tabs
            .iter()
            .find(|t| name_key(&t.name) == key)
            .map(|t| t.index);
        let mut sheet = found.unwrap_or(self.sheet).min(count - 1);
        if self.tabs[sheet as usize].hidden {
            sheet = self
                .tabs
                .iter()
                .skip(sheet as usize)
                .chain(self.tabs.iter().take(sheet as usize).rev())
                .find(|t| !t.hidden)
                .map_or(sheet, |t| t.index);
        }
        let changed = sheet != self.sheet;
        self.sheet = sheet;
        self.active_name = self.tabs[sheet as usize].name.clone();
        if changed {
            self.restore_view();
        }
    }

    /// Shows sheet `index`, keeping what the one left showed.
    pub fn show_sheet(&mut self, index: u32) {
        if index == self.sheet || index as usize >= self.tabs.len() {
            return;
        }
        if self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        self.views.insert(
            name_key(&self.active_name),
            SheetView {
                selection: self.selection.clone(),
                scroll: (self.viewport.scroll_x, self.viewport.scroll_y),
            },
        );
        self.sheet = index;
        self.active_name = self.tabs[index as usize].name.clone();
        self.restore_view();
    }

    /// The active sheet's selection and scroll as it was left, or A1 at the
    /// top left; its layout.
    fn restore_view(&mut self) {
        self.navigator.end_mode = false;
        self.drag = None;
        self.guide = None;
        self.tab_origin = None;
        self.layout = crate::model::layout_of(self.workbook.engine(), self.sheet);
        let view = self.views.get(&name_key(&self.active_name)).cloned();
        let (selection, scroll) = match view {
            Some(v) => (v.selection, v.scroll),
            None => (Selection::default(), (0.0, 0.0)),
        };
        self.selection = selection;
        self.viewport.scroll_x = scroll.0;
        self.viewport.scroll_y = scroll.1;
        self.viewport = self.layout.clamp_scroll(self.viewport);
        self.leave_pictures();
    }

    pub(crate) fn sheet_action(&mut self, action: SheetAction) {
        self.message = None;
        match action {
            SheetAction::Activate(index) => self.show_sheet(index),
            SheetAction::Step(step) => {
                let next = next_visible_sheet(&self.workbook, self.sheet, step);
                self.show_sheet(next);
            }
            SheetAction::InsertBefore | SheetAction::InsertAfter => {
                let at = self.sheet + u32::from(action == SheetAction::InsertAfter);
                let command = AddSheet::new(&self.workbook, at);
                if self.run_sheet_command(Box::new(command)) {
                    self.sync_sheets();
                    self.show_sheet(at);
                }
            }
            SheetAction::AskDelete(index) => {
                let Some(tab) = self.tabs.get(index as usize) else {
                    return;
                };
                if self.workbook.used_extent(index).is_some() {
                    self.alerts.push_back(Alert::DeleteSheet {
                        index,
                        name: tab.name.clone(),
                    });
                } else {
                    self.sheet_action(SheetAction::Delete(index));
                }
            }
            SheetAction::Delete(index) => {
                let visible = self.tabs.iter().filter(|t| !t.hidden).count();
                if visible <= 1 {
                    self.alerts.push_back(Alert::Refused(
                        "A workbook must contain at least one visible worksheet.".to_owned(),
                    ));
                    return;
                }
                let command = DeleteSheet::new(&self.workbook, index);
                self.run_sheet_command(Box::new(command));
            }
            SheetAction::Rename(index, name) => {
                let name = name.trim().to_owned();
                let same = self
                    .tabs
                    .get(index as usize)
                    .is_some_and(|t| t.name == name);
                if same {
                    return;
                }
                if let Err(err) = self.workbook.engine().check_sheet_name(&name, Some(index)) {
                    self.alerts.push_back(Alert::Refused(err.to_string()));
                    return;
                }
                let was_active = index == self.sheet;
                let old = name_key(&self.active_name);
                let command = RenameSheet::new(&self.workbook, index, name.clone());
                if self.run_sheet_command(Box::new(command)) && was_active {
                    if let Some(view) = self.views.remove(&old) {
                        self.views.insert(name_key(&name), view);
                    }
                    self.active_name = name;
                }
            }
            SheetAction::Move { from, to } => {
                if from == to {
                    return;
                }
                let command = MoveSheet::new(&self.workbook, from, to);
                self.run_sheet_command(Box::new(command));
            }
            SheetAction::Color(index, color) => {
                let command = SetTabColor::new(&self.workbook, index, color);
                self.run_sheet_command(Box::new(command));
            }
            SheetAction::Hide(index) => {
                let visible = self.tabs.iter().filter(|t| !t.hidden).count();
                if visible <= 1 {
                    self.alerts.push_back(Alert::Refused(
                        "A workbook must contain at least one visible worksheet.".to_owned(),
                    ));
                    return;
                }
                self.run_sheet_command(Box::new(HideSheet::new(index, true)));
            }
            SheetAction::Unhide(index) => {
                if self.run_sheet_command(Box::new(HideSheet::new(index, false))) {
                    self.show_sheet(index);
                }
            }
        }
    }

    /// Runs a sheet command; a refusal goes into a dialog. Whether it was
    /// made (or went to the worker).
    fn run_sheet_command(&mut self, command: Box<dyn Command>) -> bool {
        let before = self.history.changes();
        let label = command.label();
        self.message = None;
        self.run(command);
        if let Some(why) = self.message.take() {
            let why = why
                .strip_prefix(&format!("{label} failed: "))
                .map_or_else(|| why.clone(), str::to_owned);
            self.alerts.push_back(Alert::Refused(why));
            return false;
        }
        self.history.changes() != before || self.workbook.is_calculating()
    }

    // ----- Rows and columns ----------------------------------------------

    /// Which lines Insert and Delete act on without asking: whole rows or
    /// whole columns selected. `None`: Excel asks (Entire row / Entire
    /// column).
    pub fn selected_axis(&self) -> Option<Axis> {
        let ranges = self.selection.ranges();
        if ranges.iter().all(CellRange::is_whole_rows) {
            Some(Axis::Rows)
        } else if ranges.iter().all(CellRange::is_whole_cols) {
            Some(Axis::Cols)
        } else {
            None
        }
    }

    pub(crate) fn line_action(&mut self, action: LineAction) {
        self.message = None;
        let mut ranges = self.selection.ranges().to_vec();
        if action == LineAction::Delete(Axis::Rows) {
            // On a filtered sheet, only the rows that show.
            ranges = visible_parts(&self.workbook, self.sheet, &ranges);
        }
        let mut commands: Vec<Box<dyn Command>> = match action {
            LineAction::Delete(Axis::Rows) => {
                let blocks = line_blocks(&ranges, Axis::Rows);
                let command = ShiftLines::delete_rows(&self.workbook, self.sheet, blocks);
                vec![Box::new(command) as Box<dyn Command>]
            }
            LineAction::Insert(axis) | LineAction::Delete(axis) => {
                let insert = matches!(action, LineAction::Insert(_));
                line_blocks(&ranges, axis)
                    .into_iter()
                    .map(|(a, b)| {
                        let count = b - a + 1;
                        let command = if insert {
                            ShiftLines::insert(&self.workbook, self.sheet, axis, a, count)
                        } else {
                            ShiftLines::delete(&self.workbook, self.sheet, axis, a, count)
                        };
                        Box::new(command) as Box<dyn Command>
                    })
                    .collect()
            }
            LineAction::Hide(axis) | LineAction::Unhide(axis) => {
                let mut blocks = line_blocks(&ranges, axis);
                blocks.reverse();
                let hidden = matches!(action, LineAction::Hide(_));
                let command = HideLines::new(self.sheet, axis, blocks, hidden);
                vec![Box::new(command) as Box<dyn Command>]
            }
        };
        let command = if commands.len() == 1 {
            commands.pop()
        } else {
            let label = commands.first().map_or("Insert Rows", |c| c.label());
            Some(Box::new(Batch::new(label, commands)) as Box<dyn Command>)
        };
        let Some(command) = command else { return };
        let label = command.label();
        self.run(command);
        if is_structure(label)
            && let Some(why) = self.message.take()
        {
            let why = why
                .strip_prefix(&format!("{label} failed: "))
                .map_or_else(|| why.clone(), str::to_owned);
            self.alerts.push_back(Alert::Refused(why));
        }
    }

    /// A right-click at (`x`, `y`): a header outside the selection selects
    /// its line, a cell outside it selects the cell, as in Excel. What was
    /// hit, for the menu.
    pub fn context_press(&mut self, x: f64, y: f64) -> ContextKind {
        if self.editor.is_some() && !self.commit_for_save() {
            return ContextKind::Nothing;
        }
        if self.is_on_picture(x, y) {
            self.context_press_picture(x, y);
            return ContextKind::Pictures;
        }
        self.unpick_pictures();
        let vp = self.fitted_viewport();
        let inside = |s: &Selection, c: CellRef| s.ranges().iter().any(|r| r.contains(c));
        match self.layout.hit(&vp, x, y) {
            Hit::ColumnHeader { col } | Hit::ColumnEdge { col } => {
                let selected = self
                    .selection
                    .ranges()
                    .iter()
                    .any(|r| r.is_whole_cols() && r.left <= col && col <= r.right);
                if !selected {
                    let row = self.layout.top_left(&vp).0;
                    self.selection.select_cols(col, row, false);
                }
                ContextKind::Cols
            }
            Hit::RowHeader { row } | Hit::RowEdge { row } => {
                let selected = self
                    .selection
                    .ranges()
                    .iter()
                    .any(|r| r.is_whole_rows() && r.top <= row && row <= r.bottom);
                if !selected {
                    let col = self.layout.top_left(&vp).1;
                    self.selection.select_rows(row, col, false);
                }
                ContextKind::Rows
            }
            Hit::Cell { row, col } => {
                let cell = CellRef { row, col };
                if !inside(&self.selection, cell) {
                    self.selection.select_cell(cell);
                    let merges = self.workbook.merges(self.sheet);
                    self.selection.fit_merges(&merges);
                }
                ContextKind::Cells
            }
            Hit::Corner => {
                self.selection.select_all();
                ContextKind::Cells
            }
            Hit::Nothing => ContextKind::Nothing,
        }
    }

    // ----- Find, Replace, Go To ------------------------------------------

    /// The selection Find stays in: the selected block when it is more
    /// than one cell, as in Excel.
    fn find_within(&self) -> Option<CellRange> {
        match self.selection.ranges() {
            [one] if !one.is_single_cell() => Some(*one),
            _ => None,
        }
    }

    pub(crate) fn find(&mut self, options: &FindOptions, action: FindAction) {
        self.message = None;
        if self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        let within = self.find_within();
        match action {
            FindAction::Next { backwards } => self.find_next(options, within, backwards, None),
            FindAction::Replace(with) => {
                let options = FindOptions {
                    look_in: LookIn::Formulas,
                    ..options.clone()
                };
                let a = self.selection.active();
                let content = self
                    .workbook
                    .engine()
                    .content(self.sheet, a.row, a.col)
                    .unwrap_or_default();
                if let Some(new) = find::replaced(&content, &options, &with) {
                    self.run(Box::new(SetCells::replacing(
                        self.sheet,
                        vec![(a.row, a.col)],
                        vec![new],
                    )));
                    if self.workbook.is_calculating() {
                        return;
                    }
                }
                self.find_next(&options, within, false, None);
            }
            FindAction::ReplaceAll(with) => {
                let options = FindOptions {
                    look_in: LookIn::Formulas,
                    ..options.clone()
                };
                let sheet = self.sheet;
                let all = options.clone();
                let search: Search = Box::new(move |engine| {
                    Searched::All(find::replace_all(engine, &all, &with, sheet, within))
                });
                self.search(search, &options, within);
            }
        }
    }

    /// Find Next: searches (here or on the worker), or shows what a search
    /// `found`.
    fn find_next(
        &mut self,
        options: &FindOptions,
        within: Option<CellRange>,
        backwards: bool,
        found: Option<Option<(u32, CellRef)>>,
    ) {
        let found = match found {
            Some(found) => found,
            None => {
                let (search_options, sheet) = (options.clone(), self.sheet);
                let from = self.selection.active();
                let search: Search = Box::new(move |engine| {
                    Searched::Next(find::find_next(
                        engine,
                        &search_options,
                        sheet,
                        from,
                        within,
                        backwards,
                    ))
                });
                self.search(search, options, within);
                return;
            }
        };
        let Some((sheet, cell)) = found else {
            self.alerts
                .push_back(Alert::Info(find::NOT_FOUND.to_owned()));
            return;
        };
        // The selected block is the searching sheet's: a match on another
        // sheet selects just its cell.
        let same_sheet = sheet == self.sheet;
        self.show_sheet(sheet);
        match within {
            Some(range) if same_sheet && range.contains(cell) => {
                self.selection.select_range(range, cell);
            }
            _ => self.selection.select_cell(cell),
        }
        self.reveal(cell);
    }

    /// Runs `search` here when it reads few cells, else on the worker
    /// (`options` tell which sheets it reads).
    fn search(&mut self, search: Search, options: &FindOptions, within: Option<CellRange>) {
        let size = match within {
            Some(r) => r.cell_count(),
            None => find::search_size(self.workbook.engine(), options, self.sheet),
        };
        self.read_engine_within(size, search, within);
    }

    /// Reads `size` cells: here when few, else on the worker (input waits,
    /// as for a recalculation); [`Self::searched`] gets the result.
    pub(crate) fn read_engine(&mut self, size: u64, search: Search) {
        self.read_engine_within(size, search, None);
    }

    fn read_engine_within(&mut self, size: u64, search: Search, within: Option<CellRange>) {
        if size <= SEARCH_HERE {
            let found = search(self.workbook.engine_mut());
            self.searched(found, within);
            return;
        }
        self.freeze_view();
        match self.workbook.start_search(search) {
            Some(job) => {
                self.busy_label = Some("Searching...");
                self.searching = Some(within);
                self.send_job(job);
            }
            None => {
                self.frozen_scene = None;
                self.message = Some("The workbook is busy; try again in a moment.".to_owned());
            }
        }
    }

    /// A search came back from the worker.
    pub(crate) fn searched_on_worker(&mut self, found: Result<Searched, String>) {
        self.busy_label = None;
        let within = self.searching.take().flatten();
        match found {
            Ok(found) => self.searched(found, within),
            Err(why) => self.alerts.push_back(Alert::Failed(why)),
        }
    }

    fn searched(&mut self, found: Searched, within: Option<CellRange>) {
        match found {
            Searched::Filter(list) => self.filter_listed(list),
            Searched::List(items) => self.list_read(items),
            Searched::Accepts(accepts) => self.entry_checked(accepts),
            Searched::Rule(problem) => self.rule_checked(problem),
            Searched::Next(found) => {
                self.find_next(&FindOptions::default(), within, false, Some(found));
            }
            Searched::All(Some((command, count))) => {
                self.run(command);
                self.alerts
                    .push_back(Alert::Info(find::replaced_message(count)));
            }
            Searched::All(None) => self
                .alerts
                .push_back(Alert::Info(find::NOT_FOUND.to_owned())),
        }
    }

    /// Go To or the name box: a reference (`B7`, `A1:C5`, `Sheet2!B2`) or
    /// a defined name; selects it, on its sheet.
    pub(crate) fn go_to_reference(&mut self, text: &str) {
        self.unpick_pictures();
        match find::go_to(&self.workbook, text, self.sheet) {
            Ok(target) => {
                let hidden = self
                    .tabs
                    .get(target.sheet as usize)
                    .is_none_or(|t| t.hidden);
                if hidden {
                    self.alerts.push_back(Alert::InvalidReference);
                    return;
                }
                self.show_sheet(target.sheet);
                self.tab_origin = None;
                let corner = CellRef {
                    row: target.range.top,
                    col: target.range.left,
                };
                self.selection.select_range(target.range, corner);
                self.reveal(corner);
            }
            Err(_) => self.alerts.push_back(Alert::InvalidReference),
        }
    }

    /// The workbook's defined names, for Go To.
    pub fn defined_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .workbook
            .engine()
            .defined_names()
            .into_iter()
            .map(|(n, _, _)| n)
            .filter(|n| !n.starts_with("_xlnm"))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }
}

/// Excel's tab color menu: theme colors then standard colors.
pub const TAB_THEME_COLORS: [(&str, i32); 10] = [
    ("White, Background 1", 0),
    ("Black, Text 1", 1),
    ("Background 2", 2),
    ("Text 2", 3),
    ("Accent 1", 4),
    ("Accent 2", 5),
    ("Accent 3", 6),
    ("Accent 4", 7),
    ("Accent 5", 8),
    ("Accent 6", 9),
];

/// Sheet tab color for a standard color (0xRRGGBB).
pub fn rgb_tab_color(rgb: u32) -> SheetColor {
    SheetColor::Rgb(format!("FF{rgb:06X}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use fs_core::Workbook;

    fn model() -> GridModel {
        let wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        let mut m = GridModel::new(wb, 0, |_, t| t.len() as f64 * 7.0);
        m.resize(800.0, 600.0);
        m
    }

    /// Hands input to the model, then runs the recalculations and edits
    /// it sent to the worker, as the view would.
    trait Send {
        fn send(&mut self, input: Input);
    }

    impl Send for GridModel {
        fn send(&mut self, input: Input) {
            self.input(input);
            while let Some(job) = self.take_job() {
                self.finish_recalc(job.run());
            }
        }
    }

    fn typed(m: &mut GridModel, cell: &str, text: &str) {
        m.send(Input::NameBox(cell.to_owned()));
        m.send(Input::Type(text.to_owned()));
        m.send(Input::EditKey(crate::editing::EditKey::Commit(
            fs_core::Advance::Down,
        )));
    }

    fn content(m: &GridModel, sheet: u32, row: u32, col: u32) -> String {
        m.workbook
            .engine()
            .content(sheet, row, col)
            .unwrap_or_default()
    }

    #[test]
    fn sheets_keep_their_own_view() {
        let mut m = model();
        m.send(Input::Sheet(SheetAction::InsertAfter));
        assert_eq!(m.tabs().len(), 2);
        assert_eq!(m.sheet, 1);
        assert_eq!(m.tabs()[1].name, "Sheet2");
        m.send(Input::NameBox("C9".to_owned()));
        m.send(Input::Sheet(SheetAction::Step(-1)));
        assert_eq!(m.sheet, 0);
        assert_eq!(m.selection.active(), CellRef { row: 1, col: 1 });
        m.send(Input::Sheet(SheetAction::Step(1)));
        assert_eq!(m.selection.active(), CellRef { row: 9, col: 3 });
        // Moving the active sheet: it stays active under its name.
        m.send(Input::Sheet(SheetAction::Move { from: 1, to: 0 }));
        assert_eq!(m.sheet, 0);
        assert_eq!(m.active_name, "Sheet2");
        m.send(Input::Key(crate::model::GridKey::Undo, Default::default()));
        assert_eq!(m.sheet, 1);
        assert_eq!(m.tabs()[0].name, "Sheet1");
        // Go To another sheet.
        m.send(Input::NameBox("Sheet1!B2".to_owned()));
        assert_eq!(m.sheet, 0);
        assert_eq!(m.selection.active(), CellRef { row: 2, col: 2 });
    }

    #[test]
    fn deleting_a_sheet_warns_when_it_has_something() {
        let mut m = model();
        m.send(Input::Sheet(SheetAction::InsertAfter));
        m.send(Input::Sheet(SheetAction::AskDelete(1)));
        assert!(m.alerts.is_empty(), "an empty sheet goes at once");
        assert_eq!(m.tabs().len(), 1);
        m.send(Input::Sheet(SheetAction::InsertAfter));
        typed(&mut m, "A1", "5");
        m.send(Input::Sheet(SheetAction::AskDelete(1)));
        assert!(matches!(
            m.alerts.pop_front(),
            Some(Alert::DeleteSheet { index: 1, .. })
        ));
        m.send(Input::Sheet(SheetAction::Delete(1)));
        assert_eq!(m.tabs().len(), 1);
        assert_eq!(m.sheet, 0);
        // The last visible sheet stays.
        m.send(Input::Sheet(SheetAction::Delete(0)));
        assert!(matches!(m.alerts.pop_front(), Some(Alert::Refused(_))));
        // A bad name is refused with Excel's message.
        m.send(Input::Sheet(SheetAction::Rename(0, "a/b".to_owned())));
        assert!(matches!(m.alerts.pop_front(), Some(Alert::Refused(_))));
        m.send(Input::Sheet(SheetAction::Rename(0, "Data".to_owned())));
        assert_eq!(m.tabs()[0].name, "Data");
        m.send(Input::Sheet(SheetAction::Color(
            0,
            Some(rgb_tab_color(0xFF0000)),
        )));
        assert_eq!(m.tabs()[0].color, Some(0xFF0000));
    }

    #[test]
    fn insert_delete_and_hide_rows() {
        let mut m = model();
        typed(&mut m, "A1", "1");
        typed(&mut m, "A2", "2");
        typed(&mut m, "B1", "=A2*10");
        m.send(Input::NameBox("2:2".to_owned()));
        assert_eq!(m.selected_axis(), Some(Axis::Rows));
        m.send(Input::Lines(LineAction::Insert(Axis::Rows)));
        assert_eq!(content(&m, 0, 3, 1), "2");
        assert_eq!(content(&m, 0, 1, 2), "=A3*10");
        m.send(Input::Lines(LineAction::Delete(Axis::Rows)));
        assert_eq!(content(&m, 0, 2, 1), "2");
        assert_eq!(content(&m, 0, 1, 2), "=A2*10");
        m.send(Input::Lines(LineAction::Hide(Axis::Rows)));
        assert_eq!(m.layout.rows.size(2), 0.0);
        // Arrows step over hidden rows.
        m.send(Input::NameBox("A1".to_owned()));
        m.send(Input::Key(
            crate::model::GridKey::Nav(fs_core::navigation::NavKey::Arrow(
                fs_core::navigation::Direction::Down,
            )),
            Default::default(),
        ));
        assert_eq!(m.selection.active(), CellRef { row: 3, col: 1 });
        m.send(Input::NameBox("1:3".to_owned()));
        m.send(Input::Lines(LineAction::Unhide(Axis::Rows)));
        assert!(m.layout.rows.size(2) > 0.0);
        // A deleted reference shows Excel's refusal for arrays only; a
        // cell selection asks which lines.
        m.send(Input::NameBox("B2".to_owned()));
        assert_eq!(m.selected_axis(), None);
    }

    #[test]
    fn find_and_replace() {
        let mut m = model();
        typed(&mut m, "A1", "apple");
        typed(&mut m, "A5", "Pineapple");
        let options = FindOptions {
            what: "apple".to_owned(),
            ..FindOptions::default()
        };
        m.send(Input::NameBox("A1".to_owned()));
        m.send(Input::Find {
            options: options.clone(),
            action: FindAction::Next { backwards: false },
        });
        assert_eq!(m.selection.active(), CellRef { row: 5, col: 1 });
        m.send(Input::Find {
            options: options.clone(),
            action: FindAction::Replace("pear".to_owned()),
        });
        assert_eq!(content(&m, 0, 5, 1), "Pinepear");
        assert_eq!(m.selection.active(), CellRef { row: 1, col: 1 });
        m.send(Input::Find {
            options: options.clone(),
            action: FindAction::ReplaceAll("fig".to_owned()),
        });
        assert_eq!(content(&m, 0, 1, 1), "fig");
        assert_eq!(
            m.alerts.pop_back(),
            Some(Alert::Info("All done. We made 1 replacement.".to_owned()))
        );
        m.send(Input::Find {
            options,
            action: FindAction::Next { backwards: false },
        });
        assert_eq!(
            m.alerts.pop_back(),
            Some(Alert::Info(find::NOT_FOUND.to_owned()))
        );
    }

    /// Found on screen: a match on another sheet kept the first sheet's
    /// selected block around it.
    #[test]
    fn a_match_on_another_sheet_selects_just_its_cell() {
        let mut m = model();
        m.send(Input::Sheet(SheetAction::InsertAfter));
        typed(&mut m, "A2", "Tea");
        m.send(Input::Sheet(SheetAction::Activate(0)));
        m.send(Input::NameBox("A2:A4".to_owned()));
        m.send(Input::Find {
            options: FindOptions {
                what: "tea".to_owned(),
                workbook: true,
                ..FindOptions::default()
            },
            action: FindAction::Next { backwards: false },
        });
        assert_eq!(m.sheet, 1);
        assert_eq!(m.selection.active(), CellRef { row: 2, col: 1 });
        assert_eq!(m.selection.ranges().len(), 1);
        assert!(m.selection.ranges()[0].is_single_cell());
    }

    #[test]
    fn cut_and_paste_onto_another_sheet() {
        let mut m = model();
        typed(&mut m, "A1", "7");
        typed(&mut m, "B1", "=A1+1");
        m.send(Input::Sheet(SheetAction::InsertAfter));
        m.send(Input::Sheet(SheetAction::Activate(0)));
        m.send(Input::NameBox("A1".to_owned()));
        m.send(Input::Copy { cut: true });
        m.send(Input::Sheet(SheetAction::Activate(1)));
        m.send(Input::NameBox("C3".to_owned()));
        m.send(Input::Paste {
            special: Default::default(),
            ours: true,
        });
        assert_eq!(content(&m, 1, 3, 3), "7");
        assert_eq!(content(&m, 0, 1, 1), "");
        assert_eq!(content(&m, 0, 1, 2), "=Sheet2!C3+1");
    }

    /// What structure edits cost on a 1,000,000-row sheet (4 columns, a
    /// formula column referring to them, formatted), by part: the UI
    /// thread hands the edit to the worker, which makes it and
    /// recalculates. `cargo test -p fs-app --profile dev-release --
    /// --ignored --nocapture structure_cost`
    #[test]
    #[ignore = "measurement"]
    fn structure_cost() {
        use std::time::Instant;
        const ROWS: u32 = 1_000_000;
        let (mut engine, took) = match crate::bench::filled_engine(ROWS, 4, true) {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let t = Instant::now();
        for row in 1..=ROWS / 10 {
            let f = format!("=A{row}*2+C{row}");
            if let Err(err) = engine.set_input(0, row, 5, &f) {
                panic!("{err}");
            }
        }
        println!(
            "filled {ROWS} rows x 4 columns (formatted) in {took:?}, {} formulas in {:?}",
            ROWS / 10,
            t.elapsed()
        );
        let mut wb = Workbook::from_engine(Box::new(engine));
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, |_, t| t.chars().count() as f64 * 7.0);
        m.resize(1200.0, 640.0);
        let settle = |m: &mut GridModel| {
            let t = Instant::now();
            while let Some(job) = m.take_job() {
                m.finish_recalc(job.run());
            }
            t.elapsed()
        };
        let step = |m: &mut GridModel, what: &str, input: Input| {
            let t = Instant::now();
            m.input(input);
            let ui = t.elapsed();
            let worker = settle(m);
            assert!(m.alerts.is_empty(), "{what}: {:?}", m.alerts);
            println!("{what}: UI thread {ui:?}, worker {worker:?}");
        };
        step(&mut m, "select row 2", Input::NameBox("2:2".to_owned()));
        step(
            &mut m,
            "insert a row at 2",
            Input::Lines(LineAction::Insert(Axis::Rows)),
        );
        assert_eq!(content(&m, 0, 3, 5), "=A3*2+C3");
        step(
            &mut m,
            "undo the insert",
            Input::Key(crate::model::GridKey::Undo, Default::default()),
        );
        step(
            &mut m,
            "delete row 2",
            Input::Lines(LineAction::Delete(Axis::Rows)),
        );
        assert_eq!(content(&m, 0, 2, 5), "=A2*2+C2");
        step(
            &mut m,
            "undo the delete",
            Input::Key(crate::model::GridKey::Undo, Default::default()),
        );
        step(&mut m, "select column B", Input::NameBox("B:B".to_owned()));
        step(
            &mut m,
            "insert a column at B",
            Input::Lines(LineAction::Insert(Axis::Cols)),
        );
        step(&mut m, "select row 10", Input::NameBox("10:10".to_owned()));
        step(
            &mut m,
            "hide row 10",
            Input::Lines(LineAction::Hide(Axis::Rows)),
        );
        let options = FindOptions {
            what: "Item 999999".to_owned(),
            whole_cell: true,
            ..FindOptions::default()
        };
        m.input(Input::NameBox("A1".to_owned()));
        step(
            &mut m,
            "find a value near the end (formulas)",
            Input::Find {
                options,
                action: FindAction::Next { backwards: false },
            },
        );
        step(
            &mut m,
            "add a sheet",
            Input::Sheet(SheetAction::InsertAfter),
        );
        step(
            &mut m,
            "back to the big sheet",
            Input::Sheet(SheetAction::Activate(0)),
        );
        step(
            &mut m,
            "delete the big sheet",
            Input::Sheet(SheetAction::Delete(0)),
        );
        assert_eq!(m.tabs().len(), 1);
        step(
            &mut m,
            "undo the sheet delete",
            Input::Key(crate::model::GridKey::Undo, Default::default()),
        );
        assert_eq!(m.tabs().len(), 2);
    }
}
