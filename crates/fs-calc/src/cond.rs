//! Conditional formatting: a sheet's rules, as its file holds them.
//!
//! A rule keeps the file's own XML (`<cfRule>`, and the `x14:cfRule` Excel
//! 2010 and later add beside or instead of it) next to a typed view, so
//! kinds this program can't edit yet (icon sets) are written back as they
//! were. Which cells a rule formats is worked out in `cond_eval.rs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::CellArea;
use crate::rules::{Ruled, parse_sqref, repeated, sqref_text};
use crate::structure::LineShift;
use crate::style::{Color, Dxf, parse};
use crate::xlsx::tree::Elem;

/// The `<ext>` of a sheet's `extLst` that holds the newer rules.
pub(crate) const COND_EXT: &str = "{78C0D931-6437-407d-A8EE-F0AAD7539E65}";
/// The `<ext>` of a `<cfRule>` that names its `x14:cfRule`.
const RULE_ID_EXT: &str = "{B025F937-C7B1-47D3-B67F-A62EFF666E3E}";
pub(crate) const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
pub(crate) const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

/// A sheet's conditional formats, the one that counts most first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CondFormats {
    pub rules: Vec<CondRule>,
}

/// One rule.
#[derive(Debug, Clone, PartialEq)]
pub struct CondRule {
    areas: Vec<CellArea>,
    kind: CondKind,
    /// The format it gives: a `<dxf>` of the workbook, by place.
    dxf: Option<u32>,
    /// The rules after it don't apply where this one does.
    stop: bool,
    /// `<cfRule>`; `None` for a rule only newer Excels have.
    main: Option<Elem>,
    /// `<x14:cfRule>`.
    ext: Option<Elem>,
    /// The format an `x14:cfRule` carries in itself.
    pub(crate) inline: Option<Dxf>,
    /// Over a PivotTable's cells (kept).
    pivot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellOp {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
}

impl CellOp {
    pub const ALL: [CellOp; 8] = [
        CellOp::Between,
        CellOp::NotBetween,
        CellOp::Equal,
        CellOp::NotEqual,
        CellOp::Greater,
        CellOp::Less,
        CellOp::GreaterEqual,
        CellOp::LessEqual,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            CellOp::Between => "between",
            CellOp::NotBetween => "notBetween",
            CellOp::Equal => "equal",
            CellOp::NotEqual => "notEqual",
            CellOp::Greater => "greaterThan",
            CellOp::Less => "lessThan",
            CellOp::GreaterEqual => "greaterThanOrEqual",
            CellOp::LessEqual => "lessThanOrEqual",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<CellOp> {
        Self::ALL.into_iter().find(|op| op.name() == name)
    }

    /// Whether it compares with two values.
    pub fn two(self) -> bool {
        matches!(self, CellOp::Between | CellOp::NotBetween)
    }

    /// As Excel's windows call it.
    pub fn label(self) -> &'static str {
        match self {
            CellOp::Between => "between",
            CellOp::NotBetween => "not between",
            CellOp::Equal => "equal to",
            CellOp::NotEqual => "not equal to",
            CellOp::Greater => "greater than",
            CellOp::Less => "less than",
            CellOp::GreaterEqual => "greater than or equal to",
            CellOp::LessEqual => "less than or equal to",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOp {
    Contains,
    NotContains,
    Begins,
    Ends,
}

impl TextOp {
    pub const ALL: [TextOp; 4] = [
        TextOp::Contains,
        TextOp::NotContains,
        TextOp::Begins,
        TextOp::Ends,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextOp::Contains => "containing",
            TextOp::NotContains => "not containing",
            TextOp::Begins => "beginning with",
            TextOp::Ends => "ending with",
        }
    }
}

/// Excel's date periods: (the file's name, the windows' name).
pub const PERIODS: [(&str, &str); 10] = [
    ("yesterday", "Yesterday"),
    ("today", "Today"),
    ("tomorrow", "Tomorrow"),
    ("last7Days", "In the last 7 days"),
    ("lastWeek", "Last week"),
    ("thisWeek", "This week"),
    ("nextWeek", "Next week"),
    ("lastMonth", "Last month"),
    ("thisMonth", "This month"),
    ("nextMonth", "Next month"),
];

/// Where a color scale's color or a data bar's end sits (`<cfvo>`).
#[derive(Debug, Clone, PartialEq)]
pub enum Point {
    Min,
    Max,
    /// The lowest value or 0, whichever is less (the highest, more).
    AutoMin,
    AutoMax,
    /// A number or a formula, as text.
    Number(String),
    Percent(String),
    Percentile(String),
    Formula(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisPlace {
    /// Where 0 falls between the lowest and highest values.
    #[default]
    Automatic,
    Middle,
    /// Negative values' bars go the same way.
    None,
}

/// How a data bar looks.
#[derive(Debug, Clone, PartialEq)]
pub struct BarStyle {
    pub low: Point,
    pub high: Point,
    pub color: Color,
    pub gradient: bool,
    pub show_value: bool,
    pub border: Option<Color>,
    /// Negative values' color; `None`: the same.
    pub negative: Option<Color>,
    pub negative_border: Option<Color>,
    pub axis: AxisPlace,
    pub axis_color: Option<Color>,
    /// The shortest and longest bar, in percent of the cell.
    pub lengths: (f64, f64),
    pub right_to_left: bool,
}

impl BarStyle {
    /// Excel's presets (Gradient Fill, Solid Fill): `color` with its border,
    /// red for negative values.
    pub fn preset(color: u32, gradient: bool) -> BarStyle {
        let color = Color::rgb(color);
        let red = Color::rgb(0xFF_0000);
        BarStyle {
            low: Point::AutoMin,
            high: Point::AutoMax,
            color,
            gradient,
            show_value: true,
            border: gradient.then_some(color),
            negative: Some(red),
            negative_border: gradient.then_some(red),
            axis: AxisPlace::Automatic,
            axis_color: Some(Color::rgb(0)),
            lengths: (0.0, 100.0),
            right_to_left: false,
        }
    }
}

/// What a rule asks.
#[derive(Debug, Clone, PartialEq)]
pub enum CondKind {
    /// The value compared with one or two others (formulas without `=`,
    /// written for the rule's first cell).
    Cell {
        op: CellOp,
        a: String,
        b: Option<String>,
    },
    Text {
        op: TextOp,
        text: String,
    },
    /// One of [`PERIODS`].
    Date(String),
    Top {
        top: bool,
        percent: bool,
        rank: u32,
    },
    Average {
        above: bool,
        equal: bool,
        /// Standard deviations away from the average.
        deviations: u32,
    },
    Duplicate,
    Unique,
    Blanks,
    NoBlanks,
    Errors,
    NoErrors,
    /// Without `=`.
    Formula(String),
    Scale(Vec<(Point, Color)>),
    Bar(BarStyle),
    /// A kind that isn't drawn here (icon sets), by its name in the file.
    Other(String),
}

/// What a person types as a value to compare with, as a rule holds it: a
/// formula without its `=`, a number (also `12%` or a date), or a text in
/// quotes. Empty when nothing is typed.
pub fn operand_text(typed: &str) -> String {
    let t = typed.trim();
    if let Some(formula) = t.strip_prefix('=') {
        return formula.trim().to_owned();
    }
    if t.is_empty() {
        return String::new();
    }
    if t.eq_ignore_ascii_case("TRUE") || t.eq_ignore_ascii_case("FALSE") {
        return t.to_ascii_uppercase();
    }
    match crate::filter::typed_number(t) {
        Some(n) => n.to_string(),
        None => format!("\"{}\"", t.replace('"', "\"\"")),
    }
}

/// The other way: a number as it is, anything else with its `=`.
pub fn operand_shown(text: &str) -> String {
    if text.is_empty() || text.parse::<f64>().is_ok() {
        text.to_owned()
    } else {
        format!("={text}")
    }
}

/// The formula of a rule on the text another cell holds: `text` (a formula
/// without `=`) in cell `here`.
pub fn text_formula(op: TextOp, text: &str, here: &str) -> String {
    match op {
        TextOp::Contains => format!("NOT(ISERROR(SEARCH({text},{here})))"),
        TextOp::NotContains => format!("ISERROR(SEARCH({text},{here}))"),
        TextOp::Begins => format!("LEFT({here},LEN({text}))={text}"),
        TextOp::Ends => format!("RIGHT({here},LEN({text}))={text}"),
    }
}

/// The areas a list of cells names (`A1:B2 D5`, also `A:A` and `3:4`);
/// what can't be read is left out.
pub fn parse_areas(text: &str) -> Vec<CellArea> {
    parse_sqref(text)
}

impl CondKind {
    fn formulas_mut(&mut self) -> Vec<&mut String> {
        fn of(p: &mut Point) -> Option<&mut String> {
            match p {
                Point::Number(v) | Point::Percent(v) | Point::Percentile(v) | Point::Formula(v) => {
                    Some(v)
                }
                _ => None,
            }
        }
        match self {
            CondKind::Cell { a, b, .. } => std::iter::once(a).chain(b).collect(),
            CondKind::Formula(f) => vec![f],
            CondKind::Scale(stops) => stops.iter_mut().filter_map(|(p, _)| of(p)).collect(),
            CondKind::Bar(bar) => [&mut bar.low, &mut bar.high]
                .into_iter()
                .filter_map(of)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Its formulas (constants too), without `=`.
    pub fn formulas(&self) -> Vec<String> {
        let mut kind = self.clone();
        kind.formulas_mut().into_iter().map(|f| f.clone()).collect()
    }

    /// The same question asked from a cell `by` (rows, columns) away:
    /// relative references move along.
    pub fn moved(&self, by: (i64, i64)) -> CondKind {
        let mut kind = self.clone();
        for f in kind.formulas_mut() {
            *f = crate::clip::shifted_text(f, by, false);
        }
        kind
    }

    /// Whether it gives a format (not a color scale, bar or icons).
    pub fn formats(&self) -> bool {
        !matches!(
            self,
            CondKind::Scale(_) | CondKind::Bar(_) | CondKind::Other(_)
        )
    }

    /// As Excel's rules manager names it.
    pub fn title(&self) -> String {
        let shown = |t: &str| {
            let plain = t.trim().parse::<f64>().is_ok() || t.starts_with('"');
            if plain { t.to_owned() } else { format!("={t}") }
        };
        match self {
            CondKind::Cell { op, a, b } => {
                let (a, b) = (shown(a), b.as_deref().map(shown).unwrap_or_default());
                match op {
                    CellOp::Between => format!("Cell Value between {a} and {b}"),
                    CellOp::NotBetween => format!("Cell Value not between {a} and {b}"),
                    CellOp::Equal => format!("Cell Value = {a}"),
                    CellOp::NotEqual => format!("Cell Value <> {a}"),
                    CellOp::Greater => format!("Cell Value > {a}"),
                    CellOp::Less => format!("Cell Value < {a}"),
                    CellOp::GreaterEqual => format!("Cell Value >= {a}"),
                    CellOp::LessEqual => format!("Cell Value <= {a}"),
                }
            }
            CondKind::Text { op, text } => match op {
                TextOp::Contains => format!("Cell Value contains '{text}'"),
                TextOp::NotContains => format!("Cell Value does not contain '{text}'"),
                TextOp::Begins => format!("Cell Value begins with '{text}'"),
                TextOp::Ends => format!("Cell Value ends with '{text}'"),
            },
            CondKind::Date(period) => PERIODS
                .iter()
                .find(|(name, _)| name == period)
                .map_or_else(|| period.clone(), |(_, label)| (*label).to_owned()),
            CondKind::Top { top, percent, rank } => format!(
                "{} {rank}{}",
                if *top { "Top" } else { "Bottom" },
                if *percent { "%" } else { "" }
            ),
            CondKind::Average {
                above,
                equal,
                deviations,
            } => {
                let side = if *above { "Above" } else { "Below" };
                if *deviations > 0 {
                    format!("{deviations} std dev {side} Average")
                } else if *equal {
                    format!("Equal or {side} Average")
                } else {
                    format!("{side} Average")
                }
            }
            CondKind::Duplicate => "Duplicate Values".to_owned(),
            CondKind::Unique => "Unique Values".to_owned(),
            CondKind::Blanks => "Cell contains a blank value".to_owned(),
            CondKind::NoBlanks => "Cell does not contain a blank value".to_owned(),
            CondKind::Errors => "Cell contains an error".to_owned(),
            CondKind::NoErrors => "Cell does not contain an error".to_owned(),
            CondKind::Formula(f) => format!("Formula: ={f}"),
            CondKind::Scale(_) => "Graded Color Scale".to_owned(),
            CondKind::Bar(_) => "Data Bar".to_owned(),
            CondKind::Other(name) if name == "iconSet" => "Icon Set".to_owned(),
            CondKind::Other(name) => name.clone(),
        }
    }
}

// ----- XML -----------------------------------------------------------------

pub(crate) fn color_of(e: &Elem) -> Option<Color> {
    parse::color(&e.attrs.iter().cloned().collect())
}

fn color_elem(name: &str, color: Color) -> Elem {
    let e = Elem::new(name);
    match color {
        Color::Auto => e.with("auto", "1"),
        Color::Argb(v) => e.with("rgb", format!("{v:08X}")),
        Color::Theme { index, tint } => {
            let e = e.with("theme", index.to_string());
            if tint == 0.0 {
                e
            } else {
                e.with("tint", tint.to_string())
            }
        }
        Color::Indexed(i) => e.with("indexed", i.to_string()),
    }
}

/// The texts of a rule's own formulas (`<formula>`, `<xm:f>`).
pub(crate) fn formulas_of(e: &Elem) -> Vec<String> {
    e.children
        .iter()
        .filter(|c| matches!(c.local(), "formula" | "f"))
        .map(|c| c.text.trim().to_owned())
        .collect()
}

fn point_of(e: &Elem) -> Point {
    let val = e
        .child("f")
        .map(|f| f.text.trim().to_owned())
        .or_else(|| e.attr("val").map(str::to_owned))
        .unwrap_or_default();
    match e.attr("type") {
        Some("min") => Point::Min,
        Some("max") => Point::Max,
        Some("autoMin") => Point::AutoMin,
        Some("autoMax") => Point::AutoMax,
        Some("percent") => Point::Percent(val),
        Some("percentile") => Point::Percentile(val),
        Some("formula") => Point::Formula(val),
        _ => Point::Number(val),
    }
}

/// `<cfvo>`, or `<x14:cfvo>` (`newer`).
fn point_elem(point: &Point, newer: bool) -> Elem {
    let (kind, val) = match point {
        Point::Min => ("min", None),
        Point::Max => ("max", None),
        Point::AutoMin => (if newer { "autoMin" } else { "min" }, None),
        Point::AutoMax => (if newer { "autoMax" } else { "max" }, None),
        Point::Number(v) => ("num", Some(v)),
        Point::Percent(v) => ("percent", Some(v)),
        Point::Percentile(v) => ("percentile", Some(v)),
        Point::Formula(v) => ("formula", Some(v)),
    };
    let mut e = Elem::new(if newer { "x14:cfvo" } else { "cfvo" }).with("type", kind);
    if let Some(v) = val {
        if newer {
            e.children.push(Elem::of_text("xm:f", v.as_str()));
        } else {
            e.set("val", v.as_str());
        }
    }
    e
}

fn scale_of(e: &Elem) -> Option<CondKind> {
    let scale = e.child("colorScale")?;
    let points = scale.children.iter().filter(|c| c.local() == "cfvo");
    let colors = scale.children.iter().filter(|c| c.local() == "color");
    let stops: Vec<(Point, Color)> = points
        .zip(colors)
        .map(|(p, c)| (point_of(p), color_of(c).unwrap_or_default()))
        .collect();
    (stops.len() >= 2).then_some(CondKind::Scale(stops))
}

fn bar_of(main: Option<&Elem>, ext: Option<&Elem>) -> Option<CondKind> {
    let old = main.and_then(|m| m.child("dataBar"));
    let new = ext.and_then(|x| x.child("dataBar"));
    let ends = |e: &Elem| {
        let mut points = e
            .children
            .iter()
            .filter(|c| c.local() == "cfvo")
            .map(point_of);
        Some((points.next()?, points.next()?))
    };
    let (low, high) = new.and_then(ends).or_else(|| old.and_then(ends))?;
    let named = |e: Option<&Elem>, name: &str| e?.child(name).and_then(color_of);
    let color = named(new, "fillColor")
        .or_else(|| named(old, "color"))
        .unwrap_or(Color::rgb(0x63_8EC6));
    let look = new.or(old)?;
    let length =
        |key: &str, default: f64| look.num::<f64>(key).unwrap_or(default).clamp(0.0, 100.0);
    let same = |key: &str, default: bool| new.and_then(|n| n.flag(key)).unwrap_or(default);
    let border = new
        .and_then(|n| n.flag("border"))
        .unwrap_or(false)
        .then(|| named(new, "borderColor").unwrap_or(color));
    Some(CondKind::Bar(BarStyle {
        low,
        high,
        color,
        gradient: new.and_then(|n| n.flag("gradient")).unwrap_or(true),
        show_value: old
            .or(new)
            .and_then(|e| e.flag("showValue"))
            .unwrap_or(true),
        border,
        negative: (new.is_some() && !same("negativeBarColorSameAsPositive", false))
            .then(|| named(new, "negativeFillColor"))
            .flatten(),
        negative_border: border.and_then(|b| {
            if same("negativeBarBorderColorSameAsPositive", true) {
                Some(b)
            } else {
                named(new, "negativeBorderColor")
            }
        }),
        axis: match (new, new.and_then(|n| n.attr("axisPosition"))) {
            (None, _) | (_, Some("none")) => AxisPlace::None,
            (_, Some("middle")) => AxisPlace::Middle,
            _ => AxisPlace::Automatic,
        },
        axis_color: named(new, "axisColor"),
        lengths: (length("minLength", 10.0), length("maxLength", 90.0)),
        right_to_left: look.attr("direction") == Some("rightToLeft"),
    }))
}

/// What a rule's XML asks.
fn kind_of(main: Option<&Elem>, ext: Option<&Elem>) -> CondKind {
    let Some(e) = main.or(ext) else {
        return CondKind::Other(String::new());
    };
    let name = e.attr("type").unwrap_or_default();
    let other = || CondKind::Other(name.to_owned());
    let formulas = formulas_of(e);
    let first = formulas.first().cloned();
    let formula = || first.clone().map_or_else(other, CondKind::Formula);
    let text = |op| match e.attr("text") {
        // A rule on another cell's text has no text of its own.
        Some(t) => CondKind::Text {
            op,
            text: t.to_owned(),
        },
        None => formula(),
    };
    match name {
        "cellIs" => {
            let op = CellOp::from_name(e.attr("operator").unwrap_or_default());
            match (op, first.clone()) {
                (Some(op), Some(a)) => CondKind::Cell {
                    op,
                    a,
                    b: formulas.get(1).cloned().filter(|_| op.two()),
                },
                _ => other(),
            }
        }
        "containsText" => text(TextOp::Contains),
        "notContainsText" => text(TextOp::NotContains),
        "beginsWith" => text(TextOp::Begins),
        "endsWith" => text(TextOp::Ends),
        "timePeriod" => e
            .attr("timePeriod")
            .map_or_else(other, |p| CondKind::Date(p.to_owned())),
        "top10" => CondKind::Top {
            top: e.flag("bottom") != Some(true),
            percent: e.flag("percent") == Some(true),
            rank: e.num("rank").unwrap_or(10),
        },
        "aboveAverage" => CondKind::Average {
            above: e.flag("aboveAverage") != Some(false),
            equal: e.flag("equalAverage") == Some(true),
            deviations: e.num("stdDev").unwrap_or(0),
        },
        "duplicateValues" => CondKind::Duplicate,
        "uniqueValues" => CondKind::Unique,
        "containsBlanks" => CondKind::Blanks,
        "notContainsBlanks" => CondKind::NoBlanks,
        "containsErrors" => CondKind::Errors,
        "notContainsErrors" => CondKind::NoErrors,
        "expression" => formula(),
        "colorScale" => scale_of(e).unwrap_or_else(other),
        "dataBar" => bar_of(main, ext).unwrap_or_else(other),
        _ => other(),
    }
}

/// The formula Excel writes beside a kind that isn't one, for cell `c`.
fn helper_formula(kind: &CondKind, c: &str) -> Option<String> {
    Some(match kind {
        CondKind::Text { op, text } => {
            text_formula(*op, &format!("\"{}\"", text.replace('"', "\"\"")), c)
        }
        CondKind::Blanks => format!("LEN(TRIM({c}))=0"),
        CondKind::NoBlanks => format!("LEN(TRIM({c}))>0"),
        CondKind::Errors => format!("ISERROR({c})"),
        CondKind::NoErrors => format!("NOT(ISERROR({c}))"),
        CondKind::Date(period) => match period.as_str() {
            "yesterday" => format!("FLOOR({c},1)=TODAY()-1"),
            "today" => format!("FLOOR({c},1)=TODAY()"),
            "tomorrow" => format!("FLOOR({c},1)=TODAY()+1"),
            "last7Days" => format!("AND(TODAY()-FLOOR({c},1)<=6,FLOOR({c},1)<=TODAY())"),
            "lastWeek" => format!(
                "AND(TODAY()-ROUNDDOWN({c},0)>=(WEEKDAY(TODAY())),TODAY()-ROUNDDOWN({c},0)<(WEEKDAY(TODAY())+7))"
            ),
            "thisWeek" => format!(
                "AND(TODAY()-ROUNDDOWN({c},0)<=WEEKDAY(TODAY())-1,ROUNDDOWN({c},0)-TODAY()<=7-WEEKDAY(TODAY()))"
            ),
            "nextWeek" => format!(
                "AND(ROUNDDOWN({c},0)-TODAY()>(7-WEEKDAY(TODAY())),ROUNDDOWN({c},0)-TODAY()<(15-WEEKDAY(TODAY())))"
            ),
            "lastMonth" => format!(
                "AND(MONTH({c})=MONTH(EDATE(TODAY(),0-1)),YEAR({c})=YEAR(EDATE(TODAY(),0-1)))"
            ),
            "thisMonth" => {
                format!("AND(MONTH({c})=MONTH(TODAY()),YEAR({c})=YEAR(TODAY()))")
            }
            "nextMonth" => format!(
                "AND(MONTH({c})=MONTH(EDATE(TODAY(),0+1)),YEAR({c})=YEAR(EDATE(TODAY(),0+1)))"
            ),
            _ => return None,
        },
        _ => return None,
    })
}

/// A new id for a rule that is in both lists.
fn new_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // Scattered, so that ids from two sessions differ.
    let x = (t ^ n.rotate_left(40)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let y = t.wrapping_add(n).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    format!(
        "{{{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}}}",
        (x >> 32) as u32,
        (x >> 16) as u16,
        x & 0xFFF,
        (y >> 48) & 0xFFF,
        y & 0xFFFF_FFFF_FFFF
    )
}

/// The elements a new rule of `kind` on `areas` is written as.
fn elems_of(kind: &CondKind, areas: &[CellArea]) -> (Option<Elem>, Option<Elem>) {
    let (row, col) = crate::rules::anchor_of(areas);
    let here = format!("{}{row}", crate::column_letters(col));
    let rule = |name: &str| Elem::new("cfRule").with("type", name);
    let formula = |text: &str| Elem::of_text("formula", text);
    let mut ext = None;
    let mut e = match kind {
        CondKind::Cell { op, a, b } => {
            let mut e = rule("cellIs").with("operator", op.name());
            e.children.push(formula(a));
            if let Some(b) = b {
                e.children.push(formula(b));
            }
            e
        }
        CondKind::Text { op, text } => {
            let (name, operator) = match op {
                TextOp::Contains => ("containsText", "containsText"),
                TextOp::NotContains => ("notContainsText", "notContains"),
                TextOp::Begins => ("beginsWith", "beginsWith"),
                TextOp::Ends => ("endsWith", "endsWith"),
            };
            rule(name)
                .with("operator", operator)
                .with("text", text.as_str())
        }
        CondKind::Date(period) => rule("timePeriod").with("timePeriod", period.as_str()),
        CondKind::Top { top, percent, rank } => {
            let mut e = rule("top10");
            if *percent {
                e.set("percent", "1");
            }
            if !top {
                e.set("bottom", "1");
            }
            e.with("rank", rank.to_string())
        }
        CondKind::Average {
            above,
            equal,
            deviations,
        } => {
            let mut e = rule("aboveAverage");
            if !above {
                e.set("aboveAverage", "0");
            }
            if *equal {
                e.set("equalAverage", "1");
            }
            if *deviations > 0 {
                e.set("stdDev", deviations.to_string());
            }
            e
        }
        CondKind::Duplicate => rule("duplicateValues"),
        CondKind::Unique => rule("uniqueValues"),
        CondKind::Blanks => rule("containsBlanks"),
        CondKind::NoBlanks => rule("notContainsBlanks"),
        CondKind::Errors => rule("containsErrors"),
        CondKind::NoErrors => rule("notContainsErrors"),
        CondKind::Formula(f) => {
            let mut e = rule("expression");
            e.children.push(formula(f));
            e
        }
        CondKind::Scale(stops) => {
            let mut scale = Elem::new("colorScale");
            for (p, _) in stops {
                scale.children.push(point_elem(p, false));
            }
            for (_, c) in stops {
                scale.children.push(color_elem("color", *c));
            }
            let mut e = rule("colorScale");
            e.children.push(scale);
            e
        }
        CondKind::Bar(bar) => {
            let (main, newer) = bar_elems(bar);
            ext = Some(newer);
            main
        }
        CondKind::Other(name) => rule(name),
    };
    if let Some(f) = helper_formula(kind, &here) {
        e.children.push(formula(&f));
    }
    (Some(e), ext)
}

fn bar_elems(bar: &BarStyle) -> (Elem, Elem) {
    let id = new_id();
    let mut old = Elem::new("dataBar");
    if !bar.show_value {
        old.set("showValue", "0");
    }
    old.children = vec![
        point_elem(&bar.low, false),
        point_elem(&bar.high, false),
        color_elem("color", bar.color),
    ];
    let mut list = Elem::new("extLst");
    let mut entry = Elem::new("ext")
        .with("xmlns:x14", X14)
        .with("uri", RULE_ID_EXT);
    entry.children.push(Elem::of_text("x14:id", id.as_str()));
    list.children.push(entry);
    let mut main = Elem::new("cfRule").with("type", "dataBar");
    main.children = vec![old, list];

    let mut new = Elem::new("x14:dataBar")
        .with("minLength", bar.lengths.0.to_string())
        .with("maxLength", bar.lengths.1.to_string());
    if bar.border.is_some() {
        new.set("border", "1");
    }
    if !bar.gradient {
        new.set("gradient", "0");
    }
    if bar.right_to_left {
        new.set("direction", "rightToLeft");
    }
    if bar.negative.is_none() {
        new.set("negativeBarColorSameAsPositive", "1");
    }
    if bar.border.is_some() && bar.negative_border != bar.border {
        new.set("negativeBarBorderColorSameAsPositive", "0");
    }
    match bar.axis {
        AxisPlace::Automatic => {}
        AxisPlace::Middle => new.set("axisPosition", "middle"),
        AxisPlace::None => new.set("axisPosition", "none"),
    }
    new.children = vec![point_elem(&bar.low, true), point_elem(&bar.high, true)];
    if let Some(c) = bar.border {
        new.children.push(color_elem("x14:borderColor", c));
    }
    if let Some(c) = bar.negative {
        new.children.push(color_elem("x14:negativeFillColor", c));
    }
    if let Some(c) = bar
        .negative_border
        .filter(|_| bar.negative_border != bar.border)
    {
        new.children.push(color_elem("x14:negativeBorderColor", c));
    }
    if let Some(c) = bar.axis_color.filter(|_| bar.axis != AxisPlace::None) {
        new.children.push(color_elem("x14:axisColor", c));
    }
    let mut ext = Elem::new("x14:cfRule")
        .with("type", "dataBar")
        .with("id", id);
    ext.children.push(new);
    (main, ext)
}

/// The id that joins a `<cfRule>` with its `<x14:cfRule>`.
fn rule_id(main: &Elem) -> Option<&str> {
    let ext = main
        .child("extLst")?
        .children
        .iter()
        .find(|x| x.attr("uri") == Some(RULE_ID_EXT))?;
    Some(ext.child("id")?.text.trim())
}

impl Ruled for CondRule {
    fn areas(&self) -> &[CellArea] {
        &self.areas
    }

    fn put_areas(&mut self, areas: Vec<CellArea>) {
        self.areas = areas;
    }

    fn map_formulas(&mut self, f: &mut dyn FnMut(&str) -> String) {
        let mut change = |e: &mut Elem| {
            if matches!(e.local(), "formula" | "f") && !e.text.trim().is_empty() {
                e.text = f(&e.text);
            } else if e.local() == "cfvo"
                && matches!(
                    e.attr("type"),
                    Some("formula" | "num" | "percent" | "percentile")
                )
                && let Some(v) = e.attr("val").filter(|v| v.parse::<f64>().is_err())
            {
                let v = f(v);
                e.set("val", v);
            }
        };
        for e in self.main.iter_mut().chain(&mut self.ext) {
            e.walk(&mut change);
        }
        self.kind = kind_of(self.main.as_ref(), self.ext.as_ref());
    }
}

impl CondRule {
    pub fn new(areas: Vec<CellArea>, kind: CondKind, dxf: Option<u32>) -> CondRule {
        let (main, ext) = elems_of(&kind, &areas);
        CondRule {
            areas,
            dxf: dxf.filter(|_| kind.formats()),
            kind,
            stop: false,
            main,
            ext,
            inline: None,
            pivot: false,
        }
    }

    pub fn areas(&self) -> &[CellArea] {
        &self.areas
    }

    pub fn kind(&self) -> &CondKind {
        &self.kind
    }

    /// The `<dxf>` it formats with, by place.
    pub fn dxf(&self) -> Option<u32> {
        self.dxf
    }

    pub fn stop(&self) -> bool {
        self.stop
    }

    pub fn with_stop(mut self, stop: bool) -> CondRule {
        self.stop = stop;
        self
    }

    /// The rule with another format.
    pub fn with_dxf(mut self, dxf: u32) -> CondRule {
        self.dxf = self.kind.formats().then_some(dxf);
        self
    }

    /// Whether the rules manager can change it (it can always move it and
    /// delete it): not icon sets, nor rules only newer Excels know, whose
    /// format isn't one of the workbook's.
    pub fn editable(&self) -> bool {
        self.main.is_some() && !self.pivot && !matches!(self.kind, CondKind::Other(_))
    }

    /// The rule on other cells, as the rules manager's Applies To changes
    /// them: relative references keep their distance.
    pub fn on_areas(mut self, areas: Vec<CellArea>) -> CondRule {
        self.change_areas(areas);
        self
    }

    /// A copy with an id of its own.
    fn renamed(mut self) -> CondRule {
        if let (Some(main), Some(ext)) = (&mut self.main, &mut self.ext) {
            let id = new_id();
            main.walk(&mut |e| {
                if e.local() == "id" {
                    e.text = id.clone();
                }
            });
            ext.set("id", id);
        }
        self
    }

    /// The same rule, apart from its cells and id?
    fn same_as(&self, other: &CondRule) -> bool {
        let mut other = other.clone();
        let (from, to) = (other.anchor(), self.anchor());
        let by = (
            i64::from(to.0) - i64::from(from.0),
            i64::from(to.1) - i64::from(from.1),
        );
        other.map_formulas(&mut |f| crate::clip::shifted_text(f, by, false));
        self.kind == other.kind && self.dxf == other.dxf && self.inline == other.inline
    }
}

impl CondFormats {
    /// Reads the sheet's `<conditionalFormatting>` elements and the `<ext>`
    /// with the newer ones; `None` without any.
    pub(crate) fn from_xml(blocks: &[Elem], newer: Option<&Elem>) -> Option<CondFormats> {
        // (areas, x14:cfRule), taken out as their partners turn up.
        let mut newer: Vec<(Vec<CellArea>, Elem, bool)> = newer
            .and_then(|x| x.child("conditionalFormattings"))
            .into_iter()
            .flat_map(|l| &l.children)
            .flat_map(|block| {
                let areas = block
                    .child("sqref")
                    .map(|s| parse_sqref(&s.text))
                    .unwrap_or_default();
                let pivot = block.flag("pivot") == Some(true);
                block
                    .children
                    .iter()
                    .filter(|c| c.local() == "cfRule")
                    .map(move |r| (areas.clone(), r.clone(), pivot))
            })
            .collect();
        let mut rules: Vec<(i64, CondRule)> = Vec::new();
        for block in blocks {
            let areas = parse_sqref(block.attr("sqref").unwrap_or_default());
            let pivot = block.flag("pivot") == Some(true);
            for e in block.children.iter().filter(|c| c.local() == "cfRule") {
                let ext = rule_id(e)
                    .and_then(|id| newer.iter().position(|(_, x, _)| x.attr("id") == Some(id)))
                    .map(|at| newer.remove(at).1);
                rules.push((
                    e.num("priority").unwrap_or(i64::MAX),
                    CondRule {
                        areas: areas.clone(),
                        kind: kind_of(Some(e), ext.as_ref()),
                        dxf: e.num("dxfId"),
                        stop: e.flag("stopIfTrue") == Some(true),
                        main: Some(e.clone()),
                        ext,
                        inline: None,
                        pivot,
                    },
                ));
            }
        }
        for (areas, e, pivot) in newer {
            let inline = e.child("dxf").and_then(|d| {
                let mut d = d.clone();
                d.name = "dxf".to_owned();
                parse::dxf(&d.to_xml()).ok()
            });
            rules.push((
                e.num("priority").unwrap_or(i64::MAX),
                CondRule {
                    areas,
                    kind: kind_of(None, Some(&e)),
                    dxf: None,
                    stop: e.flag("stopIfTrue") == Some(true),
                    main: None,
                    ext: Some(e),
                    inline,
                    pivot,
                },
            ));
        }
        rules.retain(|(_, r)| !r.areas.is_empty());
        rules.sort_by_key(|(p, _)| *p);
        (!rules.is_empty()).then(|| CondFormats {
            rules: rules.into_iter().map(|(_, r)| r).collect(),
        })
    }

    /// The sheet's `<conditionalFormatting>` elements, and the `<ext>` for
    /// the newer rules if there are any.
    pub(crate) fn to_xml(&self) -> (String, Option<String>) {
        type Group = (Vec<CellArea>, bool, Vec<Elem>);
        fn add(groups: &mut Vec<Group>, rule: &CondRule, e: Elem) {
            let at = groups
                .iter()
                .position(|(areas, pivot, _)| *areas == rule.areas && *pivot == rule.pivot);
            match at {
                Some(i) => groups[i].2.push(e),
                None => groups.push((rule.areas.clone(), rule.pivot, vec![e])),
            }
        }
        let (mut main, mut newer): (Vec<Group>, Vec<Group>) = (Vec::new(), Vec::new());
        for (i, rule) in self.rules.iter().enumerate() {
            let numbered = |e: &Elem| {
                let mut e = e.clone();
                e.attrs
                    .retain(|(k, _)| !matches!(k.as_str(), "priority" | "stopIfTrue" | "dxfId"));
                if let Some(dxf) = rule.dxf.filter(|_| rule.main.is_some()) {
                    e.set("dxfId", dxf.to_string());
                }
                e.set("priority", (i + 1).to_string());
                if rule.stop {
                    e.set("stopIfTrue", "1");
                }
                e
            };
            match (&rule.main, &rule.ext) {
                (Some(m), ext) => {
                    add(&mut main, rule, numbered(m));
                    if let Some(x) = ext {
                        add(&mut newer, rule, x.clone());
                    }
                }
                (None, Some(x)) => add(&mut newer, rule, numbered(x)),
                (None, None) => {}
            }
        }
        let mut out = String::new();
        for (areas, pivot, rules) in main {
            let mut block = Elem::new("conditionalFormatting").with("sqref", sqref_text(&areas));
            if pivot {
                block.set("pivot", "1");
            }
            block.children = rules;
            block.write(&mut out);
        }
        if newer.is_empty() {
            return (out, None);
        }
        let mut list = Elem::new("x14:conditionalFormattings");
        for (areas, pivot, rules) in newer {
            let mut block = Elem::new("x14:conditionalFormatting").with("xmlns:xm", XM);
            if pivot {
                block.set("pivot", "1");
            }
            block.children = rules;
            block
                .children
                .push(Elem::of_text("xm:sqref", sqref_text(&areas)));
            list.children.push(block);
        }
        let mut ext = Elem::new("ext")
            .with("xmlns:x14", X14)
            .with("uri", COND_EXT);
        ext.children.push(list);
        (out, Some(ext.to_xml()))
    }

    pub(crate) fn shifted(&self, here: &str, target: &str, shift: &LineShift) -> CondFormats {
        CondFormats {
            rules: self
                .rules
                .iter()
                .filter_map(|r| r.shifted(here, target, shift))
                .collect(),
        }
    }

    /// The rules without the cells of `areas` (Clear Rules from Selected
    /// Cells, clearing formats, pasting over).
    pub fn without(&self, areas: &[CellArea]) -> CondFormats {
        CondFormats {
            rules: self
                .rules
                .iter()
                .filter_map(|r| areas.iter().try_fold(r.clone(), |r, a| r.without(a)))
                .collect(),
        }
    }

    /// The rules on the cells of `area` only.
    pub(crate) fn within(&self, area: &CellArea) -> Vec<CondRule> {
        self.rules.iter().filter_map(|r| r.within(area)).collect()
    }

    /// Whether a rule covers a cell of `area`.
    pub fn touches(&self, area: &CellArea) -> bool {
        self.rules
            .iter()
            .flat_map(|r| &r.areas)
            .any(|a| crate::rules::overlap(a, area).is_some())
    }

    /// The rules after `copy` was pasted over `target`, repeated from
    /// `from`: copies come before the others, as in Excel; a `fill` widens
    /// the rules it copies. `None` when nothing changes: cells that had the
    /// same rules keep them whole (Excel cuts them up).
    pub(crate) fn pasted(
        &self,
        target: &CellArea,
        from: (u32, u32),
        copy: &CondCopy,
        fill: bool,
    ) -> Option<CondFormats> {
        let cells = |r: &CondRule| -> u64 {
            let count =
                |a: &CellArea| u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1);
            r.areas.iter().map(count).sum()
        };
        let copies: Vec<CondRule> = copy
            .rules
            .iter()
            .filter_map(|r| {
                let areas = repeated(&r.areas, &copy.area, target, from, copy.transpose);
                (!areas.is_empty()).then(|| r.clone().on_areas(joined(areas)))
            })
            .collect();
        let there = self.within(target);
        if there.len() == copies.len()
            && there.iter().zip(&copies).all(|(a, b)| {
                // The whole target, or the same cells of it.
                let whole = cells(a) == cells(b) && b.areas == [*target];
                (whole || joined(a.areas.clone()) == b.areas) && a.same_as(b)
            })
        {
            return None;
        }
        let mut rules = self.without(&[*target]);
        let mut first = Vec::new();
        for copy in copies {
            let same = fill
                .then(|| rules.rules.iter().position(|r| r.same_as(&copy)))
                .flatten();
            match same {
                Some(at) => {
                    let mut areas = rules.rules[at].areas.clone();
                    areas.extend(copy.areas.iter().copied());
                    rules.rules[at].change_areas(joined(areas));
                }
                None => first.push(copy.renamed()),
            }
        }
        rules.rules.splice(0..0, first);
        Some(rules)
    }
}

/// `areas` with neighbors that make one rectangle together as one.
pub(crate) fn joined(mut areas: Vec<CellArea>) -> Vec<CellArea> {
    areas.sort_unstable_by_key(|a| (a.left, a.right, a.top));
    areas.dedup_by(|b, a| {
        let one = (a.left, a.right, a.bottom + 1) == (b.left, b.right, b.top);
        if one {
            a.bottom = b.bottom;
        }
        one
    });
    areas.sort_unstable_by_key(|a| (a.top, a.bottom, a.left));
    areas.dedup_by(|b, a| {
        let one = (a.top, a.bottom, a.right + 1) == (b.top, b.bottom, b.left);
        if one {
            a.right = b.right;
        }
        one
    });
    areas
}

/// Copied cells' rules, to paste with the cells or their formats.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CondCopy {
    /// The cells copied.
    pub area: CellArea,
    /// The rules on them, on those cells only.
    pub rules: Vec<CondRule>,
    /// Rows become columns.
    pub transpose: bool,
}

/// The conditional formats of every sheet, to put back when undoing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CondSet(pub(crate) HashMap<u32, Arc<CondFormats>>);
#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx::tree;

    fn elems(xml: &str, names: &[&str]) -> Vec<Elem> {
        let root = tree::root_of(
            format!("<worksheet xmlns=\"m\" xmlns:x14=\"{X14}\" xmlns:xm=\"{XM}\">").as_bytes(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        tree::take(&mut xml.as_bytes().to_vec(), &root, names).unwrap_or_else(|e| panic!("{e}"))
    }

    fn read(xml: &str) -> CondFormats {
        let blocks = elems(xml, &["conditionalFormatting"]);
        let list = elems(xml, &["extLst"]);
        CondFormats::from_xml(&blocks, list.first().and_then(|l| l.child("ext")))
            .unwrap_or_else(|| panic!("no rules in {xml}"))
    }

    fn areas(text: &str) -> Vec<CellArea> {
        parse_sqref(text)
    }

    const EXCEL_BAR: &str = r#"<conditionalFormatting sqref="A1:A5"><cfRule type="dataBar" priority="2"><dataBar showValue="0"><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar><extLst><ext uri="{B025F937-C7B1-47D3-B67F-A62EFF666E3E}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:id>{6ECC8C71-0084-4EBF-948D-0B555294AEDD}</x14:id></ext></extLst></cfRule></conditionalFormatting><conditionalFormatting sqref="B2:B9 D4"><cfRule type="cellIs" dxfId="3" priority="1" stopIfTrue="1" operator="greaterThan"><formula>B1</formula></cfRule><cfRule type="iconSet" priority="4"><iconSet iconSet="3Arrows"><cfvo type="percent" val="0"/></iconSet></cfRule></conditionalFormatting><extLst><ext uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:conditionalFormattings><x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="dataBar" id="{6ECC8C71-0084-4EBF-948D-0B555294AEDD}"><x14:dataBar minLength="0" maxLength="100" gradient="0" negativeBarColorSameAsPositive="1" axisPosition="middle"><x14:cfvo type="autoMin"/><x14:cfvo type="num"><xm:f>$C$1</xm:f></x14:cfvo></x14:dataBar></x14:cfRule><xm:sqref>A1:A5</xm:sqref></x14:conditionalFormatting><x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="expression" priority="3" id="{11111111-0084-4EBF-948D-0B555294AEDD}"><xm:f>A1&gt;Other!$A$1</xm:f><x14:dxf><font><b/><color rgb="FFFF0000"/></font></x14:dxf></x14:cfRule><xm:sqref>A1:C3</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>"#;

    #[test]
    fn reads_and_writes_what_excel_writes() {
        let f = read(EXCEL_BAR);
        let kinds: Vec<String> = f.rules.iter().map(|r| r.kind().title()).collect();
        assert_eq!(
            kinds,
            [
                "Cell Value > =B1",
                "Data Bar",
                "Formula: =A1>Other!$A$1",
                "Icon Set"
            ]
        );
        assert!(f.rules[0].stop());
        assert_eq!(f.rules[0].dxf(), Some(3));
        let CondKind::Bar(bar) = f.rules[1].kind() else {
            panic!("{:?}", f.rules[1]);
        };
        assert!(!bar.gradient && !bar.show_value && bar.axis == AxisPlace::Middle);
        assert_eq!(bar.low, Point::AutoMin);
        assert_eq!(bar.high, Point::Number("$C$1".to_owned()));
        let inline = f.rules[2].inline.as_ref();
        assert_eq!(inline.and_then(|d| d.bold), Some(true));
        assert_eq!(
            [true, true, false, false],
            [0, 1, 2, 3].map(|i| f.rules[i].editable())
        );

        // Written and read again, it is the same.
        let (main, ext) = f.to_xml();
        let ext = ext.unwrap_or_else(|| panic!("no ext"));
        let again = read(&format!("{main}<extLst>{ext}</extLst>"));
        assert_eq!(again.rules.len(), 4);
        for (a, b) in again.rules.iter().zip(&f.rules) {
            assert_eq!(
                (a.kind(), a.areas(), a.dxf()),
                (b.kind(), b.areas(), b.dxf())
            );
            assert_eq!((a.stop(), &a.inline), (b.stop(), &b.inline));
        }
        assert!(main.contains(r#"<iconSet iconSet="3Arrows">"#), "{main}");
    }

    #[test]
    fn every_kind_survives_being_written() {
        let kinds = [
            CondKind::Cell {
                op: CellOp::NotBetween,
                a: "1".into(),
                b: Some("$B$1+2".into()),
            },
            CondKind::Text {
                op: TextOp::Begins,
                text: "say \"a<b\"".into(),
            },
            CondKind::Date("last7Days".into()),
            CondKind::Top {
                top: false,
                percent: true,
                rank: 7,
            },
            CondKind::Average {
                above: false,
                equal: true,
                deviations: 2,
            },
            CondKind::Duplicate,
            CondKind::Unique,
            CondKind::Blanks,
            CondKind::NoBlanks,
            CondKind::Errors,
            CondKind::NoErrors,
            CondKind::Formula("MOD(ROW(),2)=0".into()),
            CondKind::Scale(vec![
                (Point::Min, Color::rgb(0xF8_696B)),
                (Point::Percentile("50".into()), Color::rgb(0xFF_EB84)),
                (Point::Max, Color::rgb(0x63_BE7B)),
            ]),
            CondKind::Bar(BarStyle::preset(0x63_8EC6, true)),
            CondKind::Bar(BarStyle {
                border: None,
                negative: None,
                negative_border: None,
                axis: AxisPlace::None,
                axis_color: None,
                right_to_left: true,
                show_value: false,
                ..BarStyle::preset(0x63_C384, false)
            }),
        ];
        let f = CondFormats {
            rules: kinds
                .iter()
                .map(|k| CondRule::new(areas("C3:D9"), k.clone(), Some(0)))
                .collect(),
        };
        let (main, ext) = f.to_xml();
        let again = read(&format!(
            "{main}<extLst>{}</extLst>",
            ext.unwrap_or_default()
        ));
        let back: Vec<CondKind> = again.rules.iter().map(|r| r.kind().clone()).collect();
        assert_eq!(back, kinds);
    }

    #[test]
    fn rules_follow_inserted_and_deleted_rows() {
        let rule = |f: &str| CondFormats {
            rules: vec![CondRule::new(
                areas("A3:B9"),
                CondKind::Formula(f.into()),
                Some(0),
            )],
        };
        let see = |f: &CondFormats| {
            f.rules
                .iter()
                .map(|r| format!("{} {}", sqref_text(r.areas()), r.kind().title()))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let f = rule("$A3>A2");
        let gone = f.shifted("S", "S", &LineShift::delete(Axis::Rows, 3, 1));
        assert_eq!(see(&gone), "A3:B8 Formula: =$A3>A2");
        let more = f.shifted("S", "S", &LineShift::insert(Axis::Rows, 1, 2));
        assert_eq!(see(&more), "A5:B11 Formula: =$A5>A4");
        let inside = f.shifted("S", "S", &LineShift::insert(Axis::Rows, 5, 2));
        assert_eq!(see(&inside), "A3:B11 Formula: =$A3>A2");
        assert!(
            f.shifted("S", "S", &LineShift::delete(Axis::Rows, 2, 20))
                .rules
                .is_empty()
        );
        // Another sheet's rule that reads this one.
        let far = rule("A3>S!$C$9").shifted("T", "S", &LineShift::insert(Axis::Rows, 1, 1));
        assert_eq!(see(&far), "A3:B9 Formula: =A3>S!$C$10");
    }

    #[test]
    fn clearing_and_copying_as_excel_does() {
        let f = CondFormats {
            rules: vec![CondRule::new(
                areas("A4:B9"),
                CondKind::Formula("$A4>A3".into()),
                Some(0),
            )],
        };
        let cleared = f.without(&areas("A4"));
        assert_eq!(sqref_text(cleared.rules[0].areas()), "B4 A5:B9");
        assert_eq!(cleared.rules[0].kind().title(), "Formula: =$A4>A3");
        assert!(f.without(&areas("A1:C20")).rules.is_empty());

        let part = f.within(&areas("B6:B7")[0]);
        assert_eq!(part[0].kind().title(), "Formula: =$A6>B5");
        let copy = part[0].clone().on_areas(areas("D6:D7"));
        assert_eq!(copy.kind().title(), "Formula: =$A6>D5");

        // A fill widens the rule; a paste adds one, first.
        let see = |f: &CondFormats| -> Vec<String> {
            let one = |r: &CondRule| format!("{} {}", sqref_text(r.areas()), r.kind().title());
            f.rules.iter().map(one).collect()
        };
        let copied = |a1: &str| CondCopy {
            area: areas(a1)[0],
            rules: f.within(&areas(a1)[0]),
            transpose: false,
        };
        let paste = |copy: &str, to: &str, from, fill| {
            f.pasted(&areas(to)[0], from, &copied(copy), fill)
                .map(|f| see(&f))
                .unwrap_or_default()
        };
        assert_eq!(
            paste("A8:B9", "A10:B12", (8, 1), true),
            ["A4:B12 Formula: =$A4>A3"]
        );
        assert_eq!(
            paste("A4", "D6:D7", (6, 4), false),
            ["D6:D7 Formula: =$A6>D5", "A4:B9 Formula: =$A4>A3"]
        );
        // Cells without rules take them away; the rule's own cells keep it.
        assert_eq!(
            paste("F1", "A4:B5", (4, 1), false),
            ["A6:B9 Formula: =$A6>A5"]
        );
        assert!(
            f.pasted(&areas("A6:B7")[0], (6, 1), &copied("A4:B5"), false)
                .is_none()
        );
        assert!(
            f.pasted(&areas("F6:G7")[0], (6, 6), &copied("H4:I5"), false)
                .is_none()
        );
    }

    use crate::structure::Axis;
}
