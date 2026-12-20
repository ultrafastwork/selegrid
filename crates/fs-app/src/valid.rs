//! Data validation's commands on [`GridModel`] (M8): what its window holds
//! ([`ValidDraft`], drawn by [`crate::valid_windows`]), the list a cell
//! offers, the message beside it, and Excel's alerts for an entry that
//! doesn't fit. What a rule accepts is the engine's work
//! (`fs_calc::valid`). Plain Rust, tested without a window.

use std::time::Duration;

use fs_calc::cond::CellOp;
use fs_calc::filter::typed_number;
use fs_calc::style::numfmt::NumberFormat;
use fs_calc::{AlertStyle, CellArea, ListItem, ValidKind, ValidProblem, Validation, Validations};
use fs_core::find::Searched;
use fs_core::rules::SetValidations;
use fs_core::{CellRef, SetCells};
use fs_render::scene::{FILTER_BUTTON, Rect};

use crate::data::{DataAction, Dialog};
use crate::editing::{Alert, Ask, Commit, Input};
use crate::model::{CELL_FONT, GridModel};
use crate::view::on_screen;

/// The longest title, message and typed list Excel takes.
pub const MAX_TITLE: usize = 32;
pub const MAX_MESSAGE: usize = 255;
const MAX_TYPED_LIST: usize = 255;

/// A check that calculates runs here while calculating is quicker than
/// this, else on the worker.
const CHECK_HERE: Duration = Duration::from_millis(30);

/// The width of the message beside a cell.
pub const PROMPT_WIDTH: f64 = 210.0;

/// What to do with an entry that doesn't fit, as its alert was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Enter it all the same.
    Keep,
    /// Go on editing it.
    Edit,
    /// Forget it.
    Drop,
}

/// A Data Validation command.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidAction {
    /// Opens the window for the selection.
    Open,
    /// The same, after Excel's question: `true` starts from the rule some
    /// of the cells have, `false` from nothing.
    OpenFrom(bool),
    /// Back to the window, as it was.
    Reopen(Box<ValidDraft>),
    /// The window's OK; `sure`: though a formula comes to an error.
    Apply { draft: Box<ValidDraft>, sure: bool },
    /// Opens the active cell's list (Alt+Down, its button), or else the
    /// list of its filter button.
    OpenList,
    /// Enters an item of the list.
    Pick(String),
    /// The answer to an entry's alert.
    Answer(Entry),
}

/// What the Data Validation window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidDraft {
    /// The cells it is for.
    pub areas: Vec<CellArea>,
    /// The kind, the switches and the messages.
    pub rule: Validation,
    /// The limits, list or formula as typed, for the active cell.
    pub a: String,
    pub b: String,
    /// "Apply these changes to all other cells with the same settings".
    pub everywhere: bool,
    /// The rule the cells had.
    pub old: Option<Validation>,
}

/// The open list of a cell.
#[derive(Debug, Clone, PartialEq)]
pub struct ListChoice {
    pub items: Vec<ListItem>,
    /// The highlighted one.
    pub at: usize,
    /// The cell, in view points.
    pub cell: Rect,
}

/// The message beside the active cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub x: f64,
    pub y: f64,
    pub title: String,
    pub text: String,
}

/// What Excel calls the first and the second value.
pub fn value_names(kind: ValidKind, op: CellOp) -> (&'static str, Option<&'static str>) {
    let (low, high, one) = match kind {
        ValidKind::Any => return ("", None),
        ValidKind::List => return ("Source", None),
        ValidKind::Custom => return ("Formula", None),
        ValidKind::Date => ("Start date", "End date", "Date"),
        ValidKind::Time => ("Start time", "End time", "Time"),
        ValidKind::TextLength => ("Minimum", "Maximum", "Length"),
        ValidKind::Whole | ValidKind::Decimal => ("Minimum", "Maximum", "Value"),
    };
    match op {
        CellOp::Between | CellOp::NotBetween => (low, Some(high)),
        CellOp::Equal | CellOp::NotEqual => (one, None),
        CellOp::Greater | CellOp::GreaterEqual => (low, None),
        CellOp::Less | CellOp::LessEqual => (high, None),
    }
}

/// A rule's formula as the window shows it.
fn shown(kind: ValidKind, formula: &str) -> String {
    if formula.is_empty() {
        return String::new();
    }
    if kind == ValidKind::List
        && let Some(items) = formula.strip_prefix('"').and_then(|f| f.strip_suffix('"'))
    {
        return items.replace("\"\"", "\"");
    }
    match formula.parse::<f64>() {
        Ok(n) => {
            let code = match kind {
                ValidKind::Date if n.fract() == 0.0 => "m/d/yyyy",
                ValidKind::Date => "m/d/yyyy h:mm:ss AM/PM",
                ValidKind::Time => "h:mm:ss AM/PM",
                _ => return formula.to_owned(),
            };
            NumberFormat::parse(code).format_number(n).text
        }
        Err(_) => format!("={formula}"),
    }
}

/// A typed limit as a rule holds it, or what is wrong with it.
fn limit(name: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if let Some(formula) = text.strip_prefix('=') {
        let formula = formula.trim();
        if !formula.is_empty() {
            return Ok(formula.to_owned());
        }
    }
    if text.is_empty() || text == "=" {
        return Err(format!("You must enter a {name}."));
    }
    typed_number(text).map(|n| n.to_string()).ok_or_else(|| {
        format!(
            "The {name} must be a number, a date or time, or a formula that starts with = (such as =B1)."
        )
    })
}

impl ValidDraft {
    fn new(areas: Vec<CellArea>, old: Option<Validation>, active: (u32, u32)) -> ValidDraft {
        let rule = old.clone().unwrap_or_default();
        let (a, b) = rule.formulas_at(active);
        ValidDraft {
            areas,
            a: shown(rule.kind, &a),
            b: shown(rule.kind, &b),
            rule,
            everywhere: false,
            old,
        }
    }

    /// Clear All: as if the cells had no rule (they get none with OK).
    pub fn clear(&mut self) {
        self.rule = Validation::default();
        self.a.clear();
        self.b.clear();
    }

    /// Whether it says nothing about its cells.
    fn is_empty(&self) -> bool {
        let r = &self.rule;
        let says = [&r.prompt_title, &r.prompt, &r.error_title, &r.error];
        r.kind == ValidKind::Any && says.iter().all(|t| t.is_empty())
    }

    /// The rule it describes, or what is wrong with it.
    fn rule(&self, active: (u32, u32)) -> Result<Validation, String> {
        let mut rule = self.rule.clone();
        let (first, second) = value_names(rule.kind, rule.op);
        let (a, b) = match rule.kind {
            ValidKind::Any => (String::new(), String::new()),
            ValidKind::List => {
                let text = self.a.trim();
                match text.strip_prefix('=').map(str::trim) {
                    Some(formula) if !formula.is_empty() => (formula.to_owned(), String::new()),
                    _ if text.is_empty() || text == "=" => {
                        return Err("You must enter a Source.".to_owned());
                    }
                    _ if text.encode_utf16().count() > MAX_TYPED_LIST => {
                        return Err(format!(
                            "A list typed here can have at most {MAX_TYPED_LIST} characters. \
                             Put the items in cells and refer to them (such as =$F$1:$F$9)."
                        ));
                    }
                    _ => (format!("\"{}\"", text.replace('"', "\"\"")), String::new()),
                }
            }
            ValidKind::Custom => {
                let formula = self.a.trim().trim_start_matches('=').trim();
                if formula.is_empty() {
                    return Err("You must enter a Formula.".to_owned());
                }
                (formula.to_owned(), String::new())
            }
            _ => match second {
                Some(second) => {
                    if self.a.trim().is_empty() || self.b.trim().is_empty() {
                        return Err(format!("You must enter both a {first} and a {second}."));
                    }
                    let (a, b) = (limit(first, &self.a)?, limit(second, &self.b)?);
                    if let (Ok(x), Ok(y)) = (a.parse::<f64>(), b.parse::<f64>())
                        && x > y
                    {
                        return Err(format!(
                            "The {second} must be greater than or equal to the {first}."
                        ));
                    }
                    (a, b)
                }
                None => (limit(first, &self.a)?, String::new()),
            },
        };
        for (text, most, name) in [
            (&rule.prompt_title, MAX_TITLE, "title"),
            (&rule.error_title, MAX_TITLE, "title"),
            (&rule.prompt, MAX_MESSAGE, "message"),
            (&rule.error, MAX_MESSAGE, "message"),
        ] {
            if text.encode_utf16().count() > most {
                return Err(format!("A {name} can have at most {most} characters."));
            }
        }
        let here = CellArea {
            top: active.0,
            left: active.1,
            bottom: active.0,
            right: active.1,
        };
        // Unchanged formulas keep all the file says of them.
        rule = rule.on_areas(vec![here]);
        rule.set_formulas(a, b);
        Ok(rule.on_areas(self.areas.clone()))
    }
}

impl GridModel {
    pub(crate) fn valid_action(&mut self, action: ValidAction) {
        match action {
            ValidAction::Open => self.open_validation(),
            ValidAction::OpenFrom(keep) => {
                let areas = self.selected_areas();
                let old = self
                    .sheet_validations()
                    .touching(&areas)
                    .first()
                    .filter(|_| keep)
                    .map(|r| (*r).clone());
                self.open_draft(areas, old);
            }
            ValidAction::Reopen(draft) => self.dialog = Some(Dialog::Valid(draft)),
            ValidAction::Apply { draft, sure } => self.apply_validation(*draft, sure),
            ValidAction::OpenList => {
                if !self.open_list() {
                    self.filter_action(crate::filters::FilterAction::Open(None));
                }
            }
            ValidAction::Pick(input) => self.pick(input),
            ValidAction::Answer(answer) => self.answer_entry(answer),
        }
    }

    pub(crate) fn sheet_validations(&self) -> Validations {
        let valids = self.workbook.engine().validations(self.sheet);
        valids.as_deref().cloned().unwrap_or_default()
    }

    // ----- The window -----------------------------------------------------

    fn open_draft(&mut self, areas: Vec<CellArea>, old: Option<Validation>) {
        let active = self.selection.active();
        let draft = ValidDraft::new(areas, old, (active.row, active.col));
        self.dialog = Some(Dialog::Valid(Box::new(draft)));
    }

    /// Opens the window, after Excel's questions for cells with several
    /// rules or only some with one.
    fn open_validation(&mut self) {
        let areas = self.selected_areas();
        let valids = self.sheet_validations();
        let rules = valids.touching(&areas);
        let open = |keep| Input::Data(DataAction::Valid(ValidAction::OpenFrom(keep)));
        match rules.as_slice() {
            [] => self.open_draft(areas, None),
            [rule] if valids.cover(&areas) => {
                let rule = (*rule).clone();
                self.open_draft(areas, Some(rule));
            }
            [_] => self.alerts.push_back(Alert::Ask(Box::new(Ask {
                title: "FastSpreadsheet".to_owned(),
                text: "The selection contains some cells without Data Validation settings. Do \
                       you want to extend Data Validation to these cells?"
                    .to_owned(),
                answers: vec![("No", open(false)), ("Yes", open(true))],
                otherwise: ("Cancel", None),
            }))),
            _ => self.alerts.push_back(Alert::Ask(Box::new(Ask {
                title: "FastSpreadsheet".to_owned(),
                text: "The selection contains more than one type of validation. Erase current \
                       settings and continue?"
                    .to_owned(),
                answers: vec![("OK", open(false))],
                otherwise: ("Cancel", None),
            }))),
        }
    }

    fn apply_validation(&mut self, draft: ValidDraft, sure: bool) {
        let active = self.selection.active();
        let rule = match draft.rule((active.row, active.col)) {
            Ok(rule) => rule,
            Err(why) => {
                self.refuse(&why);
                self.dialog = Some(Dialog::Valid(Box::new(draft)));
                return;
            }
        };
        let (row, col) = rule.first_cell();
        let engine = self.workbook.engine();
        let unreadable = [&rule.a, &rule.b]
            .into_iter()
            .filter(|f| !f.is_empty())
            .any(|f| {
                let formula = format!("={f}");
                engine
                    .formula_error(self.sheet, row, col, &formula)
                    .is_some()
            });
        if unreadable {
            self.alerts.push_back(Alert::FormulaProblem);
            self.dialog = Some(Dialog::Valid(Box::new(draft)));
            return;
        }
        if sure || rule.kind == ValidKind::Any {
            return self.set_validation(&draft, rule);
        }
        let sheet = self.sheet;
        let size = self.calculating_size(true);
        self.checked_rule = Some(Box::new((draft, rule.clone())));
        self.read_engine(
            size,
            Box::new(move |engine| Searched::Rule(engine.validation_problem(sheet, &rule))),
        );
    }

    /// What the engine says of the rule the window asks for.
    pub(crate) fn rule_checked(&mut self, problem: Option<ValidProblem>) {
        let Some(checked) = self.checked_rule.take() else {
            return;
        };
        let (draft, rule) = *checked;
        let (first, other) = value_names(rule.kind, rule.op);
        let name = match problem {
            None => return self.set_validation(&draft, rule),
            Some(ValidProblem::NotALine) => {
                self.refuse(
                    "The list source must be a delimited list, or a reference to a single row or \
                     column.",
                );
                self.dialog = Some(Dialog::Valid(Box::new(draft)));
                return;
            }
            Some(ValidProblem::Error { second: true }) => other.unwrap_or(first),
            Some(ValidProblem::Error { second: false }) => first,
        };
        let send = |action| Input::Data(DataAction::Valid(action));
        let draft = Box::new(draft);
        self.alerts.push_back(Alert::Ask(Box::new(Ask {
            title: "FastSpreadsheet".to_owned(),
            text: format!("The {name} currently evaluates to an error. Do you want to continue?"),
            answers: vec![(
                "Yes",
                send(ValidAction::Apply {
                    draft: draft.clone(),
                    sure: true,
                }),
            )],
            otherwise: ("No", Some(send(ValidAction::Reopen(draft)))),
        })));
    }

    fn set_validation(&mut self, draft: &ValidDraft, rule: Validation) {
        let valids = self.sheet_validations();
        let mut areas = draft.areas.clone();
        if draft.everywhere
            && let Some(old) = &draft.old
        {
            let others = valids.without(&areas);
            let same = others.rules.iter().filter(|r| r.same_as(old));
            areas.extend(same.flat_map(Validation::areas).copied());
        }
        let left = valids.without(&areas);
        let new = if draft.is_empty() {
            left
        } else {
            left.with(rule.on_areas(areas))
        };
        if new != valids {
            self.run_or_refuse(Box::new(SetValidations::new(
                self.sheet,
                "Data Validation",
                new,
            )));
        }
    }

    // ----- The list -------------------------------------------------------

    /// The size [`GridModel::read_engine`] gets for a read that calculates
    /// (or not): small when it can run here.
    fn calculating_size(&self, calculates: bool) -> u64 {
        let quick = self.recalc_measured && self.workbook.last_recalc() < CHECK_HERE;
        if calculates && !quick { u64::MAX } else { 0 }
    }

    /// The rule of the active cell.
    fn active_rule(&self) -> Option<Validation> {
        let active = self.selection.active();
        let valids = self.workbook.engine().validations(self.sheet)?;
        valids.at(active.row, active.col).cloned()
    }

    /// The active cell (with the cells merged with it) in view points, when
    /// it shows.
    pub(crate) fn active_rect(&self) -> Option<Rect> {
        let active = self.selection.active();
        let vp = self.fitted_viewport();
        let (rows, cols) = (self.layout.visible_rows(&vp), self.layout.visible_cols(&vp));
        let row = rows.lines().find(|l| l.index == active.row)?;
        let col = cols.lines().find(|l| l.index == active.col)?;
        let merge = self
            .workbook
            .merges(self.sheet)
            .into_iter()
            .find(|m| m.contains(active));
        let (w, h) = match merge {
            Some(m) => (
                self.layout.col_pos(&vp, m.right) + self.layout.cols.size(m.right) - col.pos,
                self.layout.row_pos(&vp, m.bottom) + self.layout.rows.size(m.bottom) - row.pos,
            ),
            None => (col.size, row.size),
        };
        Some(Rect::new(col.pos, row.pos, w, h))
    }

    /// The button of the active cell's list: at the right of the cell, or
    /// in it at the view's edge.
    pub(crate) fn list_button(&self) -> Option<Rect> {
        self.active_rule()
            .filter(|r| r.kind == ValidKind::List && r.dropdown)?;
        let cell = self.active_rect()?;
        let room = self.viewport.width;
        let x = if cell.right() + FILTER_BUTTON <= room {
            cell.right()
        } else {
            cell.right().min(room) - FILTER_BUTTON
        };
        let h = FILTER_BUTTON.min(cell.h);
        Some(Rect::new(x, cell.bottom() - h, FILTER_BUTTON, h))
    }

    /// Opens the active cell's list. Whether it has one.
    pub(crate) fn open_list(&mut self) -> bool {
        if self
            .active_rule()
            .is_none_or(|r| r.kind != ValidKind::List || !r.dropdown)
        {
            return false;
        }
        let CellRef { row, col } = self.selection.active();
        self.reveal(CellRef { row, col });
        let sheet = self.sheet;
        let calculates = self.workbook.engine().list_calculates(sheet, row, col);
        self.read_engine(
            self.calculating_size(calculates),
            Box::new(move |engine| Searched::List(engine.list_items(sheet, row, col))),
        );
        true
    }

    /// The items of the list came.
    pub(crate) fn list_read(&mut self, items: Vec<ListItem>) {
        let active = self.selection.active();
        let now = self
            .workbook
            .engine()
            .display(self.sheet, active.row, active.col)
            .map(|s| s.text)
            .unwrap_or_default();
        let at = items.iter().position(|i| i.shown == now).unwrap_or(0);
        if let Some(cell) = self.active_rect() {
            self.valid_list = Some(ListChoice {
                items,
                at,
                cell: on_screen(&cell, self.zoom()),
            });
        }
    }

    /// Enters an item of the list, as if it was typed.
    fn pick(&mut self, input: String) {
        let cell = self.selection.active();
        let now = self
            .workbook
            .engine()
            .content(self.sheet, cell.row, cell.col);
        if now.as_deref() == Ok(input.as_str()) {
            return;
        }
        let before = self.history.changes();
        self.run(Box::new(SetCells::typing(
            self.sheet, cell.row, cell.col, input,
        )));
        if self.history.changes() != before {
            self.after_typing(cell, false);
        }
    }

    // ----- The message beside the cell ------------------------------------

    /// The active cell's message, below it (above it without room).
    pub fn prompt(&self) -> Option<Prompt> {
        let rule = self
            .active_rule()
            .filter(|r| r.show_prompt && !(r.prompt_title.is_empty() && r.prompt.is_empty()))?;
        // A box of the screen: as large at every zoom.
        let cell = on_screen(&self.active_rect()?, self.zoom());
        let room = PROMPT_WIDTH - 16.0;
        let lines: f64 = rule
            .prompt_title
            .lines()
            .chain(rule.prompt.lines())
            .map(|l| ((self.measure)(CELL_FONT, l) / room).ceil().max(1.0))
            .sum();
        let height = lines * 19.0 + 14.0;
        let (w, h) = self.screen;
        let x = (cell.x + cell.w / 2.0).min(w - PROMPT_WIDTH - 4.0).max(0.0);
        let below = cell.bottom() + 6.0;
        let above = cell.y - height - 6.0;
        let y = if below + height > h && above >= 0.0 {
            above
        } else {
            below
        };
        Some(Prompt {
            x,
            y,
            title: rule.prompt_title,
            text: rule.prompt,
        })
    }

    // ----- Entries that don't fit -----------------------------------------

    /// Whether `cell` takes `input`, typed and about to be entered by `how`.
    /// If not (or if only the worker can tell) the editor stays, and Excel's
    /// alert, or the worker's answer, goes on from there.
    pub(crate) fn takes_entry(&mut self, cell: CellRef, input: &str, how: Commit) -> bool {
        let (sheet, CellRef { row, col }) = (self.sheet, cell);
        let engine = self.workbook.engine();
        let judged = engine
            .validations(sheet)
            .is_some_and(|v| v.at(row, col).is_some());
        if !judged {
            return true;
        }
        let size = self.calculating_size(engine.input_calculates(sheet, row, col, input));
        if size == 0 {
            let accepts = self
                .workbook
                .engine_mut()
                .accepts_input(sheet, row, col, input);
            if accepts != Ok(false) {
                return true;
            }
            self.entry = Some(how);
            self.ask_entry(cell);
            return false;
        }
        self.entry = Some(how);
        self.entry_out = true;
        self.hide_editor = true;
        let input = input.to_owned();
        self.read_engine(
            size,
            Box::new(move |engine| {
                Searched::Accepts(engine.accepts_input(sheet, row, col, &input) != Ok(false))
            }),
        );
        false
    }

    /// The worker's answer for [`GridModel::takes_entry`].
    pub(crate) fn entry_checked(&mut self, accepts: bool) {
        if accepts {
            return self.answer_entry(Entry::Keep);
        }
        // What came after was for an entry that isn't made.
        self.queue.clear();
        self.hide_editor = false;
        match self.editor.as_ref().map(|e| e.cell()) {
            Some(cell) => self.ask_entry(cell),
            None => self.entry = None,
        }
    }

    /// Excel's alert for an entry that doesn't fit.
    fn ask_entry(&mut self, cell: CellRef) {
        let valids = self.workbook.engine().validations(self.sheet);
        let Some(rule) = valids.as_ref().and_then(|v| v.at(cell.row, cell.col)) else {
            return;
        };
        let or = |text: &str, other: &str| if text.is_empty() { other } else { text }.to_owned();
        let mut text = or(
            &rule.error,
            "This value doesn't match the data validation restrictions defined for this cell.",
        );
        let answer = |a| Input::Data(DataAction::Valid(ValidAction::Answer(a)));
        // The last answer is the one Enter gives.
        let answers = match rule.alert {
            AlertStyle::Stop => vec![("Retry", answer(Entry::Edit))],
            AlertStyle::Warning => {
                text.push_str("\n\nContinue?");
                vec![("Yes", answer(Entry::Keep)), ("No", answer(Entry::Edit))]
            }
            AlertStyle::Information => vec![("OK", answer(Entry::Keep))],
        };
        let ask = Ask {
            title: or(&rule.error_title, "FastSpreadsheet"),
            text,
            answers,
            otherwise: ("Cancel", Some(answer(Entry::Drop))),
        };
        self.alerts.push_back(Alert::Ask(Box::new(ask)));
    }

    pub(crate) fn answer_entry(&mut self, answer: Entry) {
        let Some(how) = self.entry.take() else {
            return;
        };
        match answer {
            Entry::Keep => self.enter(how),
            Entry::Edit => {
                self.hide_editor = false;
                if let Some(editor) = &mut self.editor {
                    let end = editor.text().chars().count();
                    editor.selection_changed(0, end);
                    self.push += 1;
                }
            }
            Entry::Drop => {
                self.editor = None;
                self.hide_editor = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{PasteKind, PasteSpecial};
    use crate::editing::EditKey;
    use fs_core::{Advance, CellRange, Workbook};

    fn model(cells: &[(&str, &str)]) -> GridModel {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (at, text) in cells {
            let at = cell(at);
            assert_eq!(wb.set_input(0, at.row, at.col, text), Ok(()));
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, |_, text| text.chars().count() as f64 * 8.0);
        m.resize(1000.0, 600.0);
        m
    }

    fn cell(a1: &str) -> CellRef {
        let r = CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"));
        CellRef {
            row: r.top,
            col: r.left,
        }
    }

    fn select(m: &mut GridModel, a1: &str) {
        let range = CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"));
        m.selection.select_range(range, cell(a1));
    }

    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        work(m);
    }

    fn work(m: &mut GridModel) {
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn act(m: &mut GridModel, action: ValidAction) {
        send(m, Input::Data(DataAction::Valid(action)));
    }

    /// The window's draft for the cells of `a1`.
    fn open(m: &mut GridModel, a1: &str) -> Box<ValidDraft> {
        select(m, a1);
        act(m, ValidAction::Open);
        draft(m)
    }

    fn draft(m: &mut GridModel) -> Box<ValidDraft> {
        match m.dialog.take() {
            Some(Dialog::Valid(draft)) => draft,
            other => panic!("{other:?}"),
        }
    }

    fn apply(m: &mut GridModel, draft: Box<ValidDraft>) {
        act(m, ValidAction::Apply { draft, sure: false });
    }

    fn set(m: &mut GridModel, a1: &str, kind: ValidKind, op: CellOp, a: &str, b: &str) {
        let mut d = open(m, a1);
        (d.rule.kind, d.rule.op) = (kind, op);
        (d.a, d.b) = (a.to_owned(), b.to_owned());
        apply(m, d);
        assert_eq!(m.alerts, [], "{a} {b}");
    }

    fn refused(m: &mut GridModel) -> String {
        match m.alerts.pop_front() {
            Some(Alert::Refused(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    fn ask(m: &mut GridModel) -> Ask {
        match m.alerts.pop_front() {
            Some(Alert::Ask(ask)) => *ask,
            other => panic!("{other:?}"),
        }
    }

    /// Gives the answer named `name`.
    fn answer(m: &mut GridModel, ask: &Ask, name: &str) {
        let input = ask
            .answers
            .iter()
            .find(|a| a.0 == name)
            .map(|a| a.1.clone())
            .or_else(|| ask.otherwise.1.clone().filter(|_| ask.otherwise.0 == name))
            .unwrap_or_else(|| panic!("no {name}: {ask:?}"));
        send(m, input);
    }

    fn enter(m: &mut GridModel, text: &str) {
        send(m, Input::Type(text.to_owned()));
        send(m, Input::EditKey(EditKey::Commit(Advance::Down)));
    }

    fn content(m: &GridModel, a1: &str) -> String {
        let at = cell(a1);
        let content = m.workbook.engine().content(0, at.row, at.col);
        content.unwrap_or_else(|e| panic!("{e}"))
    }

    fn rules(m: &GridModel) -> Vec<(String, String, String)> {
        let valids = m.sheet_validations();
        let each = valids.rules.iter().map(|r| {
            let cells = crate::rules::applies_text(r.areas()).replace(['=', '$'], "");
            let mut cells: Vec<&str> = cells.split(',').collect();
            cells.sort_unstable();
            (cells.join(","), r.a.clone(), r.b.clone())
        });
        each.collect()
    }

    #[test]
    fn the_window_makes_changes_and_clears_a_rule() {
        let mut m = model(&[]);
        use CellOp::{Between, Greater};
        set(&mut m, "A1:A3", ValidKind::Whole, Between, "1", "=C1*2");
        let rule = |cells: &str, a: &str, b: &str| (cells.to_owned(), a.to_owned(), b.to_owned());
        assert_eq!(rules(&m), [rule("A1:A3", "1", "C1*2")]);
        // Formulas show as the active cell reads them.
        let d = open(&mut m, "A2");
        assert_eq!((d.a.as_str(), d.b.as_str()), ("1", "=C2*2"));
        // Everywhere: also the other cells with that rule.
        let mut d = open(&mut m, "A2");
        d.rule.op = Greater;
        d.a = "1/5/2024".to_owned();
        d.rule.kind = ValidKind::Date;
        d.everywhere = true;
        apply(&mut m, d);
        assert_eq!(rules(&m), [rule("A1:A3", "45296", "")]);
        let d = open(&mut m, "A1:A3");
        assert_eq!(d.a, "1/5/2024");
        // Clear All, then OK.
        let mut d = open(&mut m, "A2");
        d.clear();
        apply(&mut m, d);
        assert_eq!(rules(&m), [rule("A1,A3", "45296", "")]);
        m.undo();
        assert_eq!(rules(&m), [rule("A1:A3", "45296", "")]);
    }

    #[test]
    fn the_window_refuses_what_excel_refuses() {
        use CellOp::{Between, Greater};
        let mut m = model(&[("F1", "a"), ("F2", "b"), ("G1", "c")]);
        let cases = [
            (
                ValidKind::Whole,
                Between,
                "1",
                "",
                "You must enter both a Minimum and a Maximum.",
            ),
            (
                ValidKind::Whole,
                Between,
                "5",
                "1",
                "The Maximum must be greater than or equal to the Minimum.",
            ),
            (
                ValidKind::Time,
                Between,
                "9:30 PM",
                "9:30",
                "The End time must be greater than or equal to the Start time.",
            ),
            (
                ValidKind::Whole,
                Greater,
                "",
                "",
                "You must enter a Minimum.",
            ),
            (ValidKind::List, Between, "", "", "You must enter a Source."),
            (
                ValidKind::List,
                Between,
                "=$F$1:$G$2",
                "",
                "The list source must be a delimited list, or a reference to a single row or column.",
            ),
            (
                ValidKind::Custom,
                Between,
                "=",
                "",
                "You must enter a Formula.",
            ),
        ];
        for (kind, op, a, b, why) in cases {
            let mut d = open(&mut m, "A1");
            (d.rule.kind, d.rule.op) = (kind, op);
            (d.a, d.b) = (a.to_owned(), b.to_owned());
            apply(&mut m, d.clone());
            assert_eq!(refused(&mut m), why);
            assert_eq!(draft(&mut m), d, "the window is back");
            assert!(rules(&m).is_empty());
        }
        let mut d = open(&mut m, "A1");
        d.rule.kind = ValidKind::Decimal;
        d.rule.op = Greater;
        d.a = "abc".to_owned();
        apply(&mut m, d);
        assert!(refused(&mut m).starts_with("The Minimum must be a number"));
        // A formula that can't be read, and one that comes to an error.
        let mut d = draft(&mut m);
        d.a = "=1+".to_owned();
        apply(&mut m, d);
        assert_eq!(m.alerts.pop_front(), Some(Alert::FormulaProblem));
        let mut d = draft(&mut m);
        d.a = "=1/0".to_owned();
        apply(&mut m, d.clone());
        let a = ask(&mut m);
        assert_eq!(
            a.text,
            "The Minimum currently evaluates to an error. Do you want to continue?"
        );
        answer(&mut m, &a, "No");
        assert_eq!(draft(&mut m), d);
        answer(&mut m, &a, "Yes");
        assert_eq!(rules(&m).len(), 1);
    }

    #[test]
    fn cells_with_other_rules_are_asked_about() {
        let mut m = model(&[]);
        set(
            &mut m,
            "A1:A2",
            ValidKind::List,
            CellOp::Between,
            "x, \"y\"",
            "",
        );
        select(&mut m, "A1:A5");
        act(&mut m, ValidAction::Open);
        let a = ask(&mut m);
        assert!(a.text.contains("without Data Validation settings"));
        answer(&mut m, &a, "Yes");
        let d = draft(&mut m);
        assert_eq!(d.a, "x, \"y\"");
        apply(&mut m, d);
        assert_eq!(rules(&m)[0].0, "A1:A5");
        set(
            &mut m,
            "B1",
            ValidKind::Custom,
            CellOp::Between,
            "=A1=1",
            "",
        );
        select(&mut m, "A1:B5");
        act(&mut m, ValidAction::Open);
        let a = ask(&mut m);
        assert!(a.text.contains("more than one type"));
        answer(&mut m, &a, "OK");
        let d = draft(&mut m);
        assert_eq!((d.rule.kind, d.a.as_str()), (ValidKind::Any, ""));
    }

    #[test]
    fn an_entry_that_does_not_fit_gets_excels_alert() {
        let mut m = model(&[("A1", "5")]);
        set(
            &mut m,
            "A1:A9",
            ValidKind::Whole,
            CellOp::Between,
            "1",
            "10",
        );
        select(&mut m, "A1");
        enter(&mut m, "7");
        assert_eq!(content(&m, "A1"), "7");
        assert_eq!(m.selection.active(), cell("A2"));
        // Stop: Retry goes on editing, Cancel forgets it.
        select(&mut m, "A1");
        enter(&mut m, "70");
        let a = ask(&mut m);
        assert_eq!(a.title, "FastSpreadsheet");
        assert!(
            a.text
                .starts_with("This value doesn't match the data validation")
        );
        answer(&mut m, &a, "Retry");
        let editor = m
            .editor
            .as_ref()
            .map(|e| (e.text().to_owned(), e.selection()));
        assert_eq!(editor, Some(("70".to_owned(), (0, 2))));
        send(&mut m, Input::EditKey(EditKey::Commit(Advance::Down)));
        let a = ask(&mut m);
        answer(&mut m, &a, "Cancel");
        assert!(m.editor.is_none());
        assert_eq!(content(&m, "A1"), "7");
        assert_eq!(m.selection.active(), cell("A1"));
        // Warning: Yes enters it and goes on as Enter would.
        let mut d = open(&mut m, "A1:A9");
        d.rule.alert = AlertStyle::Warning;
        d.rule.error_title = "Careful".to_owned();
        d.rule.error = "1 to 10".to_owned();
        apply(&mut m, d);
        select(&mut m, "A1");
        enter(&mut m, "70");
        let a = ask(&mut m);
        assert_eq!(
            (a.title.as_str(), a.text.as_str()),
            ("Careful", "1 to 10\n\nContinue?")
        );
        answer(&mut m, &a, "Yes");
        assert_eq!(content(&m, "A1"), "70");
        assert_eq!(m.selection.active(), cell("A2"));
        assert!(m.workbook.engine().validations(0).is_some());
        // Deleting isn't typing.
        select(&mut m, "A1");
        send(
            &mut m,
            Input::Key(crate::model::GridKey::Delete, crate::model::Mods::default()),
        );
        assert_eq!(content(&m, "A1"), "");
        assert_eq!(m.alerts, []);
    }

    #[test]
    fn a_slow_check_runs_on_the_worker_and_input_waits() {
        let mut m = model(&[("B1", "=SUM(A1:A9)")]);
        set(
            &mut m,
            "A1:A9",
            ValidKind::Custom,
            CellOp::Between,
            "=$B$1<=10",
            "",
        );
        // As in a workbook just opened: nobody knows how long it takes.
        m.recalc_measured = false;
        select(&mut m, "A1");
        m.input(Input::Type("8".to_owned()));
        m.input(Input::EditKey(EditKey::Commit(Advance::Down)));
        assert!(m.workbook.is_calculating());
        m.input(Input::Type("1".to_owned()));
        m.input(Input::EditKey(EditKey::Commit(Advance::Down)));
        work(&mut m);
        assert_eq!(
            (content(&m, "A1"), content(&m, "A2")),
            ("8".into(), "1".into())
        );
        // A press elsewhere commits, then selects.
        m.recalc_measured = false;
        m.input(Input::Type("1".to_owned()));
        let (x, y) = {
            let vp = m.fitted_viewport();
            (
                m.layout.col_pos(&vp, 4) + 5.0,
                m.layout.row_pos(&vp, 6) + 5.0,
            )
        };
        let press = Input::Press {
            x,
            y,
            mods: crate::model::Mods::default(),
            clicks: 1,
        };
        m.input(press.clone());
        work(&mut m);
        assert_eq!(content(&m, "A3"), "1");
        assert_eq!(m.selection.active(), cell("D6"));
        // Refused: what waited behind it is dropped, the editor is back.
        m.recalc_measured = false;
        select(&mut m, "A4");
        m.input(Input::Type("9".to_owned()));
        m.input(press);
        m.input(Input::Type("z".to_owned()));
        work(&mut m);
        let a = ask(&mut m);
        assert_eq!(m.alerts, [], "asked once");
        answer(&mut m, &a, "Cancel");
        assert_eq!(content(&m, "A4"), "");
        assert_eq!(m.selection.active(), cell("A4"));
        assert!(!m.is_busy());
    }

    #[test]
    fn a_cell_offers_its_list() {
        let mut m = model(&[("F1", "red"), ("F2", "green"), ("A2", "green")]);
        set(
            &mut m,
            "A1:A5",
            ValidKind::List,
            CellOp::Between,
            "=$F$1:$F$2",
            "",
        );
        select(&mut m, "A2");
        let Some(button) = m.list_button() else {
            panic!("no button");
        };
        let b = m.active_rect().map(|r| r.right());
        assert_eq!(Some(button.x), b, "right of the cell");
        send(
            &mut m,
            Input::Press {
                x: button.x + 4.0,
                y: button.y + 4.0,
                mods: crate::model::Mods::default(),
                clicks: 1,
            },
        );
        let Some(list) = m.valid_list.take() else {
            panic!("no list");
        };
        assert_eq!((list.items.len(), list.at), (2, 1));
        assert_eq!(m.selection.active(), cell("A2"));
        act(&mut m, ValidAction::Pick(list.items[0].input.clone()));
        assert_eq!(content(&m, "A2"), "red");
        m.undo();
        assert_eq!(content(&m, "A2"), "green");
        // No button without the switch, and none elsewhere.
        select(&mut m, "B2");
        assert_eq!(m.list_button(), None);
        let mut d = open(&mut m, "A2");
        d.rule.dropdown = false;
        apply(&mut m, d);
        assert_eq!(m.list_button(), None);
        act(&mut m, ValidAction::OpenList);
        assert_eq!(m.valid_list, None);
    }

    #[test]
    fn the_message_follows_the_active_cell() {
        let mut m = model(&[]);
        let mut d = open(&mut m, "B2:B900");
        d.rule.prompt_title = "Pick".to_owned();
        d.rule.prompt = "One of\nthese".to_owned();
        apply(&mut m, d);
        let Some(p) = m.prompt() else {
            panic!("no message");
        };
        assert_eq!(
            (p.title.as_str(), p.text.as_str()),
            ("Pick", "One of\nthese")
        );
        let Some(r) = m.active_rect() else {
            panic!("not shown");
        };
        assert!(p.y > r.bottom() && p.x > r.x);
        select(&mut m, "A1");
        assert_eq!(m.prompt(), None);
        // At the bottom of the view it goes above the cell.
        select(&mut m, "B600");
        m.reveal(cell("B600"));
        assert!(
            m.prompt()
                .zip(m.active_rect())
                .is_some_and(|(p, r)| p.y < r.y)
        );
    }

    #[test]
    fn clear_all_and_paste_special_take_rules_along() {
        let mut m = model(&[("A1", "5")]);
        set(&mut m, "A1:A3", ValidKind::Whole, CellOp::Greater, "1", "");
        select(&mut m, "A1");
        m.copy(false);
        select(&mut m, "C1:C2");
        let special = PasteSpecial {
            what: PasteKind::Validation,
            ..PasteSpecial::default()
        };
        m.paste(special, true);
        let cells = |m: &GridModel| -> Vec<String> { rules(m).into_iter().map(|r| r.0).collect() };
        assert_eq!(cells(&m), ["A1:A3,C1:C2"]);
        assert_eq!(content(&m, "C1"), "", "only the rule");
        select(&mut m, "A1:A2");
        send(&mut m, Input::Action(crate::actions::Action::ClearAll));
        assert_eq!(cells(&m), ["A3,C1:C2"]);
        assert_eq!(content(&m, "A1"), "");
        m.undo();
        assert_eq!(cells(&m), ["A1:A3,C1:C2"]);
        assert_eq!(content(&m, "A1"), "5");
    }
}
