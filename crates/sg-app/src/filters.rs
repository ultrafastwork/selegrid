//! AutoFilter on [`GridModel`] (M8): turning it on and off, the buttons in
//! the header cells, and what the list under a button holds
//! ([`FilterChoice`], drawn by [`crate::filter_menu`]). Which rows pass is
//! the engine's work. Plain Rust, tested without a window.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use sg_calc::filter::{Compare, DateGroup, FilterItem, Test, typed_number, wildcard};
use sg_calc::{AutoFilter, CellArea, Criteria, FilterList, SortKey, SortOn};
use sg_core::command::{Batch, Command};
use sg_core::filter::{SetFilter, filter_range};
use sg_core::find::Searched;
use sg_core::sort::Sort;
use sg_core::{CellRange, CellRef};
use sg_render::scene::{FilterButton, Rect, filter_button_rect};

use crate::data::{ColumnKind, Dialog};
use crate::editing::Alert;
use crate::model::GridModel;

/// Excel's message when there is nothing to filter.
const NOTHING_TO_FILTER: &str = "This can't be applied to the selected range. Select a single \
     cell in a range and try again.";

/// A sheet's filter over a table would make a file Excel has to repair.
const IN_A_TABLE: &str = "These cells are in a table, and a table's filter can't be changed here \
     yet. The table keeps the filter its file has.";

/// What a filter command does. `col` is a column of the sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterAction {
    /// Ctrl+Shift+L, Data > Filter: the buttons on or off.
    Toggle,
    /// Data > Clear: every row shows, the buttons stay.
    Clear,
    /// Data > Reapply.
    Reapply,
    /// Opens the list of a column (`None`: the active cell's, Alt+Down).
    Open(Option<u32>),
    /// What a column asks from now on (`None`: nothing).
    Set(u32, Option<Criteria>),
    /// By a fill color, or a font color (`None`: no fill, automatic).
    Color {
        col: u32,
        font: bool,
        color: Option<u32>,
    },
    Sort {
        col: u32,
        descending: bool,
        on: SortOn,
    },
    /// Opens the Custom AutoFilter window, its first line set to a relation.
    Custom { col: u32, relation: Relation },
    /// The same, for between two values.
    Between(u32),
    /// The Custom AutoFilter window's OK.
    SetCustom(CustomFilter),
    /// Opens the Top 10 window.
    Top(u32),
}

/// How a line of the Custom AutoFilter window compares, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Equals,
    DoesNotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    BeginsWith,
    DoesNotBeginWith,
    EndsWith,
    DoesNotEndWith,
    Contains,
    DoesNotContain,
}

impl Relation {
    pub const ALL: [Relation; 12] = [
        Relation::Equals,
        Relation::DoesNotEqual,
        Relation::Greater,
        Relation::GreaterOrEqual,
        Relation::Less,
        Relation::LessOrEqual,
        Relation::BeginsWith,
        Relation::DoesNotBeginWith,
        Relation::EndsWith,
        Relation::DoesNotEndWith,
        Relation::Contains,
        Relation::DoesNotContain,
    ];

    /// Excel's words for it on a column of `kind`.
    pub fn name(self, kind: ColumnKind) -> &'static str {
        let date = kind == ColumnKind::Date;
        match self {
            Relation::Equals => "equals",
            Relation::DoesNotEqual => "does not equal",
            Relation::Greater if date => "is after",
            Relation::Greater => "is greater than",
            Relation::GreaterOrEqual if date => "is after or equal to",
            Relation::GreaterOrEqual => "is greater than or equal to",
            Relation::Less if date => "is before",
            Relation::Less => "is less than",
            Relation::LessOrEqual if date => "is before or equal to",
            Relation::LessOrEqual => "is less than or equal to",
            Relation::BeginsWith => "begins with",
            Relation::DoesNotBeginWith => "does not begin with",
            Relation::EndsWith => "ends with",
            Relation::DoesNotEndWith => "does not end with",
            Relation::Contains => "contains",
            Relation::DoesNotContain => "does not contain",
        }
    }

    /// The comparison a file holds for it.
    fn test(self, text: &str) -> Test {
        let (compare, value) = match self {
            Relation::Equals => (Compare::Equal, text.to_owned()),
            Relation::DoesNotEqual => (Compare::NotEqual, text.to_owned()),
            Relation::Greater => (Compare::Greater, text.to_owned()),
            Relation::GreaterOrEqual => (Compare::GreaterOrEqual, text.to_owned()),
            Relation::Less => (Compare::Less, text.to_owned()),
            Relation::LessOrEqual => (Compare::LessOrEqual, text.to_owned()),
            Relation::BeginsWith => (Compare::Equal, format!("{text}*")),
            Relation::DoesNotBeginWith => (Compare::NotEqual, format!("{text}*")),
            Relation::EndsWith => (Compare::Equal, format!("*{text}")),
            Relation::DoesNotEndWith => (Compare::NotEqual, format!("*{text}")),
            Relation::Contains => (Compare::Equal, format!("*{text}*")),
            Relation::DoesNotContain => (Compare::NotEqual, format!("*{text}*")),
        };
        let ordered = !matches!(compare, Compare::Equal | Compare::NotEqual);
        // Greater and less compare values: a date or `1,200` as its number.
        let value = match typed_number(&value) {
            Some(n) if ordered => n.to_string(),
            _ => value,
        };
        Test { compare, value }
    }

    /// The line a file's comparison stands for.
    fn of(test: &Test) -> (Relation, String) {
        let v = test.value.as_str();
        let equal = test.compare == Compare::Equal;
        let relation = match test.compare {
            Compare::Greater => Relation::Greater,
            Compare::GreaterOrEqual => Relation::GreaterOrEqual,
            Compare::Less => Relation::Less,
            Compare::LessOrEqual => Relation::LessOrEqual,
            Compare::Equal | Compare::NotEqual => {
                let (start, end) = (v.starts_with('*'), v.ends_with('*') && !v.ends_with("~*"));
                let inner = v.trim_matches('*');
                let plain = !inner.contains('*') && !inner.is_empty();
                let pick = |yes, no| if equal { yes } else { no };
                let relation = match (start, end) {
                    (true, true) if plain => pick(Relation::Contains, Relation::DoesNotContain),
                    (false, true) if plain => {
                        pick(Relation::BeginsWith, Relation::DoesNotBeginWith)
                    }
                    (true, false) if plain => pick(Relation::EndsWith, Relation::DoesNotEndWith),
                    _ => {
                        let relation = pick(Relation::Equals, Relation::DoesNotEqual);
                        return (relation, v.to_owned());
                    }
                };
                return (relation, inner.to_owned());
            }
        };
        (relation, v.to_owned())
    }
}

/// What the Custom AutoFilter window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomFilter {
    pub col: u32,
    pub header: String,
    pub kind: ColumnKind,
    /// Both lines must hold ("And"), or one ("Or").
    pub and: bool,
    /// Each line's relation and what it compares with.
    pub lines: [(Option<Relation>, String); 2],
}

impl CustomFilter {
    /// What it asks; nothing when no line has a relation.
    pub fn criteria(&self) -> Option<Criteria> {
        let tests: Vec<Test> = self
            .lines
            .iter()
            .filter_map(|(relation, text)| Some(relation.as_ref()?.test(text.trim())))
            .collect();
        (!tests.is_empty()).then_some(Criteria::Custom {
            and: self.and && tests.len() > 1,
            tests,
        })
    }
}

/// What the Top 10 AutoFilter window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct TopFilter {
    pub col: u32,
    pub top: bool,
    pub percent: bool,
    pub count: String,
}

impl TopFilter {
    /// What it asks, or Excel's complaint about the number.
    pub fn criteria(&self) -> Result<Criteria, String> {
        let most = if self.percent { 100.0 } else { 500.0 };
        match self.count.trim().parse::<f64>() {
            Ok(n) if (1.0..=most).contains(&n) && n.fract() == 0.0 => Ok(Criteria::Top {
                top: self.top,
                percent: self.percent,
                count: n,
            }),
            _ => Err(format!("Enter a whole number between 1 and {most}.")),
        }
    }
}

/// A line of a filter's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    /// "(Select All)", or the search's.
    All,
    /// "Add current selection to filter", while searching.
    Add,
    Year(i64),
    Month(i64, u32),
    /// An item of the list, by its place.
    Item(usize),
    Blanks,
}

/// A box's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Off,
    /// Some of what is under it.
    Part,
    On,
}

/// The open list of a filter button, and what the user ticked in it.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterChoice {
    pub list: Arc<FilterList>,
    pub header: String,
    pub kind: ColumnKind,
    /// What the column asks now.
    pub criteria: Option<Criteria>,
    /// Per item, then whether blanks are ticked.
    ticks: Vec<bool>,
    blanks: bool,
    search: String,
    /// While searching: the items found, and their own ticks.
    found: Vec<(usize, bool)>,
    add: bool,
    /// The years and months opened.
    open: BTreeSet<(i64, Option<u32>)>,
    /// The items of each year and month, in the list's order.
    years: BTreeMap<i64, BTreeMap<u32, Vec<usize>>>,
}

impl FilterChoice {
    pub fn new(list: FilterList, header: String, criteria: Option<Criteria>) -> Self {
        let most = list.texts.max(list.numbers).max(list.dates);
        let kind = if list.dates == most && most > 0 {
            ColumnKind::Date
        } else if list.numbers == most && most > list.texts {
            ColumnKind::Number
        } else {
            ColumnKind::Text
        };
        let mut years: BTreeMap<i64, BTreeMap<u32, Vec<usize>>> = BTreeMap::new();
        for (i, item) in list.items.iter().enumerate() {
            if let Some(d) = item.date {
                let months = years.entry(d.year).or_default();
                months.entry(d.month.unwrap_or(1)).or_default().push(i);
            }
        }
        Self {
            ticks: list.items.iter().map(|i| i.ticked).collect(),
            blanks: list.blanks.unwrap_or(false),
            list: Arc::new(list),
            header,
            kind,
            criteria,
            search: String::new(),
            found: Vec::new(),
            add: false,
            open: BTreeSet::new(),
            years,
        }
    }

    pub fn item(&self, i: usize) -> Option<&FilterItem> {
        self.list.items.get(i)
    }

    pub fn searching(&self) -> bool {
        !self.search.trim().is_empty()
    }

    /// Typing in the search box: the values containing `text` (`*` and `?`
    /// stand for anything), all ticked.
    pub fn set_search(&mut self, text: &str) {
        self.search = text.to_owned();
        self.found.clear();
        self.add = false;
        let what = text.trim().to_lowercase();
        if what.is_empty() {
            return;
        }
        let wild = what.contains(['*', '?']);
        let pattern = format!("*{what}*");
        for (i, item) in self.list.items.iter().enumerate() {
            let hit = if wild {
                wildcard(&pattern, &item.text)
            } else {
                item.text.to_lowercase().contains(&what)
            };
            if hit {
                self.found.push((i, true));
            }
        }
    }

    /// The list's lines, dates under their years and months.
    pub fn rows(&self) -> Vec<Row> {
        if self.searching() {
            if self.found.is_empty() {
                return Vec::new();
            }
            let mut rows = vec![Row::All, Row::Add];
            rows.extend(self.found.iter().map(|&(i, _)| Row::Item(i)));
            return rows;
        }
        let mut rows = vec![Row::All];
        // The latest year first, as in Excel.
        for (&year, months) in self.years.iter().rev() {
            rows.push(Row::Year(year));
            if !self.open.contains(&(year, None)) {
                continue;
            }
            for (&month, days) in months {
                rows.push(Row::Month(year, month));
                if self.open.contains(&(year, Some(month))) {
                    rows.extend(days.iter().map(|&i| Row::Item(i)));
                }
            }
        }
        let others = self.list.items.iter().enumerate();
        rows.extend(
            others
                .filter(|(_, item)| item.date.is_none())
                .map(|(i, _)| Row::Item(i)),
        );
        if self.list.blanks.is_some() {
            rows.push(Row::Blanks);
        }
        rows
    }

    /// Whether a year or month shows what is under it; `None` for others.
    pub fn opened(&self, row: Row) -> Option<bool> {
        match row {
            Row::Year(y) => Some(self.open.contains(&(y, None))),
            Row::Month(y, m) => Some(self.open.contains(&(y, Some(m)))),
            _ => None,
        }
    }

    pub fn toggle_open(&mut self, row: Row) {
        let key = match row {
            Row::Year(y) => (y, None),
            Row::Month(y, m) => (y, Some(m)),
            _ => return,
        };
        if !self.open.remove(&key) {
            self.open.insert(key);
        }
    }

    /// The items under a year or month.
    fn under(&self, row: Row) -> Vec<usize> {
        match row {
            Row::Year(y) => self
                .years
                .get(&y)
                .map(|m| m.values().flatten().copied().collect())
                .unwrap_or_default(),
            Row::Month(y, m) => self
                .years
                .get(&y)
                .and_then(|months| months.get(&m))
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub fn tick(&self, row: Row) -> Tick {
        let of = |on: usize, all: usize| match on {
            0 => Tick::Off,
            n if n == all => Tick::On,
            _ => Tick::Part,
        };
        match row {
            Row::All if self.searching() => {
                of(self.found.iter().filter(|f| f.1).count(), self.found.len())
            }
            Row::All => {
                let blank = usize::from(self.list.blanks.is_some());
                let on = self.ticks.iter().filter(|t| **t).count();
                of(
                    on + usize::from(self.blanks && blank == 1),
                    self.ticks.len() + blank,
                )
            }
            Row::Add => of(usize::from(self.add), 1),
            Row::Year(_) | Row::Month(..) => {
                let items = self.under(row);
                of(
                    items.iter().filter(|&&i| self.ticks[i]).count(),
                    items.len(),
                )
            }
            Row::Item(i) if self.searching() => {
                let at = self.found.binary_search_by_key(&i, |f| f.0);
                of(usize::from(at.is_ok_and(|at| self.found[at].1)), 1)
            }
            Row::Item(i) => of(usize::from(self.ticks.get(i) == Some(&true)), 1),
            Row::Blanks => of(usize::from(self.blanks), 1),
        }
    }

    /// A click on a line's box.
    pub fn flip(&mut self, row: Row) {
        let on = self.tick(row) != Tick::On;
        match row {
            Row::All if self.searching() => self.found.iter_mut().for_each(|f| f.1 = on),
            Row::All => {
                self.ticks.fill(on);
                self.blanks = on && self.list.blanks.is_some();
            }
            Row::Add => self.add = on,
            Row::Year(_) | Row::Month(..) => {
                for i in self.under(row) {
                    self.ticks[i] = on;
                }
            }
            Row::Item(i) if self.searching() => {
                if let Ok(at) = self.found.binary_search_by_key(&i, |f| f.0) {
                    self.found[at].1 = on;
                }
            }
            Row::Item(i) => {
                if let Some(t) = self.ticks.get_mut(i) {
                    *t = on;
                }
            }
            Row::Blanks => self.blanks = on,
        }
    }

    /// The items chosen, and whether blanks are.
    fn chosen(&self) -> (Vec<bool>, bool) {
        if !self.searching() {
            return (self.ticks.clone(), self.blanks);
        }
        let (mut ticks, blanks) = if self.add {
            (self.ticks.clone(), self.blanks)
        } else {
            (vec![false; self.ticks.len()], false)
        };
        for &(i, on) in &self.found {
            ticks[i] = on || self.add && ticks[i] && on;
        }
        (ticks, blanks)
    }

    /// OK works: something is ticked.
    pub fn can_apply(&self) -> bool {
        let (ticks, blanks) = self.chosen();
        blanks || ticks.contains(&true)
    }

    /// What the column asks with these ticks: nothing when all are ticked.
    pub fn chosen_criteria(&self) -> Option<Criteria> {
        let (ticks, blanks) = self.chosen();
        if ticks.iter().all(|t| *t) && (blanks || self.list.blanks.is_none()) {
            return None;
        }
        let mut dates = Vec::new();
        for (&year, months) in &self.years {
            let all = |items: &[usize]| items.iter().all(|&i| ticks[i]);
            if months.values().all(|items| all(items)) {
                dates.push(DateGroup {
                    year,
                    month: None,
                    day: None,
                });
                continue;
            }
            for (&month, items) in months {
                if all(items) {
                    dates.push(DateGroup {
                        year,
                        month: Some(month),
                        day: None,
                    });
                    continue;
                }
                let days = items.iter().filter(|&&i| ticks[i]);
                dates.extend(days.filter_map(|&i| self.list.items[i].date));
            }
        }
        dates.dedup();
        let values = self.list.items.iter().zip(&ticks);
        Some(Criteria::Values {
            blanks,
            values: values
                .filter(|(item, on)| **on && item.date.is_none())
                .map(|(item, _)| item.text.clone())
                .collect(),
            dates,
        })
    }
}

fn range_of(a: &CellArea) -> CellRange {
    CellRange {
        top: a.top,
        left: a.left,
        bottom: a.bottom,
        right: a.right,
    }
}

impl GridModel {
    pub(crate) fn filter_action(&mut self, action: FilterAction) {
        let filter = self.workbook.engine().filter(self.sheet);
        let Some(filter) = filter.as_deref().cloned() else {
            match action {
                FilterAction::Toggle => self.start_filter(),
                FilterAction::Open(None) => {}
                _ => self.message = Some("This sheet has no filter.".to_owned()),
            }
            return;
        };
        match action {
            FilterAction::Toggle => self.set_filter(None),
            FilterAction::Clear => self.set_filter(Some(filter.cleared())),
            FilterAction::Reapply => self.set_filter(Some(filter)),
            FilterAction::Open(col) => self.open_filter(&filter, col),
            FilterAction::Set(col, criteria) => {
                self.set_filter(Some(filter.with_criteria(col, criteria)));
            }
            FilterAction::Color { col, font, color } => {
                let dxf = self.workbook.engine_mut().color_dxf(color, font);
                let criteria = Criteria::Color { font, dxf };
                self.set_filter(Some(filter.with_criteria(col, Some(criteria))));
            }
            FilterAction::Sort {
                col,
                descending,
                on,
            } => self.sort_filter(filter, col, descending, on),
            FilterAction::Custom { col, relation } => {
                let kind = self.filter_kind(col);
                let mut spec = CustomFilter {
                    col,
                    header: self.filter_header(col),
                    kind,
                    and: true,
                    lines: [(Some(relation), String::new()), (None, String::new())],
                };
                if let Some(Criteria::Custom { and, tests }) = filter.criteria(col) {
                    spec.and = *and || tests.len() < 2;
                    for (line, test) in spec.lines.iter_mut().zip(tests) {
                        let (relation, text) = Relation::of(test);
                        *line = (Some(relation), self.shown_value(col, &text));
                    }
                }
                self.dialog = Some(Dialog::CustomFilter(spec));
            }
            FilterAction::Between(col) => {
                self.dialog = Some(Dialog::CustomFilter(CustomFilter {
                    col,
                    header: self.filter_header(col),
                    kind: self.filter_kind(col),
                    and: true,
                    lines: [
                        (Some(Relation::GreaterOrEqual), String::new()),
                        (Some(Relation::LessOrEqual), String::new()),
                    ],
                }));
            }
            FilterAction::SetCustom(spec) => {
                let criteria = spec.criteria();
                self.set_filter(Some(filter.with_criteria(spec.col, criteria)));
            }
            FilterAction::Top(col) => {
                let spec = match filter.criteria(col) {
                    Some(Criteria::Top {
                        top,
                        percent,
                        count,
                    }) => TopFilter {
                        col,
                        top: *top,
                        percent: *percent,
                        count: count.to_string(),
                    },
                    _ => TopFilter {
                        col,
                        top: true,
                        percent: false,
                        count: "10".to_owned(),
                    },
                };
                self.dialog = Some(Dialog::TopFilter(spec));
            }
        }
    }

    fn start_filter(&mut self) {
        let [selected] = self.selection.ranges() else {
            return self.refuse(crate::data::ONE_RANGE);
        };
        let active = self.selection.active();
        match filter_range(&self.workbook, self.sheet, *selected, active) {
            Some(r)
                if self
                    .workbook
                    .engine()
                    .table_areas(self.sheet)
                    .iter()
                    .any(|t| {
                        t.top <= r.bottom
                            && r.top <= t.bottom
                            && t.left <= r.right
                            && r.left <= t.right
                    }) =>
            {
                self.refuse(IN_A_TABLE)
            }
            Some(r) => self.set_filter(Some(AutoFilter::new(CellArea {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            }))),
            None => self.refuse(NOTHING_TO_FILTER),
        }
    }

    fn set_filter(&mut self, filter: Option<AutoFilter>) {
        let command = SetFilter::new(&self.workbook, self.sheet, filter);
        self.run_filter(Box::new(command));
    }

    fn run_filter(&mut self, command: Box<dyn Command>) {
        let alerts = self.alerts.len();
        self.run_or_refuse(command);
        if self.alerts.len() == alerts && !self.workbook.is_calculating() {
            self.message = self.records_found();
        }
    }

    /// Excel's "3 of 20 records found", while a filter works.
    pub(crate) fn records_found(&self) -> Option<String> {
        let engine = self.workbook.engine();
        engine.filter(self.sheet).filter(|f| f.is_active())?;
        let data = engine.filter_data(self.sheet)?;
        let all = data.bottom - data.top + 1;
        let hidden: u32 = engine
            .filtered_rows(self.sheet)
            .iter()
            .map(|(a, b)| b - a + 1)
            .sum();
        Some(format!(
            "{} of {all} records found",
            all.saturating_sub(hidden)
        ))
    }

    /// Sorts the filtered rows by column `col`, as its list's commands do.
    fn sort_filter(&mut self, filter: AutoFilter, col: u32, descending: bool, on: SortOn) {
        let Some(data) = self.workbook.engine().filter_data(self.sheet) else {
            return;
        };
        let level = SortKey {
            col,
            descending,
            on,
        };
        let sort = Sort::new(self.sheet, range_of(&data), vec![level], false);
        let remember = SetFilter::new(
            &self.workbook,
            self.sheet,
            Some(filter.with_sort(col, descending)),
        );
        self.run_filter(Box::new(Batch::new(
            "Sort",
            vec![Box::new(sort), Box::new(remember)],
        )));
    }

    /// The column's header, for its list and windows.
    pub fn filter_header(&self, col: u32) -> String {
        let engine = self.workbook.engine();
        let shown = engine
            .filter(self.sheet)
            .and_then(|f| engine.display(self.sheet, f.area.top, col).ok())
            .map(|s| s.text.trim().to_owned())
            .unwrap_or_default();
        if shown.is_empty() {
            format!("Column {}", sg_calc::column_letters(col))
        } else {
            shown
        }
    }

    fn filter_kind(&self, col: u32) -> ColumnKind {
        match self.workbook.engine().filter_data(self.sheet) {
            Some(data) => self.column_kind(range_of(&data), col),
            None => ColumnKind::Text,
        }
    }

    /// A file's number (a date's serial) as the column shows it.
    fn shown_value(&self, col: u32, text: &str) -> String {
        let engine = self.workbook.engine();
        match (self.filter_kind(col), text.parse::<f64>()) {
            (ColumnKind::Date, Ok(n)) => engine
                .filter_data(self.sheet)
                .map(|d| engine.format_number(engine.style_index(self.sheet, d.top, col), n))
                .unwrap_or_else(|| text.to_owned()),
            _ => text.to_owned(),
        }
    }

    /// Opens the list of column `col`, its values read on the worker when
    /// there are many rows.
    fn open_filter(&mut self, filter: &AutoFilter, col: Option<u32>) {
        let active = self.selection.active();
        let (top, left, right) = (filter.area.top, filter.area.left, filter.area.right);
        let col = match col {
            Some(col) => col,
            // Alt+Down works on a header cell.
            None if active.row == top && (left..=right).contains(&active.col) => active.col,
            None => return,
        };
        if filter
            .columns
            .get(&(col - left))
            .is_some_and(|c| c.hide_button)
        {
            return;
        }
        self.selection.select_cell(CellRef { row: top, col });
        self.reveal(CellRef { row: top, col });
        let working = filter.columns.values().filter(|c| c.criteria.is_some());
        let size = u64::from(filter.area.bottom - top) * (1 + working.count() as u64);
        let sheet = self.sheet;
        self.read_engine(
            size,
            Box::new(move |engine| {
                Searched::Filter(engine.filter_list(sheet, col).map_err(|e| e.to_string()))
            }),
        );
    }

    /// The values of a filter's list came.
    pub(crate) fn filter_listed(&mut self, list: Result<FilterList, String>) {
        match list {
            Ok(list) => {
                let col = list.col;
                let filter = self.workbook.engine().filter(self.sheet);
                let criteria = filter.and_then(|f| f.criteria(col).cloned());
                let header = self.filter_header(col);
                self.filter_menu = Some(FilterChoice::new(list, header, criteria));
            }
            Err(why) => self.alerts.push_back(Alert::Refused(why)),
        }
    }

    // ----- The buttons ----------------------------------------------------

    /// The buttons the scene draws.
    pub(crate) fn filter_buttons(&self) -> Vec<FilterButton> {
        let Some(f) = self.workbook.engine().filter(self.sheet) else {
            return Vec::new();
        };
        let sorted = f.sorted_by();
        let span = self.layout.visible_cols(&self.viewport);
        span.lines()
            .filter(|l| (f.area.left..=f.area.right).contains(&l.index))
            .filter_map(|l| {
                let column = f.columns.get(&(l.index - f.area.left));
                if column.is_some_and(|c| c.hide_button) {
                    return None;
                }
                Some(FilterButton {
                    row: f.area.top,
                    col: l.index,
                    active: column.is_some_and(|c| c.criteria.is_some()),
                    sorted: sorted.filter(|s| s.0 == l.index).map(|s| s.1),
                })
            })
            .collect()
    }

    /// The rows whose numbers show blue: a working filter's.
    pub(crate) fn filtered_span(&self) -> Option<(u32, u32)> {
        let f = self.workbook.engine().filter(self.sheet)?;
        f.is_active().then_some((f.area.top + 1, f.area.bottom))
    }

    /// The button of column `col`, in view points, if it shows.
    pub fn filter_button_at(&self, col: u32) -> Option<Rect> {
        let f = self.workbook.engine().filter(self.sheet)?;
        let vp = self.fitted_viewport();
        let (rows, cols) = (self.layout.visible_rows(&vp), self.layout.visible_cols(&vp));
        let row = rows.lines().find(|l| l.index == f.area.top)?;
        let col = cols.lines().find(|l| l.index == col)?;
        let cell = Rect::new(col.pos, row.pos, col.size, row.size);
        Some(filter_button_rect(cell))
    }

    /// The column of the filter button at (`x`, `y`), if one is there.
    pub fn filter_button_hit(&self, x: f64, y: f64) -> Option<u32> {
        let sg_render::Hit::Cell { row, col } = self.layout.hit(&self.fitted_viewport(), x, y)
        else {
            return None;
        };
        let button = self.filter_buttons().into_iter().find(|b| b.col == col)?;
        let inside = self.filter_button_at(col)?.contains(x, y);
        (button.row == row && inside).then_some(col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataAction;
    use crate::editing::Input;
    use crate::model::{GridKey, Mods};
    use sg_core::Workbook;

    fn model(rows: &[&[&str]]) -> GridModel {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in (1..).zip(rows) {
            for (c, text) in (1..).zip(*row) {
                if !text.is_empty() {
                    assert_eq!(wb.set_input(0, r, c, text), Ok(()));
                }
            }
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, |_, t| t.chars().count() as f64 * 8.0);
        m.resize(1000.0, 600.0);
        m
    }

    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn act(m: &mut GridModel, action: FilterAction) {
        send(m, Input::Data(DataAction::Filter(action)));
    }

    fn hidden(m: &GridModel) -> Vec<(u32, u32)> {
        m.workbook.engine().filtered_rows(0)
    }

    fn open(m: &mut GridModel, col: u32) -> FilterChoice {
        act(m, FilterAction::Open(Some(col)));
        m.filter_menu.take().unwrap_or_else(|| panic!("no list"))
    }

    fn column(m: &GridModel, col: u32, rows: u32) -> Vec<String> {
        (1..=rows)
            .map(|r| m.workbook.engine().content(0, r, col).unwrap_or_default())
            .collect()
    }

    const TABLE: &[&[&str]] = &[
        &["Name", "Qty"],
        &["apple", "1"],
        &["pear", "2"],
        &["apple", "3"],
        &["", "4"],
        &["plum", "5"],
    ];

    #[test]
    fn a_value_list_filters_and_undoes() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        assert_eq!(m.filter_buttons().len(), 2);
        let mut choice = open(&mut m, 1);
        assert_eq!(
            choice.rows(),
            [
                Row::All,
                Row::Item(0),
                Row::Item(1),
                Row::Item(2),
                Row::Blanks
            ]
        );
        assert_eq!(choice.tick(Row::All), Tick::On);
        assert_eq!(choice.chosen_criteria(), None);
        choice.flip(Row::All);
        assert!(!choice.can_apply());
        choice.flip(Row::Item(0));
        choice.flip(Row::Blanks);
        assert_eq!(choice.tick(Row::All), Tick::Part);
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        assert_eq!(hidden(&m), [(3, 3), (6, 6)]);
        assert!(
            m.status().contains("3 of 5 records found"),
            "{}",
            m.status()
        );
        assert!(m.filter_buttons()[0].active);
        assert_eq!(m.filtered_span(), Some((2, 6)));
        m.undo();
        assert!(hidden(&m).is_empty());
        m.redo();
        act(&mut m, FilterAction::Clear);
        assert!(hidden(&m).is_empty());
        assert_eq!(m.filter_buttons().len(), 2, "the buttons stay");
        act(&mut m, FilterAction::Toggle);
        assert!(m.filter_buttons().is_empty());
    }

    #[test]
    fn typing_down_a_filtered_list_skips_hidden_rows() {
        use crate::editing::EditKey;
        use sg_core::Advance;
        use sg_core::navigation::{Direction, NavKey};
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        let mut choice = open(&mut m, 1);
        choice.flip(Row::All);
        choice.flip(Row::Item(0));
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        assert_eq!(hidden(&m), [(3, 3), (5, 6)]);
        send(&mut m, Input::NameBox("C2".to_owned()));
        for text in ["x", "y", "z"] {
            send(&mut m, Input::Type(text.to_owned()));
            send(&mut m, Input::EditKey(EditKey::Commit(Advance::Down)));
        }
        assert_eq!(column(&m, 3, 7), ["", "x", "", "y", "", "", "z"]);
        // Ctrl+Shift+Down stops at the last row that shows.
        send(&mut m, Input::NameBox("B2".to_owned()));
        let down = GridKey::Nav(NavKey::Arrow(Direction::Down));
        let mods = Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        };
        send(&mut m, Input::Key(down, mods));
        assert_eq!(m.selection.last().bottom, 4);
        // So does pointing at cells in a formula.
        send(&mut m, Input::NameBox("D2".to_owned()));
        send(&mut m, Input::Type("=".to_owned()));
        send(
            &mut m,
            Input::EditKey(EditKey::Arrow(Direction::Down, false)),
        );
        let text = m.editor.as_ref().map(|e| e.input());
        assert_eq!(text.as_deref(), Some("=D4"));
    }

    #[test]
    fn searching_takes_what_is_found() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        let mut choice = open(&mut m, 1);
        choice.set_search("P?A");
        assert_eq!(choice.rows(), [Row::All, Row::Add, Row::Item(1)]);
        choice.set_search("pl");
        assert_eq!(
            choice.rows(),
            [Row::All, Row::Add, Row::Item(0), Row::Item(2)]
        );
        choice.flip(Row::Item(0));
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        assert_eq!(hidden(&m), [(2, 5)]);
        // Adding to it keeps plum.
        let mut choice = open(&mut m, 1);
        choice.set_search("pear");
        choice.flip(Row::Add);
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        assert_eq!(hidden(&m), [(2, 2), (4, 5)]);
        choice.set_search("zzz");
        assert!(choice.rows().is_empty() && !choice.can_apply());
    }

    #[test]
    fn dates_group_by_year_and_month() {
        let mut m = model(&[
            &["Day"],
            &["1/5/2023"],
            &["1/9/2023"],
            &["3/1/2023"],
            &["6/2/2024"],
        ]);
        act(&mut m, FilterAction::Toggle);
        let mut choice = open(&mut m, 1);
        assert_eq!(choice.kind, ColumnKind::Date);
        assert_eq!(choice.rows(), [Row::All, Row::Year(2024), Row::Year(2023)]);
        choice.toggle_open(Row::Year(2023));
        choice.toggle_open(Row::Month(2023, 1));
        assert_eq!(choice.rows().len(), 7);
        choice.flip(Row::Year(2024));
        choice.flip(Row::Item(0));
        assert_eq!(choice.tick(Row::Year(2023)), Tick::Part);
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        assert_eq!(hidden(&m), [(2, 2), (5, 5)]);
    }

    #[test]
    fn custom_and_top_filters() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        act(
            &mut m,
            FilterAction::Custom {
                col: 1,
                relation: Relation::BeginsWith,
            },
        );
        let Some(Dialog::CustomFilter(mut spec)) = m.dialog.take() else {
            panic!("no window");
        };
        assert_eq!(spec.header, "Name");
        spec.lines[0].1 = "p".to_owned();
        act(&mut m, FilterAction::SetCustom(spec));
        assert_eq!(hidden(&m), [(2, 2), (4, 5)]);
        // Opened again, it shows what was asked.
        act(
            &mut m,
            FilterAction::Custom {
                col: 1,
                relation: Relation::Equals,
            },
        );
        let Some(Dialog::CustomFilter(spec)) = m.dialog.take() else {
            panic!("no window");
        };
        assert_eq!(spec.lines[0], (Some(Relation::BeginsWith), "p".to_owned()));
        act(&mut m, FilterAction::Clear);
        let top = TopFilter {
            col: 2,
            top: true,
            percent: false,
            count: "2".to_owned(),
        };
        let Ok(criteria) = top.criteria() else {
            panic!("2 is fine");
        };
        act(&mut m, FilterAction::Set(2, Some(criteria)));
        assert_eq!(hidden(&m), [(2, 4)]);
        let none = TopFilter {
            count: "0".to_owned(),
            ..top
        };
        assert!(none.criteria().is_err());
    }

    #[test]
    fn edits_reach_only_the_rows_that_show() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        let mut choice = open(&mut m, 1);
        choice.flip(Row::All);
        choice.flip(Row::Item(0));
        act(&mut m, FilterAction::Set(1, choice.chosen_criteria()));
        let at = |row, col| CellRef { row, col };
        let select = |m: &mut GridModel, top, left, bottom, right| {
            let r = CellRange {
                top,
                left,
                bottom,
                right,
            };
            m.selection.select_range(r, at(top, left));
        };
        // Copy packs the rows that show.
        select(&mut m, 1, 1, 6, 2);
        send(&mut m, Input::Copy { cut: false });
        m.selection.select_cell(at(1, 5));
        let special = crate::clipboard::PasteSpecial::default();
        send(
            &mut m,
            Input::Paste {
                special,
                ours: true,
            },
        );
        assert_eq!(column(&m, 6, 6), ["Qty", "1", "3", "", "", ""]);
        // Delete, and one cell pasted over several.
        select(&mut m, 2, 2, 6, 2);
        send(&mut m, Input::Key(GridKey::Delete, Mods::default()));
        assert_eq!(column(&m, 2, 6), ["Qty", "", "2", "", "4", "5"]);
        m.selection.select_cell(at(2, 1));
        send(&mut m, Input::Copy { cut: false });
        select(&mut m, 2, 3, 6, 3);
        send(
            &mut m,
            Input::Paste {
                special,
                ours: true,
            },
        );
        assert_eq!(column(&m, 3, 6), ["", "apple", "", "apple", "", ""]);
        // Deleting rows leaves the hidden ones.
        select(&mut m, 2, 1, 6, 1);
        let delete = crate::sheets::LineAction::Delete(sg_calc::Axis::Rows);
        send(&mut m, Input::Lines(delete));
        assert_eq!(column(&m, 1, 4), ["Name", "pear", "", "plum"]);
        m.undo();
        assert_eq!(column(&m, 1, 4), ["Name", "apple", "pear", "apple"]);
    }

    #[test]
    fn its_lists_sort_and_mark_the_button() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        act(
            &mut m,
            FilterAction::Sort {
                col: 2,
                descending: true,
                on: SortOn::Values,
            },
        );
        assert_eq!(column(&m, 2, 6), ["Qty", "5", "4", "3", "2", "1"]);
        assert_eq!(m.filter_buttons()[1].sorted, Some(true));
        m.undo();
        assert_eq!(column(&m, 2, 3), ["Qty", "1", "2"]);
        assert_eq!(m.filter_buttons()[1].sorted, None);
    }

    /// What filtering a 1,000,000-row sheet costs, by part: the UI thread
    /// hands the work to the worker and lays the sheet out again after it.
    /// `cargo test -p sg-app --profile dev-release -- --ignored
    /// --nocapture filter_cost`
    #[test]
    #[ignore = "measurement"]
    fn filter_cost() {
        use std::time::Instant;
        const ROWS: u32 = 1_000_000;
        let (engine, _) = match crate::bench::filled_engine(ROWS, 10, false) {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let wb = Workbook::from_engine(Box::new(engine));
        let mut m = GridModel::new(wb, 0, |_, t| t.chars().count() as f64 * 7.0);
        m.resize(1200.0, 640.0);
        let step = |m: &mut GridModel, what: &str, input: Input| {
            let t = Instant::now();
            m.input(input);
            let mut ui = t.elapsed();
            let mut worker = std::time::Duration::ZERO;
            while let Some(job) = m.take_job() {
                let t = Instant::now();
                let done = job.run();
                worker += t.elapsed();
                let t = Instant::now();
                m.finish_recalc(done);
                ui = ui.max(t.elapsed());
            }
            let t = Instant::now();
            let items = m.scene().items.len();
            let frame = t.elapsed();
            assert!(m.alerts.is_empty(), "{what}: {:?}", m.alerts);
            println!(
                "{what}: longest on the UI thread {ui:?}, worker {worker:?}, frame {frame:?} ({items} items)"
            );
        };
        let t = Instant::now();
        let region =
            sg_core::navigation::current_region(m.selection.active(), &m.workbook.sheet(0));
        println!("region {region:?}: {:?}", t.elapsed());
        let t = Instant::now();
        let extent = m.workbook.engine().used_extent(0);
        println!("extent {extent:?}: {:?}", t.elapsed());
        let filter = |a| Input::Data(DataAction::Filter(a));
        let undo = || Input::Key(GridKey::Undo, Mods::default());
        for descending in [true, false] {
            let what = format!("sort by column A, descending {descending}");
            step(&mut m, &what, Input::Data(DataAction::Sort { descending }));
            step(&mut m, "undo the sort", undo());
        }
        step(&mut m, "filter buttons on", filter(FilterAction::Toggle));
        for col in 1..=4 {
            step(
                &mut m,
                &format!("list of column {col}"),
                filter(FilterAction::Open(Some(col))),
            );
            let t = Instant::now();
            let choice = m.filter_menu.take().unwrap_or_else(|| panic!("no list"));
            let rows = choice.rows().len();
            let criteria = choice.chosen_criteria();
            println!("  {rows} lines, {:?}, {criteria:?}", t.elapsed());
        }
        let find = |m: &GridModel, col| m.workbook.engine().content(0, 3, col).unwrap_or_default();
        println!(
            "row 3: {:?}",
            (1..=10).map(|c| find(&m, c)).collect::<Vec<_>>()
        );
        // Every other row: the most runs there can be.
        let every_other: String = "=MOD(ROW(),2)".to_owned();
        step(
            &mut m,
            "select K2:K100001",
            Input::NameBox("K2:K100001".to_owned()),
        );
        m.input(Input::Type(every_other));
        step(
            &mut m,
            "Ctrl+Enter",
            Input::EditKey(crate::editing::EditKey::Fill),
        );
        step(
            &mut m,
            "select A1:K100001",
            Input::NameBox("A1:K100001".to_owned()),
        );
        step(&mut m, "filter off", filter(FilterAction::Toggle));
        step(&mut m, "filter A1:K100001", filter(FilterAction::Toggle));
        let ones = Criteria::Custom {
            and: false,
            tests: vec![Relation::Equals.test("1")],
        };
        step(
            &mut m,
            "keep every other row",
            filter(FilterAction::Set(11, Some(ones))),
        );
        println!("{} runs hidden", hidden(&m).len());
        {
            use sg_core::navigation::{Direction, NavKey};
            let ctrl = Mods {
                ctrl: true,
                ..Mods::default()
            };
            let arrow = |dir| GridKey::Nav(NavKey::Arrow(dir));
            step(&mut m, "select B3", Input::NameBox("B3".to_owned()));
            step(
                &mut m,
                "Ctrl+Down",
                Input::Key(arrow(Direction::Down), ctrl),
            );
            println!("  to row {}", m.selection.active().row);
            step(&mut m, "Ctrl+Up", Input::Key(arrow(Direction::Up), ctrl));
            println!("  to row {}", m.selection.active().row);
            step(
                &mut m,
                "Down",
                Input::Key(arrow(Direction::Down), Mods::default()),
            );
        }
        step(
            &mut m,
            "select B2:B100001",
            Input::NameBox("B2:B100001".to_owned()),
        );
        step(&mut m, "copy", Input::Copy { cut: false });
        step(
            &mut m,
            "clear contents",
            Input::Key(GridKey::Delete, Mods::default()),
        );
        step(&mut m, "undo", undo());
        let bold = Input::Format(crate::formatting::FormatAction::Bold);
        step(&mut m, "bold", bold);
        step(&mut m, "undo", undo());
        let paste = Input::Paste {
            special: crate::clipboard::PasteSpecial::default(),
            ours: true,
        };
        step(&mut m, "select A3", Input::NameBox("A3".to_owned()));
        step(&mut m, "copy", Input::Copy { cut: false });
        step(
            &mut m,
            "select B2:B100001",
            Input::NameBox("B2:B100001".to_owned()),
        );
        step(&mut m, "paste one cell", paste);
        assert_eq!(find(&m, 2), find(&m, 1), "pasted: {:?}", m.message);
        step(&mut m, "undo", undo());
        step(
            &mut m,
            "select rows 2:2001",
            Input::NameBox("2:2001".to_owned()),
        );
        assert!(hidden(&m).len() > 50_000, "the filter still works");
        let delete = crate::sheets::LineAction::Delete(sg_calc::Axis::Rows);
        step(
            &mut m,
            "delete the 1,000 rows that show",
            Input::Lines(delete),
        );
        step(&mut m, "undo", undo());
    }

    #[test]
    fn a_press_on_a_button_opens_its_list() {
        let mut m = model(TABLE);
        act(&mut m, FilterAction::Toggle);
        let Some(r) = m.filter_button_at(2) else {
            panic!("no button");
        };
        let press = Input::Press {
            x: r.x + 4.0,
            y: r.y + 4.0,
            mods: Mods::default(),
            clicks: 1,
        };
        send(&mut m, press);
        assert_eq!(m.filter_menu.as_ref().map(|c| c.list.col), Some(2));
        assert_eq!(m.filter_button_hit(r.x - 3.0, r.y + 4.0), None);
        assert!(m.drag.is_none());
    }
}
