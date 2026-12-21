//! Which cells conditional formats format, and how (`cond.rs` has the
//! rules). Only cells that are drawn are judged: what a rule needs to know
//! of all its cells (lowest, highest, average, repeated values) is worked
//! out once per recalculation, formulas are run for the cells on screen.
//!
//! Read off the installed Excel: a blank cell compares as 0 (as "" with a
//! text), texts are above numbers and TRUE above texts, errors match
//! nothing; `5` and `'5` are duplicates, and a formula's "" is one of a
//! blank cell; "top 30%" of 6 numbers is 1 of them, at least one always;
//! deviations are the whole population's; a scale's color steps are cut
//! off towards the lower color.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ironcalc::base::cf_types::{CfRule, ConditionalFormatting};
use ironcalc::base::expressions::token::Error;
use ironcalc::base::types::{Cell, Dxf as EngineDxf, FormulaValue, NumFmt, SpillValue};

use crate::clip::rows_between;
use crate::cond::{
    AxisPlace, BarStyle, CellOp, CondCopy, CondFormats, CondKind, CondRule, Point, TextOp,
};
use crate::filter::{Period, period, today, typed_number, wildcard};
use crate::rules::{Ruled, change_all, cut_text, move_all, shift_all};
use crate::sort::compare_texts;
use crate::structure::{LineShift, shift_formula_text};
use crate::style::{Dxf, LineStyle, Underline, numfmt};
use crate::valid::{RuleSet, ValidCopy, Validations};
use crate::{CellArea, IronCalcEngine, column_letters, formula_references, to_u32};

/// What conditional formats change of a cell's look; `None`: nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CondLook {
    /// 0xRRGGBB; `Some(None)`: no fill.
    pub fill: Option<Option<u32>>,
    /// `Some(None)`: automatic.
    pub font_color: Option<Option<u32>>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub strike: Option<bool>,
    pub underline: Option<Underline>,
    /// Left, top, right, bottom.
    pub edges: [Option<(LineStyle, u32)>; 4],
    /// A number format's code.
    pub format: Option<Arc<str>>,
    pub bar: Option<BarLook>,
    /// A data bar that shows no value.
    pub hide_value: bool,
}

/// A data bar in a cell; places are fractions of the cell's width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarLook {
    pub from: f64,
    pub to: f64,
    /// Where negative and positive values part.
    pub axis: Option<(f64, u32)>,
    pub color: u32,
    /// Fades towards the end away from the axis.
    pub gradient: bool,
    pub border: Option<u32>,
    /// It grows to the left.
    pub leftward: bool,
}

/// A cell's value, as rules compare it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val<'a> {
    Blank,
    Num(f64),
    Text(&'a str),
    Bool(bool),
    Err(Error),
}

/// A value a rule compares with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Operand {
    Blank,
    Num(f64),
    Text(String),
    Bool(bool),
    Err(Error),
    /// It takes the engine to work it out, cell by cell.
    Formula,
}

impl Operand {
    pub(crate) fn of(v: &Val<'_>) -> Operand {
        match v {
            Val::Blank => Operand::Blank,
            Val::Num(n) => Operand::Num(*n),
            Val::Text(t) => Operand::Text((*t).to_owned()),
            Val::Bool(b) => Operand::Bool(*b),
            Val::Err(e) => Operand::Err(e.clone()),
        }
    }

    pub(crate) fn val(&self) -> Val<'_> {
        match self {
            Operand::Blank => Val::Blank,
            Operand::Num(n) => Val::Num(*n),
            Operand::Text(t) => Val::Text(t),
            Operand::Bool(b) => Val::Bool(*b),
            Operand::Err(e) => Val::Err(e.clone()),
            Operand::Formula => Val::Err(Error::VALUE),
        }
    }
}

/// How `a` compares with `b`, as `=A1<B1` does; `None` with an error.
pub(crate) fn compare(a: &Val<'_>, b: &Val<'_>) -> Option<Ordering> {
    let rank = |v: &Val<'_>| match v {
        Val::Num(_) | Val::Blank => 0,
        Val::Text(_) => 1,
        Val::Bool(_) | Val::Err(_) => 2,
    };
    Some(match (a, b) {
        (Val::Err(_), _) | (_, Val::Err(_)) => return None,
        (Val::Blank, Val::Blank) => Ordering::Equal,
        (Val::Blank, Val::Text(_)) => return compare(&Val::Text(""), b),
        (Val::Text(_), Val::Blank) => return compare(a, &Val::Text("")),
        (Val::Blank, Val::Bool(b)) => false.cmp(b),
        (Val::Bool(a), Val::Blank) => a.cmp(&false),
        (Val::Blank, Val::Num(b)) => 0.0_f64.partial_cmp(b)?,
        (Val::Num(a), Val::Blank) => a.partial_cmp(&0.0)?,
        (Val::Num(a), Val::Num(b)) => a.partial_cmp(b)?,
        (Val::Bool(a), Val::Bool(b)) => a.cmp(b),
        (Val::Text(a), Val::Text(b)) => {
            if a.to_lowercase() == b.to_lowercase() {
                Ordering::Equal
            } else {
                compare_texts(a, b)
            }
        }
        _ => rank(a).cmp(&rank(b)),
    })
}

/// Whether `v` is `op` the operands (Between takes them in any order).
pub(crate) fn meets(op: CellOp, v: &Val<'_>, a: &Val<'_>, b: Option<&Val<'_>>) -> bool {
    let Some(first) = compare(v, a) else {
        return false;
    };
    let between = || {
        let b = b?;
        let second = compare(v, b)?;
        Some(if compare(a, b)? == Ordering::Greater {
            first != Ordering::Greater && second != Ordering::Less
        } else {
            first != Ordering::Less && second != Ordering::Greater
        })
    };
    match op {
        CellOp::Between => between() == Some(true),
        CellOp::NotBetween => between() == Some(false),
        CellOp::Equal => first == Ordering::Equal,
        CellOp::NotEqual => first != Ordering::Equal,
        CellOp::Greater => first == Ordering::Greater,
        CellOp::Less => first == Ordering::Less,
        CellOp::GreaterEqual => first != Ordering::Less,
        CellOp::LessEqual => first != Ordering::Greater,
    }
}

/// What a rule knows of all its cells.
#[derive(Debug, Default)]
struct Facts {
    operands: Vec<Operand>,
    /// Lowest, highest, average, standard deviation of the numbers.
    low: f64,
    high: f64,
    mean: f64,
    deviation: f64,
    count: usize,
    /// The last value that is in the top (bottom).
    cut: Option<f64>,
    /// A color scale's or data bar's points.
    points: Vec<Option<f64>>,
    /// Hashes of the values found more than once, in order.
    repeated: Vec<u64>,
    /// The formula to run for each cell, and whether one cell answers for
    /// its whole row.
    formula: Option<(String, bool)>,
    period: Option<Period>,
}

/// What is worked out of a sheet's rules until something changes.
#[derive(Debug, Default)]
pub(crate) struct CondCache {
    /// The sheet was drawn: worth working out right after recalculating.
    wanted: bool,
    /// Every rule's facts are known.
    complete: bool,
    facts: Vec<Facts>,
    /// By rule: where its formula was run, and whether it held.
    held: Vec<HashMap<(u32, u32), bool>>,
    looks: HashMap<(u32, u32), Option<Arc<CondLook>>>,
    /// The looks before the last change: shown until the new ones are
    /// known, so nothing flickers.
    stale: HashMap<(u32, u32), Option<Arc<CondLook>>>,
}

impl CondCache {
    fn forget(&mut self) {
        let looks = std::mem::take(&mut self.looks);
        let stale = if looks.is_empty() {
            std::mem::take(&mut self.stale)
        } else {
            looks
        };
        *self = CondCache {
            wanted: self.wanted,
            stale,
            ..CondCache::default()
        };
    }
}

fn log_failed() {
    log::error!("a conditional format's formula stopped the engine");
}

/// Cells remembered per sheet before starting over (scrolling far); more
/// than the biggest screen shows.
const MOST_LOOKS: usize = 50_000;
/// Marks the format IronCalc gives cells where a formula holds.
const MARK: &str = "\"sg-rule\"";

fn hash(v: &Val<'_>) -> Option<u64> {
    let mut h = DefaultHasher::new();
    match v {
        Val::Blank => return None,
        Val::Num(n) => (0_u8, (n + 0.0).to_bits()).hash(&mut h),
        Val::Text("") => 1_u8.hash(&mut h),
        Val::Text(t) => match typed_number(t) {
            Some(n) => (0_u8, (n + 0.0).to_bits()).hash(&mut h),
            None => (2_u8, t.to_lowercase()).hash(&mut h),
        },
        Val::Bool(b) => (3_u8, *b).hash(&mut h),
        Val::Err(e) => (4_u8, e.to_string()).hash(&mut h),
    }
    Some(h.finish())
}

/// The value `share` (0–1) of the way through `numbers`.
fn percentile(numbers: &mut [f64], share: f64) -> Option<f64> {
    let last = numbers.len().checked_sub(1)?;
    let place = share.clamp(0.0, 1.0) * last as f64;
    let at = place.floor() as usize;
    let (_, &mut low, above) = numbers.select_nth_unstable_by(at.min(last), f64::total_cmp);
    let next = above.iter().copied().min_by(f64::total_cmp).unwrap_or(low);
    Some(low + (next - low) * (place - at as f64))
}

fn mix(a: u32, b: u32, t: f64) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let (x, y) = (i32::from((a >> shift) as u8), i32::from((b >> shift) as u8));
        let z = x + (f64::from(y - x) * t) as i32;
        out | (u32::try_from(z.clamp(0, 255)).unwrap_or(0) << shift)
    })
}

/// A scale's color at `v`; points may fall together.
fn scale_color(v: f64, stops: &[(f64, u32)]) -> Option<u32> {
    let (first, last) = (stops.first()?, stops.last()?);
    if v <= first.0 {
        return Some(first.1);
    }
    for pair in stops.windows(2) {
        let [(a, from), (b, to)] = pair else { continue };
        if v <= *b {
            let span = b - a;
            let t = if span > 0.0 { (v - a) / span } else { 1.0 };
            return Some(mix(*from, *to, t));
        }
    }
    Some(last.1)
}

/// Whether one cell of a row answers for all of them: no reference moves
/// with the column.
fn same_along_row(formula: &str) -> bool {
    let full = format!("={formula}");
    let upper = full.to_ascii_uppercase();
    if ["COLUMN", "CELL", "INDIRECT", "RAND"]
        .iter()
        .any(|f| upper.contains(f))
    {
        return false;
    }
    let chars: Vec<char> = full.chars().collect();
    formula_references(&full).iter().all(|r| {
        let token: String = chars
            .get(r.start..r.end)
            .unwrap_or_default()
            .iter()
            .collect();
        let plain = token.rsplit('!').next().unwrap_or_default();
        plain
            .split(':')
            .all(|p| !p.starts_with(|c: char| c.is_ascii_alphabetic()))
    })
}

fn bar_look(
    v: f64,
    bar: &BarStyle,
    points: &[Option<f64>],
    color: impl Fn(Option<crate::style::Color>) -> Option<u32>,
) -> Option<BarLook> {
    let (low, high) = (points.first().copied()??, points.get(1).copied()??);
    let (shortest, longest) = (bar.lengths.0 / 100.0, bar.lengths.1 / 100.0);
    let share = |part: f64, whole: f64| {
        if whole > 0.0 {
            (part / whole).clamp(0.0, 1.0)
        } else {
            1.0
        }
    };
    let axis = match bar.axis {
        AxisPlace::None => None,
        AxisPlace::Middle => Some(0.5),
        AxisPlace::Automatic if low >= 0.0 => None,
        AxisPlace::Automatic if high <= 0.0 => Some(1.0),
        AxisPlace::Automatic => Some(share(-low, high - low)),
    };
    let negative = v < 0.0 && axis.is_some();
    let (mut from, mut to) = match axis {
        None => (
            0.0,
            shortest + share(v - low, high - low) * (longest - shortest),
        ),
        Some(at) if negative => (at - share(-v, -low) * at, at),
        Some(at) => (at, at + share(v, high) * (1.0 - at)),
    };
    let mut axis = axis;
    let mut leftward = negative;
    if bar.right_to_left {
        (from, to) = (1.0 - to, 1.0 - from);
        axis = axis.map(|a| 1.0 - a);
        leftward = !leftward;
    }
    let plain = color(Some(bar.color)).unwrap_or(0);
    Some(BarLook {
        from,
        to,
        axis: axis.map(|a| (a, color(bar.axis_color).unwrap_or(0))),
        color: if negative {
            color(bar.negative).unwrap_or(plain)
        } else {
            plain
        },
        gradient: bar.gradient,
        border: color(if negative {
            bar.negative_border
        } else {
            bar.border
        }),
        leftward,
    })
}

impl IronCalcEngine {
    /// What `cell` holds.
    pub(crate) fn val<'a>(&'a self, cell: &'a Cell) -> Val<'a> {
        let error = |e: &Error| {
            if *e == Error::CIRC {
                Val::Num(0.0)
            } else {
                Val::Err(e.clone())
            }
        };
        match cell {
            Cell::EmptyCell { .. } => Val::Blank,
            Cell::BooleanCell { v, .. } => Val::Bool(*v),
            Cell::NumberCell { v, .. } => Val::Num(*v),
            Cell::ErrorCell { ei, .. } => error(ei),
            Cell::SharedString { si, .. } => {
                let at = usize::try_from(*si).unwrap_or(usize::MAX);
                let strings = &self.model.workbook.shared_strings;
                Val::Text(strings.get(at).map_or("", String::as_str))
            }
            Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                FormulaValue::Unevaluated => Val::Num(0.0),
                FormulaValue::Boolean(b) => Val::Bool(*b),
                FormulaValue::Number(n) => Val::Num(*n),
                FormulaValue::Text(t) => Val::Text(t),
                FormulaValue::Error { ei, .. } => error(ei),
            },
            Cell::SpillCell { v, .. } => match v {
                SpillValue::Boolean(b) => Val::Bool(*b),
                SpillValue::Number(n) => Val::Num(*n),
                SpillValue::Text(t) => Val::Text(t),
                SpillValue::Error(e) => error(e),
            },
        }
    }

    /// `f` of what the cell holds.
    pub(crate) fn with_val<R>(
        &self,
        sheet: u32,
        row: u32,
        col: u32,
        f: impl FnOnce(&Val<'_>) -> R,
    ) -> R {
        let at = (i32::try_from(row), i32::try_from(col));
        let cell = match (self.model.workbook.worksheet(sheet), at) {
            (Ok(ws), (Ok(r), Ok(c))) => ws.sheet_data.cell(r, c),
            _ => None,
        };
        match cell {
            Some(cell) => f(&self.val(&cell)),
            None => f(&Val::Blank),
        }
    }

    /// The text `v` shows as in General, as `SEARCH` and `LEFT` read it.
    pub(crate) fn text_of(v: &Val<'_>) -> Option<String> {
        Some(match v {
            Val::Blank => String::new(),
            Val::Num(n) => numfmt::general(*n).text,
            Val::Text(t) => (*t).to_owned(),
            Val::Bool(true) => "TRUE".to_owned(),
            Val::Bool(false) => "FALSE".to_owned(),
            Val::Err(_) => return None,
        })
    }

    /// Every filled cell of `areas`.
    pub(crate) fn each_val(&self, sheet: u32, areas: &[CellArea], mut f: impl FnMut(&Val<'_>)) {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return;
        };
        let n = |x: u32| i32::try_from(x).unwrap_or(i32::MAX);
        for a in areas {
            for row in rows_between(ws, n(a.top), n(a.bottom)) {
                if a.left == a.right {
                    if let Some(cell) = ws.sheet_data.cell(row, n(a.left)) {
                        f(&self.val(&cell));
                    }
                } else {
                    for (_, cell) in ws
                        .sheet_data
                        .cells_in_row_between(row, n(a.left), n(a.right))
                    {
                        f(&self.val(&cell));
                    }
                }
            }
        }
    }

    /// What a rule on `sheet` compares with: `5`, `"text"`, `TRUE`,
    /// `$B$1`; anything else needs the engine.
    pub(crate) fn operand(&self, sheet: u32, text: &str) -> Operand {
        let text = text.trim().trim_start_matches('=').trim();
        if text.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c))
            && let Ok(n) = text.parse::<f64>()
        {
            return Operand::Num(n);
        }
        if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
            return Operand::Bool(text.eq_ignore_ascii_case("true"));
        }
        if let Some(inner) = text
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .filter(|t| !t.replace("\"\"", "").contains('"'))
        {
            return Operand::Text(inner.replace("\"\"", "\""));
        }
        let full = format!("={text}");
        let refs = formula_references(&full);
        if let [r] = refs.as_slice()
            && r.start == 1
            && r.end == full.chars().count()
            && (r.area.top, r.area.left) == (r.area.bottom, r.area.right)
            && text.rsplit('!').next().is_some_and(|t| {
                t.strip_prefix('$')
                    .is_some_and(|t| t.contains('$') && !t.contains(':'))
            })
        {
            let on = match &r.sheet {
                None => Some(sheet),
                Some(name) => self
                    .model
                    .workbook
                    .worksheets
                    .iter()
                    .position(|w| w.name.eq_ignore_ascii_case(name))
                    .and_then(|i| u32::try_from(i).ok()),
            };
            return match on {
                Some(on) => self.with_val(on, r.area.top, r.area.left, Operand::of),
                None => Operand::Err(Error::REF),
            };
        }
        Operand::Formula
    }

    /// The formula to run for each cell of `rule`, for its first cell.
    fn formula_for(rule: &CondRule, operands: &[Operand]) -> Option<String> {
        match rule.kind() {
            CondKind::Formula(f) => Some(f.clone()),
            CondKind::Cell { op, a, b } if operands.contains(&Operand::Formula) => {
                let (row, col) = rule.anchor();
                let c = format!("{}{row}", column_letters(col));
                let b = b.as_deref().unwrap_or("0");
                Some(match op {
                    CellOp::Between => format!("AND({c}>=MIN({a},{b}),{c}<=MAX({a},{b}))"),
                    CellOp::NotBetween => format!("OR({c}<MIN({a},{b}),{c}>MAX({a},{b}))"),
                    CellOp::Equal => format!("{c}=({a})"),
                    CellOp::NotEqual => format!("{c}<>({a})"),
                    CellOp::Greater => format!("{c}>({a})"),
                    CellOp::Less => format!("{c}<({a})"),
                    CellOp::GreaterEqual => format!("{c}>=({a})"),
                    CellOp::LessEqual => format!("{c}<=({a})"),
                })
            }
            _ => None,
        }
    }

    fn facts(&self, sheet: u32, rule: &CondRule) -> Facts {
        let mut facts = Facts::default();
        let kind = rule.kind();
        if let CondKind::Cell { a, b, .. } = kind {
            facts.operands.push(self.operand(sheet, a));
            if let Some(b) = b {
                facts.operands.push(self.operand(sheet, b));
            }
        }
        facts.formula = Self::formula_for(rule, &facts.operands).map(|f| {
            let row = same_along_row(&f);
            (f, row)
        });
        if let CondKind::Date(p) = kind {
            let today = today();
            facts.period = match p.as_str() {
                "last7Days" => Some(Period::Days(today - 6, today + 1)),
                p => period(p, today),
            };
        }
        if matches!(kind, CondKind::Duplicate | CondKind::Unique) {
            self.find_repeated(sheet, rule, &mut facts);
        }
        let points: Vec<&Point> = match kind {
            CondKind::Scale(stops) => stops.iter().map(|(p, _)| p).collect(),
            CondKind::Bar(bar) => vec![&bar.low, &bar.high],
            CondKind::Top { .. } | CondKind::Average { .. } => Vec::new(),
            _ => return facts,
        };
        let mut numbers = Vec::new();
        self.each_val(sheet, rule.areas(), |v| {
            if let Val::Num(n) = v
                && n.is_finite()
            {
                numbers.push(*n);
            }
        });
        facts.count = numbers.len();
        if numbers.is_empty() {
            return facts;
        }
        let n = numbers.len() as f64;
        facts.low = numbers.iter().copied().fold(f64::INFINITY, f64::min);
        facts.high = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        facts.mean = numbers.iter().sum::<f64>() / n;
        if let CondKind::Average { deviations, .. } = kind
            && *deviations > 0
        {
            let squares: f64 = numbers.iter().map(|v| (v - facts.mean).powi(2)).sum();
            facts.deviation = (squares / n).sqrt();
        }
        if let CondKind::Top { top, percent, rank } = kind {
            let wanted = if *percent {
                (n * f64::from(*rank) / 100.0).floor() as usize
            } else {
                *rank as usize
            }
            .clamp(1, numbers.len());
            let at = if *top {
                numbers.len() - wanted
            } else {
                wanted - 1
            };
            facts.cut = Some(*numbers.select_nth_unstable_by(at, f64::total_cmp).1);
        }
        facts.points = points
            .into_iter()
            .map(|p| {
                let number = |text: &str| match self.operand(sheet, text) {
                    Operand::Num(n) => Some(n),
                    Operand::Blank => Some(0.0),
                    _ => None,
                };
                match p {
                    Point::Min => Some(facts.low),
                    Point::Max => Some(facts.high),
                    Point::AutoMin => Some(facts.low.min(0.0)),
                    Point::AutoMax => Some(facts.high.max(0.0)),
                    Point::Number(t) | Point::Formula(t) => number(t),
                    Point::Percent(t) => {
                        Some(facts.low + (facts.high - facts.low) * number(t)? / 100.0)
                    }
                    Point::Percentile(t) => percentile(&mut numbers, number(t)? / 100.0),
                }
            })
            .collect();
        facts
    }

    /// The values `rule`'s cells hold more than once.
    fn find_repeated(&self, sheet: u32, rule: &CondRule, facts: &mut Facts) {
        let mut hashes = Vec::new();
        self.each_val(sheet, rule.areas(), |v| hashes.extend(hash(v)));
        let cells: u64 = rule
            .areas()
            .iter()
            .map(|a| u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1))
            .sum();
        if cells > hashes.len() as u64 {
            // Blank cells count as "".
            hashes.extend(hash(&Val::Text("")));
        }
        hashes.sort_unstable();
        facts.repeated = hashes
            .windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0])
            .collect();
        facts.repeated.dedup();
    }

    /// Whether `rule` holds for a cell with `v`; `None`: its formula
    /// wasn't run there yet.
    fn holds(rule: &CondRule, facts: &Facts, v: &Val<'_>, ran: Option<bool>) -> Option<bool> {
        let number = match v {
            Val::Num(n) => Some(*n),
            _ => None,
        };
        if facts.formula.is_some() {
            return ran;
        }
        Some(match rule.kind() {
            CondKind::Cell { op, .. } => match facts.operands.as_slice() {
                [a] => meets(*op, v, &a.val(), None),
                [a, b] => meets(*op, v, &a.val(), Some(&b.val())),
                _ => false,
            },
            CondKind::Text { op, text } => {
                let shown = Self::text_of(v).map(|t| t.to_lowercase());
                let text = text.to_lowercase();
                let found = |t: &str| wildcard(&format!("*{text}*"), t);
                match (op, shown) {
                    (TextOp::Contains, Some(t)) => found(&t),
                    (TextOp::NotContains, Some(t)) => !found(&t),
                    (TextOp::NotContains, None) => true,
                    (TextOp::Begins, Some(t)) => t.starts_with(&text),
                    (TextOp::Ends, Some(t)) => t.ends_with(&text),
                    (_, None) => false,
                }
            }
            CondKind::Date(_) => match (number, facts.period) {
                (Some(n), Some(Period::Days(from, to))) => (from as f64..to as f64).contains(&n),
                _ => false,
            },
            CondKind::Top { top, .. } => match (number, facts.cut) {
                (Some(n), Some(cut)) if *top => n >= cut,
                (Some(n), Some(cut)) => n <= cut,
                _ => false,
            },
            CondKind::Average {
                above,
                equal,
                deviations,
            } => number.filter(|_| facts.count > 0).is_some_and(|n| {
                let away = facts.deviation * f64::from(*deviations);
                let limit = if *above {
                    facts.mean + away
                } else {
                    facts.mean - away
                };
                (*equal && n == limit) || if *above { n > limit } else { n < limit }
            }),
            CondKind::Duplicate => {
                hash(v).is_some_and(|h| facts.repeated.binary_search(&h).is_ok())
            }
            CondKind::Unique => hash(v).is_some_and(|h| facts.repeated.binary_search(&h).is_err()),
            CondKind::Blanks => Self::text_of(v).is_some_and(|t| t.trim_matches(' ').is_empty()),
            CondKind::NoBlanks => Self::text_of(v).is_some_and(|t| !t.trim_matches(' ').is_empty()),
            CondKind::Errors => matches!(v, Val::Err(_)),
            CondKind::NoErrors => !matches!(v, Val::Err(_)),
            CondKind::Scale(_) | CondKind::Bar(_) => number.is_some(),
            CondKind::Formula(_) | CondKind::Other(_) => false,
        })
    }

    /// Adds what `dxf` sets to `look`, where no rule before set it.
    fn add_format(&self, look: &mut CondLook, dxf: &Dxf) {
        let color = |c| self.styles.resolve(c);
        if look.fill.is_none() {
            look.fill = dxf.fill.map(|f| f.and_then(color));
        }
        if look.font_color.is_none() {
            look.font_color = dxf.font_color.map(color);
        }
        look.bold = look.bold.or(dxf.bold);
        look.italic = look.italic.or(dxf.italic);
        look.strike = look.strike.or(dxf.strike);
        look.underline = look.underline.or(dxf.underline);
        if look.format.is_none() {
            look.format = dxf.num_fmt.as_deref().map(Arc::from);
        }
        if let Some(b) = &dxf.border {
            let edges = [&b.left, &b.top, &b.right, &b.bottom];
            for (to, edge) in look.edges.iter_mut().zip(edges) {
                if to.is_none() && edge.style != LineStyle::None {
                    *to = Some((edge.style, edge.color.and_then(color).unwrap_or(0)));
                }
            }
        }
    }

    fn cond_look_of(
        &self,
        sheet: u32,
        (row, col): (u32, u32),
        conds: &CondFormats,
        cache: &CondCache,
    ) -> (Option<CondLook>, bool) {
        let mut look = CondLook::default();
        let mut sure = true;
        self.with_val(sheet, row, col, |v| {
            for (i, rule) in conds.rules.iter().enumerate() {
                if !rule.covers(row, col) {
                    continue;
                }
                let Some(facts) = cache.facts.get(i) else {
                    sure = false;
                    continue;
                };
                let at = match &facts.formula {
                    Some((_, true)) => (row, 0),
                    _ => (row, col),
                };
                let ran = cache.held.get(i).and_then(|h| h.get(&at).copied());
                match Self::holds(rule, facts, v, ran) {
                    Some(true) => {}
                    Some(false) => continue,
                    None => {
                        sure = false;
                        continue;
                    }
                }
                match (rule.kind(), v) {
                    (CondKind::Scale(stops), Val::Num(n)) => {
                        let stops: Option<Vec<(f64, u32)>> = stops
                            .iter()
                            .zip(&facts.points)
                            .map(|((_, c), p)| {
                                Some(((*p)?, self.styles.resolve(*c).unwrap_or(0xFF_FFFF)))
                            })
                            .collect();
                        if let (None, Some(stops)) = (look.fill, stops) {
                            look.fill = scale_color(*n, &stops).map(Some);
                        }
                    }
                    (CondKind::Bar(bar), Val::Num(n)) if look.bar.is_none() => {
                        let color = |c: Option<_>| c.and_then(|c| self.styles.resolve(c));
                        look.bar = bar_look(*n, bar, &facts.points, color);
                        look.hide_value = !bar.show_value;
                    }
                    _ => {
                        let dxf = rule.inline.as_ref().or_else(|| {
                            self.styles
                                .dxfs
                                .get(usize::try_from(rule.dxf()?).unwrap_or(usize::MAX))
                        });
                        if let Some(dxf) = dxf {
                            self.add_format(&mut look, dxf);
                        }
                    }
                }
                if rule.stop() {
                    break;
                }
            }
        });
        ((look != CondLook::default()).then_some(look), sure)
    }

    /// The id the file knows a sheet by, whatever its place and name.
    pub fn sheet_key(&self, sheet: u32) -> Option<u32> {
        Some(self.model.workbook.worksheet(sheet).ok()?.sheet_id)
    }

    /// What the sheet's rules change of a cell's look.
    pub(crate) fn cond_look_at(&self, sheet: u32, row: u32, col: u32) -> Option<Arc<CondLook>> {
        if self.conds.is_empty() {
            return None;
        }
        let id = self.sheet_key(sheet)?;
        let conds = self.conds.get(&id)?;
        let mut caches = self.cond_cache.borrow_mut();
        let cache = caches.entry(id).or_default();
        if let Some(look) = cache.looks.get(&(row, col)) {
            return look.clone();
        }
        let (look, sure) = self.cond_look_of(sheet, (row, col), conds, cache);
        let look = look.map(Arc::new);
        if !sure && let Some(old) = cache.stale.get(&(row, col)) {
            return old.clone();
        }
        if sure {
            if cache.looks.len() >= MOST_LOOKS {
                cache.looks.clear();
            }
            cache.looks.insert((row, col), look.clone());
        }
        look
    }

    /// Whether the workbook has formulas whose values the engine hasn't
    /// worked out itself (it was just opened).
    pub(crate) fn unproven(&self) -> bool {
        !self.evaluated
            && self
                .model
                .workbook
                .worksheets
                .iter()
                .any(|w| !w.shared_formulas.is_empty())
    }

    /// How many cells have to be read before the sheet's rules can be
    /// drawn; 0 when they are ready ([`Self::ready_conds`]).
    pub(crate) fn conds_pending(&self, sheet: u32) -> u64 {
        let Some(id) = self.sheet_key(sheet) else {
            return 0;
        };
        let Some(conds) = self.conds.get(&id) else {
            return 0;
        };
        if self
            .cond_cache
            .borrow()
            .get(&id)
            .is_some_and(|c| c.complete)
        {
            return 0;
        }
        let last = self
            .model
            .workbook
            .worksheet(sheet)
            .ok()
            .and_then(|ws| ws.sheet_data.rows().into_iter().max())
            .map_or(1, to_u32);
        let mut cells: u64 = 1;
        for rule in &conds.rules {
            match rule.kind() {
                CondKind::Formula(_) | CondKind::Cell { .. } => {
                    if self.unproven() {
                        // The whole workbook is calculated.
                        cells += 1_000_000;
                    }
                }
                CondKind::Top { .. }
                | CondKind::Average { .. }
                | CondKind::Duplicate
                | CondKind::Unique
                | CondKind::Scale(_)
                | CondKind::Bar(_) => {
                    cells += rule
                        .areas()
                        .iter()
                        .filter(|a| a.top <= last)
                        .map(|a| {
                            u64::from(a.bottom.min(last) - a.top + 1)
                                * u64::from(a.right - a.left + 1)
                        })
                        .sum::<u64>();
                }
                _ => {}
            }
        }
        cells
    }

    /// Works out what the sheet's rules need to know of all their cells.
    pub(crate) fn ready_conds(&mut self, sheet: u32) {
        let Some(id) = self.sheet_key(sheet) else {
            return;
        };
        let Some(conds) = self.conds.get(&id).cloned() else {
            return;
        };
        let facts: Vec<Facts> = conds.rules.iter().map(|r| self.facts(sheet, r)).collect();
        if facts.iter().any(|f| f.formula.is_some()) {
            self.prove_values();
        }
        let cache = self.cond_cache.get_mut().entry(id).or_default();
        cache.forget();
        cache.held = facts.iter().map(|_| HashMap::new()).collect();
        cache.facts = facts;
        cache.wanted = true;
        cache.complete = true;
    }

    /// The engine runs a rule's formula over values it has worked out
    /// itself; it would work out a file's as it reads them, and write its
    /// own over them. So a workbook just opened is calculated once, and its
    /// own values put back.
    pub(crate) fn prove_values(&mut self) {
        if self.unproven() {
            let sheets = &self.model.workbook.worksheets;
            let saved: Vec<_> = sheets.iter().map(|w| w.sheet_data.clone()).collect();
            // A panic only leaves the rules' formulas unanswered.
            let ran = catch_unwind(AssertUnwindSafe(|| self.recalculate()));
            if ran.is_err() {
                log_failed();
            }
            for (ws, data) in self.model.workbook.worksheets.iter_mut().zip(saved) {
                ws.sheet_data = data;
            }
        }
        self.evaluated = true;
    }

    /// Values changed: what was worked out of them is worked out again for
    /// the sheets that were drawn.
    pub(crate) fn refresh_conds(&mut self) {
        let mut wanted = Vec::new();
        for (id, cache) in self.cond_cache.get_mut() {
            cache.forget();
            if cache.wanted {
                wanted.push(*id);
            }
        }
        let sheets = &self.model.workbook.worksheets;
        let ids: Vec<u32> = sheets.iter().map(|w| w.sheet_id).collect();
        for (i, id) in (0_u32..).zip(ids) {
            if wanted.contains(&id) {
                self.ready_conds(i);
            }
        }
    }

    /// The rules of the sheet with id `id` changed.
    pub(crate) fn forget_conds(&mut self, id: u32) {
        if let Some(cache) = self.cond_cache.get_mut().get_mut(&id) {
            cache.forget();
        }
    }

    pub(crate) fn cond_formats_of(&self, sheet: u32) -> Option<Arc<CondFormats>> {
        self.conds.get(&self.sheet_key(sheet)?).cloned()
    }

    /// Gives the sheet other rules (`None`: none); what it had.
    pub(crate) fn put_conds(
        &mut self,
        sheet: u32,
        conds: Option<Arc<CondFormats>>,
    ) -> Option<Arc<CondFormats>> {
        let id = self.sheet_key(sheet)?;
        let old = match conds.filter(|c| !c.rules.is_empty()) {
            Some(conds) => self.conds.insert(id, conds),
            None => self.conds.remove(&id),
        };
        self.forget_conds(id);
        old
    }

    /// Every sheet's rules as they were (an undo).
    fn put_all_conds(&mut self, conds: HashMap<u32, Arc<CondFormats>>) {
        for (id, cache) in self.cond_cache.get_mut() {
            let same = match (self.conds.get(id), conds.get(id)) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
            if !same {
                cache.forget();
            }
        }
        self.conds = conds;
    }

    /// Pastes the rules copied with some cells over `target`, repeated from
    /// `from`.
    pub(crate) fn paste_cond_copy(
        &mut self,
        sheet: u32,
        target: &CellArea,
        from: (u32, u32),
        copy: &CondCopy,
        fill: bool,
    ) {
        let there = self.cond_formats_of(sheet);
        if there.is_none() && copy.rules.is_empty() {
            return;
        }
        let pasted = there
            .as_deref()
            .unwrap_or(&CondFormats::default())
            .pasted(target, from, copy, fill);
        if let Some(conds) = pasted {
            self.put_conds(sheet, Some(Arc::new(conds)));
        }
    }

    /// Forgets what was worked out of every sheet's rules.
    fn forget_all_conds(&mut self) {
        for cache in self.cond_cache.get_mut().values_mut() {
            cache.forget();
        }
    }

    /// Every sheet's id and name.
    fn ids_and_names(&self) -> Vec<(u32, String)> {
        let sheets = &self.model.workbook.worksheets;
        sheets
            .iter()
            .map(|w| (w.sheet_id, w.name.clone()))
            .collect()
    }

    /// The rules (conditional formats and validations) of every sheet,
    /// named `names` before, after `shift` on sheet `sheet`.
    pub(crate) fn shift_rules(&mut self, names: &[String], sheet: u32, shift: &LineShift) {
        let Some(target) = names.get(sheet as usize) else {
            return;
        };
        let ids = self.model.workbook.worksheets.iter().map(|w| w.sheet_id);
        let sheets: Vec<(u32, String)> = ids.zip(names.iter().cloned()).collect();
        shift_all(&mut self.conds, &sheets, target, shift);
        shift_all(&mut self.valids, &sheets, target, shift);
        self.change_chart_links(&|f| shift_formula_text(f, "", target, shift));
        self.forget_all_conds();
    }

    /// Replaces every rule's formulas by what `f` makes of them.
    pub(crate) fn change_rule_formulas(&mut self, f: &dyn Fn(&str) -> String) {
        change_all(&mut self.conds, f);
        change_all(&mut self.valids, f);
        self.change_chart_links(f);
        self.forget_all_conds();
    }

    /// Cut cells take their rules along: those of `from` on sheet `sheet`
    /// go to the same cells `by` rows and columns further on `to_sheet`,
    /// over the rules there.
    pub(crate) fn move_rules_of(
        &mut self,
        sheet: u32,
        from: &CellArea,
        to_sheet: u32,
        by: (i64, i64),
    ) {
        let sheets = self.ids_and_names();
        let name = |i: u32| sheets.get(i as usize).map(|(_, n)| n.as_str());
        let (Some(here), Some(there)) = (name(sheet), name(to_sheet)) else {
            return;
        };
        move_all(&mut self.conds, &sheets, (here, there), from, by);
        move_all(&mut self.valids, &sheets, (here, there), from, by);
        // A chart's references name their sheets: it is on none of them.
        self.change_chart_links(&|f| cut_text(f, ("", ""), (here, there), from, by));
        self.forget_all_conds();
    }

    /// Every sheet's rules, to put back when undoing.
    pub(crate) fn rule_set(&self) -> RuleSet {
        RuleSet {
            conds: self.conds.clone(),
            valids: self.valids.clone(),
            drawings: self.drawings.clone(),
            pages: self.pages.clone(),
        }
    }

    pub(crate) fn put_rule_set(&mut self, rules: RuleSet) {
        self.put_all_conds(rules.conds);
        self.valids = rules.valids;
        self.drawings = rules.drawings;
        self.pages = rules.pages;
    }

    pub(crate) fn validations_of(&self, sheet: u32) -> Option<Arc<Validations>> {
        self.valids.get(&self.sheet_key(sheet)?).cloned()
    }

    /// Gives the sheet other validations (`None`: none).
    pub(crate) fn put_validations(&mut self, sheet: u32, valids: Option<Arc<Validations>>) {
        let Some(id) = self.sheet_key(sheet) else {
            return;
        };
        match valids.filter(|v| !v.rules.is_empty()) {
            Some(valids) => self.valids.insert(id, valids),
            None => self.valids.remove(&id),
        };
    }

    /// Pastes the validations copied with some cells over `target`,
    /// repeated from `from`.
    pub(crate) fn paste_valid_copy(
        &mut self,
        sheet: u32,
        target: &CellArea,
        from: (u32, u32),
        copy: &ValidCopy,
    ) {
        let there = self.validations_of(sheet);
        if there.is_none() && copy.rules.is_empty() {
            return;
        }
        if let Some(new) = there.unwrap_or_default().pasted(target, from, copy) {
            self.put_validations(sheet, Some(Arc::new(new)));
        }
    }
    /// Runs the sheet's rule formulas for the cells of `rows` × `cols`
    /// ((first, last) each) that they weren't run for, until `until`.
    /// Whether all of them were.
    pub(crate) fn run_conds(
        &mut self,
        sheet: u32,
        rows: &[(u32, u32)],
        cols: &[(u32, u32)],
        until: Instant,
    ) -> bool {
        let Some(id) = self.sheet_key(sheet) else {
            return true;
        };
        let Some(conds) = self.conds.get(&id).cloned() else {
            return true;
        };
        for (i, rule) in conds.rules.iter().enumerate() {
            let cache = self.cond_cache.get_mut().entry(id).or_default();
            let Some((formula, by_row)) = cache.facts.get(i).and_then(|f| f.formula.clone()) else {
                continue;
            };
            let Some(held) = cache.held.get_mut(i) else {
                continue;
            };
            if held.len() >= MOST_LOOKS {
                held.clear();
            }
            let mut todo = Vec::new();
            for &(top, bottom) in rows {
                for row in top..=bottom {
                    let across = rule
                        .areas()
                        .iter()
                        .filter(|a| (a.top..=a.bottom).contains(&row));
                    for a in across {
                        for &(left, right) in cols {
                            let (left, right) = (left.max(a.left), right.min(a.right));
                            if left > right {
                                continue;
                            }
                            if by_row {
                                if !held.contains_key(&(row, 0)) {
                                    todo.push((row, a.left));
                                }
                                break;
                            }
                            todo.extend(
                                (left..=right)
                                    .map(|c| (row, c))
                                    .filter(|at| !held.contains_key(at)),
                            );
                        }
                    }
                }
            }
            todo.sort_unstable();
            todo.dedup_by_key(|at| if by_row { (at.0, 0) } else { *at });
            let mut size = 16;
            let mut rest = todo.as_slice();
            while !rest.is_empty() {
                let (batch, after) = rest.split_at(size.min(rest.len()));
                rest = after;
                let started = Instant::now();
                let found = self.formula_holds(sheet, &formula, rule.anchor(), batch);
                let cache = self.cond_cache.get_mut().entry(id).or_default();
                if let Some(held) = cache.held.get_mut(i) {
                    held.extend(batch.iter().zip(found).map(|(&(row, col), yes)| {
                        (if by_row { (row, 0) } else { (row, col) }, yes)
                    }));
                }
                let now = Instant::now();
                if now >= until {
                    if rest.is_empty() && i + 1 == conds.rules.len() {
                        return true;
                    }
                    return false;
                }
                // As many as fit half the time left.
                let each =
                    (now - started).max(Duration::from_nanos(1)).as_secs_f64() / batch.len() as f64;
                size = (((until - now).as_secs_f64() / 2.0 / each) as usize).clamp(1, size * 8);
            }
        }
        true
    }

    /// Whether `formula`, written for cell `anchor`, holds for each of
    /// `cells`. IronCalc runs it as one of its own conditional formats.
    pub(crate) fn formula_holds(
        &mut self,
        sheet: u32,
        formula: &str,
        anchor: (u32, u32),
        cells: &[(u32, u32)],
    ) -> Vec<bool> {
        let name = |(row, col): (u32, u32)| format!("{}{row}", column_letters(col));
        // The anchor is the corner of all the cells, so it goes along.
        let mut range = name(anchor);
        let mut runs: Vec<((u32, u32), (u32, u32))> = Vec::new();
        for &at in cells {
            match runs.last_mut() {
                Some((first, last)) if at.0 == last.0 && first.0 == at.0 && at.1 == last.1 + 1 => {
                    *last = at;
                }
                Some((first, last)) if at.1 == last.1 && first.1 == at.1 && at.0 == last.0 + 1 => {
                    *last = at;
                }
                _ => runs.push((at, at)),
            }
        }
        for (first, last) in runs {
            range.push(' ');
            range.push_str(&name(first));
            range.push(':');
            range.push_str(&name(last));
        }
        let book = &mut self.model.workbook;
        let before = book.styles.dxfs.len();
        book.styles.dxfs.push(EngineDxf {
            num_fmt: Some(NumFmt {
                num_fmt_id: 0,
                format_code: MARK.to_owned(),
            }),
            ..EngineDxf::default()
        });
        let rule = ConditionalFormatting {
            range,
            cf_rule: CfRule::Formula {
                formula: formula.to_owned(),
                dxf_id: u32::try_from(before).unwrap_or(0),
                stop_if_true: false,
            },
            priority: 1,
        };
        match book.worksheet_mut(sheet) {
            Ok(ws) => ws.conditional_formatting = vec![rule],
            Err(_) => return vec![false; cells.len()],
        }
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.model.evaluate_conditional_formatting();
        }));
        if ran.is_err() {
            log_failed();
        }
        let found = cells
            .iter()
            .map(|&(row, col)| {
                let at = (i32::try_from(row), i32::try_from(col));
                let (Ok(row), Ok(col), Ok(())) = (at.0, at.1, &ran) else {
                    return false;
                };
                self.model
                    .get_extended_style_for_cell(sheet, row, col)
                    .is_ok_and(|s| s.style.num_fmt == MARK)
            })
            .collect();
        let book = &mut self.model.workbook;
        book.styles.dxfs.truncate(before);
        if let Ok(ws) = book.worksheet_mut(sheet) {
            ws.conditional_formatting.clear();
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::rules::parse_sqref;
    use crate::style::Color;

    const RED: u32 = 0xFF_0000;

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    /// An engine with `values` down columns, from A1.
    fn engine(columns: &[&[&str]]) -> IronCalcEngine {
        let mut e = ok(IronCalcEngine::new_empty());
        for (c, values) in (1..).zip(columns) {
            for (r, v) in (1..).zip(*values) {
                if !v.is_empty() {
                    ok(e.set_input(0, r, c, v));
                }
            }
        }
        e.evaluate();
        e
    }

    fn red(e: &mut IronCalcEngine) -> u32 {
        e.add_dxf(Dxf {
            fill: Some(Some(Color::rgb(RED))),
            ..Dxf::default()
        })
    }

    fn rules(e: &mut IronCalcEngine, rules: Vec<CondRule>) {
        ok(e.set_cond_formats(0, Some(Arc::new(CondFormats { rules }))));
        ready(e);
    }

    fn ready(e: &mut IronCalcEngine) {
        Engine::ready_conds(e, 0);
        let long = Instant::now() + Duration::from_secs(60);
        assert!(Engine::run_conds(e, 0, &[(1, 60)], &[(1, 9)], long));
    }

    /// The rows of column `col` filled red.
    fn hits(e: &IronCalcEngine, col: u32) -> Vec<u32> {
        (1..=60)
            .filter(|&r| e.cond_look(0, r, col).and_then(|l| l.fill) == Some(Some(RED)))
            .collect()
    }

    /// The rows of the sample Excel was asked about that `kind` formats.
    fn sample(kind: CondKind) -> Vec<u32> {
        let mut e = engine(&[&[
            "5", "", "0", "-3", "abc", "TRUE", "=1/0", "=\"\"", "5", "ABC", "12", "7.5", "'5",
        ]]);
        let dxf = red(&mut e);
        rules(
            &mut e,
            vec![CondRule::new(parse_sqref("A1:A13"), kind, Some(dxf))],
        );
        hits(&e, 1)
    }

    fn cell(op: CellOp, a: &str, b: Option<&str>) -> CondKind {
        CondKind::Cell {
            op,
            a: a.to_owned(),
            b: b.map(str::to_owned),
        }
    }

    fn text(op: TextOp, text: &str) -> CondKind {
        CondKind::Text {
            op,
            text: text.to_owned(),
        }
    }

    #[test]
    fn rules_hit_the_cells_the_installed_excel_formats() {
        use CellOp::*;
        assert_eq!(sample(cell(Less, "5", None)), [2, 3, 4]);
        assert_eq!(sample(cell(Greater, "5", None)), [5, 6, 8, 10, 11, 12, 13]);
        assert_eq!(sample(cell(Equal, "0", None)), [2, 3]);
        assert_eq!(
            sample(cell(NotEqual, "5", None)),
            [2, 3, 4, 5, 6, 8, 10, 11, 12, 13]
        );
        assert_eq!(sample(cell(Between, "8", Some("4"))), [1, 9, 12]);
        assert_eq!(
            sample(cell(NotBetween, "4", Some("8"))),
            [2, 3, 4, 5, 6, 8, 10, 11, 13]
        );
        assert_eq!(sample(cell(Equal, "\"abc\"", None)), [5, 10]);
        assert_eq!(sample(cell(Greater, "\"abb\"", None)), [5, 6, 10]);
        assert_eq!(sample(text(TextOp::Contains, "5")), [1, 9, 12, 13]);
        assert_eq!(sample(text(TextOp::Begins, "a")), [5, 10]);
        assert_eq!(sample(CondKind::Duplicate), [1, 5, 8, 9, 10, 13]);
        assert_eq!(sample(CondKind::Unique), [3, 4, 6, 7, 11, 12]);
        let top = |top, percent, rank| CondKind::Top { top, percent, rank };
        assert_eq!(sample(top(true, false, 2)), [11, 12]);
        assert_eq!(sample(top(false, false, 2)), [3, 4]);
        assert_eq!(sample(top(true, true, 30)), [11]);
        assert_eq!(sample(top(true, true, 1)), [11]);
        let average = |above| CondKind::Average {
            above,
            equal: false,
            deviations: 0,
        };
        assert_eq!(sample(average(true)), [1, 9, 11, 12]);
        assert_eq!(sample(average(false)), [3, 4]);
        assert_eq!(sample(CondKind::Blanks), [2, 8]);
        assert_eq!(
            sample(CondKind::NoErrors),
            [1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13]
        );
    }

    #[test]
    fn formulas_hit_the_same_cells_as_the_rules_they_stand_for() {
        for (formula, kind) in [
            ("A1<5", cell(CellOp::Less, "5", None)),
            ("A1=0", cell(CellOp::Equal, "0", None)),
            (
                "NOT(ISERROR(SEARCH(\"5\",A1)))",
                text(TextOp::Contains, "5"),
            ),
            ("LEN(TRIM(A1))=0", CondKind::Blanks),
        ] {
            let formula = CondKind::Formula(formula.to_owned());
            assert_eq!(sample(formula), sample(kind));
        }
    }

    #[test]
    fn wildcards_and_deviations() {
        let mut e = engine(&[
            &["abc", "xxa--czz", "ac", "'*", "a?c"],
            &["0", "0", "10", "10", "12"],
            &["0", "0", "10", "10", "11"],
        ]);
        let dxf = red(&mut e);
        let mut see = |op, t: &str| {
            let rule = CondRule::new(parse_sqref("A1:A5"), text(op, t), Some(dxf));
            rules(&mut e, vec![rule]);
            hits(&e, 1)
        };
        assert_eq!(see(TextOp::Contains, "a?c"), [1, 5]);
        assert_eq!(see(TextOp::Contains, "a*c"), [1, 2, 3, 5]);
        assert_eq!(see(TextOp::Contains, "~*"), [4]);
        assert_eq!(see(TextOp::NotContains, "a?c"), [2, 3, 4]);
        assert_eq!(see(TextOp::Begins, "a?c"), [5]);
        let far = CondKind::Average {
            above: true,
            equal: false,
            deviations: 1,
        };
        let over = |r: &str| CondRule::new(parse_sqref(r), far.clone(), Some(dxf));
        rules(&mut e, vec![over("B1:B5"), over("C1:C5")]);
        assert_eq!(hits(&e, 2), [5]);
        assert_eq!(hits(&e, 3), Vec::<u32>::new());
    }

    #[test]
    fn relative_operands_and_formulas_go_cell_by_cell() {
        let mut e = engine(&[&["3", "1", "5", "4"], &["2", "2", "9", "1"], &["4"]]);
        let dxf = red(&mut e);
        let rule = |r: &str, k| CondRule::new(parse_sqref(r), k, Some(dxf));
        rules(
            &mut e,
            vec![
                rule("A1:A4", cell(CellOp::Greater, "B1", None)),
                rule("B1:B4", cell(CellOp::Less, "$C$1", None)),
            ],
        );
        assert_eq!(hits(&e, 1), [1, 4]);
        assert_eq!(hits(&e, 2), [1, 2, 4]);
        // Whole rows by one column, and the cell above.
        rules(
            &mut e,
            vec![rule("A2:C4", CondKind::Formula("$A2>$A1".into()))],
        );
        assert_eq!([hits(&e, 1), hits(&e, 3)], [vec![3], vec![3]]);
        // A value changes: the rules see it.
        ok(e.set_input(0, 2, 1, "8"));
        e.evaluate();
        ready(&mut e);
        assert_eq!(hits(&e, 2), [2]);
    }

    #[test]
    fn scales_have_excels_colors() {
        let mut e = engine(&[&["10", "20", "30", "40", "50", "text", ""]]);
        let stops = vec![
            (Point::Min, Color::rgb(0xF8_696B)),
            (Point::Percentile("50".into()), Color::rgb(0xFF_EB84)),
            (Point::Max, Color::rgb(0x63_BE7B)),
        ];
        let dxf = e.add_dxf(Dxf {
            fill: Some(Some(Color::rgb(RED))),
            bold: Some(true),
            ..Dxf::default()
        });
        let scale = CondRule::new(parse_sqref("A1:A7"), CondKind::Scale(stops), None);
        let over = CondRule::new(
            parse_sqref("A1:A7"),
            cell(CellOp::Greater, "35", None),
            Some(dxf),
        );
        rules(&mut e, vec![scale.clone(), over.clone()]);
        let fills: Vec<Option<u32>> = (1..=7)
            .map(|r| e.cond_look(0, r, 1).and_then(|l| l.fill).flatten())
            .collect();
        let excel = [0xF8_696B, 0xFB_AA77, 0xFF_EB84, 0xB1_D580, 0x63_BE7B, RED];
        assert_eq!(fills[..6], excel.map(Some));
        assert_eq!(fills[6], None);
        // The scale counts first for the fill; the other rule's bold adds.
        let bold = |e: &IronCalcEngine, r| e.cond_look(0, r, 1).and_then(|l| l.bold);
        assert_eq!((bold(&e, 3), bold(&e, 4)), (None, Some(true)));
        rules(&mut e, vec![over.with_stop(true), scale]);
        assert_eq!(hits(&e, 1), [4, 5, 6]);
    }

    #[test]
    fn data_bars_part_at_zero() {
        let mut e = engine(&[&["-5", "0", "3", "5", "15"]]);
        let bar = |style| CondRule::new(parse_sqref("A1:A5"), CondKind::Bar(style), None);
        rules(&mut e, vec![bar(BarStyle::preset(0x63_8EC6, true))]);
        let see = |e: &IronCalcEngine, r| {
            let b = e
                .cond_look(0, r, 1)
                .and_then(|l| l.bar)
                .unwrap_or_else(|| panic!("no bar in row {r}"));
            ((b.from * 100.0).round(), (b.to * 100.0).round(), b.color)
        };
        assert_eq!(see(&e, 1), (0.0, 25.0, RED));
        assert_eq!(see(&e, 3), (25.0, 40.0, 0x63_8EC6));
        assert_eq!(see(&e, 5), (25.0, 100.0, 0x63_8EC6));
        let plain = BarStyle {
            low: Point::Min,
            high: Point::Max,
            axis: AxisPlace::None,
            ..BarStyle::preset(0x63_8EC6, false)
        };
        rules(&mut e, vec![bar(plain)]);
        assert_eq!(see(&e, 4), (0.0, 50.0, 0x63_8EC6));
        assert_eq!(see(&e, 1).1, 0.0);
    }

    #[test]
    fn dates_by_period() {
        let mut e = ok(IronCalcEngine::new_empty());
        let today = today();
        for (row, day) in (1..).zip(today - 8..=today + 2) {
            ok(e.set_input(0, row, 1, &day.to_string()));
        }
        e.evaluate();
        let dxf = red(&mut e);
        let mut see = |p: &str| {
            let rule = CondRule::new(
                parse_sqref("A1:A12"),
                CondKind::Date(p.to_owned()),
                Some(dxf),
            );
            rules(&mut e, vec![rule]);
            hits(&e, 1)
        };
        assert_eq!(see("today"), [9]);
        assert_eq!(see("yesterday"), [8]);
        assert_eq!(see("last7Days"), [3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn looking_at_an_opened_file_keeps_its_values() {
        let mut e = engine(&[&["2", "3"], &["=A1*10", "=A2*10"]]);
        let dxf = red(&mut e);
        rules(
            &mut e,
            vec![CondRule::new(
                parse_sqref("A1:A2"),
                CondKind::Formula("$B1>25".into()),
                Some(dxf),
            )],
        );
        let bytes = ok(e.to_xlsx());
        // As if another program had saved another value.
        let edited = with_value(&bytes, "<v>30</v>", "<v>7</v>");
        let mut opened = ok(IronCalcEngine::from_xlsx(&edited, "Book"));
        assert_eq!(ok(opened.display_value(0, 2, 2)), "7");
        assert!(Engine::conds_pending(&opened, 0) > 0);
        ready(&mut opened);
        // The file's own value is judged, and stays.
        assert_eq!(hits(&opened, 1), Vec::<u32>::new());
        assert_eq!(ok(opened.display_value(0, 2, 2)), "7");
        assert_eq!(Engine::conds_pending(&opened, 0), 0);
        opened.evaluate();
        ready(&mut opened);
        assert_eq!(hits(&opened, 1), [2]);
    }

    /// `bytes` (an .xlsx) with `from` in its first sheet made `to`.
    fn with_value(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        use std::io::{Cursor, Read, Write};
        let mut zip = ok(zip::ZipArchive::new(Cursor::new(bytes)));
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let mut file = ok(zip.by_index(i));
            let name = ok(file.name()).into_owned();
            let mut data = Vec::new();
            ok(file.read_to_end(&mut data));
            if name == "xl/worksheets/sheet1.xml" {
                let text = ok(String::from_utf8(data));
                assert!(text.contains(from), "{text}");
                data = text.replace(from, to).into_bytes();
            }
            ok(out.start_file(name, zip::write::SimpleFileOptions::default()));
            ok(out.write_all(&data));
        }
        ok(out.finish()).into_inner()
    }

    #[test]
    fn rules_survive_sheets_and_undo() {
        let mut e = engine(&[&["1", "2", "3"]]);
        ok(e.add_sheet(1, "Other"));
        let dxf = red(&mut e);
        let rule = CondRule::new(
            parse_sqref("A1:A3"),
            CondKind::Formula("A1>Other!$A$5".into()),
            Some(dxf),
        );
        rules(&mut e, vec![rule]);
        let see = |e: &IronCalcEngine| {
            e.cond_formats(0).map_or_else(String::new, |c| {
                let r = &c.rules[0];
                format!(
                    "{} {}",
                    crate::rules::sqref_text(r.areas()),
                    r.kind().title()
                )
            })
        };
        let start = see(&e);
        let undo = ok(e.shift_lines(1, LineShift::insert(crate::Axis::Rows, 2, 3)));
        assert_eq!(see(&e), "A1:A3 Formula: =A1>Other!$A$8");
        ok(e.unshift_lines(undo));
        assert_eq!(see(&e), start);
        ok(e.rename_sheet(1, "New name"));
        assert_eq!(see(&e), "A1:A3 Formula: =A1>'New name'!$A$5");
        ok(e.rename_sheet(1, "Other"));
        let undo = ok(e.remove_sheet(1));
        assert_eq!(see(&e), "A1:A3 Formula: =A1>#REF!");
        ok(e.restore_sheet(undo));
        assert_eq!(see(&e), start);
        let undo = ok(e.remove_sheet(0));
        assert!(e.cond_formats(0).is_none());
        ok(e.restore_sheet(undo));
        assert_eq!(see(&e), start);
    }

    #[test]
    fn cut_cells_take_their_rules() {
        let mut e = engine(&[&["1", "2", "3"]]);
        let dxf = red(&mut e);
        rules(
            &mut e,
            vec![CondRule::new(
                parse_sqref("A1:B5"),
                CondKind::Formula("$A1>1".into()),
                Some(dxf),
            )],
        );
        let cut = parse_sqref("A3")[0];
        ok(e.move_rules(0, cut, 0, (0, 5)));
        let conds = e.cond_formats(0);
        let all: Vec<String> = conds
            .iter()
            .flat_map(|c| &c.rules)
            .map(|r| {
                format!(
                    "{} {}",
                    crate::rules::sqref_text(r.areas()),
                    r.kind().title()
                )
            })
            .collect();
        assert_eq!(
            all,
            ["F3 Formula: =$F3>1", "A1:B2 B3 A4:B5 Formula: =$A1>1"]
        );
    }

    /// What rules over 1,000,000 cells cost: getting ready (the worker,
    /// after every recalculation), and cells scrolled into view.
    #[test]
    #[ignore = "a measurement"]
    fn a_million_cells_of_rules() {
        let mut e = ok(IronCalcEngine::new_empty());
        let rows = 1_000_000_u32;
        for row in 1..=rows {
            let v = f64::from(row.wrapping_mul(2_654_435_761) % 1_000_003);
            ok(e.set_value(0, row, 1, &crate::CellValue::Number(v)));
        }
        let dxf = red(&mut e);
        let stops = vec![
            (Point::Min, Color::rgb(0xF8_696B)),
            (Point::Percentile("50".into()), Color::rgb(0xFF_EB84)),
            (Point::Max, Color::rgb(0x63_BE7B)),
        ];
        let kinds = [
            ("cell value > 5", cell(CellOp::Greater, "5", None)),
            (
                "top 10",
                CondKind::Top {
                    top: true,
                    percent: false,
                    rank: 10,
                },
            ),
            ("duplicates", CondKind::Duplicate),
            ("3-color scale", CondKind::Scale(stops)),
            ("data bar", CondKind::Bar(BarStyle::preset(0x63_8EC6, true))),
            ("formula $A1>5", CondKind::Formula("$A1>5".into())),
            ("formula A1>5", CondKind::Formula("A1>5".into())),
        ];
        for (name, kind) in kinds {
            let rule = CondRule::new(parse_sqref("A1:J1000000"), kind, Some(dxf));
            ok(e.set_cond_formats(0, Some(Arc::new(CondFormats { rules: vec![rule] }))));
            let started = Instant::now();
            Engine::ready_conds(&mut e, 0);
            let ready = started.elapsed();
            // A page of 40 rows and 10 columns nobody saw yet.
            let mut pages = Vec::new();
            for page in 0..50_u32 {
                let top = 1 + page * 40;
                let started = Instant::now();
                let until = started + Duration::from_secs(9);
                Engine::run_conds(&mut e, 0, &[(top, top + 39)], &[(1, 10)], until);
                for row in top..top + 40 {
                    for col in 1..=10 {
                        std::hint::black_box(e.cond_look(0, row, col));
                    }
                }
                pages.push(started.elapsed());
            }
            pages.sort_unstable();
            println!(
                "{name}: ready in {ready:?}, a new page {:?} (at most {:?})",
                pages[25], pages[49]
            );
        }
    }
}
