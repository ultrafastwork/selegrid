//! Charts: where their data comes from, and what that data is now.
//!
//! A chart of the file is held as its own XML, cut into elements, with the
//! references to cells taken out ([`Link`]): they follow inserted and
//! deleted lines, cut cells and renamed sheets like formulas do, and the
//! rest of the XML survives as it was written, whatever is in it. `fs-io`
//! reads and writes the XML and says what it describes ([`Spec`]); the
//! values ([`Points`]) are read from the cells here, some at a time, so a
//! chart over 100,000 cells doesn't stop anything.
//!
//! What Excel does with hidden, blank, text and error cells, and with
//! references whose cells are gone, was asked of the installed Excel.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use ironcalc::base::types::{Cell, FormulaValue, SpillValue, Workbook};

use crate::drawing::{Drawn, next_id};
use crate::style::{StyleBook, ThemeColors};
use crate::{CellArea, IronCalcEngine, MAX_COLS, MAX_ROWS, formula_references, to_u32};

// ----- The XML -------------------------------------------------------------

/// A piece of a chart's XML.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// Text, comments and anything else between tags, as written.
    Text(String),
    Element(Element),
    /// One of the chart's [`Link`]s, by place.
    Link(usize),
}

/// An element, its tags as they were written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    /// `<c:ser>`, or `<c:idx val="0"/>`.
    pub open: String,
    /// `</c:ser>`; empty when the opening tag closes it.
    pub close: String,
    /// Its name without a prefix.
    pub name: String,
    pub children: Vec<Node>,
}

/// What a series or title takes from the cells of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// A name: a series', the title.
    Name,
    /// Categories, or a scatter chart's X.
    Categories,
    Values,
    /// A reference in something we don't know: only its text follows.
    Text,
}

/// A reference to cells in a chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// `Sheet1!$A$2:$A$7`, as a formula without `=`.
    pub formula: Arc<str>,
    pub used: Use,
    /// The element holding it has more after the values (`extLst`), so it
    /// stays the kind it was: `strRef`, `numRef` or `multiLvlStrRef`.
    pub open: Option<Arc<str>>,
    /// The values saved in the file, for cells we can't read (another
    /// workbook's, a name that calculates).
    pub saved: Option<Arc<Points>>,
}

/// A chart over the cells. Cheap to copy.
#[derive(Debug, Clone)]
pub struct Chart {
    /// Its own in this run of the app: another one after every change.
    pub version: u64,
    /// What comes before the root element, the root, and what comes after.
    pub xml: Arc<(String, Element, String)>,
    pub links: Arc<[Link]>,
    /// What it describes.
    pub spec: Arc<Spec>,
    /// The part of the opened file it comes from, whose styles and images
    /// it keeps.
    pub part: Option<Arc<str>>,
}

impl PartialEq for Chart {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
    }
}

impl Chart {
    pub fn new(
        xml: (String, Element, String),
        links: Vec<Link>,
        spec: Spec,
        part: Option<Arc<str>>,
    ) -> Chart {
        Chart {
            version: next_id(),
            xml: Arc::new(xml),
            links: links.into(),
            spec: Arc::new(spec),
            part,
        }
    }

    /// Without the values the file repeats of cells we read ourselves.
    pub fn without_saved(
        mut self,
        sheets: &[String],
        names: &[(String, Option<u32>, String)],
    ) -> Chart {
        let mut links = self.links.to_vec();
        for link in &mut links {
            if target_of(&link.formula, sheets, names) != Target::Elsewhere {
                link.saved = None;
            }
        }
        self.links = links.into();
        self
    }

    /// Stands for a chart whose part stays as it is in the file: `what` it
    /// is.
    pub fn placeholder(what: &'static str) -> Chart {
        let spec = Spec {
            unknown: Some(what),
            ..Spec::default()
        };
        Chart::new(Default::default(), Vec::new(), spec, None)
    }

    /// Its references after `f`; `None` when none changes.
    fn relinked(&self, f: &dyn Fn(&str) -> String) -> Option<Chart> {
        let mut changed = false;
        let links: Vec<Link> = self
            .links
            .iter()
            .map(|link| {
                let formula = f(&link.formula);
                if *formula == *link.formula {
                    return link.clone();
                }
                changed = true;
                Link {
                    formula: formula.into(),
                    ..link.clone()
                }
            })
            .collect();
        changed.then(|| Chart {
            version: next_id(),
            links: links.into(),
            ..self.clone()
        })
    }
}

// ----- What it describes ---------------------------------------------------

/// A color. Grays made of the theme's text and background colors turn with
/// dark mode; a color someone chose stays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub rgb: u32,
    /// From the theme's text or background color.
    pub neutral: bool,
    /// 0 (clear) to 1.
    pub alpha: f32,
}

impl Ink {
    pub const fn rgb(rgb: u32) -> Ink {
        Ink {
            rgb,
            neutral: false,
            alpha: 1.0,
        }
    }

    pub const fn neutral(rgb: u32) -> Ink {
        Ink {
            rgb,
            neutral: true,
            alpha: 1.0,
        }
    }
}

/// A fill: what the file says, if it says.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Paint {
    /// Nothing said: the chart's style decides.
    #[default]
    Auto,
    None,
    Solid(Ink),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dash {
    #[default]
    Solid,
    Dot,
    Dash,
    LongDash,
    DashDot,
}

/// A line around or along something.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stroke {
    pub paint: Paint,
    /// Points.
    pub width: Option<f64>,
    pub dash: Dash,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub fill: Paint,
    pub line: Stroke,
}

/// How text is written; parts not said come from what it is in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    /// Points.
    pub size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub ink: Option<Ink>,
    /// `None`: the theme's body font.
    pub font: Option<Arc<str>>,
    /// Clockwise degrees; `None`: as it fits.
    pub turn: Option<f64>,
}

impl TextStyle {
    /// With what it doesn't say taken from `outer`.
    pub fn over(&self, outer: &TextStyle) -> TextStyle {
        TextStyle {
            size: self.size.or(outer.size),
            bold: self.bold.or(outer.bold),
            italic: self.italic.or(outer.italic),
            ink: self.ink.or(outer.ink),
            font: self.font.clone().or_else(|| outer.font.clone()),
            turn: self.turn,
        }
    }
}

/// Where something was put by hand: left, top, width, height as shares of
/// the chart.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Layout {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    /// For the plot area: the box of the axes, not of their labels too.
    pub inner: bool,
}

/// Where a text or values come from.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Source {
    #[default]
    None,
    /// By place in [`Chart::links`].
    Link(usize),
    /// Typed in.
    Text(Arc<str>),
    Values(Arc<Points>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Title {
    /// `None`: the name of the only series, or Excel's `Chart Title`.
    pub text: Source,
    pub style: TextStyle,
    pub look: Look,
    /// Over the plot, which keeps its size.
    pub overlay: bool,
    pub layout: Option<Layout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    Left,
    Top,
    #[default]
    Right,
    Bottom,
    /// The corner.
    TopRight,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Legend {
    pub side: Side,
    pub overlay: bool,
    pub style: TextStyle,
    pub look: Look,
    pub layout: Option<Layout>,
    /// Entries deleted by hand, by place.
    pub without: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Column,
    Bar,
    Line,
    Pie,
    Scatter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Grouping {
    /// Side by side; lines as they are.
    #[default]
    Plain,
    Stacked,
    /// Stacked to 100%.
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Circle,
    Square,
    Diamond,
    Triangle,
    X,
    Star,
    Plus,
    Dash,
    Dot,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Marker {
    /// `None`: Excel picks; `Some(None)`: no marker.
    pub symbol: Option<Option<Symbol>>,
    /// Points.
    pub size: Option<f64>,
    pub look: Look,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LabelPlace {
    #[default]
    Auto,
    Center,
    InsideEnd,
    InsideBase,
    OutsideEnd,
    Above,
    Below,
    Left,
    Right,
}

/// Data labels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Labels {
    pub value: bool,
    pub category: bool,
    pub series: bool,
    pub percent: bool,
    pub place: LabelPlace,
    /// A number format of their own.
    pub code: Option<Arc<str>>,
    pub separator: Option<Arc<str>>,
    pub style: TextStyle,
    /// Single points without a label.
    pub without: Vec<u32>,
}

impl Labels {
    pub fn any(&self) -> bool {
        self.value || self.category || self.series || self.percent
    }
}

/// What one point of a series looks like, when not like the others.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointLook {
    pub at: u32,
    pub look: Look,
    pub marker: Option<Marker>,
    /// How far a pie slice is pulled out, percent.
    pub out: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Series {
    /// Its number, for the colors Excel picks; no other series has it.
    pub index: u32,
    /// Its place among the chart's series.
    pub order: u32,
    pub name: Source,
    /// Categories, or X.
    pub cats: Source,
    pub vals: Source,
    pub look: Look,
    pub marker: Marker,
    pub points: Vec<PointLook>,
    pub labels: Labels,
    pub smooth: bool,
    /// Negative columns turn white.
    pub invert: bool,
    pub out: f64,
}

/// Series drawn the same way on the same axes.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub grouping: Grouping,
    /// Every point in its own color (a single series; pies).
    pub vary: bool,
    /// Between the categories' bars and between bars, percent of a bar.
    pub gap: f64,
    pub overlap: f64,
    /// Lines with markers where they don't say.
    pub markers: bool,
    /// Scatter points joined where they don't say.
    pub joined: bool,
    /// Where a pie starts, degrees from the top.
    pub start: f64,
    pub series: Vec<Series>,
    /// The ids of its axes.
    pub axes: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ticks {
    #[default]
    None,
    In,
    Out,
    Cross,
}

/// Where an axis' labels are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisLabels {
    #[default]
    NextTo,
    Low,
    High,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisKind {
    /// Categories; `true`: dates count as days where the cells hold dates.
    Category(bool),
    /// Days along the axis.
    Date,
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Crossing {
    /// At zero, or the end nearest to it.
    #[default]
    Auto,
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Days,
    Months,
    Years,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    pub id: u32,
    pub kind: AxisKind,
    pub deleted: bool,
    /// Where the file has it: an axis on the right or at the top is the
    /// second one.
    pub side: Side,
    pub reversed: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub major: Option<f64>,
    pub log: Option<f64>,
    pub title: Option<Title>,
    /// The lines across the plot, if any.
    pub grid: Option<Stroke>,
    pub minor_grid: Option<Stroke>,
    /// A number format of its own (not the cells').
    pub code: Option<Arc<str>>,
    pub ticks: Ticks,
    pub labels: AxisLabels,
    pub look: Look,
    pub style: TextStyle,
    /// The axis this one crosses, and where on it.
    pub crosses: Crossing,
    pub crosses_at: Option<f64>,
    pub other: u32,
    /// A value axis: columns stand between the ticks, not on them.
    pub between: bool,
    /// Every how many categories get a label or a tick.
    pub label_skip: Option<u32>,
    pub tick_skip: Option<u32>,
    pub base: Option<Unit>,
    pub major_unit: Option<Unit>,
    /// Values are shown divided by this (thousands, millions).
    pub divide: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blanks {
    #[default]
    Gap,
    Zero,
    Span,
}

/// What a chart takes from the workbook's theme.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartTheme {
    pub colors: ThemeColors,
    /// The body font.
    pub font: Option<Arc<str>>,
}

impl ChartTheme {
    /// Of a workbook with these styles.
    pub fn of(styles: &StyleBook) -> ChartTheme {
        let font = styles.theme_xml.as_ref().and_then(|xml| body_font(xml));
        ChartTheme {
            colors: styles.theme.clone(),
            font: font.map(Arc::from),
        }
    }
}

/// The Latin typeface of a theme's body font.
fn body_font(theme: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(theme).ok()?;
    let minor = &text[text.find("minorFont>")?..];
    let latin = &minor[minor.find("latin ")?..];
    let tag = &latin[..latin.find('>')?];
    let name = tag.split("typeface=\"").nth(1)?.split('"').next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// What a chart's XML describes, as far as we draw it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spec {
    /// What it is, when it has something we don't draw: `Radar chart`.
    pub unknown: Option<&'static str>,
    pub title: Option<Title>,
    pub groups: Vec<Group>,
    pub axes: Vec<Axis>,
    pub legend: Option<Legend>,
    pub plot: Look,
    pub plot_layout: Option<Layout>,
    pub area: Look,
    pub style: TextStyle,
    pub rounded: bool,
    pub blanks: Blanks,
    /// `#N/A` is a gap like a blank, not a line drawn through.
    pub na_is_blank: bool,
    /// Hidden rows and columns are left out.
    pub visible_only: bool,
    pub theme: ChartTheme,
    /// Written without looks (by other programs): Excel's older style.
    pub plain: bool,
}

impl Spec {
    pub fn series(&self) -> impl Iterator<Item = &Series> {
        self.groups.iter().flat_map(|g| &g.series)
    }
}

// ----- Values --------------------------------------------------------------

/// What the cells of a link hold.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Points {
    /// One for each cell: NaN for blanks and `#N/A`, 0 for text and other
    /// errors, 1 and 0 for TRUE and FALSE.
    pub numbers: Vec<f64>,
    /// The cells holding something else than a number: place and text,
    /// sorted.
    pub texts: Vec<(u32, Arc<str>)>,
    /// The number format of the first cell.
    pub code: Arc<str>,
    /// Further levels of categories, the one next to these first.
    pub levels: Vec<Points>,
    /// It points at cells, and every one of them is hidden.
    pub hidden: bool,
    /// The cells are gone (`#REF!`).
    pub broken: bool,
}

impl Points {
    pub fn len(&self) -> usize {
        self.numbers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty()
    }

    pub fn text(&self, at: usize) -> Option<&Arc<str>> {
        let at = u32::try_from(at).ok()?;
        let i = self.texts.binary_search_by_key(&at, |t| t.0).ok()?;
        Some(&self.texts[i].1)
    }

    /// Nothing but numbers and blanks.
    pub fn all_numbers(&self) -> bool {
        self.texts.is_empty()
    }

    /// A value that isn't there because it is `#N/A`.
    pub fn is_na(&self, at: usize) -> bool {
        self.numbers.get(at).is_some_and(|n| n.is_nan()) && self.text(at).is_some()
    }

    /// The text of the cells together, as a name of several cells reads.
    pub fn joined(&self, format: &dyn Fn(&str, f64) -> String) -> String {
        let mut out: Vec<String> = Vec::new();
        for (i, n) in self.numbers.iter().enumerate() {
            match self.text(i) {
                Some(t) => out.push(t.to_string()),
                None if n.is_nan() => {}
                None => out.push(format(&self.code, *n)),
            }
        }
        out.join(" ")
    }

    fn broken(used: Use) -> Points {
        let mut points = Points {
            numbers: vec![1.0],
            code: "General".into(),
            broken: true,
            ..Points::default()
        };
        if used != Use::Values {
            points.numbers[0] = 0.0;
            points.texts.push((0, "#REF!".into()));
        }
        points
    }
}

/// What a link points at.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Cells of sheets (by place), in order.
    Cells(Vec<(u32, CellArea)>),
    /// `#REF!`.
    Broken,
    /// Something we can't read: another workbook, a name that calculates.
    Elsewhere,
}

/// The cells `formula` (`Sheet1!$A$2:$A$7`, several in brackets, or a name)
/// points at, in a workbook with these sheets and names.
pub fn target_of(
    formula: &str,
    sheets: &[String],
    names: &[(String, Option<u32>, String)],
) -> Target {
    resolve(formula, sheets, names, 0)
}

fn resolve(
    formula: &str,
    sheets: &[String],
    names: &[(String, Option<u32>, String)],
    depth: usize,
) -> Target {
    let text = formula.trim().trim_start_matches('=');
    if text.contains("#REF!") {
        return Target::Broken;
    }
    let inner = text
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or(text);
    let refs = formula_references(&format!("={inner}"));
    // Nothing but references and commas.
    let chars: Vec<char> = format!("={inner}").chars().collect();
    let mut at = 1;
    let mut plain = !refs.is_empty();
    for r in &refs {
        let between = chars.get(at..r.start).unwrap_or_default();
        plain &= between.iter().all(|c| c.is_whitespace() || *c == ',');
        at = r.end;
    }
    plain &= chars
        .get(at..)
        .is_some_and(|rest| rest.iter().all(|c| c.is_whitespace()));
    if plain {
        let cells: Option<Vec<(u32, CellArea)>> = refs
            .iter()
            .map(|r| {
                let on = r.sheet.as_deref()?;
                let sheet = sheets.iter().position(|s| s.eq_ignore_ascii_case(on))?;
                Some((u32::try_from(sheet).ok()?, r.area))
            })
            .collect();
        return cells.map_or(Target::Elsewhere, Target::Cells);
    }
    if depth > 4 {
        return Target::Elsewhere;
    }
    let (on, name) = match text.rsplit_once('!') {
        Some((on, name)) => (Some(on.trim_matches('\'').replace("''", "'")), name),
        None => (None, text),
    };
    let scope = on.as_deref().and_then(|on| {
        sheets
            .iter()
            .position(|s| s.eq_ignore_ascii_case(on))
            .and_then(|i| u32::try_from(i).ok())
    });
    let named = |scope: Option<u32>| {
        names
            .iter()
            .find(|(n, s, _)| *s == scope && n.eq_ignore_ascii_case(name))
    };
    // `[0]!Name` and `Book.xlsx!Name` are this workbook's names.
    let found = scope.and_then(|s| named(Some(s))).or_else(|| named(None));
    match found {
        Some((_, _, formula)) => resolve(formula, sheets, names, depth + 1),
        None => Target::Elsewhere,
    }
}

/// How the cells of an area line up.
#[derive(Debug, Clone, PartialEq)]
enum Shape {
    /// One after the other, row by row.
    Flat,
    /// Levels of categories next to each other: the last column is the one
    /// at the axis.
    Columns,
    /// The last row is.
    Rows,
}

#[derive(Debug, Clone)]
struct LinkReading {
    target: Target,
    shape: Shape,
    out: Points,
    seen: u64,
}

/// The values of a chart being read: some cells at a time.
#[derive(Debug, Clone)]
pub struct Reading {
    links: Vec<LinkReading>,
    visible_only: bool,
    /// By sheet: hidden rows and columns.
    hidden: HashMap<u32, (Vec<u32>, Vec<u32>)>,
    /// Link, area, cell.
    at: (usize, usize, u64),
    started: bool,
}

/// Cells read between looks at the clock.
const SLICE: u64 = 512;

impl Reading {
    /// What the links of `chart` hold, to be read by
    /// [`crate::Engine::read_chart`].
    pub fn new(
        chart: &Chart,
        sheets: &[String],
        names: &[(String, Option<u32>, String)],
    ) -> Reading {
        let targets: Vec<Target> = chart
            .links
            .iter()
            .map(|l| target_of(&l.formula, sheets, names))
            .collect();
        let sideways = |t: &Target| match t {
            Target::Cells(areas) => areas
                .first()
                .is_some_and(|(_, a)| a.top == a.bottom && a.left < a.right),
            _ => false,
        };
        let links = chart.links.iter().zip(&targets).enumerate();
        let links = links
            .map(|(i, (link, target))| {
                let block = match target {
                    Target::Cells(areas) => {
                        areas.len() == 1 && {
                            let a = areas[0].1;
                            a.top < a.bottom && a.left < a.right
                        }
                    }
                    _ => false,
                };
                let shape = if link.used == Use::Categories && block {
                    // Its values lie the same way.
                    let mate = (i..chart.links.len()).find(|&j| chart.links[j].used == Use::Values);
                    if mate.is_some_and(|j| sideways(&targets[j])) {
                        Shape::Rows
                    } else {
                        Shape::Columns
                    }
                } else {
                    Shape::Flat
                };
                LinkReading {
                    target: target.clone(),
                    shape,
                    out: Points {
                        code: "General".into(),
                        ..Points::default()
                    },
                    seen: 0,
                }
            })
            .collect();
        Reading {
            links,
            visible_only: chart.spec.visible_only,
            hidden: HashMap::new(),
            at: (0, 0, 0),
            started: false,
        }
    }

    /// How many cells it points at.
    pub fn cells(&self) -> u64 {
        let of = |t: &Target| match t {
            Target::Cells(areas) => areas.iter().map(|(_, a)| size(a)).sum(),
            _ => 0,
        };
        self.links.iter().map(|l| of(&l.target)).sum()
    }

    /// What was read, for `chart`.
    pub fn finish(self, chart: &Chart) -> Vec<Arc<Points>> {
        self.links
            .into_iter()
            .zip(chart.links.iter())
            .map(|(read, link)| match read.target {
                Target::Broken => Arc::new(Points::broken(link.used)),
                Target::Elsewhere => link.saved.clone().unwrap_or_default(),
                Target::Cells(_) => {
                    let mut out = read.out;
                    out.hidden = out.is_empty() && read.seen > 0;
                    Arc::new(out)
                }
            })
            .collect()
    }

    /// Reads cells until `until`; whether it got through them.
    fn read(&mut self, from: &Cells<'_>, until: Option<Instant>) -> bool {
        if !self.started {
            self.start(from);
        }
        let mut count = 0;
        while let Some(link) = self.links.get_mut(self.at.0) {
            let Target::Cells(areas) = &link.target else {
                self.at = (self.at.0 + 1, 0, 0);
                continue;
            };
            let Some(&(sheet, area)) = areas.get(self.at.1) else {
                self.at = (self.at.0 + 1, 0, 0);
                continue;
            };
            let none = (Vec::new(), Vec::new());
            let (rows, cols) = self.hidden.get(&sheet).unwrap_or(&none);
            let wide = u64::from(area.right - area.left + 1);
            let all = size(&area);
            let data = from.workbook.worksheet(sheet).map(|w| &w.sheet_data).ok();
            while self.at.2 < all {
                let n = self.at.2;
                self.at.2 += 1;
                count += 1;
                link.seen += 1;
                let row = area.top + u32::try_from(n / wide).unwrap_or(0);
                let col = area.left + u32::try_from(n % wide).unwrap_or(0);
                if rows.binary_search(&row).is_err() && cols.binary_search(&col).is_err() {
                    let cell = data.and_then(|d| {
                        let (r, c) = (i32::try_from(row).ok()?, i32::try_from(col).ok()?);
                        d.cell(r, c)
                    });
                    let level = match link.shape {
                        Shape::Flat => 0,
                        Shape::Columns => area.right - col,
                        Shape::Rows => area.bottom - row,
                    };
                    let out = match level.checked_sub(1) {
                        None => &mut link.out,
                        Some(l) => {
                            let l = l as usize;
                            if link.out.levels.len() <= l {
                                link.out.levels.resize_with(l + 1, Points::default);
                            }
                            &mut link.out.levels[l]
                        }
                    };
                    from.push(cell.as_deref(), out);
                }
                if count >= SLICE {
                    count = 0;
                    if until.is_some_and(|until| Instant::now() >= until) {
                        return false;
                    }
                }
            }
            self.at = (self.at.0, self.at.1 + 1, 0);
        }
        true
    }

    /// Cuts whole rows and columns to the cells in use, and notes what is
    /// hidden.
    fn start(&mut self, from: &Cells<'_>) {
        self.started = true;
        for link in &mut self.links {
            let Target::Cells(areas) = &mut link.target else {
                continue;
            };
            for (sheet, area) in areas {
                let Ok(ws) = from.workbook.worksheet(*sheet) else {
                    continue;
                };
                if area.bottom == MAX_ROWS {
                    let last = ws.sheet_data.rows().into_iter().max().map_or(1, to_u32);
                    area.bottom = last.max(area.top);
                }
                if area.right == MAX_COLS {
                    let last = (area.top..=area.bottom.min(area.top.saturating_add(1000)))
                        .filter_map(|r| {
                            let r = i32::try_from(r).ok()?;
                            let mut cells = ws.sheet_data.cells_in_row_between(r, 1, i32::MAX);
                            let first = cells.next()?.0;
                            Some(cells.last().map_or(first, |c| c.0))
                        })
                        .max();
                    area.right = last.map_or(1, to_u32).max(area.left);
                }
                if self.visible_only {
                    self.hidden
                        .entry(*sheet)
                        .or_insert_with(|| crate::structure::hidden_of(ws));
                }
            }
        }
    }
}

fn size(a: &CellArea) -> u64 {
    u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1)
}

/// The cells charts read: the engine's, or a copy's being saved.
pub(crate) struct Cells<'a> {
    pub(crate) workbook: &'a Workbook,
    pub(crate) styles: &'a StyleBook,
}

impl Cells<'_> {
    /// Adds what `cell` holds to `out`.
    fn push(&self, cell: Option<&Cell>, out: &mut Points) {
        if out.numbers.is_empty() {
            let style = cell.map_or(0, |c| to_u32(c.get_style()));
            out.code = if style == 0 {
                "General".into()
            } else {
                self.styles.code(self.styles.xf(style).num_fmt).into()
            };
        }
        let at = u32::try_from(out.numbers.len()).unwrap_or(u32::MAX);
        let mut text = |number: f64, text: &str| {
            out.texts.push((at, text.into()));
            number
        };
        let error = |e: &str| (if e == "#N/A" { f64::NAN } else { 0.0 }, e.to_owned());
        let of_bool = |b: bool| if b { (1.0, "TRUE") } else { (0.0, "FALSE") };
        let number = match cell {
            None | Some(Cell::EmptyCell { .. }) => f64::NAN,
            Some(Cell::NumberCell { v, .. }) => *v,
            Some(Cell::BooleanCell { v, .. }) => {
                let (n, t) = of_bool(*v);
                text(n, t)
            }
            Some(Cell::SharedString { si, .. }) => {
                let strings = &self.workbook.shared_strings;
                let t = usize::try_from(*si).ok().and_then(|i| strings.get(i));
                text(0.0, t.map_or("", String::as_str))
            }
            Some(Cell::ErrorCell { ei, .. }) => {
                let (n, t) = error(&ei.to_string());
                text(n, &t)
            }
            Some(Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. }) => match v {
                FormulaValue::Number(n) => *n,
                FormulaValue::Text(t) => text(0.0, t),
                FormulaValue::Boolean(b) => {
                    let (n, t) = of_bool(*b);
                    text(n, t)
                }
                FormulaValue::Error { ei, .. } => {
                    use ironcalc::base::expressions::token::Error;
                    if *ei == Error::CIRC {
                        0.0
                    } else {
                        let (n, t) = error(&ei.to_string());
                        text(n, &t)
                    }
                }
                _ => f64::NAN,
            },
            Some(Cell::SpillCell { v, .. }) => match v {
                SpillValue::Number(n) => *n,
                SpillValue::Text(t) => text(0.0, t),
                SpillValue::Boolean(b) => {
                    let (n, t) = of_bool(*b);
                    text(n, t)
                }
                SpillValue::Error(e) => {
                    let (n, t) = error(&e.to_string());
                    text(n, &t)
                }
            },
        };
        out.numbers.push(number);
    }

    /// What every link of `chart` holds.
    pub(crate) fn read_all(
        &self,
        chart: &Chart,
        sheets: &[String],
        names: &[(String, Option<u32>, String)],
    ) -> Vec<Arc<Points>> {
        let mut reading = Reading::new(chart, sheets, names);
        reading.read(self, None);
        reading.finish(chart)
    }
}

// ----- In the engine -------------------------------------------------------

impl IronCalcEngine {
    /// Reads cells of a chart until `until`; whether it got through them.
    pub(crate) fn read_chart_cells(&self, reading: &mut Reading, until: Instant) -> bool {
        let cells = Cells {
            workbook: &self.model.workbook,
            styles: &self.styles,
        };
        reading.read(&cells, Some(until))
    }

    /// Replaces the references of every chart by what `f` makes of them.
    pub(crate) fn change_chart_links(&mut self, f: &dyn Fn(&str) -> String) {
        for drawings in self.drawings.values_mut() {
            let changed: Vec<(usize, Arc<Chart>)> = drawings
                .iter()
                .enumerate()
                .filter_map(|(i, d)| Some((i, Arc::new(d.chart.as_ref()?.relinked(f)?))))
                .collect();
            if changed.is_empty() {
                continue;
            }
            let mut new: Vec<Drawn> = (**drawings).clone();
            for (i, chart) in changed {
                new[i].chart = Some(chart);
            }
            *drawings = Arc::new(new);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::drawing::{Anchor, Frame};
    use crate::{Axis as Lines, Engine, LineShift};

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|err| panic!("{err}"))
    }

    fn link(formula: &str, used: Use) -> Link {
        Link {
            formula: formula.into(),
            used,
            open: None,
            saved: None,
        }
    }

    pub(crate) fn chart(links: Vec<Link>) -> Chart {
        let spec = Spec {
            visible_only: true,
            ..Spec::default()
        };
        Chart::new(
            (String::new(), Element::default(), String::new()),
            links,
            spec,
            None,
        )
    }

    fn sample() -> IronCalcEngine {
        let mut e = ok(IronCalcEngine::new_empty());
        for (r, row) in [
            ["k", "A", "B"],
            ["a", "1", "10"],
            ["b", "2", "20"],
            ["c", "3", "30"],
            ["d", "4", "40"],
        ]
        .iter()
        .enumerate()
        {
            for (c, v) in row.iter().enumerate() {
                ok(e.set_input(0, r as u32 + 1, c as u32 + 1, v));
            }
        }
        let drawn = Drawn::chart(
            "Chart 1",
            Anchor::Absolute(Frame::default()),
            Arc::new(chart(vec![
                link("Sheet1!$B$1", Use::Name),
                link("Sheet1!$A$2:$A$5", Use::Categories),
                link("Sheet1!$B$2:$B$5", Use::Values),
            ])),
        );
        ok(e.set_drawings(0, Some(Arc::new(vec![drawn]))));
        e
    }

    fn held(e: &IronCalcEngine) -> Arc<Chart> {
        e.drawings(0)
            .and_then(|d| d[0].chart.clone())
            .unwrap_or_else(|| panic!("no chart"))
    }

    fn formulas(e: &IronCalcEngine) -> Vec<String> {
        held(e)
            .links
            .iter()
            .map(|l| l.formula.to_string())
            .collect()
    }

    fn read(e: &IronCalcEngine) -> Vec<Arc<Points>> {
        let chart = held(e);
        let mut reading = Reading::new(&chart, &e.sheet_names(), &e.defined_names());
        while !e.read_chart(&mut reading, Instant::now()) {}
        reading.finish(&chart)
    }

    /// Numbers with `-` for blanks, and texts.
    fn shown(p: &Points) -> String {
        let one = |i: usize| match p.text(i) {
            Some(t) => t.to_string(),
            None if p.numbers[i].is_nan() => "-".to_owned(),
            None => p.numbers[i].to_string(),
        };
        (0..p.len()).map(one).collect::<Vec<_>>().join(",")
    }

    #[test]
    fn charts_read_their_cells() {
        let mut e = sample();
        let p = read(&e);
        assert_eq!(shown(&p[0]), "A");
        assert_eq!(shown(&p[1]), "a,b,c,d");
        assert_eq!(p[2].numbers, [1.0, 2.0, 3.0, 4.0]);
        // Text counts as 0, TRUE as 1, #N/A as a gap, other errors as 0.
        for (row, input) in [(2, "text"), (3, "=NA()"), (4, "=1/0"), (5, "TRUE")] {
            ok(e.set_input(0, row, 2, input));
        }
        e.evaluate();
        let p = read(&e);
        assert_eq!(p[2].numbers[0], 0.0);
        assert!(p[2].numbers[1].is_nan() && p[2].is_na(1) && !p[2].is_na(0));
        assert_eq!(&p[2].numbers[2..], [0.0, 1.0]);
    }

    #[test]
    fn hidden_lines_are_left_out() {
        let mut e = sample();
        ok(e.set_lines_hidden(0, Lines::Rows, &[(3, 3)], true));
        let p = read(&e);
        assert_eq!(shown(&p[1]), "a,c,d");
        assert_eq!(p[2].numbers, [1.0, 3.0, 4.0]);
        ok(e.set_lines_hidden(0, Lines::Cols, &[(2, 2)], true));
        assert!(read(&e)[2].hidden, "every value is hidden");
    }

    #[test]
    fn references_follow_like_formulas() {
        // Each step as the installed Excel did it.
        let mut e = sample();
        let undo = ok(e.shift_lines(0, LineShift::insert(Lines::Rows, 3, 1)));
        assert_eq!(formulas(&e)[1..], ["Sheet1!$A$2:$A$6", "Sheet1!$B$2:$B$6"]);
        ok(e.unshift_lines(undo));
        assert_eq!(formulas(&e)[1..], ["Sheet1!$A$2:$A$5", "Sheet1!$B$2:$B$5"]);
        ok(e.shift_lines(0, LineShift::insert(Lines::Rows, 2, 1)));
        assert_eq!(formulas(&e)[1..], ["Sheet1!$A$3:$A$6", "Sheet1!$B$3:$B$6"]);
        let undo = ok(e.shift_lines(0, LineShift::delete(Lines::Cols, 2, 1)));
        assert_eq!(formulas(&e)[2], "Sheet1!#REF!");
        let p = read(&e);
        assert_eq!(
            (shown(&p[0]), p[2].numbers.clone()),
            ("#REF!".into(), vec![1.0])
        );
        ok(e.unshift_lines(undo));
        ok(e.rename_sheet(0, "Else where"));
        assert_eq!(formulas(&e)[0], "'Else where'!$B$1");
        assert_eq!(read(&e)[2].numbers, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn a_cut_takes_the_references_along() {
        let mut e = sample();
        ok(e.add_sheet(1, "Other"));
        let values = CellArea {
            top: 2,
            left: 2,
            bottom: 5,
            right: 2,
        };
        ok(e.move_rules(0, values, 1, (-1, -1)));
        assert_eq!(formulas(&e)[2], "Other!$A$1:$A$4");
        let undo = ok(e.remove_sheet(1));
        assert_eq!(formulas(&e)[2], "#REF!");
        ok(e.restore_sheet(undo));
        assert_eq!(formulas(&e)[2], "Other!$A$1:$A$4");
    }

    #[test]
    fn what_a_reference_points_at() {
        let sheets = ["One".to_owned(), "My sheet".to_owned()];
        let names = [
            ("Sales".to_owned(), None, "One!$B$2:$B$9".to_owned()),
            (
                "Moving".to_owned(),
                None,
                "OFFSET(One!$B$2,0,0,9,1)".to_owned(),
            ),
            ("Own".to_owned(), Some(1), "'My sheet'!$C$1".to_owned()),
        ];
        let of = |f: &str| target_of(f, &sheets, &names);
        let area = |top, left, bottom, right| CellArea {
            top,
            left,
            bottom,
            right,
        };
        assert_eq!(
            of("One!$A$1:$B$3"),
            Target::Cells(vec![(0, area(1, 1, 3, 2))])
        );
        assert_eq!(
            of("('My sheet'!$A$1,One!$B$2)"),
            Target::Cells(vec![(1, area(1, 1, 1, 1)), (0, area(2, 2, 2, 2))])
        );
        assert_eq!(of("[0]!Sales"), Target::Cells(vec![(0, area(2, 2, 9, 2))]));
        assert_eq!(
            of("'My sheet'!Own"),
            Target::Cells(vec![(1, area(1, 3, 1, 3))])
        );
        assert_eq!(of("Book.xlsx!Moving"), Target::Elsewhere);
        assert_eq!(of("[1]Other!$A$1"), Target::Elsewhere);
        assert_eq!(of("One!#REF!"), Target::Broken);
    }

    #[test]
    fn levels_of_categories() {
        let mut e = sample();
        let two = chart(vec![
            link("Sheet1!$A$2:$B$5", Use::Categories),
            link("Sheet1!$C$2:$C$5", Use::Values),
        ]);
        let drawn = Drawn::chart("x", Anchor::Absolute(Frame::default()), Arc::new(two));
        ok(e.set_drawings(0, Some(Arc::new(vec![drawn]))));
        let p = read(&e);
        assert_eq!(shown(&p[0]), "1,2,3,4");
        assert_eq!(shown(&p[0].levels[0]), "a,b,c,d");
    }

    #[test]
    fn whole_columns_end_at_the_last_cell() {
        let mut e = sample();
        let all = chart(vec![link("Sheet1!$C:$C", Use::Values)]);
        let drawn = Drawn::chart("x", Anchor::Absolute(Frame::default()), Arc::new(all));
        ok(e.set_drawings(0, Some(Arc::new(vec![drawn]))));
        assert_eq!(read(&e)[0].len(), 5);
    }
}
