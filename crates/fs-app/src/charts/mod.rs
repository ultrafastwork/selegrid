//! Charts over the cells (M10): drawn as Excel draws them, from the values
//! in their cells.
//!
//! A chart is worked out in steps. Its cells are read in slices between
//! frames ([`Reading`]); [`data::Digest`] makes series, categories and
//! extents of them; [`plan::Plan`] places title, legend, axes and plot
//! (the one step that measures text, so it stays on the UI thread); and
//! [`marks::draw`] makes the shapes. For a small chart all of it happens
//! in the frame that shows it; for a large one the second and last steps
//! run on a worker while the old picture stays. The result is kept until
//! the chart, its size or its values change, and scrolling only moves it.

pub mod data;
pub mod marks;
pub mod plan;
pub mod scale;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fs_calc::Engine;
use fs_calc::chart::{Chart, Points, Reading, Spec};
use fs_render::pictures::ChartView;
use fs_render::scene::{Item, Pen, Rect, Role, Seg};

use crate::looks::{Face, Looks};
use crate::model::{GridModel, Measure};
use data::Digest;
use plan::{PX, Plan};

/// What charts may take of a frame before the rest waits for the next.
const FRAME: Duration = Duration::from_millis(4);
/// Charts with more points are worked out on a worker.
const LARGE: usize = 20_000;
/// Texts are measured this much larger: widths come in whole points.
const FINER: f64 = 8.0;
/// Charts kept though they are out of view.
const KEPT: usize = 60;

/// Width and height, in pixels.
type Size = (f64, f64);

/// What a chart is drawn with, and the size it is for.
pub type ChartItems = (Arc<[Item]>, Size);

/// Widths of texts, by font and size.
pub(crate) type Widths = HashMap<(Face, u64), HashMap<String, f64>>;

/// A chart in view: its number, where it lies, and where its drawing goes.
pub(crate) type InView<'a> = (u64, Arc<Chart>, Rect, &'a mut Option<ChartView>);

/// The sheet and the chart's number on it.
type Key = (u32, u64);

/// What a worker does for a large chart.
#[derive(Debug)]
enum Step {
    Digest,
    Marks(Arc<Digest>, Box<Plan>),
}

/// A step of a large chart for a worker.
#[derive(Debug)]
pub struct ChartJob {
    key: Key,
    /// Which picture it is for ([`Made::turn`]).
    turn: u64,
    spec: Arc<Spec>,
    values: Arc<[Arc<Points>]>,
    step: Step,
}

#[derive(Debug)]
enum Made1 {
    Digest(Digest),
    Items(Vec<Item>, Vec<Face>, (f64, f64)),
}

/// What a [`ChartJob`] made.
#[derive(Debug)]
pub struct ChartDone {
    key: Key,
    turn: u64,
    made: Made1,
}

impl ChartJob {
    /// On a worker.
    pub fn run(self) -> ChartDone {
        let made = match self.step {
            Step::Digest => Made1::Digest(Digest::of(&self.spec, &self.values)),
            Step::Marks(digest, mut plan) => {
                let shapes = marks::draw(&self.spec, &digest, &plan);
                let size = plan.size;
                let items = marks::whole(&mut plan, shapes);
                Made1::Items(items, plan.faces, size)
            }
        };
        ChartDone {
            key: self.key,
            turn: self.turn,
            made,
        }
    }
}

/// A chart as far as it is worked out.
#[derive(Debug)]
struct Made {
    version: u64,
    /// The values, and the count of changes they were read at.
    values: Option<Arc<[Arc<Points>]>>,
    epoch: u64,
    reading: Option<(u64, Reading)>,
    digest: Option<Arc<Digest>>,
    /// Goes up with the values and the chart: work for an older one is
    /// thrown away.
    turn: u64,
    /// A worker is at it.
    out: bool,
    /// The picture, the size (in pixels) it is for, and its turn.
    items: Option<(Arc<[Item]>, Size, u64)>,
    /// The frame it was last shown in.
    seen: u64,
}

/// The grid's charts.
#[derive(Debug, Default)]
pub struct Charts {
    /// Goes up whenever values may have changed.
    epoch: u64,
    frame: u64,
    turns: u64,
    made: HashMap<Key, Made>,
    jobs: Vec<ChartJob>,
    /// Some in view wait for another frame.
    left: bool,
    widths: Widths,
}

/// What charts need of the rest of the model.
pub(crate) struct Around<'a> {
    pub engine: &'a dyn Engine,
    pub looks: &'a mut Looks,
    pub measure: Measure,
    pub sheet: u32,
}

/// Gives the fonts of `items` the keys the painter knows.
fn with_faces(items: Vec<Item>, faces: &[Face], looks: &mut Looks) -> Arc<[Item]> {
    let keys: Vec<u32> = faces
        .iter()
        .map(|f| looks.face(&f.name, f.bold, f.italic))
        .collect();
    let mut items = items;
    for item in &mut items {
        if let Item::Text {
            font: Some((face, _)),
            ..
        } = item
        {
            *face = keys.get(*face as usize).copied().unwrap_or(0);
        }
    }
    items.into()
}

/// What shows until a chart is first worked out.
fn blank((w, h): (f64, f64)) -> Arc<[Item]> {
    let ink = |rgb| Role::Ink {
        rgb,
        turns: true,
        alpha: 255,
    };
    let rect = [0.5, 0.5, w as f32 - 1.0, h as f32 - 1.0];
    Arc::new([Item::Path {
        path: Arc::new([Seg::Rect(rect)]),
        fill: Some(ink(0xff_ff_ff)),
        line: Some(Pen {
            role: ink(0xd9_d9_d9),
            width: 1.0,
            dash: Vec::new(),
            round: false,
        }),
    }])
}

/// A text's width in points, measured once.
fn width_of(widths: &mut Widths, measure: Measure, face: &Face, size: f64, text: &str) -> f64 {
    let key = (face.clone(), size.to_bits());
    let known = widths.entry(key).or_default();
    if let Some(w) = known.get(text) {
        return *w;
    }
    if known.len() > 20_000 {
        known.clear();
    }
    let css = face.css(size * PX * FINER);
    let w = measure(&css, text) / FINER / PX;
    known.insert(text.to_owned(), w);
    w
}

impl Charts {
    /// The workbook changed: the charts in view read their cells again.
    pub(crate) fn changed(&mut self) {
        self.epoch += 1;
    }

    /// Starts a frame's drawing.
    pub(crate) fn begin(&mut self) -> Instant {
        self.frame += 1;
        self.left = false;
        Instant::now() + FRAME
    }

    /// Whether some charts in view go on in the next frame.
    pub fn left(&self) -> bool {
        self.left
    }

    /// Forgets charts not seen for long, at the end of a frame.
    pub(crate) fn end(&mut self) {
        if self.made.len() > KEPT {
            let frame = self.frame;
            self.made.retain(|_, m| m.seen + 600 > frame);
        }
    }

    /// The chart as it is drawn at a size of `w` by `h` pixels.
    pub(crate) fn view(
        &mut self,
        id: u64,
        chart: &Arc<Chart>,
        (w, h): (f64, f64),
        until: Instant,
        around: &mut Around<'_>,
    ) -> ChartView {
        let size = (w.max(1.0), h.max(1.0));
        let key = (around.sheet, id);
        let Charts {
            epoch,
            frame,
            turns,
            made,
            jobs,
            left,
            widths,
        } = self;
        let m = made.entry(key).or_insert_with(|| Made {
            version: chart.version,
            values: None,
            epoch: 0,
            reading: None,
            digest: None,
            turn: 0,
            out: false,
            items: None,
            seen: 0,
        });
        m.seen = *frame;
        let spec = &chart.spec;
        let same_size = |s: &(f64, f64)| (s.0 - size.0).abs() < 0.01 && (s.1 - size.1).abs() < 0.01;
        if let Some(what) = spec.unknown {
            let ready = m.version == chart.version;
            if !ready || !m.items.as_ref().is_some_and(|i| same_size(&i.1)) {
                m.version = chart.version;
                m.items = Some((marks::placeholder(what, size, 0), size, 0));
            }
        } else {
            let old = m.values.is_none() || m.epoch != *epoch || m.version != chart.version;
            if old {
                // Start over when something changed while reading.
                let stale = m.version != chart.version
                    || m.reading.as_ref().is_none_or(|(at, _)| at != epoch);
                if stale {
                    let sheets = around.engine.sheet_names();
                    let names = around.engine.defined_names();
                    m.reading = Some((*epoch, Reading::new(chart, &sheets, &names)));
                }
                if m.version != chart.version {
                    m.version = chart.version;
                    m.values = None;
                }
                let done = match &mut m.reading {
                    Some((_, reading)) => around.engine.read_chart(reading, until),
                    None => false,
                };
                if done {
                    if let Some((_, reading)) = m.reading.take() {
                        let values: Arc<[Arc<Points>]> = reading.finish(chart).into();
                        m.epoch = *epoch;
                        if !m.values.as_ref().is_some_and(|v| same_values(v, &values)) {
                            m.values = Some(values);
                            m.digest = None;
                            m.out = false;
                            *turns += 1;
                            m.turn = *turns;
                        }
                    }
                } else {
                    *left = true;
                }
            }
            let fits = m
                .items
                .as_ref()
                .is_some_and(|i| i.2 == m.turn && same_size(&i.1));
            if let Some(values) = m.values.clone()
                && !fits
                && !m.out
            {
                let large = data::size(spec, &values) > LARGE;
                let job = |step| ChartJob {
                    key,
                    turn: m.turn,
                    spec: spec.clone(),
                    values: values.clone(),
                    step,
                };
                if large && m.digest.is_none() {
                    jobs.push(job(Step::Digest));
                    m.out = true;
                } else {
                    let digest = m
                        .digest
                        .get_or_insert_with(|| Arc::new(Digest::of(spec, &values)))
                        .clone();
                    let measure = around.measure;
                    let widths = std::cell::RefCell::new(widths);
                    let width = |f: &Face, size: f64, text: &str| {
                        width_of(&mut widths.borrow_mut(), measure, f, size, text)
                    };
                    let points = (size.0 / PX, size.1 / PX);
                    let mut plan = Plan::of(spec, &digest, &values, points, &width);
                    if large {
                        jobs.push(job(Step::Marks(digest, Box::new(plan))));
                        m.out = true;
                    } else {
                        let shapes = marks::draw(spec, &digest, &plan);
                        let items = marks::whole(&mut plan, shapes);
                        let items = with_faces(items, &plan.faces, around.looks);
                        m.items = Some((items, size, m.turn));
                    }
                }
            }
        }
        match &m.items {
            Some((items, size, _)) => ChartView {
                items: items.clone(),
                size: *size,
            },
            None => ChartView {
                items: blank(size),
                size,
            },
        }
    }

    /// The steps for a worker, if any wait.
    pub(crate) fn take_jobs(&mut self) -> Vec<ChartJob> {
        std::mem::take(&mut self.jobs)
    }

    fn done(&mut self, done: ChartDone, looks: &mut Looks) {
        let Some(m) = self.made.get_mut(&done.key).filter(|m| m.turn == done.turn) else {
            return;
        };
        m.out = false;
        match done.made {
            Made1::Digest(digest) => m.digest = Some(Arc::new(digest)),
            Made1::Items(items, faces, (w, h)) => {
                let items = with_faces(items, &faces, looks);
                m.items = Some((items, (w * PX, h * PX), m.turn));
            }
        }
    }
}

/// Whether two readings are the same (NaN is NaN here).
fn same_values(a: &[Arc<Points>], b: &[Arc<Points>]) -> bool {
    fn same(a: &Points, b: &Points) -> bool {
        a.numbers.len() == b.numbers.len()
            && a.hidden == b.hidden
            && a.broken == b.broken
            && a.code == b.code
            && a.texts == b.texts
            && a.levels.len() == b.levels.len()
            && a.numbers
                .iter()
                .zip(&b.numbers)
                .all(|(x, y)| x == y || (x.is_nan() && y.is_nan()))
            && a.levels.iter().zip(&b.levels).all(|(x, y)| same(x, y))
    }
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

/// `chart` worked out at once, whatever it takes: for pictures of it
/// elsewhere than on the grid.
pub(crate) fn at_once(
    chart: &Chart,
    size: (f64, f64),
    around: &mut Around<'_>,
    widths: &mut Widths,
) -> Arc<[Item]> {
    let spec = &chart.spec;
    if let Some(what) = spec.unknown {
        return marks::placeholder(what, size, 0);
    }
    let names = around.engine.defined_names();
    let mut reading = Reading::new(chart, &around.engine.sheet_names(), &names);
    let long = Instant::now() + Duration::from_secs(60);
    if !around.engine.read_chart(&mut reading, long) {
        return blank(size);
    }
    let values = reading.finish(chart);
    let digest = Digest::of(spec, &values);
    let measure = around.measure;
    let widths = std::cell::RefCell::new(widths);
    let width = |f: &Face, size: f64, text: &str| {
        width_of(&mut widths.borrow_mut(), measure, f, size, text)
    };
    let points = (size.0 / PX, size.1 / PX);
    let mut plan = Plan::of(spec, &digest, &values, points, &width);
    let shapes = marks::draw(spec, &digest, &plan);
    let items = marks::whole(&mut plan, shapes);
    with_faces(items, &plan.faces, around.looks)
}

impl GridModel {
    /// The chart `id` of the sheet shown, worked out for a picture of it:
    /// its name, items and size in pixels.
    pub fn chart_picture(&mut self, id: u64) -> Option<(String, Arc<[Item]>, Size)> {
        let drawn = self.workbook.engine().drawings(self.sheet)?;
        let d = drawn.iter().find(|d| d.id == id)?;
        let chart = d.chart.clone()?;
        let r = self.picture_rect(id)?;
        let size = (r.w.max(1.0), r.h.max(1.0));
        let mut looks = self.looks.borrow_mut();
        let mut around = Around {
            engine: self.workbook.engine(),
            looks: &mut looks,
            measure: self.measure,
            sheet: self.sheet,
        };
        let items = at_once(&chart, size, &mut around, &mut self.charts.widths);
        Some((d.name.to_string(), items, size))
    }

    /// The title a chart without a text of its own shows.
    pub(crate) fn chart_title_shown(&self, id: u64, chart: &Chart) -> String {
        let made = self.charts.made.get(&(self.sheet, id));
        let digest = made.and_then(|m| m.digest.as_ref());
        digest.map_or_else(
            || "Chart Title".to_owned(),
            |d| plan::automatic_title(&chart.spec, d),
        )
    }

    /// The names of the chart's series as it shows them, by index.
    pub(crate) fn series_names(&self, id: u64, chart: &Chart) -> Vec<(u32, String)> {
        let made = self.charts.made.get(&(self.sheet, id));
        let digest = made.and_then(|m| m.digest.as_ref());
        let series = digest.map(|d| &d.series[..]).unwrap_or_default();
        let index = |group: usize, at: usize| {
            let group = chart.spec.groups.get(group)?;
            group.series.get(at).map(|s| s.index)
        };
        series
            .iter()
            .filter_map(|s| Some((index(s.group, s.at)?, s.name.clone())))
            .collect()
    }

    /// What the chart `id` shows now: as it was drawn last, or worked out.
    pub(crate) fn chart_shown(&mut self, id: u64) -> Option<ChartItems> {
        let made = self.charts.made.get(&(self.sheet, id));
        let current = made.filter(|m| m.epoch == self.charts.epoch || m.values.is_none());
        match current.and_then(|m| m.items.as_ref()) {
            Some((items, size, _)) => Some((items.clone(), *size)),
            None => self.chart_picture(id).map(|(_, items, size)| (items, size)),
        }
    }

    /// The numbers of the charts of the sheet shown.
    pub fn chart_ids(&self) -> Vec<u64> {
        let drawn = self.workbook.engine().drawings(self.sheet);
        let drawn = drawn.unwrap_or_default();
        let charts = drawn.iter().filter(|d| d.chart.is_some());
        charts.map(|d| d.id).collect()
    }

    /// The steps of large charts for the view to run on a worker.
    pub fn take_chart_jobs(&mut self) -> Vec<ChartJob> {
        self.charts.take_jobs()
    }

    /// A worker finished a step of a large chart.
    pub fn chart_done(&mut self, done: ChartDone) {
        let mut looks = self.looks.borrow_mut();
        self.charts.done(done, &mut looks);
    }

    /// Fills in the charts among the pictures in view.
    pub(crate) fn draw_charts<'a>(&mut self, views: impl Iterator<Item = InView<'a>>) {
        let until = self.charts.begin();
        let mut looks = self.looks.borrow_mut();
        let mut around = Around {
            engine: self.workbook.engine(),
            looks: &mut looks,
            measure: self.measure,
            sheet: self.sheet,
        };
        for (id, chart, r, out) in views {
            *out = Some(self.charts.view(id, &chart, (r.w, r.h), until, &mut around));
        }
        self.charts.end();
    }
}
