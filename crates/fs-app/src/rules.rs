//! Conditional formatting on [`GridModel`] (M8): what the Conditional
//! Formatting menu and its windows ([`crate::rule_windows`]) do. Plain
//! Rust, tested without a window.
//!
//! A window edits a [`RuleDraft`] (one rule) or a [`RuleList`] (the rules
//! manager); OK hands it back here, where it becomes one undoable
//! [`SetCondFormats`]. References in a rule's formulas are written for the
//! rule's first cell; the windows show them for the active cell, as Excel's
//! do.

use fs_calc::cond::{
    AxisPlace, BarStyle, CellOp, PERIODS, Point, TextOp, operand_shown, operand_text, text_formula,
};
use fs_calc::style::{Border, Color, Dxf, Edge, LineStyle};
use fs_calc::{CellArea, CondFormats, CondKind, CondRule};
use fs_core::CellRange;
use fs_core::rules::SetCondFormats;

use crate::data::Dialog;
use crate::editing::Alert;
use crate::model::GridModel;

/// The undo step's name, and the windows' subject.
const LABEL: &str = "Conditional Formatting";

/// What the Conditional Formatting menu and its windows ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum RuleAction {
    /// Opens the short window of one kind of rule (Greater Than...).
    Quick(Quick),
    /// Adds a color scale or data bar as it is.
    Add(CondKind),
    /// Opens the New Formatting Rule window, on this kind of rule.
    New(What),
    Manage,
    /// Takes the rules off the selection, or the whole sheet.
    Clear {
        sheet: bool,
    },
    /// A rule window's OK.
    Apply(Box<RuleDraft>),
    /// The rules manager's OK.
    ApplyList(Box<RuleList>),
    /// The rules manager's New Rule and Edit Rule.
    NewIn(Box<RuleList>),
    EditIn(Box<RuleList>),
    /// A rule window opened from the manager, cancelled.
    BackTo(Box<RuleList>),
}

/// The menu's rules with a short window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quick {
    Greater,
    Less,
    Between,
    Equal,
    Text,
    Date,
    Duplicate,
    Top { top: bool, percent: bool },
    Average { above: bool },
}

/// The kinds of rules the New Formatting Rule window makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Value,
    Text,
    Date,
    Blanks,
    NoBlanks,
    Errors,
    NoErrors,
    Top,
    Average,
    Duplicate,
    Formula,
    TwoColors,
    ThreeColors,
    Bar,
}

impl What {
    pub const ALL: [What; 14] = [
        What::Value,
        What::Text,
        What::Date,
        What::Blanks,
        What::NoBlanks,
        What::Errors,
        What::NoErrors,
        What::Top,
        What::Average,
        What::Duplicate,
        What::Formula,
        What::TwoColors,
        What::ThreeColors,
        What::Bar,
    ];

    pub fn label(self) -> &'static str {
        match self {
            What::Value => "Cell Value",
            What::Text => "Specific Text",
            What::Date => "Dates Occurring",
            What::Blanks => "Blanks",
            What::NoBlanks => "No Blanks",
            What::Errors => "Errors",
            What::NoErrors => "No Errors",
            What::Top => "Top or bottom ranked values",
            What::Average => "Above or below average values",
            What::Duplicate => "Unique or duplicate values",
            What::Formula => "Use a formula",
            What::TwoColors => "2-Color Scale",
            What::ThreeColors => "3-Color Scale",
            What::Bar => "Data Bar",
        }
    }

    /// Whether it gives a format of its own choosing.
    pub fn formats(self) -> bool {
        !matches!(self, What::TwoColors | What::ThreeColors | What::Bar)
    }
}

/// Excel's choices of an average rule: its name, (above, equal, standard
/// deviations).
pub const AVERAGES: [(&str, (bool, bool, u32)); 10] = [
    ("above", (true, false, 0)),
    ("below", (false, false, 0)),
    ("equal or above", (true, true, 0)),
    ("equal or below", (false, true, 0)),
    ("1 std dev above", (true, false, 1)),
    ("1 std dev below", (false, false, 1)),
    ("2 std dev above", (true, false, 2)),
    ("2 std dev below", (false, false, 2)),
    ("3 std dev above", (true, false, 3)),
    ("3 std dev below", (false, false, 3)),
];

/// How a scale's or bar's point is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointKind {
    Lowest,
    Highest,
    Automatic,
    Number,
    Percent,
    Percentile,
    Formula,
}

impl PointKind {
    pub fn label(self) -> &'static str {
        match self {
            PointKind::Lowest => "Lowest Value",
            PointKind::Highest => "Highest Value",
            PointKind::Automatic => "Automatic",
            PointKind::Number => "Number",
            PointKind::Percent => "Percent",
            PointKind::Percentile => "Percentile",
            PointKind::Formula => "Formula",
        }
    }

    /// Whether it needs a value.
    pub fn takes_value(self) -> bool {
        !matches!(
            self,
            PointKind::Lowest | PointKind::Highest | PointKind::Automatic
        )
    }
}

/// A scale's or bar's point as the window holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct PointDraft {
    pub kind: PointKind,
    pub value: String,
    pub color: Color,
}

/// One rule in a window.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleDraft {
    pub title: &'static str,
    /// The sentence over a short window's fields; `None`: the whole window.
    pub short: Option<&'static str>,
    pub what: What,
    pub op: CellOp,
    pub a: String,
    pub b: String,
    pub text_op: TextOp,
    pub text: String,
    /// A place in [`PERIODS`].
    pub period: usize,
    pub top: bool,
    pub percent: bool,
    pub rank: String,
    /// A place in [`AVERAGES`].
    pub average: usize,
    pub unique: bool,
    pub formula: String,
    /// Lowest, middle and highest.
    pub points: [PointDraft; 3],
    pub bar: BarStyle,
    /// The bar's shortest and longest.
    pub ends: [PointDraft; 2],
    pub format: Dxf,
    pub areas: Vec<CellArea>,
    pub stop: bool,
    /// The manager that opened the window, with the rule's place in it when
    /// it is an old one.
    pub list: Option<(RuleList, Option<usize>)>,
}

/// A rule in the rules manager.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleRow {
    pub rule: CondRule,
    /// Its format; `None` for scales, bars and icons.
    pub format: Option<Dxf>,
    /// The format isn't the workbook's yet, or not the rule's old one.
    pub new_format: bool,
    /// The cells it applies to, as typed.
    pub applies: String,
    pub stop: bool,
    /// Shown for the current selection.
    pub selected: bool,
}

/// What the rules manager holds.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleList {
    pub rows: Vec<RuleRow>,
    /// The row its buttons act on.
    pub at: usize,
    /// Every rule of the sheet, not only the selection's.
    pub whole_sheet: bool,
}

impl RuleList {
    /// The rows shown.
    pub fn shown(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| self.whole_sheet || self.rows[i].selected)
            .collect()
    }

    pub fn delete(&mut self) {
        if self.at < self.rows.len() {
            self.rows.remove(self.at);
        }
        let shown = self.shown();
        let next = shown.iter().find(|&&i| i >= self.at).or(shown.last());
        self.at = next.copied().unwrap_or(0);
    }

    /// Moves the row before (after) the one shown before (after) it.
    pub fn shift(&mut self, up: bool) {
        let shown = self.shown();
        let Some(i) = shown.iter().position(|&r| r == self.at) else {
            return;
        };
        let to = if up { i.checked_sub(1) } else { Some(i + 1) };
        if let Some(&to) = to.and_then(|t| shown.get(t)) {
            let row = self.rows.remove(self.at);
            self.rows.insert(to, row);
            self.at = to;
        }
    }
}

/// The formats the short windows offer.
pub const FORMATS: [&str; 6] = [
    "Light Red Fill with Dark Red Text",
    "Yellow Fill with Dark Yellow Text",
    "Green Fill with Dark Green Text",
    "Light Red Fill",
    "Red Text",
    "Red Border",
];

/// The format [`FORMATS`] names, with Excel's colors.
pub fn named_format(name: usize) -> Dxf {
    let both = |fill, font| Dxf {
        fill: Some(Some(Color::rgb(fill))),
        font_color: Some(Color::rgb(font)),
        ..Dxf::default()
    };
    let dark_red = Color::rgb(0x9C_0006);
    match name {
        0 => both(0xFF_C7CE, 0x9C_0006),
        1 => both(0xFF_EB9C, 0x9C_5700),
        2 => both(0xC6_EFCE, 0x00_6100),
        3 => Dxf {
            fill: Some(Some(Color::rgb(0xFF_C7CE))),
            ..Dxf::default()
        },
        4 => Dxf {
            font_color: Some(dark_red),
            ..Dxf::default()
        },
        _ => bordered(Some(dark_red), Dxf::default()),
    }
}

/// `format` with a thin border in `color` on every side, or none.
pub fn bordered(color: Option<Color>, format: Dxf) -> Dxf {
    let edge = color.map(|color| Edge {
        style: LineStyle::Thin,
        color: Some(color),
    });
    Dxf {
        border: edge.map(|e| Border {
            left: e,
            right: e,
            top: e,
            bottom: e,
            ..Border::default()
        }),
        ..format
    }
}

/// The color scales of the menu, by name, as Excel lists them.
pub const SCALES: [(&str, &[u32]); 12] = [
    (
        "Green - Yellow - Red Color Scale",
        &[0xF8_696B, 0xFF_EB84, 0x63_BE7B],
    ),
    (
        "Red - Yellow - Green Color Scale",
        &[0x63_BE7B, 0xFF_EB84, 0xF8_696B],
    ),
    (
        "Green - White - Red Color Scale",
        &[0xF8_696B, 0xFC_FCFF, 0x63_BE7B],
    ),
    (
        "Red - White - Green Color Scale",
        &[0x63_BE7B, 0xFC_FCFF, 0xF8_696B],
    ),
    (
        "Blue - White - Red Color Scale",
        &[0xF8_696B, 0xFC_FCFF, 0x5A_8AC6],
    ),
    (
        "Red - White - Blue Color Scale",
        &[0x5A_8AC6, 0xFC_FCFF, 0xF8_696B],
    ),
    ("White - Red Color Scale", &[0xF8_696B, 0xFC_FCFF]),
    ("Red - White Color Scale", &[0xFC_FCFF, 0xF8_696B]),
    ("Green - White Color Scale", &[0xFC_FCFF, 0x63_BE7B]),
    ("White - Green Color Scale", &[0x63_BE7B, 0xFC_FCFF]),
    ("Green - Yellow Color Scale", &[0xFF_EB84, 0x63_BE7B]),
    ("Yellow - Green Color Scale", &[0x63_BE7B, 0xFF_EB84]),
];

/// The data bars of the menu: Excel's six colors.
pub const BARS: [(&str, u32); 6] = [
    ("Blue Data Bar", 0x63_8EC6),
    ("Green Data Bar", 0x63_C384),
    ("Red Data Bar", 0xFF_555A),
    ("Orange Data Bar", 0xFF_B628),
    ("Light Blue Data Bar", 0x00_8AEF),
    ("Purple Data Bar", 0xD6_007B),
];

/// The rule of a menu's color scale: lowest to highest.
pub fn scale(colors: &[u32]) -> CondKind {
    let last = colors.len().saturating_sub(1);
    let stops = colors.iter().enumerate().map(|(i, &c)| {
        let point = match i {
            0 => Point::Min,
            i if i == last => Point::Max,
            _ => Point::Percentile("50".to_owned()),
        };
        (point, Color::rgb(c))
    });
    CondKind::Scale(stops.collect())
}

impl RuleDraft {
    pub fn new(title: &'static str, what: What, areas: Vec<CellArea>) -> RuleDraft {
        let point = |kind, value: &str, rgb| PointDraft {
            kind,
            value: value.to_owned(),
            color: Color::rgb(rgb),
        };
        RuleDraft {
            title,
            short: None,
            what,
            op: CellOp::Between,
            a: String::new(),
            b: String::new(),
            text_op: TextOp::Contains,
            text: String::new(),
            period: 0,
            top: true,
            percent: false,
            rank: "10".to_owned(),
            average: 0,
            unique: false,
            formula: String::new(),
            points: [
                point(PointKind::Lowest, "", 0xF8_696B),
                point(PointKind::Percentile, "50", 0xFF_EB84),
                point(PointKind::Highest, "", 0x63_BE7B),
            ],
            bar: BarStyle::preset(0x63_8EC6, true),
            ends: [
                point(PointKind::Automatic, "", 0),
                point(PointKind::Automatic, "", 0),
            ],
            format: named_format(0),
            areas,
            stop: false,
            list: None,
        }
    }

    /// The window on an existing rule (its formulas already written for the
    /// active cell).
    fn of(kind: &CondKind, format: Option<Dxf>, areas: Vec<CellArea>) -> RuleDraft {
        let mut d = RuleDraft::new("Edit Formatting Rule", What::Value, areas);
        if let Some(format) = format {
            d.format = format;
        }
        let point = |p: &Point, color: Color| {
            let (kind, value) = match p {
                Point::Min => (PointKind::Lowest, ""),
                Point::Max => (PointKind::Highest, ""),
                Point::AutoMin | Point::AutoMax => (PointKind::Automatic, ""),
                Point::Number(v) => (PointKind::Number, v.as_str()),
                Point::Percent(v) => (PointKind::Percent, v.as_str()),
                Point::Percentile(v) => (PointKind::Percentile, v.as_str()),
                Point::Formula(v) => (PointKind::Formula, v.as_str()),
            };
            PointDraft {
                kind,
                value: operand_shown(value),
                color,
            }
        };
        match kind {
            CondKind::Cell { op, a, b } => {
                d.op = *op;
                d.a = operand_shown(a);
                d.b = b.as_deref().map(operand_shown).unwrap_or_default();
            }
            CondKind::Text { op, text } => {
                (d.what, d.text_op, d.text) = (What::Text, *op, text.clone());
            }
            CondKind::Date(period) => {
                d.what = What::Date;
                d.period = PERIODS.iter().position(|p| p.0 == period).unwrap_or(0);
            }
            CondKind::Top { top, percent, rank } => {
                d.what = What::Top;
                (d.top, d.percent, d.rank) = (*top, *percent, rank.to_string());
            }
            CondKind::Average {
                above,
                equal,
                deviations,
            } => {
                d.what = What::Average;
                let wanted = (*above, *equal, *deviations);
                d.average = AVERAGES.iter().position(|a| a.1 == wanted).unwrap_or(0);
            }
            CondKind::Duplicate => d.what = What::Duplicate,
            CondKind::Unique => (d.what, d.unique) = (What::Duplicate, true),
            CondKind::Blanks => d.what = What::Blanks,
            CondKind::NoBlanks => d.what = What::NoBlanks,
            CondKind::Errors => d.what = What::Errors,
            CondKind::NoErrors => d.what = What::NoErrors,
            CondKind::Formula(f) => (d.what, d.formula) = (What::Formula, format!("={f}")),
            CondKind::Scale(stops) => match stops.as_slice() {
                [a, b, c] => {
                    d.what = What::ThreeColors;
                    d.points = [a, b, c].map(|(p, c)| point(p, *c));
                }
                [a, c] => {
                    d.what = What::TwoColors;
                    d.points[0] = point(&a.0, a.1);
                    d.points[2] = point(&c.0, c.1);
                }
                _ => {}
            },
            CondKind::Bar(bar) => {
                d.what = What::Bar;
                d.ends = [point(&bar.low, bar.color), point(&bar.high, bar.color)];
                d.bar = bar.clone();
            }
            CondKind::Other(_) => {}
        }
        d
    }

    /// The rule it describes, its formulas for cell `here`, or what is
    /// wrong with it.
    pub fn kind(&self, here: &str) -> Result<CondKind, String> {
        let value = |t: &str| {
            let text = operand_text(t);
            if text.is_empty() {
                Err("Type a value to compare the cells with.".to_owned())
            } else {
                Ok(text)
            }
        };
        let point = |p: &PointDraft, low: bool| -> Result<Point, String> {
            let text = operand_text(&p.value);
            if p.kind.takes_value() && text.is_empty() {
                return Err(format!("Type a value for {}.", p.kind.label()));
            }
            let number = text.parse::<f64>();
            let share = matches!(p.kind, PointKind::Percent | PointKind::Percentile);
            if share && number.is_ok_and(|n| !(0.0..=100.0).contains(&n)) {
                return Err(format!("{} must be from 0 to 100.", p.kind.label()));
            }
            Ok(match p.kind {
                PointKind::Lowest => Point::Min,
                PointKind::Highest => Point::Max,
                PointKind::Automatic if low => Point::AutoMin,
                PointKind::Automatic => Point::AutoMax,
                PointKind::Number => Point::Number(text),
                PointKind::Percent => Point::Percent(text),
                PointKind::Percentile => Point::Percentile(text),
                PointKind::Formula => Point::Formula(text),
            })
        };
        Ok(match self.what {
            What::Value => CondKind::Cell {
                op: self.op,
                a: value(&self.a)?,
                b: if self.op.two() {
                    Some(value(&self.b)?)
                } else {
                    None
                },
            },
            What::Text if self.text.is_empty() => {
                return Err("Type the text to look for.".to_owned());
            }
            // A cell's text, or what a formula makes.
            What::Text if self.text.starts_with('=') => {
                CondKind::Formula(text_formula(self.text_op, &operand_text(&self.text), here))
            }
            What::Text => CondKind::Text {
                op: self.text_op,
                text: self.text.clone(),
            },
            What::Date => {
                CondKind::Date(PERIODS.get(self.period).map_or("today", |p| p.0).to_owned())
            }
            What::Blanks => CondKind::Blanks,
            What::NoBlanks => CondKind::NoBlanks,
            What::Errors => CondKind::Errors,
            What::NoErrors => CondKind::NoErrors,
            What::Top => {
                let most = if self.percent { 100 } else { 1000 };
                let rank = self.rank.trim().parse().ok();
                let rank = rank.filter(|r| (1..=most).contains(r)).ok_or_else(|| {
                    format!("The rank must be a whole number between 1 and {most}.")
                })?;
                CondKind::Top {
                    top: self.top,
                    percent: self.percent,
                    rank,
                }
            }
            What::Average => {
                let (above, equal, deviations) =
                    AVERAGES.get(self.average).unwrap_or(&AVERAGES[0]).1;
                CondKind::Average {
                    above,
                    equal,
                    deviations,
                }
            }
            What::Duplicate if self.unique => CondKind::Unique,
            What::Duplicate => CondKind::Duplicate,
            What::Formula => {
                let formula = self.formula.trim().trim_start_matches('=').trim();
                if formula.is_empty() {
                    return Err("Type a formula that is TRUE for the cells to format.".to_owned());
                }
                CondKind::Formula(formula.to_owned())
            }
            What::TwoColors | What::ThreeColors => {
                let [low, middle, high] = &self.points;
                let mut stops = vec![(point(low, true)?, low.color)];
                if self.what == What::ThreeColors {
                    stops.push((point(middle, false)?, middle.color));
                }
                stops.push((point(high, false)?, high.color));
                CondKind::Scale(stops)
            }
            What::Bar => {
                let [low, high] = &self.ends;
                CondKind::Bar(BarStyle {
                    low: point(low, true)?,
                    high: point(high, false)?,
                    ..self.bar.clone()
                })
            }
        })
    }
}

impl GridModel {
    pub(crate) fn rule_action(&mut self, action: RuleAction) {
        match action {
            RuleAction::Quick(quick) => self.open_quick(quick),
            RuleAction::Add(kind) => self.add_rule(kind, None),
            RuleAction::New(what) => {
                let draft = RuleDraft::new("New Formatting Rule", what, self.selected_areas());
                self.open_rule(draft);
            }
            RuleAction::Manage => {
                let list = self.rule_list();
                self.dialog = Some(Dialog::Rules(Box::new(list)));
            }
            RuleAction::Clear { sheet } => self.clear_rules(sheet),
            RuleAction::Apply(draft) => self.apply_rule(*draft),
            RuleAction::ApplyList(list) => self.apply_rules(*list),
            RuleAction::NewIn(list) => {
                let mut draft =
                    RuleDraft::new("New Formatting Rule", What::Value, self.selected_areas());
                draft.list = Some((*list, None));
                self.open_rule(draft);
            }
            RuleAction::EditIn(list) => self.edit_rule(*list),
            RuleAction::BackTo(list) => self.dialog = Some(Dialog::Rules(list)),
        }
    }

    fn open_rule(&mut self, draft: RuleDraft) {
        self.dialog = Some(Dialog::Rule(Box::new(draft)));
    }

    /// The selected blocks.
    pub(crate) fn selected_areas(&self) -> Vec<CellArea> {
        let area = |r: &CellRange| CellArea {
            top: r.top,
            left: r.left,
            bottom: r.bottom,
            right: r.right,
        };
        self.selection.ranges().iter().map(area).collect()
    }

    /// Rows and columns from the active cell to the first cell of `areas`,
    /// which a rule's formulas are written for.
    fn to_anchor(&self, areas: &[CellArea]) -> (i64, i64) {
        let active = self.selection.active();
        let top = areas.iter().map(|a| a.top).min().unwrap_or(active.row);
        let left = areas.iter().map(|a| a.left).min().unwrap_or(active.col);
        (
            i64::from(top) - i64::from(active.row),
            i64::from(left) - i64::from(active.col),
        )
    }

    fn open_quick(&mut self, quick: Quick) {
        let (title, short, what) = match quick {
            Quick::Greater => (
                "Greater Than",
                "Format cells that are GREATER THAN:",
                What::Value,
            ),
            Quick::Less => ("Less Than", "Format cells that are LESS THAN:", What::Value),
            Quick::Between => ("Between", "Format cells that are BETWEEN:", What::Value),
            Quick::Equal => ("Equal To", "Format cells that are EQUAL TO:", What::Value),
            Quick::Text => (
                "Text That Contains",
                "Format cells that contain the text:",
                What::Text,
            ),
            Quick::Date => (
                "A Date Occurring",
                "Format cells that contain a date occurring:",
                What::Date,
            ),
            Quick::Duplicate => (
                "Duplicate Values",
                "Format cells that contain:",
                What::Duplicate,
            ),
            Quick::Top { top, percent } => (
                match (top, percent) {
                    (true, false) => "Top 10 Items",
                    (true, true) => "Top 10%",
                    (false, false) => "Bottom 10 Items",
                    (false, true) => "Bottom 10%",
                },
                if top {
                    "Format cells that rank in the TOP:"
                } else {
                    "Format cells that rank in the BOTTOM:"
                },
                What::Top,
            ),
            Quick::Average { above: true } => (
                "Above Average",
                "Format cells that are ABOVE AVERAGE:",
                What::Average,
            ),
            Quick::Average { above: false } => (
                "Below Average",
                "Format cells that are BELOW AVERAGE:",
                What::Average,
            ),
        };
        let mut d = RuleDraft::new(title, what, self.selected_areas());
        d.short = Some(short);
        d.op = match quick {
            Quick::Greater => CellOp::Greater,
            Quick::Less => CellOp::Less,
            Quick::Equal => CellOp::Equal,
            _ => CellOp::Between,
        };
        if let Quick::Top { top, percent } = quick {
            (d.top, d.percent) = (top, percent);
        }
        if let Quick::Average { above } = quick {
            d.average = usize::from(!above);
        }
        self.open_rule(d);
    }

    /// The rule `kind` describes for the selection, first of the sheet's.
    fn add_rule(&mut self, kind: CondKind, format: Option<Dxf>) {
        let areas = self.selected_areas();
        let dxf = format.map(|f| self.workbook.engine_mut().add_dxf(f));
        let rule = CondRule::new(areas, kind, dxf);
        let mut rules = self.sheet_rules();
        rules.insert(0, rule);
        self.set_rules(rules);
    }

    fn sheet_rules(&self) -> Vec<CondRule> {
        let conds = self.workbook.engine().cond_formats(self.sheet);
        conds.map(|c| c.rules.clone()).unwrap_or_default()
    }

    fn set_rules(&mut self, rules: Vec<CondRule>) {
        let conds = CondFormats { rules };
        self.run_or_refuse(Box::new(SetCondFormats::new(self.sheet, LABEL, conds)));
    }

    fn clear_rules(&mut self, sheet: bool) {
        let Some(conds) = self.workbook.engine().cond_formats(self.sheet) else {
            return;
        };
        let left = if sheet {
            Vec::new()
        } else {
            conds.without(&self.selected_areas()).rules
        };
        if left != conds.rules {
            self.set_rules(left);
        }
    }

    /// Whether a rule's formulas can be read, for the cell they are for.
    fn check_rule(&self, kind: &CondKind, areas: &[CellArea]) -> bool {
        let row = areas.iter().map(|a| a.top).min().unwrap_or(1);
        let col = areas.iter().map(|a| a.left).min().unwrap_or(1);
        let engine = self.workbook.engine();
        kind.formulas().iter().all(|f| {
            let error = engine.formula_error(self.sheet, row, col, &format!("={f}"));
            error.is_none()
        })
    }

    fn apply_rule(&mut self, draft: RuleDraft) {
        let active = self.selection.active();
        let here = format!("{}{}", fs_calc::column_letters(active.col), active.row);
        let kind = match draft.kind(&here) {
            Ok(kind) => kind.moved(self.to_anchor(&draft.areas)),
            Err(why) => {
                self.refuse(&why);
                return self.open_rule(draft);
            }
        };
        if !self.check_rule(&kind, &draft.areas) {
            self.alerts.push_back(Alert::FormulaProblem);
            return self.open_rule(draft);
        }
        let format = draft.what.formats().then(|| draft.format.clone());
        let Some((mut list, at)) = draft.list else {
            return self.add_rule(kind, format);
        };
        let mut row = RuleRow {
            rule: CondRule::new(draft.areas, kind, None),
            new_format: format.is_some(),
            format,
            applies: String::new(),
            stop: draft.stop,
            selected: true,
        };
        match at.and_then(|i| list.rows.get_mut(i)) {
            Some(old) => {
                row.applies.clone_from(&old.applies);
                row.selected = old.selected;
                *old = row;
            }
            None => {
                row.applies = applies_text(row.rule.areas());
                list.rows.insert(0, row);
                list.at = 0;
            }
        }
        self.dialog = Some(Dialog::Rules(Box::new(list)));
    }

    /// The rules manager for the sheet.
    fn rule_list(&self) -> RuleList {
        let engine = self.workbook.engine();
        let selected = self.selected_areas();
        let rows: Vec<RuleRow> = self
            .sheet_rules()
            .into_iter()
            .map(|rule| {
                let touches = CondFormats {
                    rules: vec![rule.clone()],
                };
                RuleRow {
                    format: rule.dxf().and_then(|i| engine.dxf(i)),
                    new_format: false,
                    applies: applies_text(rule.areas()),
                    stop: rule.stop(),
                    selected: selected.iter().any(|a| touches.touches(a)),
                    rule,
                }
            })
            .collect();
        let whole_sheet = !rows.iter().any(|r| r.selected);
        let mut list = RuleList {
            rows,
            at: 0,
            whole_sheet,
        };
        list.at = list.shown().first().copied().unwrap_or(0);
        list
    }

    fn edit_rule(&mut self, list: RuleList) {
        let Some(row) = list.rows.get(list.at) else {
            return self.dialog = Some(Dialog::Rules(Box::new(list)));
        };
        if !row.rule.editable() {
            self.refuse(
                "This rule can't be edited here yet. It stays in the file as it is; you can move or delete it.",
            );
            return self.dialog = Some(Dialog::Rules(Box::new(list)));
        }
        let areas = row.rule.areas().to_vec();
        let (rows, cols) = self.to_anchor(&areas);
        let kind = row.rule.kind().moved((-rows, -cols));
        let mut draft = RuleDraft::of(&kind, row.format.clone(), areas);
        draft.stop = row.stop;
        let at = list.at;
        draft.list = Some((list, Some(at)));
        self.open_rule(draft);
    }

    fn apply_rules(&mut self, list: RuleList) {
        let mut areas = Vec::with_capacity(list.rows.len());
        for row in &list.rows {
            let Some(cells) = parse_applies(&row.applies) else {
                self.alerts.push_back(Alert::InvalidReference);
                return self.dialog = Some(Dialog::Rules(Box::new(list)));
            };
            areas.push(cells);
        }
        let mut rules = Vec::with_capacity(list.rows.len());
        for (row, cells) in list.rows.into_iter().zip(areas) {
            let mut rule = row.rule;
            if row.new_format
                && let Some(format) = row.format
            {
                let dxf = self.workbook.engine_mut().add_dxf(format);
                rule = rule.with_dxf(dxf);
            }
            if rule.areas() != cells {
                rule = rule.on_areas(cells);
            }
            rules.push(rule.with_stop(row.stop));
        }
        if rules != self.sheet_rules() {
            self.set_rules(rules);
        }
    }

    /// What the windows show `color` as.
    pub fn shown_color(&self, color: Color) -> Option<u32> {
        self.workbook.engine().color_rgb(color)
    }
}

/// Cells as the manager's Applies to shows them: `=$A$1:$B$9,$D$1`.
pub fn applies_text(areas: &[CellArea]) -> String {
    let parts: Vec<String> = areas
        .iter()
        .map(|a| {
            let at = |row: u32, col: u32| format!("${}${row}", fs_calc::column_letters(col));
            let (first, last) = (at(a.top, a.left), at(a.bottom, a.right));
            if first == last {
                first
            } else {
                format!("{first}:{last}")
            }
        })
        .collect();
    format!("={}", parts.join(","))
}

/// The cells typed there (whole columns and rows too); `None` when some
/// can't be read.
pub fn parse_applies(text: &str) -> Option<Vec<CellArea>> {
    let text = text.trim().trim_start_matches('=').replace('$', "");
    let parts: Vec<&str> = text
        .split([',', ';'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let areas = fs_calc::cond::parse_areas(&parts.join(" "));
    (!parts.is_empty() && areas.len() == parts.len()).then_some(areas)
}

/// Where a bar's axis may be, by name.
pub const AXES: [(&str, AxisPlace); 3] = [
    ("Automatic", AxisPlace::Automatic),
    ("Cell midpoint", AxisPlace::Middle),
    ("None", AxisPlace::None),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::DataAction;
    use crate::editing::Input;
    use fs_core::{CellRef, RulesLeft, Workbook};

    fn model(values: &[&str]) -> GridModel {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (row, v) in (1..).zip(values) {
            assert_eq!(wb.set_input(0, row, 1, v), Ok(()));
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, |_, text| text.chars().count() as f64 * 8.0);
        m.resize(1000.0, 600.0);
        m
    }

    fn act(m: &mut GridModel, action: RuleAction) {
        m.input(Input::Data(DataAction::Rules(action)));
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn select(m: &mut GridModel, a1: &str, active: (u32, u32)) {
        let range = CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"));
        let (row, col) = active;
        m.selection.select_range(range, CellRef { row, col });
    }

    fn draft(m: &mut GridModel) -> RuleDraft {
        match m.dialog.take() {
            Some(Dialog::Rule(d)) => *d,
            other => panic!("no rule window: {other:?}"),
        }
    }

    fn list(m: &mut GridModel) -> RuleList {
        match m.dialog.take() {
            Some(Dialog::Rules(l)) => *l,
            other => panic!("no manager: {other:?}"),
        }
    }

    fn see(m: &GridModel) -> Vec<String> {
        let rules = m.sheet_rules();
        rules
            .iter()
            .map(|r| format!("{} {}", applies_text(r.areas()), r.kind().title()))
            .collect()
    }

    /// The rows of column A that are filled.
    fn filled(m: &mut GridModel) -> Vec<u32> {
        m.scene();
        let engine = m.workbook.engine();
        let fill = |r: &u32| engine.cond_look(0, *r, 1).is_some_and(|l| l.fill.is_some());
        (1..=9).filter(fill).collect()
    }

    #[test]
    fn a_quick_rule_formats_the_selection() {
        let mut m = model(&["1", "5", "9", "text"]);
        select(&mut m, "A1:A4", (1, 1));
        act(&mut m, RuleAction::Quick(Quick::Greater));
        let mut d = draft(&mut m);
        assert_eq!(d.title, "Greater Than");
        // Nothing typed: it says so and stays open.
        act(&mut m, RuleAction::Apply(Box::new(d)));
        assert!(matches!(m.alerts.pop_front(), Some(Alert::Refused(_))));
        d = draft(&mut m);
        d.a = "4".to_owned();
        act(&mut m, RuleAction::Apply(Box::new(d)));
        assert_eq!(see(&m), ["=$A$1:$A$4 Cell Value > 4"]);
        // A text is above every number, as in Excel.
        assert_eq!(filled(&mut m), [2, 3, 4]);
        m.undo();
        assert!(filled(&mut m).is_empty());
        m.redo();
        assert_eq!(filled(&mut m), [2, 3, 4]);
        select(&mut m, "A3", (3, 1));
        act(&mut m, RuleAction::Clear { sheet: false });
        assert_eq!(see(&m), ["=$A$1:$A$2,$A$4 Cell Value > 4"]);
        act(&mut m, RuleAction::Clear { sheet: true });
        assert!(see(&m).is_empty());
    }

    #[test]
    fn formulas_are_typed_for_the_active_cell() {
        let mut m = model(&["3", "1", "4", "1", "5"]);
        // Selected from the bottom up.
        select(&mut m, "A2:A5", (5, 1));
        act(&mut m, RuleAction::New(What::Formula));
        let mut d = draft(&mut m);
        d.formula = "=A5>A4".to_owned();
        act(&mut m, RuleAction::Apply(Box::new(d)));
        assert_eq!(see(&m), ["=$A$2:$A$5 Formula: =A2>A1"]);
        assert_eq!(filled(&mut m), [3, 5]);
        act(&mut m, RuleAction::New(What::Formula));
        let mut d = draft(&mut m);
        d.formula = "=A5>".to_owned();
        act(&mut m, RuleAction::Apply(Box::new(d)));
        assert_eq!(m.alerts.pop_front(), Some(Alert::FormulaProblem));
        assert_eq!(draft(&mut m).formula, "=A5>");
        // The manager shows it for the active cell again.
        act(&mut m, RuleAction::Manage);
        let l = list(&mut m);
        act(&mut m, RuleAction::EditIn(Box::new(l)));
        assert_eq!(draft(&mut m).formula, "=A5>A4");
    }

    #[test]
    fn the_manager_edits_reorders_and_deletes_in_one_step() {
        let mut m = model(&["1", "5", "9"]);
        select(&mut m, "A1:A3", (1, 1));
        for (a, quick) in [("2", Quick::Greater), ("6", Quick::Less)] {
            act(&mut m, RuleAction::Quick(quick));
            let mut d = draft(&mut m);
            d.a = a.to_owned();
            act(&mut m, RuleAction::Apply(Box::new(d)));
        }
        act(&mut m, RuleAction::Add(scale(SCALES[0].1)));
        let before = see(&m);
        assert_eq!(before.len(), 3);
        act(&mut m, RuleAction::Manage);
        let mut l = list(&mut m);
        assert!(!l.whole_sheet);
        l.delete();
        l.shift(false);
        l.rows[0].applies = "=$A$2:$A$3,$C:$C".to_owned();
        l.rows[0].stop = true;
        // Edit the other rule: a window over the manager.
        l.at = 1;
        act(&mut m, RuleAction::EditIn(Box::new(l)));
        let mut d = draft(&mut m);
        assert_eq!((d.title, d.a.as_str()), ("Edit Formatting Rule", "6"));
        d.a = "7".to_owned();
        d.format = named_format(1);
        act(&mut m, RuleAction::Apply(Box::new(d)));
        assert_eq!(see(&m), before, "nothing changes until OK");
        let mut l = list(&mut m);
        l.rows[1].applies = "nonsense".to_owned();
        act(&mut m, RuleAction::ApplyList(Box::new(l)));
        assert_eq!(m.alerts.pop_front(), Some(Alert::InvalidReference));
        let mut l = list(&mut m);
        l.rows[1].applies = "A1:A3".to_owned();
        act(&mut m, RuleAction::ApplyList(Box::new(l)));
        assert_eq!(
            see(&m),
            [
                "=$A$2:$A$3,$C$1:$C$1048576 Cell Value > 2",
                "=$A$1:$A$3 Cell Value < 7"
            ]
        );
        assert!(m.sheet_rules()[0].stop());
        m.undo();
        assert_eq!(see(&m), before, "one undo step");
    }

    #[test]
    fn a_long_column_is_read_on_the_worker_without_drawing_in_a_loop() {
        let wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        let mut m = GridModel::new(wb, 0, |_, text| text.chars().count() as f64 * 8.0);
        m.resize(1000.0, 600.0);
        for row in [1, 60_000] {
            assert_eq!(m.workbook.set_input(0, row, 1, &row.to_string()), Ok(()));
        }
        m.workbook.recalculate();
        select(&mut m, "A1:A60000", (1, 1));
        act(&mut m, RuleAction::Add(scale(SCALES[0].1)));
        m.scene();
        assert_eq!(m.rules_left, RulesLeft::All);
        m.go_on_with_rules();
        let Some(job) = m.take_job() else {
            panic!("no job");
        };
        m.scene();
        assert_eq!(m.rules_left, RulesLeft::Nothing, "it waits for the worker");
        m.finish_recalc(job.run());
        m.scene();
        assert_eq!(m.rules_left, RulesLeft::Nothing);
        assert!(m.workbook.engine().cond_look(0, 1, 1).is_some());
    }

    #[test]
    fn every_kind_comes_back_from_its_window() {
        let cell = |op, a: &str, b: Option<&str>| CondKind::Cell {
            op,
            a: a.to_owned(),
            b: b.map(str::to_owned),
        };
        let average = |i: usize| {
            let (above, equal, deviations) = AVERAGES[i].1;
            CondKind::Average {
                above,
                equal,
                deviations,
            }
        };
        for kind in [
            cell(CellOp::Between, "1.5", Some("$B$1")),
            cell(CellOp::Equal, "\"two words\"", None),
            cell(CellOp::Equal, "\"5\"", None),
            cell(CellOp::NotEqual, "TRUE", None),
            CondKind::Text {
                op: TextOp::Ends,
                text: "a b".to_owned(),
            },
            CondKind::Date("lastWeek".to_owned()),
            CondKind::Top {
                top: false,
                percent: true,
                rank: 5,
            },
            average(3),
            average(8),
            CondKind::Duplicate,
            CondKind::Unique,
            CondKind::Blanks,
            CondKind::NoBlanks,
            CondKind::Errors,
            CondKind::NoErrors,
            CondKind::Formula("A1>SUM(B1:B2)".to_owned()),
            scale(SCALES[0].1),
            scale(SCALES[7].1),
            CondKind::Bar(BarStyle::preset(0x63_8EC6, false)),
        ] {
            let d = RuleDraft::of(&kind, None, Vec::new());
            assert_eq!(d.kind("A1"), Ok(kind));
        }
    }
}
