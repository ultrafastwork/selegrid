//! Inserting and editing charts on top of [`GridModel`] (M10): the Insert
//! tab's chart buttons, the Chart Design tab, and what the Edit Chart
//! window holds and does ([`crate::chart_windows`] draws it). Every change
//! is one undoable edit. Plain Rust, tested without a window.

use std::sync::Arc;

use sg_calc::chart::{Axis, Chart, Kind, Side, Source, Target, Title, target_of};
use sg_calc::drawing::{Anchor, Drawn, EMU_PER_PT, Frame, Placement};
use sg_core::charts::{ChartData, chart_data, chart_reference};
use sg_io::chart::{Edit, Named, NewChart, NewSeries, SeriesChange, edit, new_chart};

use crate::data::Dialog;
use crate::model::GridModel;
use crate::pictures::{LayoutGrid, to_emu};

/// Excel's size of a new chart: 360 × 216 points.
const NEW_SIZE: (i64, i64) = (360 * EMU_PER_PT, 216 * EMU_PER_PT);

/// What Excel says about a reference it can't use in a chart.
const BAD_REFERENCE: &str = "The reference is not valid. References for titles, names, values and \
                             categories must be cells, such as =Sheet1!$B$2:$B$7.";

/// The pages of the Edit Chart window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartPage {
    Titles,
    Data,
}

/// A chart command.
#[derive(Debug, Clone, PartialEq)]
pub enum ChartAction {
    /// Inserts a chart of the selected cells.
    Insert(Kind),
    /// Above the chart, or none.
    Title(bool),
    /// Gives the axis along the bottom (`across`) or the side a title, or
    /// takes it away.
    AxisTitle {
        across: bool,
    },
    Legend(Option<Side>),
    /// Opens the window.
    Edit(ChartPage),
    /// The window's OK.
    Apply(Box<ChartDraft>),
}

/// What the Chart Design tab shows of the selected chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChartState {
    pub title: bool,
    /// Whether the main axes have titles; `None`: no such axis.
    pub across: Option<bool>,
    pub down: Option<bool>,
    pub legend: Option<Side>,
}

/// A title in the window: shown or not, and its text (`=` and a cell for
/// one taken from the sheet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleDraft {
    pub on: bool,
    pub text: String,
    was: (bool, String),
}

impl TitleDraft {
    fn new(title: Option<&Title>, chart: &Chart, shown: &str) -> TitleDraft {
        let text = match title.map(|t| &t.text) {
            None | Some(Source::None) => shown.to_owned(),
            Some(source) => source_text(source, chart),
        };
        TitleDraft {
            on: title.is_some(),
            text: text.clone(),
            was: (title.is_some(), text),
        }
    }

    /// What changed: `Some(None)` takes the title away.
    fn change(&self, names: &Names) -> Result<Option<Option<Named>>, &'static str> {
        let (on, text) = &self.was;
        let blank = self.text.trim().is_empty();
        if !self.on || blank {
            return Ok(on.then_some(None));
        }
        if self.text == *text {
            // Shown again without typing: Excel's own text.
            return Ok((!on).then_some(Some(Named::Auto)));
        }
        names.named(&self.text).map(|n| Some(Some(n)))
    }
}

/// An axis in the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxisDraft {
    id: u32,
    pub label: &'static str,
    pub title: TitleDraft,
}

/// A series in the window, its references starting with `=`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeriesDraft {
    /// The one it was; `None`: added.
    index: Option<u32>,
    pub name: String,
    pub cats: String,
    pub vals: String,
    /// What it had: name, categories, values.
    was: [String; 3],
    /// The name the chart shows, while it isn't changed.
    shown: String,
}

impl SeriesDraft {
    /// What the list calls it.
    pub fn label(&self, n: usize) -> String {
        let name = self.name.trim();
        if !self.shown.is_empty() && self.name == self.was[0] {
            self.shown.clone()
        } else if name.is_empty() {
            format!("Series{}", n + 1)
        } else {
            name.to_owned()
        }
    }
}

/// What the Edit Chart window holds.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartDraft {
    id: u64,
    chart: Arc<Chart>,
    pub page: ChartPage,
    pub title: TitleDraft,
    pub axes: Vec<AxisDraft>,
    pub legend: Option<Side>,
    pub series: Vec<SeriesDraft>,
    /// The series the fields are for.
    pub at: usize,
    /// Each series has its own X; else all share the categories.
    pub scatter: bool,
    /// The shared categories, as they are and were.
    pub cats: String,
    was_cats: String,
}

impl ChartDraft {
    pub fn add(&mut self) {
        self.series.push(SeriesDraft::default());
        self.at = self.series.len() - 1;
    }

    pub fn remove(&mut self) {
        if self.at < self.series.len() {
            self.series.remove(self.at);
        }
        self.at = self.at.min(self.series.len().saturating_sub(1));
    }

    /// Moves the series a place up or down.
    pub fn shift(&mut self, up: bool) {
        let to = if up {
            self.at.checked_sub(1)
        } else {
            Some(self.at + 1).filter(|to| *to < self.series.len())
        };
        if let Some(to) = to
            && self.at < self.series.len()
        {
            self.series.swap(self.at, to);
            self.at = to;
        }
    }

    pub fn picked(&self) -> Option<&SeriesDraft> {
        self.series.get(self.at)
    }

    /// Every series as it is to be; `None` when that is how they are.
    fn changes(&self, names: &Names) -> Result<Option<Vec<SeriesChange>>, &'static str> {
        let was: Vec<u32> = ordered(&self.chart).iter().map(|s| s.index).collect();
        let mut same = self.series.len() == was.len();
        let shared = self.cats != self.was_cats;
        let mut out = Vec::new();
        for (n, s) in self.series.iter().enumerate() {
            same &= s.index.is_some() && s.index == was.get(n).copied();
            let [name, cats, vals] = &s.was;
            let old = s.index.is_some();
            // The shared categories are typed once for all; a new series
            // takes them too.
            let want = if self.scatter { &s.cats } else { &self.cats };
            let keep_cats = old
                && if self.scatter {
                    s.cats == *cats
                } else {
                    !shared
                };
            let keep_vals = old && s.vals == *vals;
            let keep_name = old && s.name == *name;
            same &= keep_cats && keep_vals && keep_name;
            if s.vals.trim().is_empty() {
                return Err(
                    "Every series needs values: type = and their cells, such as \
                            =Sheet1!$B$2:$B$7.",
                );
            }
            let refer = |text: &str, keep: bool| -> Result<Option<String>, &'static str> {
                if keep || text.trim().is_empty() {
                    return Ok(None);
                }
                names.cells(text).map(Some)
            };
            out.push(SeriesChange {
                index: s.index,
                name: if s.name.trim().is_empty() {
                    None
                } else if keep_name {
                    Some(kept_name(&s.name))
                } else {
                    Some(names.named(&s.name)?)
                },
                cats: refer(want, keep_cats)?,
                vals: refer(&s.vals, keep_vals)?,
                keep_cats,
                keep_vals,
            });
        }
        Ok((!same).then_some(out))
    }
}

/// A name that stays, as [`edit`] compares it with what the chart has.
fn kept_name(text: &str) -> Named {
    match text.strip_prefix('=') {
        Some(formula) => Named::Cells(formula.to_owned()),
        None => Named::Text(text.to_owned()),
    }
}

/// The series in the order they are drawn and listed.
fn ordered(chart: &Chart) -> Vec<&sg_calc::chart::Series> {
    let mut all: Vec<_> = chart.spec.series().collect();
    all.sort_by_key(|s| s.order);
    all
}

/// A text or reference as the window shows it.
fn source_text(source: &Source, chart: &Chart) -> String {
    match source {
        Source::None => String::new(),
        Source::Link(i) => chart
            .links
            .get(*i)
            .map(|l| format!("={}", l.formula))
            .unwrap_or_default(),
        Source::Text(t) => t.replace(['\r', '\n'], " "),
        Source::Values(points) => {
            // Typed into the file: a few, to know them by.
            let item = |i: usize| match points.text(i) {
                Some(t) => format!("\"{t}\""),
                None => points.numbers[i].to_string(),
            };
            let shown = points.len().min(20);
            let mut items: Vec<String> = (0..shown).map(item).collect();
            if shown < points.len() {
                items.push("...".to_owned());
            }
            format!("={{{}}}", items.join(","))
        }
    }
}

/// The main axis along the bottom or top (`across`), or at a side.
fn main_axis(chart: &Chart, across: bool) -> Option<&Axis> {
    axes(chart, across).next()
}

fn axes(chart: &Chart, across: bool) -> impl Iterator<Item = &Axis> {
    chart
        .spec
        .axes
        .iter()
        .filter(move |a| !a.deleted && matches!(a.side, Side::Bottom | Side::Top) == across)
}

/// What references in a chart are read with.
struct Names {
    sheets: Vec<String>,
    names: Vec<(String, Option<u32>, String)>,
    /// The sheet shown.
    on: String,
}

impl Names {
    /// The cells `text` names, as a chart's reference without `=`.
    fn cells(&self, text: &str) -> Result<String, &'static str> {
        let formula = chart_reference(text, &self.on).or_else(|| {
            // A name: of the workbook, unless it says its sheet.
            let name = text.trim().trim_start_matches('=').trim();
            let plain = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_.!'\\[] ".contains(c));
            plain.then(|| {
                if name.contains('!') {
                    name.to_owned()
                } else {
                    format!("[0]!{name}")
                }
            })
        });
        match formula {
            Some(f) if matches!(target_of(&f, &self.sheets, &self.names), Target::Cells(_)) => {
                Ok(f)
            }
            _ => Err(BAD_REFERENCE),
        }
    }

    /// A title or name as typed: `=` and cells, or a text (`="a"` too).
    fn named(&self, text: &str) -> Result<Named, &'static str> {
        let Some(formula) = text.trim_start().strip_prefix('=') else {
            return Ok(Named::Text(text.to_owned()));
        };
        let formula = formula.trim();
        let quoted = formula
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .map(|t| t.replace("\"\"", "\""));
        match quoted {
            Some(text) => Ok(Named::Text(text)),
            None => self.cells(formula).map(Named::Cells),
        }
    }
}

impl GridModel {
    /// What the Chart Design tab shows: `None` unless one chart is selected
    /// that we know enough of to edit.
    pub(crate) fn chart_state(&self) -> Option<ChartState> {
        let (_, chart) = self.picked_chart()?;
        let spec = &chart.spec;
        if spec.unknown.is_some() {
            return None;
        }
        let titled = |across| main_axis(&chart, across).map(|a| a.title.is_some());
        Some(ChartState {
            title: spec.title.is_some(),
            across: titled(true),
            down: titled(false),
            legend: spec.legend.as_ref().map(|l| l.side),
        })
    }

    pub fn chart_is_editable(&self) -> bool {
        self.chart_state().is_some()
    }

    fn chart_names(&self) -> Names {
        let engine = self.workbook.engine();
        let sheets = engine.sheet_names();
        Names {
            on: sheets.get(self.sheet as usize).cloned().unwrap_or_default(),
            names: engine.defined_names(),
            sheets,
        }
    }

    pub(crate) fn chart_action(&mut self, action: ChartAction) {
        self.message = None;
        if self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        if let ChartAction::Insert(kind) = action {
            return self.insert_chart(kind);
        }
        let Some((id, chart)) = self.picked_chart().filter(|_| self.chart_is_editable()) else {
            return;
        };
        match action {
            ChartAction::Insert(_) => {}
            ChartAction::Title(on) => {
                if on != chart.spec.title.is_some() {
                    let title = Edit::Title(on.then_some(Named::Auto));
                    self.edit_chart("Chart Title", id, &chart, &[title]);
                }
            }
            ChartAction::AxisTitle { across } => {
                if let Some(axis) = main_axis(&chart, across) {
                    let title = axis.title.is_none().then_some(Named::Auto);
                    let title = Edit::AxisTitle(axis.id, title);
                    self.edit_chart("Axis Titles", id, &chart, &[title]);
                }
            }
            ChartAction::Legend(side) => {
                if side != chart.spec.legend.as_ref().map(|l| l.side) {
                    self.edit_chart("Legend", id, &chart, &[Edit::Legend(side)]);
                }
            }
            ChartAction::Edit(page) => {
                let draft = self.chart_draft(id, chart, page);
                self.dialog = Some(Dialog::Chart(Box::new(draft)));
            }
            ChartAction::Apply(draft) => self.apply_chart(*draft),
        }
    }

    /// Runs `edits` on a chart as one; nothing happens when one fails.
    fn edit_chart(&mut self, label: &'static str, id: u64, chart: &Chart, edits: &[Edit]) {
        let mut new = chart.clone();
        for change in edits {
            match edit(&new, change) {
                Ok(chart) => new = chart,
                Err(why) => return self.refuse(&format!("The chart can't be changed: {why}.")),
            }
        }
        if !edits.is_empty() {
            self.set_chart(label, id, new);
        }
    }

    // ----- Inserting -----------------------------------------------------

    /// A chart of the selected cells in the middle of the window, as Excel
    /// makes it.
    fn insert_chart(&mut self, kind: Kind) {
        let data = chart_data(
            &self.workbook,
            self.sheet,
            self.selection.ranges(),
            self.selection.active(),
            kind == Kind::Scatter,
        );
        let ChartData {
            series,
            points,
            dates,
        } = match data {
            Ok(data) => data,
            Err(why) => return self.refuse(why),
        };
        let new = NewChart {
            kind,
            legend: kind == Kind::Pie || series.len() > 1,
            title: true,
            slices: u32::try_from(points).unwrap_or(u32::MAX),
            dates,
            series: series
                .into_iter()
                .map(|s| NewSeries {
                    name: s.name,
                    cats: s.cats,
                    vals: s.vals,
                })
                .collect(),
        };
        let chart = match new_chart(&new, &self.workbook.engine().chart_theme()) {
            Ok(chart) => Arc::new(chart),
            Err(why) => return self.refuse(&format!("The chart can't be inserted: {why}.")),
        };
        // The middle of the cells that scroll.
        let [cols, rows] = self.layout.shown_parts(&self.fitted_viewport());
        let middle = |parts: &[(f64, f64)], size: i64| {
            let (a, z) = parts.last().copied().unwrap_or_default();
            let from = to_emu(a);
            // On a whole pixel.
            let at = (from + (to_emu(z - a) - size) / 2).max(from);
            at / to_emu(1.0) * to_emu(1.0)
        };
        let (w, h) = NEW_SIZE;
        let frame = Frame {
            x: middle(&cols, w),
            y: middle(&rows, h),
            w,
            h,
        };
        let anchor = Anchor::new(Placement::MoveAndSize, frame, &LayoutGrid(&self.layout));
        // Named with the next number.
        self.add_pictures("Insert Chart", vec![Drawn::chart("Chart 0", anchor, chart)]);
    }

    // ----- The window ----------------------------------------------------

    fn chart_draft(&self, id: u64, chart: Arc<Chart>, page: ChartPage) -> ChartDraft {
        let shown = self.chart_title_shown(id, &chart);
        let title = TitleDraft::new(chart.spec.title.as_ref(), &chart, &shown);
        let names = self.series_names(id, &chart);
        let mut list = Vec::new();
        let labels = [
            (true, ["Horizontal axis", "Second horizontal axis"]),
            (false, ["Vertical axis", "Second vertical axis"]),
        ];
        for (across, names) in labels {
            for (axis, label) in axes(&chart, across).zip(names) {
                list.push(AxisDraft {
                    id: axis.id,
                    label,
                    title: TitleDraft::new(axis.title.as_ref(), &chart, "Axis Title"),
                });
            }
        }
        let series: Vec<SeriesDraft> = ordered(&chart)
            .into_iter()
            .map(|s| {
                let [name, cats, vals] =
                    [&s.name, &s.cats, &s.vals].map(|f| source_text(f, &chart));
                SeriesDraft {
                    index: Some(s.index),
                    shown: names
                        .iter()
                        .find(|(i, _)| *i == s.index)
                        .map(|(_, name)| name.clone())
                        .unwrap_or_default(),
                    was: [name.clone(), cats.clone(), vals.clone()],
                    name,
                    cats,
                    vals,
                }
            })
            .collect();
        let scatter = chart.spec.groups.iter().any(|g| g.kind == Kind::Scatter);
        let cats = series.first().map(|s| s.cats.clone()).unwrap_or_default();
        ChartDraft {
            id,
            page,
            title,
            axes: list,
            legend: chart.spec.legend.as_ref().map(|l| l.side),
            series,
            at: 0,
            scatter,
            was_cats: cats.clone(),
            cats,
            chart,
        }
    }

    /// The window's OK: what changed, as one edit. What can't be used is
    /// said, and the window opens again as it was.
    fn apply_chart(&mut self, draft: ChartDraft) {
        let names = self.chart_names();
        match draft_edits(&draft, &names) {
            Ok(edits) => {
                let current = self.picked_chart();
                if !current.is_some_and(|(id, c)| id == draft.id && c == draft.chart) {
                    return self.refuse("The chart changed meanwhile. Open its window again.");
                }
                self.edit_chart("Edit Chart", draft.id, &draft.chart.clone(), &edits);
            }
            Err(why) => {
                self.refuse(why);
                self.dialog = Some(Dialog::Chart(Box::new(draft)));
            }
        }
    }
}

fn draft_edits(draft: &ChartDraft, names: &Names) -> Result<Vec<Edit>, &'static str> {
    let mut edits = Vec::new();
    if let Some(title) = draft.title.change(names)? {
        edits.push(Edit::Title(title));
    }
    for axis in &draft.axes {
        if let Some(title) = axis.title.change(names)? {
            edits.push(Edit::AxisTitle(axis.id, title));
        }
    }
    if draft.legend != draft.chart.spec.legend.as_ref().map(|l| l.side) {
        edits.push(Edit::Legend(draft.legend));
    }
    if let Some(series) = draft.changes(names)? {
        edits.push(Edit::Series(series));
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::{Alert, Input};
    use crate::model::{GridKey, Mods};
    use sg_calc::chart::Grouping;
    use sg_core::{CellRange, CellRef, Workbook};
    use sg_render::scene::Item;

    fn fake_measure(_font: &str, text: &str) -> f64 {
        7.0 * text.chars().count() as f64
    }

    const SALES: &[&[&str]] = &[
        &["Month", "Tea", "Coffee"],
        &["Jan", "1", "4"],
        &["Feb", "2", "5"],
        &["Mar", "3", "6"],
    ];

    fn model(rows: &[&[&str]]) -> GridModel {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in (1..).zip(rows) {
            for (c, text) in (1..).zip(*row) {
                assert_eq!(wb.set_input(0, r, c, text), Ok(()));
            }
        }
        wb.recalculate();
        let mut m = GridModel::new(wb, 0, fake_measure);
        m.resize(1000.0, 600.0);
        m
    }

    fn select(m: &mut GridModel, range: &str) {
        let range = CellRange::parse(range).unwrap_or_else(|e| panic!("{e}"));
        let active = CellRef {
            row: range.top,
            col: range.left,
        };
        m.selection.select_range(range, active);
    }

    fn send(m: &mut GridModel, input: Input) {
        m.input(input);
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn act(m: &mut GridModel, action: ChartAction) {
        send(m, Input::Chart(action));
    }

    fn with(kind: Kind) -> GridModel {
        let mut m = model(SALES);
        select(&mut m, "A1:C4");
        act(&mut m, ChartAction::Insert(kind));
        m
    }

    fn chart(m: &GridModel) -> Arc<Chart> {
        match m.picked_chart() {
            Some((_, chart)) => chart,
            None => panic!("no chart is selected"),
        }
    }

    fn links(m: &GridModel) -> Vec<String> {
        chart(m)
            .links
            .iter()
            .map(|l| l.formula.to_string())
            .collect()
    }

    /// The texts of a chart as it is drawn now.
    fn texts(m: &mut GridModel) -> Vec<String> {
        let vp = m.fitted_viewport();
        let views = m.picture_views(&vp);
        let Some(view) = views.iter().find_map(|v| v.chart.clone()) else {
            panic!("no chart in view");
        };
        fn collect(items: &[Item], out: &mut Vec<String>) {
            for item in items {
                match item {
                    Item::Text { text, .. } => out.push(text.to_string()),
                    Item::Group { items, .. } => collect(items, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        collect(&view.items, &mut out);
        out
    }

    fn has(m: &mut GridModel, text: &str) -> bool {
        texts(m).iter().any(|t| t == text)
    }

    /// What the window opened with; its OK is [`apply`].
    fn window(m: &mut GridModel) -> ChartDraft {
        act(m, ChartAction::Edit(ChartPage::Data));
        match m.dialog.take() {
            Some(Dialog::Chart(draft)) => *draft,
            other => panic!("no window: {other:?}"),
        }
    }

    fn apply(m: &mut GridModel, draft: ChartDraft) {
        act(m, ChartAction::Apply(Box::new(draft)));
    }

    #[test]
    fn inserted_in_the_middle_selected_and_undone() {
        let mut m = with(Kind::Column);
        assert_eq!(m.name_box(), "Chart 1");
        assert_eq!(m.picked_placement(), Some(Placement::MoveAndSize));
        let (id, c) = m.picked_chart().unwrap_or_else(|| panic!("none"));
        let r = m.picture_rect(id).unwrap_or_else(|| panic!("none"));
        assert_eq!((r.w, r.h), (480.0, 288.0));
        let vp = m.fitted_viewport();
        let middle = (1000.0 - vp.header_width) / 2.0;
        assert!((r.x + r.w / 2.0 - middle).abs() <= 12.0, "{r:?}");
        assert_eq!(c.spec.groups[0].grouping, Grouping::Plain);
        assert_eq!(c.spec.series().count(), 2);
        assert!(c.spec.legend.is_some() && c.spec.title.is_some());
        for text in ["Chart Title", "Tea", "Coffee", "Jan", "Mar"] {
            assert!(has(&mut m, text), "{text}");
        }
        assert_eq!(m.history.undo_label(), Some("Insert Chart"));
        m.undo();
        assert!(m.chart_ids().is_empty());
        m.redo();
        assert_eq!(m.chart_ids().len(), 1);
        select(&mut m, "A1:B4");
        m.unpick_pictures();
        act(&mut m, ChartAction::Insert(Kind::Pie));
        assert_eq!(m.name_box(), "Chart 2");
        assert!(chart(&m).spec.legend.is_some());
    }

    #[test]
    fn every_kind_takes_its_data() {
        for kind in [
            Kind::Column,
            Kind::Bar,
            Kind::Line,
            Kind::Pie,
            Kind::Scatter,
        ] {
            let mut m = with(kind);
            assert_eq!(chart(&m).spec.groups[0].kind, kind);
            let want = ["Sheet1!$B$1", "Sheet1!$A$2:$A$4", "Sheet1!$B$2:$B$4"];
            assert_eq!(links(&m)[..3], want, "{kind:?}");
            let title = if kind == Kind::Pie {
                "Tea"
            } else {
                "Chart Title"
            };
            assert!(has(&mut m, title), "{kind:?}");
        }
        // Nothing selected that could be shown: an empty chart.
        let mut m = model(SALES);
        select(&mut m, "H20");
        act(&mut m, ChartAction::Insert(Kind::Line));
        assert_eq!(chart(&m).spec.series().count(), 0);
        assert_eq!(texts(&mut m), [""; 0], "blank, as Excel's");
    }

    #[test]
    fn follows_typing_hiding_sorting_and_undo() {
        let mut m = with(Kind::Column);
        m.unpick_pictures();
        assert!(!has(&mut m, "90"));
        m.selection.select_cell(CellRef { row: 2, col: 2 });
        send(&mut m, Input::Type("90".to_owned()));
        send(
            &mut m,
            Input::EditKey(crate::editing::EditKey::Commit(sg_core::Advance::Down)),
        );
        assert!(has(&mut m, "90"), "the axis reaches the new value");
        select(&mut m, "A3:A3");
        send(
            &mut m,
            Input::Lines(crate::sheets::LineAction::Hide(sg_calc::Axis::Rows)),
        );
        assert!(!has(&mut m, "Feb") && has(&mut m, "Mar"));
        m.undo();
        assert!(has(&mut m, "Feb"));
        m.undo();
        assert!(!has(&mut m, "90"));
        // Rows put in before it move its references.
        select(&mut m, "A1:A1");
        send(
            &mut m,
            Input::Lines(crate::sheets::LineAction::Insert(sg_calc::Axis::Rows)),
        );
        let id = m.chart_ids()[0];
        m.input(Input::Key(GridKey::Escape, Mods::default()));
        let drawn = m.workbook.engine().drawings(0).unwrap_or_default();
        let c = drawn
            .iter()
            .find(|d| d.id == id)
            .and_then(|d| d.chart.clone());
        let links = c.map(|c| c.links.clone()).unwrap_or_default();
        assert_eq!(&*links[0].formula, "Sheet1!$B$2");
        assert!(has(&mut m, "Jan"));
    }

    #[test]
    fn titles_and_legend_from_the_tab() {
        let mut m = with(Kind::Bar);
        let state = |m: &GridModel| m.chart_state().unwrap_or_default();
        assert_eq!(
            state(&m),
            ChartState {
                title: true,
                across: Some(false),
                down: Some(false),
                legend: Some(Side::Bottom),
            }
        );
        act(&mut m, ChartAction::AxisTitle { across: true });
        assert_eq!(state(&m).across, Some(true));
        assert!(has(&mut m, "Axis Title"));
        act(&mut m, ChartAction::Title(false));
        assert!(!has(&mut m, "Chart Title"));
        act(&mut m, ChartAction::Title(true));
        assert!(has(&mut m, "Chart Title"));
        act(&mut m, ChartAction::Legend(None));
        assert!(!has(&mut m, "Coffee"));
        act(&mut m, ChartAction::Legend(Some(Side::Top)));
        assert_eq!(state(&m).legend, Some(Side::Top));
        for _ in 0..5 {
            m.undo();
        }
        assert_eq!(state(&m).legend, Some(Side::Bottom));
        assert_eq!(m.history.undo_label(), Some("Insert Chart"));
        // The same again is no edit; a pie has no axes.
        act(&mut m, ChartAction::Legend(Some(Side::Bottom)));
        assert_eq!(m.history.undo_label(), Some("Insert Chart"));
        assert_eq!(
            with(Kind::Pie).chart_state().unwrap_or_default().across,
            None
        );
    }

    #[test]
    fn the_window_changes_titles_names_values_and_order() {
        let mut m = with(Kind::Column);
        assert!(has(&mut m, "Tea"));
        let mut d = window(&mut m);
        assert_eq!(d.title.text, "Chart Title");
        assert_eq!(d.cats, "=Sheet1!$A$2:$A$4");
        let names: Vec<String> = d.series.iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, ["=Sheet1!$B$1", "=Sheet1!$C$1"]);
        assert_eq!(d.series[0].label(0), "Tea");
        d.title.text = "Drinks".to_owned();
        d.axes[0].title = TitleDraft {
            on: true,
            text: "=a1".to_owned(),
            ..d.axes[0].title.clone()
        };
        d.series[0].name = "Green tea".to_owned();
        assert_eq!(d.series[0].label(0), "Green tea");
        d.at = 1;
        d.shift(true);
        d.add();
        d.series[2].vals = "=B3:C3".to_owned();
        apply(&mut m, d);
        assert_eq!(m.dialog, None);
        for text in ["Drinks", "Month", "Green tea", "Series3"] {
            assert!(has(&mut m, text), "{text}: {:?}", texts(&mut m));
        }
        assert_eq!(links(&m)[0], "Sheet1!$C$1", "Coffee comes first");
        assert!(links(&m).contains(&"Sheet1!$A$1".to_owned()));
        let c = chart(&m);
        let order: Vec<u32> = ordered(&c).iter().map(|s| s.index).collect();
        assert_eq!(order, [1, 0, 2]);
        assert!(links(&m).contains(&"Sheet1!$B$3:$C$3".to_owned()));
        assert_eq!(m.history.undo_label(), Some("Edit Chart"));
        m.undo();
        assert!(has(&mut m, "Chart Title") && has(&mut m, "Tea"));
        // OK without a change is no edit.
        let d = window(&mut m);
        apply(&mut m, d);
        assert_eq!(m.history.undo_label(), Some("Insert Chart"));
    }

    #[test]
    fn categories_are_shared_but_x_is_not() {
        let mut m = with(Kind::Line);
        let mut d = window(&mut m);
        d.cats = "=$B$2:$B$4".to_owned();
        apply(&mut m, d);
        let cats = |m: &GridModel| {
            let l = links(m);
            l.iter().filter(|f| *f == "Sheet1!$B$2:$B$4").count()
        };
        // Both series' categories, and Tea's values.
        assert_eq!(cats(&m), 3);
        let mut d = window(&mut m);
        d.cats = String::new();
        apply(&mut m, d);
        assert_eq!(cats(&m), 1);
        let mut m = with(Kind::Scatter);
        let mut d = window(&mut m);
        assert!(d.scatter);
        d.series[1].cats = "=$B$2:$B$4".to_owned();
        apply(&mut m, d);
        assert_eq!(cats(&m), 2);
    }

    #[test]
    fn what_cannot_be_used_is_said_and_the_window_comes_back() {
        for (text, name) in [
            ("=SUM(B2:B4)", ""),
            ("=Nowhere!$B$2", ""),
            ("=Nothing", ""),
            ("", ""),
            ("=B2:B4", "=1+1"),
        ] {
            let mut m = with(Kind::Column);
            let mut d = window(&mut m);
            d.series[0].vals = text.to_owned();
            if !name.is_empty() {
                d.series[0].name = name.to_owned();
            }
            apply(&mut m, d);
            assert!(
                matches!(m.alerts.pop_front(), Some(Alert::Refused(_))),
                "{text} {name}"
            );
            assert!(matches!(m.dialog, Some(Dialog::Chart(_))), "{text} {name}");
            assert_eq!(m.history.undo_label(), Some("Insert Chart"));
        }
    }

    #[test]
    fn removed_series_and_charts_without_any() {
        let mut m = with(Kind::Column);
        let mut d = window(&mut m);
        d.remove();
        assert_eq!((d.series.len(), d.at), (1, 0));
        d.remove();
        d.remove();
        apply(&mut m, d);
        assert_eq!(chart(&m).spec.series().count(), 0);
        let mut d = window(&mut m);
        d.add();
        d.series[0].vals = "=B2:B4".to_owned();
        d.series[0].name = "=\"Tea\"".to_owned();
        apply(&mut m, d);
        assert!(has(&mut m, "Tea"));
        m.undo();
        m.undo();
        assert_eq!(chart(&m).spec.series().count(), 2);
    }

    fn press(m: &mut GridModel, at: (f64, f64), clicks: u32, mods: Mods) {
        let (x, y) = at;
        m.input(Input::Press { x, y, mods, clicks });
    }

    /// The corner of the selected chart, in the view.
    fn corner(m: &GridModel) -> (f64, f64) {
        let (id, _) = m.picked_chart().unwrap_or_else(|| panic!("none"));
        let r = m.picture_rect(id).unwrap_or_else(|| panic!("none"));
        let vp = m.fitted_viewport();
        (
            r.right() + vp.header_width - vp.scroll_x,
            r.bottom() + vp.header_height - vp.scroll_y,
        )
    }

    #[test]
    fn corners_go_anywhere_unless_shift_is_held() {
        let mut m = with(Kind::Column);
        let size = |m: &GridModel| {
            let r = m.picture_rect(m.chart_ids()[0]);
            r.map(|r| (r.w.round(), r.h.round())).unwrap_or_default()
        };
        let drag = |m: &mut GridModel, dx: f64, dy: f64, mods: Mods| {
            let (x, y) = corner(m);
            press(m, (x, y), 1, mods);
            m.set_pointer_mods(mods);
            m.input(Input::DragTo(x + dx, y + dy));
            m.input(Input::Release(x + dx, y + dy));
        };
        drag(&mut m, -80.0, 20.0, Mods::default());
        assert_eq!(size(&m), (400.0, 308.0));
        assert_eq!(m.history.undo_label(), Some("Size Chart"));
        m.undo();
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        drag(&mut m, -120.0, -72.0, shift);
        let (w, h) = size(&m);
        assert!((w / h - 480.0 / 288.0).abs() < 0.02, "{w} x {h}");
    }

    #[test]
    fn copied_pasted_cut_and_deleted() {
        let mut m = with(Kind::Column);
        m.input(Input::Copy { cut: false });
        let Some(crate::clipboard::ClipTask::WritePictures { pictures, .. }) = m.take_clip_task()
        else {
            panic!("nothing for the clipboard");
        };
        assert_eq!(pictures.charts.len(), 1, "a picture for other programs");
        m.unpick_pictures();
        m.selection.select_cell(CellRef { row: 3, col: 1 });
        let paste = || Input::Paste {
            special: Default::default(),
            ours: true,
        };
        m.input(paste());
        assert_eq!(m.name_box(), "Chart 2");
        let (id, _) = m.picked_chart().unwrap_or_else(|| panic!("none"));
        let r = m.picture_rect(id).unwrap_or_else(|| panic!("none"));
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 40.0, 480.0, 288.0));
        // A change of one leaves the other.
        act(&mut m, ChartAction::Legend(None));
        m.input(Input::Key(GridKey::Delete, Mods::default()));
        assert_eq!(m.history.undo_label(), Some("Delete Chart"));
        let left = m.workbook.engine().drawings(0).unwrap_or_default();
        assert_eq!(left.len(), 1);
        assert!(
            left[0]
                .chart
                .as_ref()
                .is_some_and(|c| c.spec.legend.is_some())
        );
        m.input(Input::Key(GridKey::SelectAll, Mods::default()));
        m.undo();
        assert_eq!(m.chart_ids().len(), 2);
    }

    #[test]
    fn a_double_click_opens_the_window() {
        let mut m = with(Kind::Column);
        let (x, y) = corner(&m);
        let at = (x - 100.0, y - 100.0);
        press(&mut m, at, 1, Mods::default());
        m.input(Input::Release(at.0, at.1));
        assert_eq!(m.dialog, None);
        press(&mut m, at, 2, Mods::default());
        assert!(matches!(&m.dialog, Some(Dialog::Chart(d)) if d.page == ChartPage::Titles));
        assert!(m.drag.is_none());
    }

    /// Large charts are worked out by a worker, and the picture before it
    /// stays until that is done.
    #[test]
    fn a_large_chart_is_left_to_a_worker() {
        let mut m = model(&[&["1"]]);
        for row in 1..=30_000_u32 {
            let text = (row % 97).to_string();
            assert_eq!(m.workbook.set_input(0, row, 1, &text), Ok(()));
        }
        m.workbook.recalculate();
        select(&mut m, "A1:A30000");
        act(&mut m, ChartAction::Insert(Kind::Line));
        let vp = m.fitted_viewport();
        let mut jobs = 0;
        for _ in 0..1000 {
            m.picture_views(&vp);
            for job in m.take_chart_jobs() {
                jobs += 1;
                m.chart_done(job.run());
            }
            if has(&mut m, "Chart Title") {
                break;
            }
        }
        assert!(has(&mut m, "Chart Title"));
        assert!(jobs >= 2, "{jobs}");
        m.picture_views(&vp);
        assert!(m.take_chart_jobs().is_empty(), "nothing is done twice");
    }
}
