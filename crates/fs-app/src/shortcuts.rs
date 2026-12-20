//! Excel's everyday keys that are no command of the ribbon: the date and
//! time, the cell above, repeating the last action, extending and adding to
//! the selection with F8, jumping around it, and inserting or deleting cells
//! that shift their neighbors. Plain Rust, tested without a window.

use fs_calc::{Axis, CellArea, LineShift};
use fs_core::filter::visible_parts;
use fs_core::navigation::current_region;
use fs_core::structure::ShiftLines;
use fs_core::{CellRange, CellRef, Selection};
use fs_render::scene::Rect;

use crate::actions::Action;
use crate::data::Dialog;
use crate::editing::{Alert, Ask, Input};
use crate::format_cells::FormatPage;
use crate::formatting::FormatAction;
use crate::model::{GridKey, GridModel, Mods};
use crate::sheets::{ContextKind, FindAction, LineAction, SheetAction};

/// A key of ours with no older input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickKey {
    /// Ctrl+; and Ctrl+Shift+: type the date or the time.
    Now { time: bool },
    /// Ctrl+' and Ctrl+Shift+" copy the formula or the value above.
    CopyAbove { value: bool },
    /// F4.
    Repeat,
    /// F9.
    Calculate,
    /// Ctrl+Backspace scrolls to the active cell.
    ShowActive,
    /// Ctrl+. goes around the selection's corners.
    NextCorner,
    /// Shift+Backspace leaves only the active cell selected.
    OnlyActive,
    /// Ctrl+Shift+Space.
    EntireSheet,
    /// Ctrl+Shift+8: the block of data around the active cell.
    Region,
    /// F8: moving extends the selection.
    ExtendMode,
    /// Shift+F8: moving adds to it.
    AddMode,
    /// Alt+; leaves out what is hidden.
    VisibleCells,
    /// Shift+F4 and Ctrl+Shift+F4.
    FindAgain { backwards: bool },
    /// Ctrl+1 (and Ctrl+Shift+F, Ctrl+Shift+P).
    FormatCells(FormatPage),
    /// Ctrl+Plus, Ctrl+Minus: asks what shifts.
    AskCells { insert: bool },
}

/// What moving does to the selection (F8, Shift+F8).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SelectMode {
    #[default]
    Normal,
    Extend,
    /// Adds to these.
    Add(Selection),
}

/// The Insert and Delete windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellsChoice {
    pub insert: bool,
    /// Whole rows or columns, not only the cells.
    pub lines: bool,
    pub axis: Axis,
}

impl CellsChoice {
    /// The action OK makes.
    pub fn action(self) -> LineAction {
        match (self.lines, self.insert) {
            (true, true) => LineAction::Insert(self.axis),
            (true, false) => LineAction::Delete(self.axis),
            (false, insert) => LineAction::Cells {
                insert,
                axis: self.axis,
                sure: false,
            },
        }
    }
}

/// The most parts Alt+; makes of a selection.
const MAX_PARTS: usize = 20_000;

/// Whether F4 makes `input` again.
fn repeats(input: &Input) -> bool {
    match input {
        Input::Format(action) => !matches!(
            action,
            FormatAction::PainterStart { .. } | FormatAction::PainterCancel
        ),
        Input::Action(action) => !matches!(
            action,
            Action::AutoSum(_) | Action::Function(_) | Action::Name(_) | Action::Freeze(_)
        ),
        Input::Lines(_) => true,
        Input::Key(key, _) => matches!(
            key,
            GridKey::Delete | GridKey::FillDown | GridKey::FillRight
        ),
        Input::Sheet(action) => {
            matches!(action, SheetAction::InsertBefore | SheetAction::InsertAfter)
        }
        _ => false,
    }
}

/// Whether `input` changes the workbook some other way, after which F4 has
/// nothing to repeat.
fn forgets(input: &Input) -> bool {
    matches!(
        input,
        Input::Paste { .. }
            | Input::PasteForeign { .. }
            | Input::EditKey(_)
            | Input::Opened(_)
            | Input::NewWorkbook
            | Input::Data(_)
    )
}

fn area(r: CellRange) -> CellArea {
    CellArea {
        top: r.top,
        left: r.left,
        bottom: r.bottom,
        right: r.right,
    }
}

/// What is left of `first..=last` without the sorted `hidden` lines.
fn shown_runs(first: u32, last: u32, hidden: &[u32]) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut from = first;
    let start = hidden.partition_point(|&h| h < first);
    for &h in hidden[start..].iter().take_while(|&&h| h <= last) {
        if h > from {
            runs.push((from, h - 1));
        }
        from = h + 1;
    }
    if from <= last {
        runs.push((from, last));
    }
    runs
}

impl GridModel {
    /// Keeps `input` for F4 when it can be made again.
    pub(crate) fn remember_action(&mut self, input: &Input) {
        if repeats(input) {
            if self.editor.is_none() {
                self.last_action = Some(match input {
                    // Again, it asks about merged cells again.
                    Input::Lines(LineAction::Cells { insert, axis, .. }) => {
                        Input::Lines(LineAction::Cells {
                            insert: *insert,
                            axis: *axis,
                            sure: false,
                        })
                    }
                    _ => input.clone(),
                });
            }
        } else if forgets(input) {
            self.last_action = None;
        }
    }

    /// F4 and Ctrl+Y: redoes what was undone, else makes the last action
    /// again on what is selected now.
    pub(crate) fn repeat_action(&mut self) {
        if self.history.redo_label().is_some() {
            self.redo();
        } else if let Some(input) = self.last_action.clone() {
            self.input(input);
        }
    }

    pub(crate) fn quick_key(&mut self, key: QuickKey) {
        match key {
            QuickKey::Now { time } => return self.type_text(&fs_calc::now_text(time)),
            QuickKey::CopyAbove { value } => return self.copy_above(value),
            _ if self.editor.is_some() => return,
            _ => {}
        }
        self.message = None;
        match key {
            QuickKey::Now { .. } | QuickKey::CopyAbove { .. } => {}
            QuickKey::Repeat => self.repeat_action(),
            QuickKey::Calculate => {
                self.workbook.mark_dirty();
                self.recalc();
            }
            QuickKey::ShowActive => self.reveal(self.selection.active()),
            QuickKey::NextCorner => self.next_corner(),
            QuickKey::OnlyActive => {
                let active = self.selection.active();
                self.selection.select_cell(active);
                self.fit_selection();
            }
            QuickKey::EntireSheet => self.selection.select_all(),
            QuickKey::Region => {
                let active = self.selection.active();
                let region = current_region(active, &self.workbook.sheet(self.sheet));
                self.selection.select_range(region, active);
            }
            QuickKey::ExtendMode => {
                self.select_mode = match self.select_mode {
                    SelectMode::Extend => SelectMode::Normal,
                    _ => SelectMode::Extend,
                };
            }
            QuickKey::AddMode => {
                self.select_mode = match self.select_mode {
                    SelectMode::Add(_) => SelectMode::Normal,
                    _ => SelectMode::Add(self.selection.clone()),
                };
            }
            QuickKey::VisibleCells => self.select_visible(),
            QuickKey::FindAgain { backwards } => {
                if let Some(options) = self.last_find.clone() {
                    self.find(&options, FindAction::Next { backwards });
                }
            }
            QuickKey::FormatCells(page) => self.open_format_window(page),
            QuickKey::AskCells { insert } => self.ask_cells(insert),
        }
    }

    fn fit_selection(&mut self) {
        let merges = self.workbook.merges(self.sheet);
        self.selection.fit_merges(&merges);
    }

    /// The formula above exactly as it is, or its value, into the cell.
    fn copy_above(&mut self, value: bool) {
        let cell = match &self.editor {
            Some(editor) => editor.cell(),
            None => self.selection.active(),
        };
        if cell.row == 1 || self.workbook.is_calculating() {
            return;
        }
        let (row, col) = (cell.row - 1, cell.col);
        let engine = self.workbook.engine();
        let content = engine.content(self.sheet, row, col).unwrap_or_default();
        let text = if value && content.starts_with('=') {
            match engine.number_at(self.sheet, row, col) {
                Some(number) => number.to_string(),
                None => engine
                    .display_value(self.sheet, row, col)
                    .unwrap_or_default(),
            }
        } else {
            content
        };
        if !text.is_empty() {
            self.type_text(&text);
        }
    }

    /// The active cell goes clockwise to the block's next corner.
    fn next_corner(&mut self) {
        let r = self.selection.last();
        let a = self.selection.active();
        let corners = [
            (r.top, r.left),
            (r.top, r.right),
            (r.bottom, r.right),
            (r.bottom, r.left),
        ];
        let at = corners.iter().rposition(|&c| c == (a.row, a.col));
        // A line's ends are two corners each: on to the next other one.
        let next = match at {
            Some(i) => (1..=corners.len())
                .map(|step| corners[(i + step) % corners.len()])
                .find(|&c| c != (a.row, a.col)),
            None => Some(corners[0]),
        };
        let Some((row, col)) = next else { return };
        let to = CellRef { row, col };
        self.selection = Selection::of(self.selection.ranges().to_vec(), to);
        self.reveal(to);
    }

    fn select_visible(&mut self) {
        let engine = self.workbook.engine();
        let rows = engine.hidden_lines(self.sheet, Axis::Rows);
        let cols = engine.hidden_lines(self.sheet, Axis::Cols);
        let mut parts = Vec::new();
        // A filter's rows are hidden in their own list.
        for r in visible_parts(&self.workbook, self.sheet, self.selection.ranges()) {
            for &(top, bottom) in &shown_runs(r.top, r.bottom, &rows) {
                for &(left, right) in &shown_runs(r.left, r.right, &cols) {
                    parts.push(CellRange {
                        top,
                        left,
                        bottom,
                        right,
                    });
                }
            }
            if parts.len() > MAX_PARTS {
                self.message = Some("The selection has too many hidden parts.".to_owned());
                return;
            }
        }
        let active = self.selection.active();
        let Some(first) = parts.first().copied() else {
            return;
        };
        let active = if parts.iter().any(|r| r.contains(active)) {
            active
        } else {
            CellRef {
                row: first.top,
                col: first.left,
            }
        };
        self.selection = Selection::of(parts, active);
    }

    // ----- F8 ------------------------------------------------------------

    /// The keys held for a press, with what F8 or Shift+F8 adds.
    pub(crate) fn press_mods(&self, mods: Mods) -> Mods {
        match self.select_mode {
            SelectMode::Normal => mods,
            SelectMode::Extend => Mods {
                shift: true,
                ..mods
            },
            SelectMode::Add(_) => Mods { ctrl: true, ..mods },
        }
    }

    /// Before a key moves the selection: the keys held with it.
    pub(crate) fn before_move(&mut self, mods: Mods) -> Mods {
        match self.select_mode {
            SelectMode::Normal => mods,
            SelectMode::Extend => Mods {
                shift: true,
                ..mods
            },
            SelectMode::Add(_) => {
                if !mods.shift {
                    let active = self.selection.active();
                    self.selection.select_cell(active);
                }
                mods
            }
        }
    }

    /// After it: Shift+F8's blocks are back, with the cell moved to.
    pub(crate) fn after_move(&mut self, mods: Mods) {
        let SelectMode::Add(base) = &mut self.select_mode else {
            return;
        };
        if mods.shift {
            *base = self.selection.clone();
        } else {
            let to = self.selection.active();
            self.selection = base.clone();
            self.selection.add_cell(to);
            self.fit_selection();
        }
    }

    /// A drag ended: Shift+F8 goes on from what is selected now.
    pub(crate) fn keep_added(&mut self) {
        if let SelectMode::Add(base) = &mut self.select_mode {
            *base = self.selection.clone();
        }
    }

    // ----- Cells that shift ------------------------------------------------

    /// Ctrl+Plus and Ctrl+Minus: whole lines at once, else Excel's window.
    fn ask_cells(&mut self, insert: bool) {
        if let Some(axis) = self.selected_axis() {
            let lines = CellsChoice {
                insert,
                lines: true,
                axis,
            };
            return self.line_action(lines.action());
        }
        let r = self.selection.last();
        // As Excel guesses: a block taller than wide goes sideways.
        let tall = r.bottom - r.top > r.right - r.left;
        self.dialog = Some(Dialog::Cells(CellsChoice {
            insert,
            lines: false,
            axis: if tall { Axis::Cols } else { Axis::Rows },
        }));
    }

    /// Inserts or deletes the selected cells, whose neighbors shift.
    /// `sure`: merged cells may come apart.
    pub(crate) fn shift_cells(&mut self, insert: bool, axis: Axis, sure: bool) {
        let [range] = self.selection.ranges() else {
            self.refuse("This action won't work on multiple selections.");
            return;
        };
        let range = *range;
        // A block of whole lines shifts as lines do.
        let lines = match axis {
            Axis::Rows => range.is_whole_rows(),
            Axis::Cols => range.is_whole_cols(),
        };
        if lines {
            return self.line_action(if insert {
                LineAction::Insert(axis)
            } else {
                LineAction::Delete(axis)
            });
        }
        let shift = LineShift::cells(axis, area(range), insert);
        let merges = self.workbook.merges(self.sheet);
        if !sure && merges.iter().any(|m| shift.pulls(&area(*m))) {
            let yes = LineAction::Cells {
                insert,
                axis,
                sure: true,
            };
            self.alerts.push_back(Alert::Ask(Box::new(Ask {
                title: "Merged cells".to_owned(),
                text: "This operation will cause some merged cells to unmerge. Do you wish to \
                       continue?"
                    .to_owned(),
                answers: vec![("Continue", Input::Lines(yes))],
                otherwise: ("Cancel", None),
            })));
            return;
        }
        let command = ShiftLines::cells(&self.workbook, self.sheet, axis, &range, insert);
        self.run_or_refuse(Box::new(command));
    }

    /// What the menu opened by the keyboard is for.
    pub fn context_kind(&self) -> ContextKind {
        if self.has_picked_pictures() {
            return ContextKind::Pictures;
        }
        match self.selected_axis() {
            Some(Axis::Rows) => ContextKind::Rows,
            Some(Axis::Cols) => ContextKind::Cols,
            None => ContextKind::Cells,
        }
    }

    /// Where a menu opened by the keyboard goes: under the active cell, or
    /// near the view's corner when it is scrolled away (view points).
    pub fn menu_point(&self) -> (f64, f64) {
        let Rect { x, y, w, h } = self
            .active_rect()
            .unwrap_or(Rect::new(40.0, 40.0, 0.0, 0.0));
        (x + w / 2.0, y + h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::Workbook;
    use fs_core::navigation::{Direction, NavKey};

    fn model(inputs: &[(u32, u32, &str)]) -> GridModel {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        engine.evaluate();
        let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, |_, t| {
            t.chars().count() as f64 * 7.0
        });
        m.resize(1000.0, 600.0);
        m
    }

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn select(m: &mut GridModel, a1: &str) {
        let r = range(a1);
        let active = CellRef {
            row: r.top,
            col: r.left,
        };
        m.selection.select_range(r, active);
    }

    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn quick(m: &mut GridModel, key: QuickKey) {
        send(m, Input::Quick(key));
    }

    fn arrow(m: &mut GridModel, dir: Direction, shift: bool) {
        let mods = Mods {
            shift,
            ..Mods::default()
        };
        send(m, Input::Key(GridKey::Nav(NavKey::Arrow(dir)), mods));
    }

    fn content(m: &GridModel, row: u32, col: u32) -> String {
        m.workbook.engine().content(0, row, col).unwrap_or_default()
    }

    fn text(m: &GridModel) -> &str {
        m.editor.as_ref().map_or("", |e| e.text())
    }

    #[test]
    fn the_date_and_the_cell_above_are_typed() {
        let mut m = model(&[(1, 1, "=2*21"), (1, 2, "text")]);
        select(&mut m, "A2");
        quick(&mut m, QuickKey::CopyAbove { value: false });
        assert_eq!(text(&m), "=2*21");
        m.editor = None;
        quick(&mut m, QuickKey::CopyAbove { value: true });
        assert_eq!(text(&m), "42");
        m.editor = None;
        quick(&mut m, QuickKey::Now { time: false });
        assert_eq!(text(&m).split('/').count(), 3);
        m.editor = None;
        quick(&mut m, QuickKey::Now { time: true });
        assert!(text(&m).ends_with('M'));
    }

    #[test]
    fn f4_makes_the_last_action_again_elsewhere() {
        let mut m = model(&[(1, 1, "a"), (2, 1, "b")]);
        select(&mut m, "A1");
        send(&mut m, Input::Format(FormatAction::Bold));
        select(&mut m, "A2");
        quick(&mut m, QuickKey::Repeat);
        assert!(m.active_look().font.bold);
        // After an undo, F4 and Ctrl+Y redo it.
        m.undo();
        assert!(!m.active_look().font.bold);
        quick(&mut m, QuickKey::Repeat);
        assert!(m.active_look().font.bold);
        // With nothing to redo, Ctrl+Y repeats: the button's toggle.
        send(&mut m, Input::Key(GridKey::Redo, Mods::default()));
        assert!(!m.active_look().font.bold);
    }

    #[test]
    fn f8_extends_and_shift_f8_adds() {
        let mut m = model(&[]);
        select(&mut m, "B2");
        quick(&mut m, QuickKey::ExtendMode);
        arrow(&mut m, Direction::Right, false);
        arrow(&mut m, Direction::Down, false);
        assert_eq!(m.selection.ranges(), [range("B2:C3")]);
        assert!(m.status().contains("Extend Selection"));
        send(&mut m, Input::Key(GridKey::Escape, Mods::default()));
        arrow(&mut m, Direction::Down, false);
        assert_eq!(m.selection.ranges(), [range("B3")]);

        quick(&mut m, QuickKey::AddMode);
        arrow(&mut m, Direction::Right, false);
        arrow(&mut m, Direction::Right, false);
        arrow(&mut m, Direction::Down, true);
        assert_eq!(m.selection.ranges(), [range("B3"), range("D3:D4")]);
        quick(&mut m, QuickKey::AddMode);
        arrow(&mut m, Direction::Up, false);
        assert_eq!(m.selection.ranges().len(), 1);
    }

    #[test]
    fn corners_regions_and_visible_cells() {
        let mut m = model(&[(2, 2, "a"), (3, 3, "b")]);
        let mut corners = |block: &str, times: usize| -> Vec<String> {
            select(&mut m, block);
            (0..times)
                .map(|_| {
                    quick(&mut m, QuickKey::NextCorner);
                    m.selection.active().to_string()
                })
                .collect()
        };
        assert_eq!(corners("B2:D4", 4), ["D2", "D4", "B4", "B2"]);
        assert_eq!(corners("B2:B4", 3), ["B4", "B2", "B4"]);
        assert_eq!(corners("B2:D2", 3), ["D2", "B2", "D2"]);

        select(&mut m, "B2");
        quick(&mut m, QuickKey::Region);
        assert_eq!(m.selection.ranges(), [range("B2:C3")]);

        select(&mut m, "A3");
        send(&mut m, Input::Lines(LineAction::Hide(Axis::Rows)));
        select(&mut m, "A1:B5");
        quick(&mut m, QuickKey::VisibleCells);
        let mut parts = m.selection.ranges().to_vec();
        parts.sort_by_key(|r| r.top);
        assert_eq!(parts, [range("A1:B2"), range("A4:B5")]);
    }

    #[test]
    fn cells_shift_and_merged_ones_ask_first() {
        let mut m = model(&[(1, 1, "1"), (2, 1, "2"), (1, 2, "x")]);
        select(&mut m, "A1");
        quick(&mut m, QuickKey::AskCells { insert: true });
        let Some(Dialog::Cells(choice)) = m.dialog.take() else {
            panic!("no window");
        };
        assert_eq!(choice.axis, Axis::Rows);
        send(&mut m, Input::Lines(choice.action()));
        assert_eq!(content(&m, 2, 1), "1");
        assert_eq!(content(&m, 1, 2), "x");
        m.undo();
        assert_eq!(content(&m, 1, 1), "1");

        select(&mut m, "B5:B8");
        quick(&mut m, QuickKey::AskCells { insert: false });
        assert!(
            matches!(m.dialog.take(), Some(Dialog::Cells(c)) if c.axis == Axis::Cols && !c.insert)
        );

        select(&mut m, "A4:B4");
        let merge = FormatAction::Merge(fs_core::format::MergeKind::Cells);
        send(&mut m, Input::Format(merge));
        select(&mut m, "A1");
        let down = LineAction::Cells {
            insert: true,
            axis: Axis::Rows,
            sure: false,
        };
        send(&mut m, Input::Lines(down));
        assert_eq!(content(&m, 1, 1), "1");
        let Some(Alert::Ask(ask)) = m.alerts.pop_front() else {
            panic!("it must ask");
        };
        send(&mut m, ask.answers[0].1.clone());
        assert_eq!(content(&m, 2, 1), "1");
        assert!(m.workbook.merges(0).is_empty());
        m.undo();
        assert_eq!(m.workbook.merges(0).len(), 1);
    }
}
