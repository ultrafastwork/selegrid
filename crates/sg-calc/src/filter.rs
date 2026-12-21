//! AutoFilter: what a sheet's filter asks for, as its file holds it
//! (`<autoFilter>`), which rows pass, and the value list its buttons show.
//!
//! Read off the installed Excel:
//! - "equals" and the value list compare what cells show (spaces around it
//!   and case ignored); wildcards (`*`, `?`) match only texts; "does not
//!   equal" a number and the greater/less operators compare values, text
//!   only with text;
//! - every hidden row inside a filtered range counts as filtered out, also
//!   one hidden by hand: applying or clearing the filter shows it again;
//! - rows filled in right below the range join it when it is applied;
//! - a last row with a cell that is just a `SUBTOTAL` is a total row: it
//!   is never filtered out, nor offered in the list.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ironcalc::base::types::{Cell, FormulaValue, SpillValue};

use crate::sort::{compare_texts, text_key};
use crate::structure::{Axis, LineShift, shift_reference};
use crate::style::numfmt::serial_to_date;
use crate::xlsx::tree::Elem;
use crate::{
    CalcError, CellArea, IronCalcEngine, MAX_ROWS, column_letters, coords, is_date_format, to_u32,
};

/// A sheet's AutoFilter.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoFilter {
    /// With the header row.
    pub area: CellArea,
    /// What each filtered column asks, by its place in the area (from 0).
    pub columns: BTreeMap<u32, FilterColumn>,
    /// `<sortState>` and what else the file had, as it was.
    pub(crate) rest: Vec<Elem>,
}

/// One column of an [`AutoFilter`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilterColumn {
    /// The file asks for no button on this column.
    pub hide_button: bool,
    pub criteria: Option<Criteria>,
}

/// A part of a date to match: a year, a month of it, or a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateGroup {
    pub year: i64,
    pub month: Option<u32>,
    pub day: Option<u32>,
}

/// How a custom filter compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Compare {
    const ALL: [(Compare, &'static str); 6] = [
        (Compare::Equal, "equal"),
        (Compare::NotEqual, "notEqual"),
        (Compare::Greater, "greaterThan"),
        (Compare::GreaterOrEqual, "greaterThanOrEqual"),
        (Compare::Less, "lessThan"),
        (Compare::LessOrEqual, "lessThanOrEqual"),
    ];
}

/// One comparison of a custom filter.
#[derive(Debug, Clone, PartialEq)]
pub struct Test {
    pub compare: Compare,
    /// A number as a file writes it, or a text with wildcards.
    pub value: String,
}

/// What a filtered column's cells must match.
#[derive(Debug, Clone, PartialEq)]
pub enum Criteria {
    /// The ticked values of the list, as cells show them.
    Values {
        blanks: bool,
        values: Vec<String>,
        dates: Vec<DateGroup>,
    },
    /// One or two comparisons (`and`: both must hold).
    Custom { and: bool, tests: Vec<Test> },
    /// The highest (`top`) or lowest `count` values, or percent of them.
    Top {
        top: bool,
        percent: bool,
        count: f64,
    },
    /// Above average, this month... (`type` as the file has it).
    Dynamic(String),
    /// Cells filled with a color (`font`: written in it); `dxf` is the
    /// workbook's format record that holds it.
    Color { font: bool, dxf: u32 },
    /// A filter kept from the file that can't be applied here (icons).
    Other(Elem),
}

/// The area `A1:B9` names.
pub(crate) fn parse_area(text: &str) -> Option<CellArea> {
    let corner = |s: &str| -> Option<(u32, u32)> {
        let s: String = s.chars().filter(|c| *c != '$').collect();
        let split = s.find(|c: char| c.is_ascii_digit())?;
        let col = s[..split]
            .chars()
            .try_fold(0_u32, |n, c| match c.to_ascii_uppercase() {
                c @ 'A'..='Z' => n.checked_mul(26)?.checked_add(c as u32 - 'A' as u32 + 1),
                _ => None,
            })?;
        let row: u32 = s[split..].parse().ok()?;
        coords(row, col).ok()?;
        Some((row, col))
    };
    let (a, b) = text.trim().split_once(':').unwrap_or((text, text));
    let (a, b) = (corner(a.trim())?, corner(b.trim())?);
    Some(CellArea {
        top: a.0.min(b.0),
        left: a.1.min(b.1),
        bottom: a.0.max(b.0),
        right: a.1.max(b.1),
    })
}

/// `A1:B9` (`B2` for one cell).
pub(crate) fn area_text(a: &CellArea) -> String {
    let first = format!("{}{}", column_letters(a.left), a.top);
    if (a.top, a.left) == (a.bottom, a.right) {
        first
    } else {
        format!("{first}:{}{}", column_letters(a.right), a.bottom)
    }
}

impl AutoFilter {
    /// Filter buttons over `area`, nothing filtered yet.
    pub fn new(area: CellArea) -> AutoFilter {
        AutoFilter {
            area,
            columns: BTreeMap::new(),
            rest: Vec::new(),
        }
    }

    /// Whether any column filters (Excel's filter mode: hidden rows are
    /// filtered-out ones).
    pub fn is_active(&self) -> bool {
        self.columns.values().any(|c| c.criteria.is_some())
    }

    /// What the column at `col` of the sheet asks, if anything.
    pub fn criteria(&self, col: u32) -> Option<&Criteria> {
        let at = col.checked_sub(self.area.left)?;
        self.columns.get(&at)?.criteria.as_ref()
    }

    /// With column `col` of the sheet asking `criteria`.
    pub fn with_criteria(mut self, col: u32, criteria: Option<Criteria>) -> AutoFilter {
        let Some(at) = col.checked_sub(self.area.left) else {
            return self;
        };
        let column = self.columns.entry(at).or_default();
        column.criteria = criteria;
        if *column == FilterColumn::default() {
            self.columns.remove(&at);
        }
        self
    }

    /// With every column showing everything (Data > Clear).
    pub fn cleared(mut self) -> AutoFilter {
        for c in self.columns.values_mut() {
            c.criteria = None;
        }
        self.columns.retain(|_, c| *c != FilterColumn::default());
        self
    }

    /// The column its buttons last sorted by, and whether from the highest.
    pub fn sorted_by(&self) -> Option<(u32, bool)> {
        let state = self.rest.iter().find(|e| e.local() == "sortState")?;
        let condition = state.child("sortCondition")?;
        let area = parse_area(condition.attr("ref")?)?;
        Some((area.left, condition.flag("descending").unwrap_or(false)))
    }

    /// Remembering that its buttons sorted by column `col`.
    pub fn with_sort(mut self, col: u32, descending: bool) -> AutoFilter {
        self.rest.retain(|e| e.local() != "sortState");
        let mut data = self.area;
        data.top = (data.top + 1).min(data.bottom);
        let mut condition = Elem::new("sortCondition");
        if descending {
            condition.set("descending", "1");
        }
        condition.set(
            "ref",
            area_text(&CellArea {
                left: col,
                right: col,
                ..data
            }),
        );
        let mut state = Elem::new("sortState").with("ref", area_text(&data));
        state.children.push(condition);
        self.rest.insert(0, state);
        self
    }

    /// Reads `<autoFilter>`; `None` for one without a usable range.
    pub(crate) fn from_xml(e: &Elem) -> Option<AutoFilter> {
        let area = parse_area(e.attr("ref")?)?;
        let mut columns = BTreeMap::new();
        let mut rest = Vec::new();
        for c in &e.children {
            if c.local() != "filterColumn" {
                rest.push(c.clone());
                continue;
            }
            let Some(at) = c.num::<u32>("colId") else {
                continue;
            };
            let column = FilterColumn {
                hide_button: c.flag("hiddenButton") == Some(true)
                    || c.flag("showButton") == Some(false),
                criteria: c.children.first().map(criteria_from_xml),
            };
            if area.left + at <= area.right {
                columns.insert(at, column);
            }
        }
        Some(AutoFilter {
            area,
            columns,
            rest,
        })
    }

    pub(crate) fn to_xml(&self) -> Elem {
        let mut e = Elem::new("autoFilter").with("ref", area_text(&self.area));
        for (at, column) in &self.columns {
            let mut c = Elem::new("filterColumn").with("colId", at.to_string());
            if column.hide_button {
                c.set("hiddenButton", "1");
            }
            c.children
                .extend(column.criteria.as_ref().map(criteria_to_xml));
            e.children.push(c);
        }
        e.children.extend(self.rest.iter().cloned());
        e
    }

    /// The filter after lines were inserted or deleted; `None` when its
    /// header row or all its columns went (Excel then drops it). The flag:
    /// a column that filtered was deleted.
    pub(crate) fn shifted(&self, shift: &LineShift) -> (Option<AutoFilter>, bool) {
        let mut out = self.clone();
        let mut lost = false;
        if !shift.covers_area(&self.area) {
            return (Some(out), false);
        }
        match shift.axis {
            Axis::Rows => {
                if shift.line(self.area.top).is_none() {
                    return (None, self.is_active());
                }
                let Some((top, bottom)) = shift.span(self.area.top, self.area.bottom) else {
                    return (None, self.is_active());
                };
                (out.area.top, out.area.bottom) = (top, bottom);
            }
            Axis::Cols => {
                let Some((left, right)) = shift.span(self.area.left, self.area.right) else {
                    return (None, self.is_active());
                };
                (out.area.left, out.area.right) = (left, right);
                out.columns.clear();
                for (at, column) in &self.columns {
                    match shift.line(self.area.left + at) {
                        Some(col) if col >= left => {
                            out.columns.insert(col - left, column.clone());
                        }
                        _ => lost |= column.criteria.is_some(),
                    }
                }
            }
        }
        for e in &mut out.rest {
            e.walk(&mut |e| {
                if let Some(r) = e.attr("ref").map(str::to_owned) {
                    let moved = shift_reference(&r, shift);
                    e.set("ref", moved.unwrap_or_else(|| "#REF!".to_owned()));
                }
            });
        }
        out.rest
            .retain(|e| !e.to_xml().contains("#REF!") || e.local() != "sortState");
        (Some(out), lost)
    }
}

fn criteria_from_xml(e: &Elem) -> Criteria {
    let other = || Criteria::Other(e.clone());
    match e.local() {
        "filters" => {
            let mut values = Vec::new();
            let mut dates = Vec::new();
            for c in &e.children {
                match c.local() {
                    "filter" => values.push(c.attr("val").unwrap_or_default().to_owned()),
                    "dateGroupItem" => {
                        // Hours and finer aren't offered by the list here.
                        let grouping = c.attr("dateTimeGrouping").unwrap_or("day");
                        let Some(year) = c.num("year") else {
                            return other();
                        };
                        if !matches!(grouping, "year" | "month" | "day") {
                            return other();
                        }
                        dates.push(DateGroup {
                            year,
                            month: c.num("month").filter(|_| grouping != "year"),
                            day: c.num("day").filter(|_| grouping == "day"),
                        });
                    }
                    _ => return other(),
                }
            }
            if e.attr("calendarType").is_some_and(|c| c != "none") {
                return other();
            }
            Criteria::Values {
                blanks: e.flag("blank") == Some(true),
                values,
                dates,
            }
        }
        "customFilters" => Criteria::Custom {
            and: e.flag("and") == Some(true),
            tests: e
                .children
                .iter()
                .filter(|c| c.local() == "customFilter")
                .map(|c| Test {
                    compare: c
                        .attr("operator")
                        .and_then(|o| Compare::ALL.iter().find(|(_, n)| *n == o))
                        .map_or(Compare::Equal, |(v, _)| *v),
                    value: c.attr("val").unwrap_or_default().to_owned(),
                })
                .collect(),
        },
        "top10" => Criteria::Top {
            top: e.flag("top") != Some(false),
            percent: e.flag("percent") == Some(true),
            count: e.num("val").unwrap_or(10.0),
        },
        "dynamicFilter" => Criteria::Dynamic(e.attr("type").unwrap_or("null").to_owned()),
        "colorFilter" => match e.num("dxfId") {
            Some(dxf) => Criteria::Color {
                font: e.flag("cellColor") == Some(false),
                dxf,
            },
            None => other(),
        },
        _ => other(),
    }
}

fn criteria_to_xml(c: &Criteria) -> Elem {
    match c {
        Criteria::Values {
            blanks,
            values,
            dates,
        } => {
            let mut e = Elem::new("filters");
            if *blanks {
                e.set("blank", "1");
            }
            for v in values {
                e.children.push(Elem::new("filter").with("val", v.as_str()));
            }
            for d in dates {
                let mut g = Elem::new("dateGroupItem").with("year", d.year.to_string());
                if let Some(m) = d.month {
                    g.set("month", m.to_string());
                }
                if let Some(day) = d.day {
                    g.set("day", day.to_string());
                }
                let grouping = match (d.month, d.day) {
                    (None, _) => "year",
                    (_, None) => "month",
                    _ => "day",
                };
                g.set("dateTimeGrouping", grouping);
                e.children.push(g);
            }
            e
        }
        Criteria::Custom { and, tests } => {
            let mut e = Elem::new("customFilters");
            if *and {
                e.set("and", "1");
            }
            for t in tests {
                let mut c = Elem::new("customFilter");
                if let Some((_, name)) = Compare::ALL
                    .iter()
                    .find(|(v, _)| *v == t.compare && t.compare != Compare::Equal)
                {
                    c.set("operator", *name);
                }
                // Excel writes "not blank" with a space.
                let blank = t.value.is_empty() && t.compare == Compare::NotEqual;
                c.set("val", if blank { " " } else { t.value.as_str() });
                e.children.push(c);
            }
            e
        }
        Criteria::Top {
            top,
            percent,
            count,
        } => {
            let mut e = Elem::new("top10");
            if !top {
                e.set("top", "0");
            }
            if *percent {
                e.set("percent", "1");
            }
            e.with("val", count.to_string())
        }
        Criteria::Dynamic(kind) => Elem::new("dynamicFilter").with("type", kind.as_str()),
        Criteria::Color { font, dxf } => {
            let mut e = Elem::new("colorFilter").with("dxfId", dxf.to_string());
            if *font {
                e.set("cellColor", "0");
            }
            e
        }
        Criteria::Other(e) => e.clone(),
    }
}

// ----- Dates ---------------------------------------------------------------

/// Excel's serial number of a date (from March 1900 on).
pub fn date_to_serial(year: i64, month: u32, day: u32) -> i64 {
    // Howard Hinnant's days from a civil date, 1970-01-01 = 25569.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468 + 25_569
}

/// Today, as the computer's clock has it.
pub fn today() -> i64 {
    use chrono::Datelike;
    let now = chrono::Local::now().date_naive();
    date_to_serial(i64::from(now.year()), now.month(), now.day())
}

/// What a dynamic filter (`thisMonth`, `Q1`...) matches when today is
/// `today`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Period {
    /// From the first day up to, not including, the last.
    Days(i64, i64),
    /// Months (1–12) of any year.
    Months(u32, u32),
}

pub(crate) fn period(kind: &str, today: i64) -> Option<Period> {
    let (year, month, _) = serial_to_date(today);
    let month_start = |months_on: i64| {
        let at = year * 12 + i64::from(month) - 1 + months_on;
        let m = u32::try_from(at.rem_euclid(12) + 1).unwrap_or(1);
        date_to_serial(at.div_euclid(12), m, 1)
    };
    let months = |from: i64, to: i64| Period::Days(month_start(from), month_start(to));
    // Excel's weeks start on Sunday; serial 1 (a "Sunday" to Excel) is one.
    let week = today - (today - 1).rem_euclid(7);
    let in_quarter = i64::from((month - 1) % 3);
    let in_year = i64::from(month - 1);
    Some(match kind {
        "yesterday" => Period::Days(today - 1, today),
        "today" => Period::Days(today, today + 1),
        "tomorrow" => Period::Days(today + 1, today + 2),
        "lastWeek" => Period::Days(week - 7, week),
        "thisWeek" => Period::Days(week, week + 7),
        "nextWeek" => Period::Days(week + 7, week + 14),
        "lastMonth" => months(-1, 0),
        "thisMonth" => months(0, 1),
        "nextMonth" => months(1, 2),
        "lastQuarter" => months(-in_quarter - 3, -in_quarter),
        "thisQuarter" => months(-in_quarter, 3 - in_quarter),
        "nextQuarter" => months(3 - in_quarter, 6 - in_quarter),
        "lastYear" => months(-in_year - 12, -in_year),
        "thisYear" => months(-in_year, 12 - in_year),
        "nextYear" => months(12 - in_year, 24 - in_year),
        "yearToDate" => Period::Days(month_start(-in_year), today + 1),
        _ => {
            let (letter, n) = kind.split_at_checked(1)?;
            let n: u32 = n.parse().ok()?;
            match letter {
                "Q" if (1..=4).contains(&n) => Period::Months(n * 3 - 2, n * 3),
                "M" if (1..=12).contains(&n) => Period::Months(n, n),
                _ => return None,
            }
        }
    })
}

// ----- Reading a column ----------------------------------------------------

/// What a cell holds, as a filter looks at it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Held {
    Blank,
    Number(f64),
    Text,
    Other,
}

/// One distinct content of a column.
#[derive(Debug, Clone)]
struct Fact {
    held: Held,
    /// What it shows, without spaces around it (when asked for).
    text: String,
    /// It shows a date: its day.
    date: Option<DateGroup>,
}

/// A column's rows, each pointing at its content.
struct Column {
    ids: Vec<u32>,
    facts: Vec<Fact>,
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Number(u64, i32),
    String(i32, i32),
    Bool(bool),
}

/// Whether `text` matches `pattern` (both lowercase; `*`, `?`, and `~`
/// before one of them to mean it).
pub fn wildcard(pattern: &str, text: &str) -> bool {
    #[derive(PartialEq)]
    enum P {
        Any,
        One,
        Is(char),
    }
    let mut p = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        p.push(match c {
            '*' => P::Any,
            '?' => P::One,
            '~' if chars.peek().is_some_and(|n| matches!(n, '*' | '?' | '~')) => {
                P::Is(chars.next().unwrap_or('~'))
            }
            c => P::Is(c),
        });
    }
    let t: Vec<char> = text.chars().collect();
    let (mut i, mut j) = (0, 0);
    // Where to go on when a star takes one more character.
    let mut back: Option<(usize, usize)> = None;
    while j < t.len() {
        match p.get(i) {
            Some(P::Any) => {
                back = Some((i + 1, j));
                i += 1;
            }
            Some(P::One) => (i, j) = (i + 1, j + 1),
            Some(P::Is(c)) if *c == t[j] => (i, j) = (i + 1, j + 1),
            _ => match back {
                Some((pi, tj)) => {
                    back = Some((pi, tj + 1));
                    (i, j) = (pi, tj + 1);
                }
                None => return false,
            },
        }
    }
    p[i..].iter().all(|x| *x == P::Any)
}

/// One comparison, ready to run.
struct Ready {
    compare: Compare,
    number: Option<f64>,
    text: String,
    lower: String,
    /// It has a `*` or `?` that isn't meant as itself.
    wild: bool,
}

impl Ready {
    fn new(t: &Test) -> Ready {
        let text = t.value.trim().to_owned();
        let plain = text.replace("~*", "").replace("~?", "");
        Ready {
            compare: t.compare,
            wild: plain.contains(['*', '?']),
            number: text.parse().ok().filter(|n: &f64| n.is_finite()),
            lower: text.to_lowercase(),
            text,
        }
    }

    fn matches(&self, f: &Fact) -> bool {
        use std::cmp::Ordering;
        let shown = || {
            (!self.wild || f.held == Held::Text) && wildcard(&self.lower, &f.text.to_lowercase())
        };
        let order = match (self.compare, self.number, f.held) {
            (Compare::Equal, ..) => return shown(),
            (Compare::NotEqual, Some(n), Held::Number(v)) => return v != n,
            (Compare::NotEqual, Some(_), _) => return true,
            (Compare::NotEqual, None, _) => return !shown(),
            (_, Some(n), Held::Number(v)) => v.partial_cmp(&n),
            (_, None, Held::Text) => Some(compare_texts(&f.text, &self.text)),
            _ => None,
        };
        match (self.compare, order) {
            (Compare::Greater, Some(o)) => o == Ordering::Greater,
            (Compare::GreaterOrEqual, Some(o)) => o != Ordering::Less,
            (Compare::Less, Some(o)) => o == Ordering::Less,
            (Compare::LessOrEqual, Some(o)) => o != Ordering::Greater,
            _ => false,
        }
    }
}

/// What a filter's button offers for its column.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilterList {
    pub col: u32,
    /// The values its cells show, in Excel's order.
    pub items: Vec<FilterItem>,
    /// There are blank cells, and they are ticked.
    pub blanks: Option<bool>,
    /// How many of the items are texts, numbers and dates.
    pub texts: usize,
    pub numbers: usize,
    pub dates: usize,
    /// The fill colors, and the font colors, of its cells (`None`: none).
    pub fills: Vec<Option<u32>>,
    pub fonts: Vec<Option<u32>>,
}

/// A value in a [`FilterList`].
#[derive(Debug, Clone, PartialEq)]
pub struct FilterItem {
    pub text: String,
    /// For dates, which the list groups by year and month.
    pub date: Option<DateGroup>,
    pub ticked: bool,
}

/// What takes back a filter change. Opaque.
#[derive(Debug)]
pub struct FilterUndo {
    sheet_id: u32,
    sheet: u32,
    filter: Option<Arc<AutoFilter>>,
    hidden: Vec<(u32, u32)>,
    shown: Vec<(u32, u32)>,
}

impl FilterUndo {
    /// Puts back `filter`; no row was hidden or shown.
    pub(crate) fn only(sheet: u32, sheet_id: u32, filter: Arc<AutoFilter>) -> FilterUndo {
        FilterUndo {
            sheet_id,
            sheet,
            filter: Some(filter),
            hidden: Vec::new(),
            shown: Vec::new(),
        }
    }

    pub(crate) fn set_filter(&mut self, filter: Option<Arc<AutoFilter>>) {
        self.filter = filter;
    }
}

/// The number `text` stands for as a person types one: `1,200`, `$5`,
/// `12%`, a date (`3/15/2024`, `2024-03-15`, `15-Mar-24`, `Mar 15, 2024`), a
/// time (`9:30`, `9:30:15 PM`) or both.
pub fn typed_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let (body, negative) = match text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(inner) => (inner, true),
        None => (text, false),
    };
    let (body, scale) = match body.strip_suffix('%') {
        Some(b) => (b, 0.01),
        None => (body, 1.0),
    };
    let digits: String = body.chars().filter(|c| !matches!(c, '$' | ',')).collect();
    let digits = digits.trim();
    if digits.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c))
        && let Ok(n) = digits.parse::<f64>()
        && n.is_finite()
    {
        return Some(if negative { -n * scale } else { n * scale });
    }
    if let Some((time, _)) = typed_moment(text) {
        return Some(time);
    }
    typed_date(text).map(|date| date as f64)
}

/// The number a typed time, or a date with a time, stands for, and the
/// format Excel gives a General cell for it.
pub(crate) fn typed_moment(text: &str) -> Option<(f64, &'static str)> {
    let text = text.trim();
    typed_time(text).or_else(|| {
        text.match_indices(' ').find_map(|(at, _)| {
            let (a, b) = (&text[..at], text[at..].trim());
            let (date, time) = match (typed_date(a), typed_date(b)) {
                (Some(date), _) => (date, typed_time(b)?.0),
                (_, Some(date)) => (date, typed_time(a)?.0),
                _ => return None,
            };
            Some((date as f64 + time, "m/d/yyyy h:mm"))
        })
    })
}

/// A time as a share of the day: `9:30`, `9:30:15`, `25:30`, `9 PM`.
fn typed_time(text: &str) -> Option<(f64, &'static str)> {
    let lower = text.to_lowercase();
    let half = |ends: [&str; 2]| ends.iter().find_map(|e| lower.strip_suffix(e));
    let (body, half) = match (half([" am", " a"]), half([" pm", " p"])) {
        (Some(body), _) => (body.trim_end(), Some(0)),
        (_, Some(body)) => (body.trim_end(), Some(12)),
        _ => (lower.as_str(), None),
    };
    // `9:` is nine o'clock.
    let body = body.strip_suffix(':').map_or(body, |h| {
        if h.contains(':') || half.is_some() {
            body
        } else {
            h
        }
    });
    let clock = text.contains(':') || half.is_some();
    let parts = body
        .split(':')
        .map(|p| {
            let digits = (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| p.parse::<u32>().ok()).flatten()
        })
        .collect::<Option<Vec<u32>>>()?;
    let (hours, minutes, seconds) = match parts.as_slice() {
        _ if !clock => return None,
        [h] => (*h, 0, 0),
        [h, m] => (*h, *m, 0),
        [h, m, s] => (*h, *m, *s),
        _ => return None,
    };
    let hours = match half {
        Some(half) if (1..=12).contains(&hours) => hours % 12 + half,
        Some(_) => return None,
        None => hours,
    };
    let long = parts.len() == 3;
    // Excel takes `9:75`, but shows it as a plain number.
    let format = match half {
        _ if minutes > 59 || seconds > 59 => "General",
        Some(_) if long => "h:mm:ss AM/PM",
        Some(_) => "h:mm AM/PM",
        None if hours > 23 => "[h]:mm:ss",
        None if long => "h:mm:ss",
        None => "h:mm",
    };
    let seconds = f64::from(hours) * 3600.0 + f64::from(minutes) * 60.0 + f64::from(seconds);
    Some((seconds / 86_400.0, format))
}

/// A date or time as the formula bar shows it: `3/15/2024`, `9:30:00 AM`,
/// or both.
pub(crate) fn moment_text(value: f64) -> Option<String> {
    if !(0.0..2_958_466.0).contains(&value) {
        return None;
    }
    let seconds = (value * 86_400.0).round();
    let (day, second) = ((seconds / 86_400.0).floor(), seconds % 86_400.0);
    let (day, second) = (day as i64, second as u32);
    let hour = second / 3600;
    let time = format!(
        "{}:{:02}:{:02} {}",
        (hour + 11) % 12 + 1,
        second / 60 % 60,
        second % 60,
        if hour < 12 { "AM" } else { "PM" }
    );
    if day == 0 {
        return Some(time);
    }
    let (year, month, date) = serial_to_date(day);
    let date = format!("{month}/{date}/{year}");
    Some(if second == 0 {
        date
    } else {
        format!("{date} {time}")
    })
}
fn typed_date(text: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let parts: Vec<&str> = text
        .split(['/', '-', ' ', ','])
        .filter(|p| !p.is_empty())
        .collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    let name = |s: &str| {
        let s = s.to_lowercase();
        let at = MONTHS
            .iter()
            .position(|m| s.len() >= 3 && s.starts_with(m))?;
        u32::try_from(at + 1).ok()
    };
    let number = |s: &str| s.parse::<u32>().ok();
    let (year, month, day) = match (name(a), name(b)) {
        (Some(month), _) => (*c, month, number(b)?),
        (_, Some(month)) => (*c, month, number(a)?),
        _ if a.len() == 4 => (*a, number(b)?, number(c)?),
        _ => (*c, number(a)?, number(b)?),
    };
    let year = match (year.len(), year.parse::<i64>().ok()?) {
        // Excel reads 00-29 as this century.
        (1 | 2, y) if y < 30 => 2000 + y,
        (1 | 2, y) => 1900 + y,
        (_, y) => y,
    };
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    let serial = date_to_serial(year, month, day);
    // Excel's 1900 has a 29 February: the days before it are one less.
    [serial, serial - 1]
        .into_iter()
        .find(|&s| s > 0 && serial_to_date(s) == (year, month, day))
}

/// Rows in a row, as (first, last).
pub(crate) fn runs(rows: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for r in rows {
        match out.last_mut() {
            Some((_, last)) if *last + 1 == r => *last = r,
            _ => out.push((r, r)),
        }
    }
    out
}

impl IronCalcEngine {
    fn sheet_id(&self, sheet: u32) -> Result<u32, CalcError> {
        Ok(self.model.workbook.worksheet(sheet)?.sheet_id)
    }

    pub(crate) fn filter_of(&self, sheet: u32) -> Option<Arc<AutoFilter>> {
        self.filters.get(&self.sheet_id(sheet).ok()?).cloned()
    }

    /// The contents of `rows` of column `col`.
    fn read_column(
        &self,
        sheet: u32,
        col: u32,
        rows: &[u32],
        with_text: bool,
    ) -> Result<Column, CalcError> {
        let ws = self.model.workbook.worksheet(sheet)?;
        let c = i32::try_from(col).unwrap_or(i32::MAX);
        let mut known: HashMap<Key, u32> = HashMap::new();
        let mut dates: HashMap<i32, bool> = HashMap::new();
        let mut out = Column {
            ids: Vec::with_capacity(rows.len()),
            facts: vec![Fact {
                held: Held::Blank,
                text: String::new(),
                date: None,
            }],
        };
        for &row in rows {
            let r = i32::try_from(row).unwrap_or(i32::MAX);
            let Some(cell) = ws.sheet_data.cell(r, c) else {
                out.ids.push(0);
                continue;
            };
            let style = cell.get_style();
            let number = |v: f64| (Held::Number(v), Some(Key::Number(v.to_bits(), style)));
            let (held, key) = match &*cell {
                Cell::EmptyCell { .. } => {
                    out.ids.push(0);
                    continue;
                }
                Cell::NumberCell { v, .. } => number(*v),
                Cell::SharedString { si, .. } => (Held::Text, Some(Key::String(*si, style))),
                Cell::BooleanCell { v, .. } => (Held::Other, Some(Key::Bool(*v))),
                Cell::ErrorCell { .. } => (Held::Other, None),
                Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                    FormulaValue::Unevaluated => number(0.0),
                    FormulaValue::Number(n) => number(*n),
                    FormulaValue::Boolean(b) => (Held::Other, Some(Key::Bool(*b))),
                    FormulaValue::Text(_) => (Held::Text, None),
                    FormulaValue::Error { ei, .. } => {
                        if *ei == ironcalc::base::expressions::token::Error::CIRC {
                            number(0.0)
                        } else {
                            (Held::Other, None)
                        }
                    }
                },
                Cell::SpillCell { v, .. } => match v {
                    SpillValue::Number(n) => number(*n),
                    SpillValue::Boolean(b) => (Held::Other, Some(Key::Bool(*b))),
                    SpillValue::Text(_) => (Held::Text, None),
                    SpillValue::Error(_) => (Held::Other, None),
                },
            };
            if let Some(id) = key.as_ref().and_then(|k| known.get(k)) {
                out.ids.push(*id);
                continue;
            }
            let text = if with_text {
                let shown = self.shown(sheet, r, c)?.text;
                let trimmed = shown.trim();
                if trimmed.len() == shown.len() {
                    shown
                } else {
                    trimmed.to_owned()
                }
            } else {
                String::new()
            };
            let held = if with_text && held == Held::Text && text.is_empty() {
                Held::Blank
            } else {
                held
            };
            let date = match held {
                Held::Number(v) if (0.0..2_958_466.0).contains(&v) => {
                    let is = *dates.entry(style).or_insert_with(|| {
                        let xf = self.styles.xf(to_u32(style));
                        is_date_format(&self.styles.code(xf.num_fmt))
                    });
                    is.then(|| {
                        let (year, month, day) = serial_to_date(v.floor() as i64);
                        DateGroup {
                            year,
                            month: Some(month),
                            day: Some(day),
                        }
                    })
                }
                _ => None,
            };
            let id = u32::try_from(out.facts.len()).unwrap_or(0);
            out.facts.push(Fact { held, text, date });
            if let Some(key) = key {
                known.insert(key, id);
            }
            out.ids.push(id);
        }
        Ok(out)
    }

    /// Clears `keep` for the rows whose cell in `col` doesn't match.
    fn apply_criteria(
        &self,
        sheet: u32,
        col: u32,
        criteria: &Criteria,
        rows: &[u32],
        keep: &mut [bool],
    ) -> Result<(), CalcError> {
        if let Criteria::Color { font, dxf } = criteria {
            let wanted = self.styles.dxf_color(*dxf, *font);
            let wanted = wanted.filter(|&c| !*font || c != 0);
            let c = i32::try_from(col).unwrap_or(i32::MAX);
            let mut known: HashMap<u32, bool> = HashMap::new();
            for (row, keep) in rows.iter().zip(keep) {
                let style = self.style_at(sheet, i32::try_from(*row).unwrap_or(i32::MAX), c);
                *keep &= *known
                    .entry(style)
                    .or_insert_with(|| self.styles.look(style).color_of(*font) == wanted);
            }
            return Ok(());
        }
        let with_text = matches!(criteria, Criteria::Values { .. } | Criteria::Custom { .. });
        let column = self.read_column(sheet, col, rows, with_text)?;
        let numbers = || {
            column
                .ids
                .iter()
                .filter_map(|id| match column.facts[*id as usize].held {
                    Held::Number(v) => Some(v),
                    _ => None,
                })
        };
        let passes: Vec<bool> = match criteria {
            Criteria::Values {
                blanks,
                values,
                dates,
            } => {
                let values: BTreeSet<String> =
                    values.iter().map(|v| v.trim().to_lowercase()).collect();
                let dates: BTreeSet<DateGroup> = dates.iter().copied().collect();
                let dated = |d: &DateGroup| {
                    dates.contains(d)
                        || dates.contains(&DateGroup { day: None, ..*d })
                        || dates.contains(&DateGroup {
                            day: None,
                            month: None,
                            ..*d
                        })
                };
                column
                    .facts
                    .iter()
                    .map(|f| {
                        if f.text.is_empty() {
                            *blanks
                        } else {
                            f.date.as_ref().is_some_and(dated)
                                || values.contains(&f.text.to_lowercase())
                        }
                    })
                    .collect()
            }
            Criteria::Custom { and, tests } => {
                let tests: Vec<Ready> = tests.iter().map(Ready::new).collect();
                column
                    .facts
                    .iter()
                    .map(|f| {
                        if *and {
                            tests.iter().all(|t| t.matches(f))
                        } else {
                            tests.iter().any(|t| t.matches(f))
                        }
                    })
                    .collect()
            }
            Criteria::Top {
                top,
                percent,
                count,
            } => {
                let mut all: Vec<f64> = numbers().collect();
                all.sort_unstable_by(f64::total_cmp);
                if *top {
                    all.reverse();
                }
                let n = if *percent {
                    (all.len() as f64 * count / 100.0).floor()
                } else {
                    count.floor()
                };
                // Ties with the last one pass too.
                let last = (n.max(1.0) as usize).min(all.len());
                let edge = last.checked_sub(1).map(|i| all[i]);
                column
                    .facts
                    .iter()
                    .map(|f| match (f.held, edge) {
                        (Held::Number(v), Some(e)) if *top => v >= e,
                        (Held::Number(v), Some(e)) => v <= e,
                        _ => false,
                    })
                    .collect()
            }
            Criteria::Dynamic(kind) if kind == "aboveAverage" || kind == "belowAverage" => {
                let (sum, n) = numbers().fold((0.0, 0_u32), |(s, n), v| (s + v, n + 1));
                let average = sum / f64::from(n.max(1));
                let above = kind == "aboveAverage";
                column
                    .facts
                    .iter()
                    .map(|f| match f.held {
                        Held::Number(v) if above => v > average,
                        Held::Number(v) => v < average,
                        _ => false,
                    })
                    .collect()
            }
            Criteria::Dynamic(kind) => {
                let Some(period) = period(kind, today()) else {
                    return Ok(());
                };
                column
                    .facts
                    .iter()
                    .map(|f| match (f.held, period) {
                        (Held::Number(v), Period::Days(from, to)) => {
                            (from as f64..to as f64).contains(&v)
                        }
                        (Held::Number(v), Period::Months(first, last)) => {
                            let month = serial_to_date(v.floor() as i64).1;
                            (first..=last).contains(&month)
                        }
                        _ => false,
                    })
                    .collect()
            }
            // Can't be judged here: the rows stay as the file had them.
            Criteria::Color { .. } | Criteria::Other(_) => {
                let hidden = self.hidden_set(sheet);
                for (row, keep) in rows.iter().zip(keep) {
                    *keep &= !hidden.contains(row);
                }
                return Ok(());
            }
        };
        for (id, keep) in column.ids.iter().zip(keep) {
            *keep &= passes[*id as usize];
        }
        Ok(())
    }

    fn hidden_set(&self, sheet: u32) -> std::collections::HashSet<u32> {
        self.hidden_lines(sheet, Axis::Rows).into_iter().collect()
    }

    /// The rows under the header that `filter` covers, with those filled
    /// in right below it.
    fn extend_filter(&self, sheet: u32, filter: &mut AutoFilter) -> Result<(), CalcError> {
        let data = &self.model.workbook.worksheet(sheet)?.sheet_data;
        let a = filter.area;
        let left = i32::try_from(a.left).unwrap_or(1);
        let right = i32::try_from(a.right).unwrap_or(1);
        let filled = |row: u32| {
            data.cells_in_row_between(i32::try_from(row).unwrap_or(i32::MAX), left, right)
                .into_iter()
                .any(|(_, c)| !matches!(*c, Cell::EmptyCell { .. }))
        };
        let mut bottom = a.bottom;
        while bottom < MAX_ROWS && filled(bottom + 1) {
            bottom += 1;
        }
        filter.area.bottom = bottom;
        Ok(())
    }

    /// The rows a filter over `a` judges: not the header, nor a total row.
    fn data_rows(&self, sheet: u32, a: &CellArea) -> Result<Vec<u32>, CalcError> {
        let row = i32::try_from(a.bottom).unwrap_or(i32::MAX);
        let left = i32::try_from(a.left).unwrap_or(1);
        let right = i32::try_from(a.right).unwrap_or(1);
        let data = &self.model.workbook.worksheet(sheet)?.sheet_data;
        let total = data
            .cells_in_row_between(row, left, right)
            .into_iter()
            .any(|(_, c)| c.get_formula().is_some_and(|f| self.is_total(sheet, f)));
        let bottom = if total { a.bottom - 1 } else { a.bottom };
        Ok((a.top + 1..=bottom).collect())
    }

    /// The cells a filter judges: without the header and a total row, with
    /// the rows filled in right below.
    pub(crate) fn judged(&self, sheet: u32) -> Option<CellArea> {
        let mut filter = (*self.filter_of(sheet)?).clone();
        self.extend_filter(sheet, &mut filter).ok()?;
        let rows = self.data_rows(sheet, &filter.area).ok()?;
        Some(CellArea {
            top: *rows.first()?,
            bottom: *rows.last()?,
            ..filter.area
        })
    }

    /// Gives the sheet `filter` (`None`: takes its filter off) and hides
    /// the rows that don't pass, showing every other row of its range.
    pub(crate) fn put_filter(
        &mut self,
        sheet: u32,
        filter: Option<AutoFilter>,
    ) -> Result<FilterUndo, CalcError> {
        let sheet_id = self.sheet_id(sheet)?;
        let old = self.filters.get(&sheet_id).cloned();
        let mut undo = FilterUndo {
            sheet_id,
            sheet,
            filter: old.clone(),
            hidden: Vec::new(),
            shown: Vec::new(),
        };
        let mut show: BTreeSet<u32> = BTreeSet::new();
        let hidden = self.hidden_lines(sheet, Axis::Rows);
        // Leaving filter mode (or its range) shows what it hid.
        if let Some(old) = old.as_deref().filter(|f| f.is_active()) {
            show.extend(
                hidden
                    .iter()
                    .filter(|r| (old.area.top + 1..=old.area.bottom).contains(r)),
            );
        }
        let mut hide = Vec::new();
        let mut filter = filter;
        if let Some(f) = filter.as_mut().filter(|f| f.is_active()) {
            self.extend_filter(sheet, f)?;
            let rows = self.data_rows(sheet, &f.area)?;
            let mut keep = vec![true; rows.len()];
            for (at, column) in &f.columns {
                if let Some(criteria) = &column.criteria {
                    self.apply_criteria(sheet, f.area.left + at, criteria, &rows, &mut keep)?;
                }
            }
            let was: std::collections::HashSet<u32> = hidden.into_iter().collect();
            if rows.last().is_none_or(|r| *r < f.area.bottom) && was.contains(&f.area.bottom) {
                show.insert(f.area.bottom);
            }
            for (row, keep) in rows.iter().zip(&keep) {
                if *keep {
                    if was.contains(row) {
                        show.insert(*row);
                    }
                } else {
                    show.remove(row);
                    if !was.contains(row) {
                        hide.push(*row);
                    }
                }
            }
        }
        let hide = runs(hide.into_iter());
        let show = runs(show.into_iter());
        if !hide.is_empty() {
            undo.hidden = self.set_lines_hidden(sheet, Axis::Rows, &hide, true)?;
        }
        if !show.is_empty() {
            undo.shown = self.set_lines_hidden(sheet, Axis::Rows, &show, false)?;
        }
        match filter {
            Some(f) => self.filters.insert(sheet_id, Arc::new(f)),
            None => self.filters.remove(&sheet_id),
        };
        Ok(undo)
    }

    /// Takes back [`IronCalcEngine::put_filter`].
    pub(crate) fn take_back_filter(&mut self, undo: FilterUndo) -> Result<(), CalcError> {
        if !undo.shown.is_empty() {
            self.set_lines_hidden(undo.sheet, Axis::Rows, &undo.shown, true)?;
        }
        if !undo.hidden.is_empty() {
            self.set_lines_hidden(undo.sheet, Axis::Rows, &undo.hidden, false)?;
        }
        match undo.filter {
            Some(f) => self.filters.insert(undo.sheet_id, f),
            None => self.filters.remove(&undo.sheet_id),
        };
        Ok(())
    }

    /// The rows filtered out, as (first, last) runs: none unless a column
    /// filters.
    pub(crate) fn filtered_out(&self, sheet: u32) -> Vec<(u32, u32)> {
        let Some(f) = self.filter_of(sheet).filter(|f| f.is_active()) else {
            return Vec::new();
        };
        let range = f.area.top + 1..=f.area.bottom;
        runs(
            self.hidden_lines(sheet, Axis::Rows)
                .into_iter()
                .filter(|r| range.contains(r)),
        )
    }

    /// What the button of column `col` offers: the values of the rows the
    /// other columns let through.
    pub(crate) fn filter_values(&self, sheet: u32, col: u32) -> Result<FilterList, CalcError> {
        let Some(filter) = self.filter_of(sheet) else {
            return Err(CalcError::from("There is no filter here.".to_owned()));
        };
        let mut filter = (*filter).clone();
        if filter.is_active() {
            self.extend_filter(sheet, &mut filter)?;
        }
        let a = filter.area;
        let rows = self.data_rows(sheet, &a)?;
        let mut others = vec![true; rows.len()];
        let mut own = vec![true; rows.len()];
        for (at, column) in &filter.columns {
            let Some(criteria) = &column.criteria else {
                continue;
            };
            let this = a.left + at == col;
            let keep = if this { &mut own } else { &mut others };
            self.apply_criteria(sheet, a.left + at, criteria, &rows, keep)?;
        }
        let column = self.read_column(sheet, col, &rows, true)?;
        // Present among the rows shown by the others, and ticked.
        let mut seen = vec![(false, false); column.facts.len()];
        let mut styles: BTreeSet<u32> = BTreeSet::new();
        let c = i32::try_from(col).unwrap_or(i32::MAX);
        for (i, id) in column.ids.iter().enumerate() {
            if others[i] {
                let s = &mut seen[*id as usize];
                *s = (true, s.1 || own[i]);
            }
            styles.insert(self.style_at(sheet, i32::try_from(rows[i]).unwrap_or(1), c));
        }
        let mut list = FilterList {
            col,
            ..FilterList::default()
        };
        for style in styles {
            let look = self.styles.look(style);
            let (fill, font) = (look.color_of(false), look.color_of(true));
            if !list.fills.contains(&fill) {
                list.fills.push(fill);
            }
            if !list.fonts.contains(&font) {
                list.fonts.push(font);
            }
        }
        // Contents that show alike are one item.
        let mut items: HashMap<(String, Option<DateGroup>), (usize, bool)> = HashMap::new();
        for (i, fact) in column.facts.iter().enumerate() {
            let (present, ticked) = seen[i];
            if !present {
                continue;
            }
            if fact.text.is_empty() {
                let was = list.blanks.unwrap_or(false);
                list.blanks = Some(was || ticked);
                continue;
            }
            let entry = items
                .entry((fact.text.to_lowercase(), fact.date))
                .or_insert_with(|| {
                    match (fact.date, fact.held) {
                        (Some(_), _) => list.dates += 1,
                        (_, Held::Number(_)) => list.numbers += 1,
                        _ => list.texts += 1,
                    }
                    (i, false)
                });
            entry.1 |= ticked;
        }
        let mut order: Vec<(usize, bool)> = items.into_values().collect();
        // Each key made once: a million texts in seconds, not a quarter of
        // a minute.
        order.sort_by_cached_key(|(i, _)| {
            let f = &column.facts[*i];
            match f.held {
                // The bits of a number, so they sort as it does.
                Held::Number(v) => {
                    let bits = v.to_bits();
                    let flip = if v.is_sign_negative() {
                        u64::MAX
                    } else {
                        1 << 63
                    };
                    (0, bits ^ flip, Vec::new())
                }
                Held::Text | Held::Blank => (1, 0, text_key(&f.text)),
                Held::Other if f.text.starts_with('#') => (3, 0, text_key(&f.text)),
                Held::Other => (2, 0, text_key(&f.text)),
            }
        });
        list.items = order
            .into_iter()
            .map(|(i, ticked)| FilterItem {
                text: column.facts[i].text.clone(),
                date: column.facts[i].date,
                ticked,
            })
            .collect();
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;

    #[test]
    fn typed_numbers_and_dates() {
        for (text, value) in [
            ("1,200.5", 1200.5),
            ("$5", 5.0),
            ("12%", 0.12),
            ("(3)", -3.0),
            ("3/15/2024", 45366.0),
            ("2024-03-15", 45366.0),
            ("15-Mar-24", 45366.0),
            ("March 15, 2024", 45366.0),
            ("9:30", 9.5 / 24.0),
            ("9:30:15 PM", (21.5 * 3600.0 + 15.0) / 86_400.0),
            ("12 am", 0.0),
            ("25:30", 25.5 / 24.0),
            ("3/15/2024 18:00", 45366.75),
            ("6 PM 3/15/2024", 45366.75),
        ] {
            let got = typed_number(text);
            assert!(
                got.is_some_and(|g| (g - value).abs() < 1e-9),
                "{text}: {got:?}"
            );
        }
        for text in [
            "",
            "abc",
            "2/30/2024",
            "1-2",
            "inf",
            "13/1/2024",
            "13 PM",
            "9:30PM",
            "10000:00",
            "-9:30",
        ] {
            assert_eq!(typed_number(text), None, "{text}");
        }
    }

    #[test]
    fn typed_times_are_times() {
        let mut e = IronCalcEngine::new_empty().unwrap_or_else(|e| panic!("{e}"));
        // What Excel shows in the cell and in the formula bar (asked by
        // script; the bar from its window).
        for (row, (text, shown, bar)) in (1..).zip([
            ("9:30", "9:30", "9:30:00 AM"),
            ("9:30:15", "9:30:15", "9:30:15 AM"),
            ("9:30 PM", "9:30 PM", "9:30:00 PM"),
            ("12 am", "12:00 AM", "12:00:00 AM"),
            ("25:30", "25:30:00", "1/1/1900 1:30:00 AM"),
            ("1/5/2024 14:00", "1/5/2024 14:00", "1/5/2024 2:00:00 PM"),
            ("9:30PM", "9:30PM", "9:30PM"),
            ("'9:30", "9:30", "'9:30"),
        ]) {
            for text in [text, bar] {
                assert_eq!(e.set_input(0, row, 1, text), Ok(()));
                assert_eq!(e.display_value(0, row, 1).as_deref(), Ok(shown), "{text}");
                assert_eq!(e.content(0, row, 1).as_deref(), Ok(bar), "{text}");
            }
        }
        // A cell with a format keeps it; one for dates takes a time's.
        assert_eq!(e.set_input(0, 1, 2, "5%"), Ok(()));
        assert_eq!(e.set_input(0, 1, 2, "12:00"), Ok(()));
        assert_eq!(e.display_value(0, 1, 2).as_deref(), Ok("50%"));
        assert_eq!(e.set_input(0, 2, 2, "1/5/2024"), Ok(()));
        assert_eq!(e.content(0, 2, 2).as_deref(), Ok("1/5/2024"));
        assert_eq!(e.set_input(0, 2, 2, "9:30"), Ok(()));
        assert_eq!(e.display_value(0, 2, 2).as_deref(), Ok("9:30"));
    }

    fn engine(values: &[&str]) -> IronCalcEngine {
        let mut e = IronCalcEngine::new_empty().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(e.set_input(0, 1, 1, "H"), Ok(()));
        for (i, v) in values.iter().enumerate() {
            let row = u32::try_from(i).unwrap_or(0) + 2;
            if !v.is_empty() {
                assert_eq!(e.set_input(0, row, 1, v), Ok(()));
            }
        }
        e.evaluate();
        e
    }

    fn area(e: &IronCalcEngine) -> CellArea {
        let last = e.used_extent(0).ok().flatten().map_or(1, |(r, _)| r);
        CellArea {
            top: 1,
            left: 1,
            bottom: last,
            right: 1,
        }
    }

    fn shown_with(e: &mut IronCalcEngine, criteria: Criteria) -> Vec<u32> {
        let a = area(e);
        let f = AutoFilter::new(a).with_criteria(1, Some(criteria));
        e.put_filter(0, Some(f)).unwrap_or_else(|e| panic!("{e}"));
        let hidden = e.hidden_lines(0, Axis::Rows);
        (2..=a.bottom).filter(|r| !hidden.contains(r)).collect()
    }

    fn test(compare: Compare, value: &str) -> Criteria {
        Criteria::Custom {
            and: false,
            tests: vec![Test {
                compare,
                value: value.to_owned(),
            }],
        }
    }

    /// Text written in black and text with no color of its own are one
    /// color, as in Excel: no choice to offer.
    #[test]
    fn black_text_is_automatic() {
        use crate::style::{Color, FormatChange};
        let paint = |e: &mut IronCalcEngine, row: u32, rgb: u32| {
            let style = e
                .style_with(0, &FormatChange::FontColor(Color::rgb(rgb)))
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(e.set_style_index(0, row, 1, style), Ok(()));
        };
        let mut e = engine(&["a", "b", "c"]);
        paint(&mut e, 2, 0);
        let a = area(&e);
        e.put_filter(0, Some(AutoFilter::new(a)))
            .unwrap_or_else(|e| panic!("{e}"));
        let fonts = |e: &IronCalcEngine| {
            let mut fonts = e.filter_list(0, 1).unwrap_or_else(|e| panic!("{e}")).fonts;
            fonts.sort_unstable();
            fonts
        };
        assert_eq!(fonts(&e), [None]);
        paint(&mut e, 3, 0xFF_0000);
        assert_eq!(fonts(&e), [None, Some(0xFF_0000)]);
    }

    /// Every expected list was read off the installed Excel.
    #[test]
    fn matches_what_excel_matches() {
        use Compare::*;
        let mut e = engine(&[
            "5", "5", "12", "apple", "Apricot", "=1/0", "TRUE", "", "banana", "1,000", "5/1/2026",
            "5 apples", "'5", " apple", "~x*y", "0",
        ]);
        let two = e
            .style_with(0, &crate::style::FormatChange::NumberFormat("0.00".into()))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(e.set_style_index(0, 3, 1, two), Ok(()));
        for (compare, value, rows) in [
            (Equal, "5", vec![2, 14]),
            (
                NotEqual,
                "5",
                vec![4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17],
            ),
            (Greater, "5", vec![4, 11, 12]),
            (GreaterOrEqual, "5", vec![2, 3, 4, 11, 12]),
            (Less, "12", vec![2, 3, 17]),
            (Equal, "a*", vec![5, 6, 15]),
            (Equal, "*pp*", vec![5, 13, 15]),
            (NotEqual, "*a*", vec![2, 3, 4, 7, 8, 9, 11, 12, 14, 16, 17]),
            (Greater, "b", vec![10]),
            (Less, "b", vec![5, 6, 13, 14, 15, 16]),
            (Equal, "", vec![9]),
            (
                NotEqual,
                "",
                vec![2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 16, 17],
            ),
            (Equal, "apple", vec![5, 15]),
            (Equal, "TRUE", vec![8]),
            (Equal, "#DIV/0!", vec![7]),
            (Equal, "5.00", vec![3]),
            (Equal, "1,000", vec![11]),
            (Equal, "1000", vec![]),
            (Equal, "~~x~**", vec![16]),
            (Equal, "?pple", vec![5, 15]),
            (GreaterOrEqual, "a", vec![5, 6, 10, 15]),
            (Equal, "5*", vec![13, 14]),
        ] {
            let got = shown_with(&mut e, test(compare, value));
            assert_eq!(got, rows, "{compare:?} {value}");
        }
        let values = |v: &[&str], blanks| Criteria::Values {
            blanks,
            values: v.iter().map(|s| (*s).to_owned()).collect(),
            dates: Vec::new(),
        };
        assert_eq!(shown_with(&mut e, values(&["5"], false)), [2, 14]);
        assert_eq!(shown_with(&mut e, values(&["apple"], false)), [5, 15]);
        assert_eq!(shown_with(&mut e, values(&["TRUE"], true)), [8, 9]);
        let may = Criteria::Values {
            blanks: false,
            values: Vec::new(),
            dates: vec![DateGroup {
                year: 2026,
                month: Some(5),
                day: None,
            }],
        };
        assert_eq!(shown_with(&mut e, may), [12]);
    }

    #[test]
    fn top_and_average_like_excel() {
        let mut e = engine(&[
            "10", "20", "20", "30", "40", "50", "50", "60", "70", "80", "x", "",
        ]);
        let top = |top, percent, count| Criteria::Top {
            top,
            percent,
            count,
        };
        assert_eq!(shown_with(&mut e, top(true, false, 3.0)), [9, 10, 11]);
        assert_eq!(shown_with(&mut e, top(true, false, 4.0)), [7, 8, 9, 10, 11]);
        assert_eq!(shown_with(&mut e, top(false, false, 2.0)), [2, 3, 4]);
        assert_eq!(shown_with(&mut e, top(true, true, 25.0)), [10, 11]);
        assert_eq!(shown_with(&mut e, top(true, true, 5.0)), [11]);
        let dynamic = |k: &str| Criteria::Dynamic(k.to_owned());
        assert_eq!(
            shown_with(&mut e, dynamic("aboveAverage")),
            [7, 8, 9, 10, 11]
        );
        assert_eq!(shown_with(&mut e, dynamic("belowAverage")), [2, 3, 4, 5, 6]);
    }

    #[test]
    fn hidden_rows_in_the_range_are_the_filters() {
        let mut e = engine(&["a", "b", "c", "a", "b", "c", "a", "b"]);
        let a = area(&e);
        let filter = |v: &str| AutoFilter::new(a).with_criteria(1, Some(test(Compare::Equal, v)));
        // Hidden by hand first: buttons alone change nothing.
        assert!(e.set_lines_hidden(0, Axis::Rows, &[(3, 3)], true).is_ok());
        assert!(e.put_filter(0, Some(AutoFilter::new(a))).is_ok());
        assert_eq!(e.hidden_lines(0, Axis::Rows), [3]);
        assert!(e.filtered_out(0).is_empty());
        let first = e.put_filter(0, Some(filter("a")));
        assert_eq!(e.hidden_lines(0, Axis::Rows), [3, 4, 6, 7, 9]);
        assert_eq!(e.filtered_out(0), [(3, 4), (6, 7), (9, 9)]);
        let second = e.put_filter(0, Some(filter("b")));
        assert_eq!(e.hidden_lines(0, Axis::Rows), [2, 4, 5, 7, 8]);
        let cleared = e.put_filter(0, Some(filter("b").cleared()));
        assert!(e.hidden_lines(0, Axis::Rows).is_empty());
        for (undo, hidden) in [
            (cleared, vec![2, 4, 5, 7, 8]),
            (second, vec![3, 4, 6, 7, 9]),
            (first, vec![3]),
        ] {
            let undo = undo.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(e.take_back_filter(undo), Ok(()));
            assert_eq!(e.hidden_lines(0, Axis::Rows), hidden);
        }
        // A row filled in below joins when the filter is applied.
        assert_eq!(e.set_input(0, 10, 1, "c"), Ok(()));
        assert!(e.put_filter(0, Some(filter("b"))).is_ok());
        assert_eq!(e.filter_of(0).map(|f| f.area.bottom), Some(10));
        assert_eq!(e.hidden_lines(0, Axis::Rows), [2, 4, 5, 7, 8, 10]);
    }

    #[test]
    fn a_total_row_is_never_filtered() {
        // Each read off the installed Excel: the last rows, and whether
        // the last one stays when only "a" passes.
        for (rows, stays) in [
            (&["=SUBTOTAL(9,A2:A4)"][..], true),
            (&["=SUBTOTAL(109,A2:A4)"], true),
            (&["=SUBTOTAL(9,D2:D7)"], true),
            (&["=SUM(A2:A4)"], false),
            (&["=SUBTOTAL(9,A2:A4)+1"], false),
            (&["=SUBTOTAL(9,A2:A4)", "b"], false),
        ] {
            let values: Vec<&str> = ["a", "b", "a"].iter().chain(rows).copied().collect();
            let mut e = engine(&values);
            let got = shown_with(&mut e, test(Compare::Equal, "a"));
            let mut want = vec![2, 4];
            if stays {
                want.push(5);
            }
            assert_eq!(got, want, "{rows:?}");
            let list = e.filter_values(0, 1).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(list.numbers == 0, stays, "{rows:?}");
        }
    }

    #[test]
    fn the_list_offers_what_the_other_columns_show() {
        let mut e = engine(&["b", "10", "a", "9", "B", "", "5/3/2026", "#N/A"]);
        for (row, v) in [(2, "x"), (3, "x"), (4, "y"), (5, "x"), (6, "x"), (7, "x")] {
            assert_eq!(e.set_input(0, row, 2, v), Ok(()));
        }
        e.evaluate();
        let a = CellArea {
            right: 2,
            ..area(&e)
        };
        let f = AutoFilter::new(a).with_criteria(2, Some(test(Compare::Equal, "x")));
        assert!(e.put_filter(0, Some(f.clone())).is_ok());
        let list = e.filter_values(0, 1).unwrap_or_else(|e| panic!("{e}"));
        let texts: Vec<&str> = list.items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, ["9", "10", "b"]);
        assert_eq!(list.blanks, Some(true));
        assert_eq!((list.numbers, list.texts, list.dates), (2, 1, 0));
        // The column itself offers its own hidden values, unticked.
        let list = e.filter_values(0, 2).unwrap_or_else(|e| panic!("{e}"));
        let ticked: Vec<(&str, bool)> = list
            .items
            .iter()
            .map(|i| (i.text.as_str(), i.ticked))
            .collect();
        assert_eq!(ticked, [("x", true), ("y", false)]);
    }

    #[test]
    fn xml_comes_back_as_it_was() {
        let xml = r#"<autoFilter ref="A1:F9"><filterColumn colId="0"><filters blank="1"><filter val="a&amp;b"/><dateGroupItem year="2026" month="5" dateTimeGrouping="month"/></filters></filterColumn><filterColumn colId="1" hiddenButton="1"><customFilters and="1"><customFilter operator="greaterThan" val="5"/><customFilter val="a*"/></customFilters></filterColumn><filterColumn colId="2"><top10 top="0" percent="1" val="25"/></filterColumn><filterColumn colId="3"><dynamicFilter type="thisMonth"/></filterColumn><filterColumn colId="4"><colorFilter dxfId="3" cellColor="0"/></filterColumn><filterColumn colId="5"><iconFilter iconSet="3Arrows" iconId="1"/></filterColumn><sortState ref="A2:F9"><sortCondition descending="1" ref="B2:B9"/></sortState></autoFilter>"#;
        let mut bytes = xml.as_bytes().to_vec();
        let root = crate::xlsx::tree::Root::default();
        let e = crate::xlsx::tree::take(&mut bytes, &root, &["autoFilter"])
            .unwrap_or_else(|e| panic!("{e}"));
        let f = AutoFilter::from_xml(&e[0]).unwrap_or_else(|| panic!("not read"));
        assert_eq!(f.to_xml().to_xml(), xml);
        assert_eq!(f.sorted_by(), Some((2, true)));
        // A column inserted before C, then A deleted.
        let (f, lost) = f.shifted(&LineShift::insert(Axis::Cols, 3, 1));
        assert!(!lost);
        let f = f.unwrap_or_else(|| panic!("gone"));
        assert_eq!(area_text(&f.area), "A1:G9");
        assert!(f.criteria(3).is_none() && f.criteria(4).is_some());
        let (f, lost) = f.shifted(&LineShift::delete(Axis::Cols, 1, 1));
        assert!(lost);
        let f = f.unwrap_or_else(|| panic!("gone"));
        assert!(matches!(f.criteria(1), Some(Criteria::Custom { .. })));
        assert_eq!(f.sorted_by(), Some((1, true)));
        let (gone, _) = f.shifted(&LineShift::delete(Axis::Rows, 1, 1));
        assert!(gone.is_none());
    }

    #[test]
    fn periods_of_dates() {
        // Thursday 14 May 2026.
        let today = date_to_serial(2026, 5, 14);
        assert_eq!(serial_to_date(today), (2026, 5, 14));
        let days = |k: &str| match period(k, today) {
            Some(Period::Days(a, b)) => (serial_to_date(a), serial_to_date(b - 1)),
            other => panic!("{k}: {other:?}"),
        };
        assert_eq!(days("thisWeek"), ((2026, 5, 10), (2026, 5, 16)));
        assert_eq!(days("lastMonth"), ((2026, 4, 1), (2026, 4, 30)));
        assert_eq!(days("thisQuarter"), ((2026, 4, 1), (2026, 6, 30)));
        assert_eq!(days("nextQuarter"), ((2026, 7, 1), (2026, 9, 30)));
        assert_eq!(days("lastYear"), ((2025, 1, 1), (2025, 12, 31)));
        assert_eq!(days("yearToDate"), ((2026, 1, 1), (2026, 5, 14)));
        assert_eq!(period("Q2", today), Some(Period::Months(4, 6)));
        assert_eq!(period("M12", today), Some(Period::Months(12, 12)));
        assert_eq!(period("null", today), None);
    }

    /// `cargo test -p sg-calc --profile dev-release --lib -- --ignored
    /// --nocapture a_million_rows_filter`
    #[test]
    #[ignore = "a measurement"]
    fn a_million_rows_filter() {
        use std::time::Instant;
        let mut e = IronCalcEngine::new_empty().unwrap_or_else(|e| panic!("{e}"));
        let rows: u32 = 1_000_000;
        for row in 2..=rows {
            for (col, v) in [(1, row % 97), (2, row), (3, row % 2)] {
                let value = crate::CellValue::Number(f64::from(v));
                assert_eq!(e.set_value(0, row, col, &value), Ok(()));
            }
            let text = crate::CellValue::Text(format!("name {}", row % 5000));
            assert_eq!(e.set_value(0, row, 4, &text), Ok(()));
        }
        let a = CellArea {
            top: 1,
            left: 1,
            bottom: rows,
            right: 4,
        };
        assert!(e.put_filter(0, Some(AutoFilter::new(a))).is_ok());
        for col in 1..=4 {
            let t = Instant::now();
            let n = e.filter_values(0, col).map(|l| l.items.len());
            println!("list of column {col}: {n:?} values, {:?}", t.elapsed());
        }
        let criteria = [
            (1, test(Compare::Less, "40")),
            (2, test(Compare::Greater, "500000")),
            (3, test(Compare::Equal, "1")),
            (4, test(Compare::Equal, "*7*")),
        ];
        for (col, c) in criteria {
            let f = AutoFilter::new(a).with_criteria(col, Some(c));
            let t = Instant::now();
            let undo = e.put_filter(0, Some(f)).unwrap_or_else(|e| panic!("{e}"));
            let made = t.elapsed();
            let hidden = e.hidden_lines(0, Axis::Rows).len();
            let t = Instant::now();
            assert_eq!(e.take_back_filter(undo), Ok(()));
            println!(
                "filter column {col}: {hidden} rows hidden in {made:?}, undo {:?}",
                t.elapsed()
            );
        }
    }
}
