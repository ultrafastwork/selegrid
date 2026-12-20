//! The Data tab's commands on [`GridModel`] (M8): sorting. What they need
//! to ask goes to a window of ours ([`Dialog`], drawn by
//! [`crate::dialogs`]) or to Excel's question ([`Alert::SortExpand`]).
//! Plain Rust, tested without a window.

use fs_calc::{Axis, SortKey, SortOn, ValueKind, column_letters, is_date_format};
use fs_core::sort::{NOTHING_TO_SORT, Sort, SortScope, below_header, has_header, sort_scope};
use fs_core::{CellRange, CellRef};

use crate::chart_edit::ChartDraft;
use crate::editing::Alert;
use crate::filters::{CustomFilter, FilterAction, TopFilter};
use crate::model::GridModel;
use crate::rules::{RuleAction, RuleDraft, RuleList};
use crate::valid::{ValidAction, ValidDraft};

/// Excel's message for several selected blocks.
pub(crate) const ONE_RANGE: &str = "This action won't work on multiple selections.";

/// The most rows looked at for a column's colors.
const COLOR_ROWS: u32 = 20_000;

/// A Data command.
#[derive(Debug, Clone, PartialEq)]
pub enum DataAction {
    /// Sort A to Z (or Z to A) by the active cell's column.
    Sort { descending: bool },
    /// The same over `range`, which the user chose when asked.
    SortRange { range: CellRange, descending: bool },
    /// Opens the Sort window (for `range` when the user chose it).
    CustomSort(Option<CellRange>),
    /// The Sort window's OK.
    ApplySort(SortSpec),
    /// The filter's commands.
    Filter(FilterAction),
    /// Conditional formatting's commands.
    Rules(RuleAction),
    /// Data validation's commands.
    Valid(ValidAction),
}

/// What the Sort window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    /// With the header, if it has one.
    pub range: CellRange,
    /// "My data has headers".
    pub header: bool,
    pub match_case: bool,
    pub levels: Vec<SortKey>,
}

/// The kind of most values of a column: it names the orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnKind {
    #[default]
    Text,
    Number,
    Date,
}

impl ColumnKind {
    /// What Excel calls the ascending and the descending order.
    pub fn orders(self) -> [&'static str; 2] {
        match self {
            ColumnKind::Text => ["A to Z", "Z to A"],
            ColumnKind::Number => ["Smallest to Largest", "Largest to Smallest"],
            ColumnKind::Date => ["Oldest to Newest", "Newest to Oldest"],
        }
    }
}

/// A window of ours, open over the grid.
#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    Sort(SortSpec),
    CustomFilter(CustomFilter),
    TopFilter(TopFilter),
    /// A conditional formatting rule.
    Rule(Box<RuleDraft>),
    /// The conditional formatting rules manager.
    Rules(Box<RuleList>),
    /// Data validation.
    Valid(Box<ValidDraft>),
    /// A chart's titles, legend and data.
    Chart(Box<ChartDraft>),
    /// Format Cells.
    Format(Box<crate::format_cells::FormatDraft>),
    /// Page Setup.
    Page(Box<crate::printing::setup::PageDraft>),
    /// Insert or Delete: what shifts.
    Cells(crate::shortcuts::CellsChoice),
}

impl GridModel {
    pub(crate) fn data_action(&mut self, action: DataAction) {
        self.message = None;
        if let DataAction::Valid(ValidAction::Answer(answer)) = action {
            // It is about the edit that goes on.
            return self.answer_entry(answer);
        }
        if self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        match action {
            DataAction::Sort { descending } => self.sort(None, Some(descending)),
            DataAction::SortRange { range, descending } => self.sort(Some(range), Some(descending)),
            DataAction::CustomSort(range) => self.sort(range, None),
            DataAction::ApplySort(spec) => self.apply_sort(spec),
            DataAction::Filter(action) => self.filter_action(action),
            DataAction::Rules(action) => self.rule_action(action),
            DataAction::Valid(action) => self.valid_action(action),
        }
    }

    pub(crate) fn refuse(&mut self, why: &str) {
        self.alerts.push_back(Alert::Refused(why.to_owned()));
    }

    /// Sorts the selection (or `range`, which the user chose) by the active
    /// cell's column, or opens the Sort window for it (`descending`: `None`).
    fn sort(&mut self, range: Option<CellRange>, descending: Option<bool>) {
        let active = self.selection.active();
        let range = match range {
            Some(range) => range,
            None => {
                let [selected] = self.selection.ranges() else {
                    return self.refuse(ONE_RANGE);
                };
                match sort_scope(&self.workbook, self.sheet, *selected, active) {
                    Some(SortScope::Range(range)) => range,
                    Some(SortScope::Ask { selected, expanded }) => {
                        self.alerts.push_back(Alert::SortExpand {
                            selected,
                            expanded,
                            descending,
                        });
                        return;
                    }
                    None => return self.refuse(NOTHING_TO_SORT),
                }
            }
        };
        let header = has_header(self.workbook.engine(), self.sheet, range);
        let col = active.col.clamp(range.left, range.right);
        let level = SortKey {
            col,
            descending: descending == Some(true),
            on: SortOn::Values,
        };
        let spec = SortSpec {
            range,
            header,
            match_case: false,
            levels: vec![level],
        };
        if descending.is_some() {
            return self.apply_sort(spec);
        }
        // Excel shows what it is about to sort.
        self.select_sorted(&spec);
        self.dialog = Some(Dialog::Sort(spec));
    }

    /// Selects the rows a sort takes, the active cell kept if it is inside.
    fn select_sorted(&mut self, spec: &SortSpec) {
        let range = data_rows(spec);
        let active = self.selection.active();
        let corner = CellRef {
            row: range.top,
            col: range.left,
        };
        let active = if range.contains(active) {
            active
        } else {
            corner
        };
        self.selection.select_range(range, active);
    }

    fn apply_sort(&mut self, spec: SortSpec) {
        let range = data_rows(&spec);
        if spec.levels.is_empty() || range.top >= range.bottom {
            return;
        }
        if self.selection.ranges().len() != 1 || !self.selection.last().is_single_cell() {
            self.select_sorted(&spec);
        }
        self.run_or_refuse(Box::new(Sort::new(
            self.sheet,
            range,
            spec.levels,
            spec.match_case,
        )));
    }

    // ----- What the windows and menus show --------------------------------

    /// What column `col` mostly holds in the rows of `range` (its first
    /// rows tell).
    pub fn column_kind(&self, range: CellRange, col: u32) -> ColumnKind {
        let engine = self.workbook.engine();
        let (mut texts, mut numbers, mut dates) = (0, 0, 0);
        for row in range.top..=range.bottom.min(range.top.saturating_add(50)) {
            match engine.value_kind(self.sheet, row, col) {
                Ok(ValueKind::Number) => {
                    let look = engine.style_look(engine.style_index(self.sheet, row, col));
                    if is_date_format(&look.number_format_code) {
                        dates += 1;
                    } else {
                        numbers += 1;
                    }
                }
                Ok(ValueKind::Text) => texts += 1,
                _ => {}
            }
        }
        if texts >= numbers + dates {
            ColumnKind::Text
        } else if dates >= numbers {
            ColumnKind::Date
        } else {
            ColumnKind::Number
        }
    }

    /// What the active cell's column holds: it names the sort buttons.
    pub fn active_kind(&self) -> ColumnKind {
        let a = self.selection.active();
        self.column_kind(
            CellRange {
                top: a.row,
                left: a.col,
                bottom: a.row,
                right: a.col,
            },
            a.col,
        )
    }

    /// The columns of a sort's range, as its window lists them: their
    /// header, or "Column B".
    pub fn sort_columns(&self, spec: &SortSpec) -> Vec<(u32, String)> {
        let engine = self.workbook.engine();
        (spec.range.left..=spec.range.right)
            .map(|col| {
                let header = if spec.header {
                    engine
                        .display(self.sheet, spec.range.top, col)
                        .map(|s| s.text)
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let name = if header.trim().is_empty() {
                    format!("Column {}", column_letters(col))
                } else {
                    header
                };
                (col, name)
            })
            .collect()
    }

    /// The colors the cells of `col` are filled with (or written in,
    /// `font`), in the order they come; `None`: no fill, or automatic.
    pub fn column_colors(&self, range: CellRange, col: u32, font: bool) -> Vec<Option<u32>> {
        let engine = self.workbook.engine();
        let mut styles: Vec<u32> = Vec::new();
        let mut colors: Vec<Option<u32>> = Vec::new();
        for row in range.top..=range.bottom.min(range.top.saturating_add(COLOR_ROWS)) {
            let style = engine.style_index(self.sheet, row, col);
            if styles.contains(&style) {
                continue;
            }
            styles.push(style);
            let color = engine.style_look(style).color_of(font);
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        colors
    }

    /// Whether `axis` has hidden lines in the rows of `range`.
    pub fn has_hidden(&self, range: CellRange, axis: Axis) -> bool {
        let lines = match axis {
            Axis::Rows => range.top..=range.bottom,
            Axis::Cols => range.left..=range.right,
        };
        self.workbook
            .engine()
            .hidden_lines(self.sheet, axis)
            .iter()
            .any(|l| lines.contains(l))
    }
}

/// The rows a sort moves.
pub fn data_rows(spec: &SortSpec) -> CellRange {
    if spec.header {
        below_header(spec.range)
    } else {
        spec.range
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use fs_core::Workbook;

    fn fake_measure(_font: &str, text: &str) -> f64 {
        text.chars().count() as f64 * 8.0
    }

    fn model(rows: &[&[&str]]) -> GridModel {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    assert_eq!(wb.set_input(0, r as u32 + 1, c as u32 + 1, text), Ok(()));
                }
            }
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, fake_measure);
        m.resize(1000.0, 600.0);
        m
    }

    fn send(m: &mut GridModel, action: DataAction) {
        m.input(Input::Data(action));
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn column(m: &GridModel, col: u32, rows: u32) -> Vec<String> {
        (1..=rows)
            .map(|r| m.workbook.engine().content(0, r, col).unwrap_or_default())
            .collect()
    }

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn select(m: &mut GridModel, a1: &str) {
        let r = range(a1);
        let corner = CellRef {
            row: r.top,
            col: r.left,
        };
        m.selection.select_range(r, corner);
    }

    const TABLE: &[&[&str]] = &[&["Name", "Qty"], &["b", "2"], &["a", "3"], &["c", "1"]];

    #[test]
    fn one_cell_sorts_its_table_under_the_header() {
        let mut m = model(TABLE);
        select(&mut m, "B3");
        send(&mut m, DataAction::Sort { descending: false });
        assert_eq!(column(&m, 1, 4), ["Name", "c", "b", "a"]);
        assert_eq!(m.selection.last(), range("B3"), "the selection stays");
        send(&mut m, DataAction::Sort { descending: true });
        assert_eq!(column(&m, 2, 4), ["Qty", "3", "2", "1"]);
        m.undo();
        m.undo();
        assert_eq!(column(&m, 1, 4), ["Name", "b", "a", "c"]);
    }

    #[test]
    fn a_column_beside_data_asks_first() {
        let mut m = model(TABLE);
        select(&mut m, "A2:A4");
        send(&mut m, DataAction::Sort { descending: false });
        assert_eq!(
            m.alerts.pop_front(),
            Some(Alert::SortExpand {
                selected: range("A2:A4"),
                expanded: range("A1:B4"),
                descending: Some(false),
            })
        );
        assert_eq!(column(&m, 1, 4), ["Name", "b", "a", "c"]);
        let only = DataAction::SortRange {
            range: range("A2:A4"),
            descending: false,
        };
        send(&mut m, only);
        assert_eq!(column(&m, 1, 4), ["Name", "a", "b", "c"]);
        assert_eq!(column(&m, 2, 4), ["Qty", "2", "3", "1"]);
    }

    #[test]
    fn the_sort_window_opens_with_the_table() {
        let mut m = model(TABLE);
        select(&mut m, "B2");
        send(&mut m, DataAction::CustomSort(None));
        let Some(Dialog::Sort(mut spec)) = m.dialog.take() else {
            panic!("no window");
        };
        assert!(spec.header);
        assert_eq!(spec.range, range("A1:B4"));
        assert_eq!(m.selection.last(), range("A2:B4"));
        assert_eq!(
            m.sort_columns(&spec),
            [(1, "Name".to_owned()), (2, "Qty".to_owned())]
        );
        assert_eq!(m.column_kind(data_rows(&spec), 2), ColumnKind::Number);
        assert_eq!(m.column_kind(data_rows(&spec), 1), ColumnKind::Text);
        spec.header = false;
        assert_eq!(m.sort_columns(&spec)[1].1, "Column B");
        spec.header = true;
        spec.levels[0].col = 1;
        send(&mut m, DataAction::ApplySort(spec));
        assert_eq!(column(&m, 1, 4), ["Name", "a", "b", "c"]);
    }

    #[test]
    fn refusals_go_to_a_dialog() {
        let mut m = model(TABLE);
        select(&mut m, "D9");
        send(&mut m, DataAction::Sort { descending: false });
        assert_eq!(
            m.alerts.pop_front(),
            Some(Alert::Refused(NOTHING_TO_SORT.to_owned()))
        );
        let merged = fs_calc::CellArea {
            top: 2,
            left: 1,
            bottom: 3,
            right: 1,
        };
        assert_eq!(m.workbook.engine_mut().merge(0, merged), Ok(()));
        select(&mut m, "B2");
        send(&mut m, DataAction::Sort { descending: false });
        assert!(
            matches!(m.alerts.pop_front(), Some(Alert::Refused(why)) if why.contains("merged"))
        );
    }
}
