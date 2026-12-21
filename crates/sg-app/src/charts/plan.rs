//! Where the parts of a chart go: title, legend, axes with their labels,
//! and the plot between them. The distances were measured on charts of the
//! installed Excel (in points; what is drawn is in pixels at 96 dpi).

use std::sync::Arc;

use sg_calc::chart::{
    Axis, AxisLabels, Crossing, Dash, Group, Grouping, Ink, Kind, LabelPlace, Labels, Layout,
    Paint, Points, Series, Side, Source, Spec, Stroke, TextStyle, Ticks, Title, Unit,
};
use sg_render::scene::{Align, Item, Pen, Rect, Role, Seg};

use super::data::{Digest, axes_of, category_text, formatted, text_of};
use super::scale::{Rules, Scale, most_steps};
use crate::looks::Face;

/// Pixels to a point.
pub const PX: f64 = 4.0 / 3.0;

/// The width of a text in a font of so many points, in points.
pub type Width<'a> = &'a dyn Fn(&Face, f64, &str) -> f64;

/// Free space around everything.
const MARGIN: f64 = 11.0;
/// From the chart's edge to its title and its legend.
const EDGE: f64 = 6.0;
/// A rotated label needs this much of the axis more than its line's height.
const PITCH: f64 = 1.01;

pub const DARK: Ink = Ink::neutral(0x00_00_00);
pub const GRAY: Ink = Ink::neutral(0x86_86_86);
const LIGHT: Ink = Ink::neutral(0xff_ff_ff);

/// How a text is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    /// In [`Plan::faces`].
    pub face: u32,
    pub size: f64,
    pub role: Role,
}

/// The height of a line of text.
pub fn line(size: f64) -> f64 {
    size * 1.2207
}

/// Collects items; places in points from the chart's corner.
#[derive(Debug, Default)]
pub struct Draw {
    pub items: Vec<Item>,
}

/// On the middle of a pixel, so a thin line is sharp.
pub fn crisp(v: f64) -> f64 {
    (v * PX - 0.25).round() + 0.5
}

impl Draw {
    /// A line of text whose middle is `cy` down.
    pub fn text(&mut self, t: &Type, text: &str, x: f64, cy: f64, align: Align) {
        if text.is_empty() {
            return;
        }
        self.items.push(Item::Text {
            text: text.replace(['\n', '\r'], " "),
            x: x * PX,
            // Digits and capitals are in the middle, not the em box.
            y: cy * PX + t.size * PX * 0.56,
            align,
            role: t.role,
            font: Some((t.face, t.size * PX)),
        });
    }

    /// Text around (`x`, `cy`) turned by `degrees` clockwise.
    pub fn turned(
        &mut self,
        t: &Type,
        text: &str,
        (x, cy): (f64, f64),
        align: Align,
        degrees: f64,
    ) {
        self.items.push(Item::PushRotate {
            x: x * PX,
            y: cy * PX,
            degrees: -degrees,
        });
        self.text(t, text, x, cy, align);
        self.items.push(Item::PopClip);
    }

    pub fn fill(&mut self, r: &Rect, role: Role) {
        let (x, y) = ((r.x * PX).round(), (r.y * PX).round());
        let (right, bottom) = ((r.right() * PX).round(), (r.bottom() * PX).round());
        self.items.push(Item::Path {
            path: Arc::new([Seg::Rect([
                x as f32,
                y as f32,
                (right - x) as f32,
                (bottom - y) as f32,
            ])]),
            fill: Some(role),
            line: None,
        });
    }

    /// Straight lines, sharp where they go along or down the chart.
    pub fn lines(&mut self, pen: &Pen, segments: &[[f64; 4]]) {
        if segments.is_empty() {
            return;
        }
        let path = segments
            .iter()
            .flat_map(|&[x0, y0, x1, y1]| {
                let (a, b) = if x0 == x1 {
                    (crisp(x0), crisp(x0))
                } else {
                    (x0 * PX, x1 * PX)
                };
                let (c, d) = if y0 == y1 {
                    (crisp(y0), crisp(y0))
                } else {
                    (y0 * PX, y1 * PX)
                };
                [Seg::Move(a as f32, c as f32), Seg::Line(b as f32, d as f32)]
            })
            .collect();
        self.items.push(Item::Path {
            path,
            fill: None,
            line: Some(pen.clone()),
        });
    }

    /// A rectangle's outline, inside it.
    pub fn outline(&mut self, r: &Rect, pen: &Pen) {
        let half = pen.width / 2.0;
        let (x, y) = ((r.x * PX).round() + half, (r.y * PX).round() + half);
        let (right, bottom) = (
            (r.right() * PX).round() - half,
            (r.bottom() * PX).round() - half,
        );
        self.items.push(Item::Path {
            path: Arc::new([Seg::Rect([
                x as f32,
                y as f32,
                (right - x) as f32,
                (bottom - y) as f32,
            ])]),
            fill: None,
            line: Some(pen.clone()),
        });
    }

    fn look(&mut self, r: &Rect, fill: Option<Role>, pen: Option<&Pen>) {
        if let Some(role) = fill {
            self.fill(r, role);
        }
        if let Some(pen) = pen {
            self.outline(r, pen);
        }
    }
}

/// How colors are told: whether the chart's grays turn with dark
/// appearance.
#[derive(Debug, Clone, Copy)]
pub struct Colors {
    pub turns: bool,
}

impl Colors {
    /// A chart on a color someone chose stays as it is on it.
    fn of(spec: &Spec) -> Colors {
        Colors {
            turns: !matches!(spec.area.fill, Paint::Solid(ink) if !ink.neutral),
        }
    }

    pub fn role(&self, ink: &Ink) -> Role {
        Role::Ink {
            rgb: ink.rgb,
            turns: ink.neutral && self.turns,
            alpha: (ink.alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        }
    }

    pub fn fill(&self, paint: &Paint, auto: Option<Ink>) -> Option<Role> {
        match paint {
            Paint::None => None,
            Paint::Solid(ink) => Some(self.role(ink)),
            Paint::Auto => auto.map(|ink| self.role(&ink)),
        }
    }

    /// `width`: in points, when it says none.
    pub fn pen(&self, stroke: &Stroke, auto: Option<Ink>, width: f64) -> Option<Pen> {
        let role = self.fill(&stroke.paint, auto)?;
        let width = (stroke.width.unwrap_or(width) * PX).max(1.0);
        let dash: &[f64] = match stroke.dash {
            Dash::Solid => &[],
            Dash::Dot => &[1.0, 1.0],
            Dash::Dash => &[4.0, 3.0],
            Dash::LongDash => &[8.0, 3.0],
            Dash::DashDot => &[4.0, 3.0, 1.0, 3.0],
        };
        Some(Pen {
            role,
            width,
            dash: dash.iter().map(|d| d * width).collect(),
            round: false,
        })
    }
}

/// The color Excel picks for series (or slice) `index`.
pub fn series_ink(spec: &Spec, index: u32) -> Ink {
    let accent = spec.theme.colors.get(4 + index % 6);
    // How much of it stays, and how much white is added, round by round.
    let (stays, white) = match index / 6 % 6 {
        0 => (1.0, 0.0),
        1 => (0.6, 0.0),
        2 => (0.8, 0.2),
        3 => (0.8, 0.0),
        4 => (0.6, 0.4),
        _ => (0.5, 0.0),
    };
    let part = |shift: u32| {
        let c = f64::from((accent >> shift) & 0xff) * stays + 255.0 * white;
        (c.round().min(255.0) as u32) << shift
    };
    Ink::rgb(part(16) | part(8) | part(0))
}

/// How an axis runs through the plot.
#[derive(Debug, Clone)]
pub enum Run {
    /// Categories: how many, and whether the first stands half a place in.
    Places {
        count: usize,
        between: bool,
    },
    Value(Scale),
}

/// An axis placed on the plot.
#[derive(Debug, Clone)]
pub struct Lane {
    pub run: Run,
    /// Along the chart, not up it.
    pub across: bool,
    pub reversed: bool,
}

impl Lane {
    /// The share of the plot, from the left or from the bottom, of a share
    /// of the axis.
    fn turn(&self, share: f64) -> f64 {
        if self.reversed { 1.0 - share } else { share }
    }

    /// Where place `i` (categories) or value `v` is, as a share.
    pub fn share(&self, v: f64) -> f64 {
        self.turn(match &self.run {
            Run::Places { count, between } => {
                if *between {
                    (v + 0.5) / *count as f64
                } else {
                    v / (count.saturating_sub(1)).max(1) as f64
                }
            }
            Run::Value(s) => s.at(v),
        })
    }

    pub fn scale(&self) -> Option<&Scale> {
        match &self.run {
            Run::Value(s) => Some(s),
            Run::Places { .. } => None,
        }
    }

    /// The point on the chart of `share` of the plot.
    pub fn point(&self, plot: &Rect, share: f64) -> f64 {
        if self.across {
            plot.x + share * plot.w
        } else {
            plot.bottom() - share * plot.h
        }
    }
}

/// The two axes of a group.
#[derive(Debug, Clone)]
pub struct Lanes {
    pub cat: Lane,
    pub value: Lane,
    /// The value columns stand on.
    pub base: f64,
}

/// A pie's place.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pie {
    pub x: f64,
    pub y: f64,
    pub r: f64,
}

/// A chart laid out.
#[derive(Debug, Default)]
pub struct Plan {
    /// In points.
    pub size: (f64, f64),
    pub plot: Rect0,
    /// For each group of the chart.
    pub lanes: Vec<Option<Lanes>>,
    pub pie: Pie,
    /// How the labels of each series of the digest are written.
    pub labels: Vec<Option<Type>>,
    pub turns: bool,
    pub faces: Vec<Face>,
    /// Under the series and over them.
    pub under: Vec<Item>,
    pub over: Vec<Item>,
}

/// A rectangle that starts as nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect0(pub Rect);

impl Default for Rect0 {
    fn default() -> Self {
        Rect0(Rect::new(0.0, 0.0, 0.0, 0.0))
    }
}

/// How category labels fit their axis.
#[derive(Debug, Clone, PartialEq)]
struct Fit {
    /// Every how many get a label.
    skip: usize,
    /// Clockwise degrees: 0, -45 or -90.
    turn: f64,
    /// How deep the labels are.
    depth: f64,
    /// How wide one may be.
    room: f64,
}

struct Planner<'a> {
    spec: &'a Spec,
    digest: &'a Digest,
    links: &'a [Arc<Points>],
    width: Width<'a>,
    colors: Colors,
    faces: Vec<Face>,
}

/// An axis with what is written along it.
struct Written<'a> {
    axis: &'a Axis,
    lane: Lane,
    t: Type,
    /// Share of the plot along the axis, and text.
    labels: Vec<(f64, String)>,
    fit: Fit,
    /// The widest label.
    widest: f64,
    /// Where it crosses, as a share of the plot the other way.
    at: f64,
    /// Where its labels are.
    side: Place,
    /// Where its title would be.
    outer: Side,
    title: Option<(String, Type, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    /// Outside the plot, taking room.
    Outside(Side),
    /// Next to the axis, inside the plot.
    Inside,
    Nowhere,
}

/// What Excel writes over a chart whose title has no text of its own.
pub fn automatic_title(spec: &Spec, digest: &Digest) -> String {
    let pie = spec.groups.iter().any(|g| g.kind == Kind::Pie);
    let named = spec.series().next().is_some_and(|s| s.name != Source::None);
    match &digest.series[..] {
        [only] if named => only.name.clone(),
        [first, ..] if pie && named => first.name.clone(),
        _ => "Chart Title".to_owned(),
    }
}

/// Cuts `text` into lines at most `room` wide, between words.
pub fn wrap(text: &str, room: f64, width: &dyn Fn(&str) -> f64) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in text.split('\n') {
        let mut now = String::new();
        for word in part.split_whitespace() {
            let longer = if now.is_empty() {
                word.to_owned()
            } else {
                format!("{now} {word}")
            };
            if now.is_empty() || width(&longer) <= room {
                now = longer;
            } else {
                lines.push(std::mem::replace(&mut now, word.to_owned()));
            }
        }
        lines.push(now);
    }
    lines
}

/// `text`, its end left out where it is wider than `room`.
fn shortened(text: &str, room: f64, width: &dyn Fn(&str) -> f64) -> String {
    if width(text) <= room {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| chars[..n].iter().collect::<String>() + "...";
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&cut(mid)) <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    cut(lo)
}

impl Planner<'_> {
    /// The type `style` asks for inside the chart's own; `size` and `bold`
    /// where neither says.
    fn kind(&mut self, style: &TextStyle, size: f64, bold: bool) -> Type {
        let own = &self.spec.style;
        let inner = style.over(own);
        // A title is larger than the rest of a chart with a size.
        let size = style
            .size
            .unwrap_or_else(|| own.size.map_or(size, |s| s * (size / 10.0).clamp(1.0, 1.2)));
        let name = inner.font.or_else(|| self.spec.theme.font.clone());
        let face = Face {
            name: name.map_or_else(|| "Calibri".to_owned(), |n| n.to_string()),
            bold: inner.bold.unwrap_or(bold),
            italic: inner.italic.unwrap_or(false),
        };
        let found = self.faces.iter().position(|f| *f == face);
        let at = found.unwrap_or_else(|| {
            self.faces.push(face);
            self.faces.len() - 1
        });
        Type {
            face: u32::try_from(at).unwrap_or(0),
            size: size.clamp(1.0, 400.0),
            role: self.colors.role(&inner.ink.unwrap_or(DARK)),
        }
    }

    fn wide(&self, t: &Type, text: &str) -> f64 {
        let face = self.faces.get(t.face as usize);
        face.map_or(0.0, |f| (self.width)(f, t.size, text))
    }

    /// The text of the chart's title.
    fn title_text(&self, title: &Title) -> String {
        match title.text {
            Source::None => automatic_title(self.spec, self.digest),
            _ => text_of(&title.text, self.links).unwrap_or_default(),
        }
    }

    // ----- Axes ----------------------------------------------------------

    /// Whether the columns of this axis' groups need room at its ends.
    fn between(&self, cat: Option<&Axis>, value: Option<&Axis>) -> bool {
        let columns = self.spec.groups.iter().any(|g| {
            matches!(g.kind, Kind::Column | Kind::Bar)
                && axes_of(self.spec, g).0.map(|a| a.id) == cat.map(|a| a.id)
        });
        columns || value.is_none_or(|v| v.between)
    }

    fn rules(&self, axis: &Axis) -> Rules {
        let mut groups = self
            .spec
            .groups
            .iter()
            .filter(|g| g.axes.contains(&axis.id));
        let scatter = groups.clone().any(|g| g.kind == Kind::Scatter);
        Rules {
            min: axis.min,
            max: axis.max,
            step: axis.major,
            log: axis.log,
            wide: !scatter,
            percent: groups.any(|g| g.grouping == Grouping::Percent),
        }
    }

    /// `plot`: how large it is when the steps of the axes are picked.
    fn lanes(&self, g: &Group, plot: &Rect) -> Lanes {
        let (cat, value) = axes_of(self.spec, g);
        let bar = g.kind == Kind::Bar;
        let line = line(9.0);
        let scale = |axis: Option<&Axis>, across: bool| {
            let length = if across { plot.w } else { plot.h };
            let most = most_steps(length, axis.map_or(line, |a| self.line_of(a)), across);
            match axis {
                Some(a) => {
                    let (lo, hi) = self.digest.extent(a.id);
                    Scale::of(lo, hi, &self.rules(a), most)
                }
                None => Scale::of(0.0, 1.0, &Rules::default(), most),
            }
        };
        let value_lane = Lane {
            run: Run::Value(scale(value, bar)),
            across: bar,
            reversed: value.is_some_and(|a| a.reversed),
        };
        let run = if g.kind == Kind::Scatter {
            Run::Value(scale(cat, true))
        } else {
            Run::Places {
                count: self.digest.places(),
                between: self.between(cat, value),
            }
        };
        let cat_lane = Lane {
            run,
            across: !bar,
            reversed: cat.is_some_and(|a| a.reversed),
        };
        let base = value_lane.scale().map_or(0.0, |s| match cat {
            // Where the categories' axis crosses.
            Some(c) => crossing(c, s),
            None => s.clamp(0.0),
        });
        Lanes {
            cat: cat_lane,
            value: value_lane,
            base,
        }
    }

    fn line_of(&self, axis: &Axis) -> f64 {
        let size = axis.style.size.or(self.spec.style.size).unwrap_or(10.0);
        line(size)
    }

    /// The number format of a value axis' labels.
    fn code(&self, axis: &Axis) -> Arc<str> {
        if let Some(code) = &axis.code {
            return code.clone();
        }
        let of = |g: &Group| g.axes.contains(&axis.id);
        if self.rules(axis).percent {
            return "0%".into();
        }
        let first = self
            .digest
            .series
            .iter()
            .find(|s| of(&self.spec.groups[s.group]));
        first.map_or_else(
            || "General".into(),
            |s| match &s.xs {
                Some(xs) if matches!(axis.side, Side::Bottom | Side::Top) => xs.code.clone(),
                _ => s.values.code.clone(),
            },
        )
    }

    /// An axis with its labels for a plot of this size.
    fn write<'b>(
        &mut self,
        axis: &'b Axis,
        lane: &Lane,
        other: Option<(&Axis, &Lane)>,
        plot: &Rect,
        whole: (f64, f64),
    ) -> Written<'b> {
        let t = self.kind(&axis.style, 10.0, false);
        let length = if lane.across { plot.w } else { plot.h };
        // Where it crosses the other one.
        let at = other.map_or(0.0, |(_, lane)| match &lane.run {
            Run::Value(s) => lane.turn(s.at(crossing(axis, s)).clamp(0.0, 1.0)),
            Run::Places { count, between } => {
                let count = *count as f64;
                let share = match (axis.crosses_at, axis.crosses) {
                    (Some(n), _) if *between => (n - 1.0) / count,
                    (Some(n), _) => (n - 1.0) / (count - 1.0).max(1.0),
                    (None, Crossing::Max) => 1.0,
                    (None, _) => 0.0,
                };
                lane.turn(share.clamp(0.0, 1.0))
            }
        });
        let start = if lane.across {
            Side::Bottom
        } else {
            Side::Left
        };
        let end = if lane.across { Side::Top } else { Side::Right };
        let turned = other.is_some_and(|(_, l)| l.reversed);
        let shown = !axis.deleted && axis.labels != AxisLabels::None;
        let side = match axis.labels {
            _ if !shown => Place::Nowhere,
            AxisLabels::Low => Place::Outside(if turned { end } else { start }),
            AxisLabels::High => Place::Outside(if turned { start } else { end }),
            _ if at <= 1e-6 => Place::Outside(start),
            _ if at >= 1.0 - 1e-6 => Place::Outside(end),
            _ => Place::Inside,
        };
        let outer = match side {
            Place::Outside(s) => s,
            _ if at >= 1.0 - 1e-6 => end,
            _ => start,
        };
        let mut out = Written {
            axis,
            lane: lane.clone(),
            t,
            labels: Vec::new(),
            fit: Fit {
                skip: 1,
                turn: 0.0,
                depth: line(t.size),
                room: f64::MAX,
            },
            widest: 0.0,
            at,
            side,
            outer,
            title: None,
        };
        if !axis.deleted
            && let Some(title) = &axis.title
        {
            let text = match title.text {
                Source::None => "Axis Title".to_owned(),
                _ => text_of(&title.text, self.links).unwrap_or_default(),
            };
            let turn = title
                .style
                .turn
                .unwrap_or(if lane.across { 0.0 } else { -90.0 });
            out.title = Some((text, self.kind(&title.style, 10.0, true), turn));
        }
        if !shown {
            return out;
        }
        match &lane.run {
            Run::Value(scale) => {
                let code = self.code(axis);
                let divide = axis.divide.unwrap_or(1.0);
                for v in scale.ticks() {
                    let text = formatted(&code, v / divide);
                    out.widest = out.widest.max(self.wide(&t, &text));
                    out.labels.push((lane.share(v), text));
                }
            }
            Run::Places { count, .. } => {
                let deepest = whole.1 * 0.45;
                self.write_places(&mut out, axis, *count, length, deepest);
            }
        }
        out
    }

    /// The labels of categories or dates.
    fn write_places(
        &mut self,
        out: &mut Written<'_>,
        axis: &Axis,
        count: usize,
        length: f64,
        deepest: f64,
    ) {
        let t = out.t;
        let digest = self.digest;
        let slot = length / count as f64;
        let code = axis.code.as_deref();
        let text = |i: usize| match &digest.dates {
            Some(d) => {
                let cells = digest.cats.as_ref().map_or("General", |c| &*c.code);
                formatted(code.unwrap_or(cells), d.serial(i as i64))
            }
            None => digest.category(i, code),
        };
        // The longest labels of many tell how wide they are.
        let sample = count.min(400);
        let mut longest: Vec<String> = (0..sample)
            .map(|i| text(i * count / sample))
            .chain([text(count - 1)])
            .collect();
        longest.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
        longest.dedup();
        let widest = longest
            .iter()
            .take(40)
            .map(|s| self.wide(&t, s))
            .fold(0.0, f64::max);
        out.widest = widest;
        let pitch = line(t.size) * PITCH;
        let every = |room: f64| (room / slot.max(1e-9)).ceil().max(1.0) as usize;
        let height = line(t.size);
        if !out.lane.across {
            out.fit.skip = axis.label_skip.map_or_else(|| every(pitch), |n| n as usize);
            out.fit.room = deepest.max(40.0) * 1.2;
        } else {
            let fixed = axis.label_skip.map(|n| n as usize);
            let words = longest
                .iter()
                .take(40)
                .flat_map(|s| s.split_whitespace())
                .map(|w| self.wide(&t, w))
                .fold(0.0, f64::max);
            let deep = |text: &str, room: f64| {
                wrap(text, room, &|s| self.wide(&t, s)).len() as f64 * height
            };
            let flat = every(widest);
            let wrapped = every(words);
            let slanted = every(pitch * std::f64::consts::SQRT_2);
            let upright = every(pitch);
            let dated = digest.dates.is_some();
            let best = fixed.unwrap_or_else(|| {
                let lines = !dated && deep(&longest[0], words.max(slot)) <= deepest;
                let flat = if lines { flat.min(wrapped) } else { flat };
                flat.min(slanted).min(upright)
            });
            // Steps of months are longer than the days asked for.
            let best_room = match &digest.dates {
                Some(d) => {
                    let steps = date_steps(d, best, axis);
                    let gaps = steps.windows(2).map(|w| w[1] - w[0]);
                    gaps.min().unwrap_or(best)
                }
                None => best,
            };
            let room = slot * best_room as f64;
            let turn = match axis.style.turn {
                Some(turn) => turn,
                None if widest <= room => 0.0,
                None if !dated && words <= room && deep(&longest[0], room) <= deepest => 0.0,
                None if pitch * std::f64::consts::SQRT_2 <= room => -45.0,
                None => -90.0,
            };
            let long = widest.min(deepest);
            let (sin, cos) = turn.to_radians().sin_cos();
            out.fit = Fit {
                skip: best,
                turn,
                depth: if turn == 0.0 {
                    let deep = longest.iter().take(40).map(|s| deep(s, room));
                    deep.fold(height, f64::max).min(deepest.max(height))
                } else {
                    long * sin.abs() + height * cos.abs()
                },
                room: if turn == 0.0 { room } else { long },
            };
        }
        let skip = out.fit.skip.max(1);
        if let Some(d) = &digest.dates {
            for i in date_steps(d, skip, axis) {
                out.labels.push((out.lane.share(i as f64), text(i)));
            }
            return;
        }
        for i in (0..count).step_by(skip) {
            out.labels.push((out.lane.share(i as f64), text(i)));
        }
    }

    /// How many levels of categories there are above the first.
    fn levels(&self, w: &Written<'_>) -> usize {
        let outside = matches!(w.side, Place::Outside(_));
        let on = outside && matches!(w.lane.run, Run::Places { .. });
        let cats = self.digest.cats.as_ref().filter(|_| on);
        cats.map_or(0, |c| c.levels.len())
    }

    /// The room an axis takes on its side.
    fn room(&self, w: &Written<'_>) -> f64 {
        let labels = match w.side {
            Place::Outside(_) if w.lane.across => w.fit.depth + 1.2,
            Place::Outside(_) => w.widest.min(w.fit.room) + 3.8,
            _ => 0.0,
        };
        let levels = self.levels(w) as f64 * self.level_size(w);
        let title = w.title.as_ref().map_or(0.0, |(text, t, turn)| {
            let lines = text.lines().count().max(1) as f64;
            let deep = line(t.size) * lines + 3.0;
            let deep = if !w.lane.across && *turn == 0.0 {
                self.wide(t, text) + 6.0
            } else {
                deep
            };
            if labels > 0.0 { deep + 6.0 } else { deep }
        });
        labels + levels + title
    }

    fn level_size(&self, w: &Written<'_>) -> f64 {
        if w.lane.across {
            line(w.t.size) + 5.7
        } else {
            // The widest text of any level.
            let cats = self.digest.cats.as_ref();
            let texts = cats.into_iter().flat_map(|c| &c.levels);
            let widest = texts
                .flat_map(|l| (0..l.len().min(200)).map(|i| category_text(l, i, None)))
                .map(|s| self.wide(&w.t, &s))
                .fold(0.0, f64::max);
            widest + 8.0
        }
    }
}

/// The places with a label on an axis of dates, at least `skip` apart.
fn date_steps(d: &super::data::Dates, skip: usize, axis: &Axis) -> Vec<usize> {
    let asked = axis.major.filter(|m| *m >= 1.0).map(|m| m as usize);
    let (skip, unit) = match (asked, axis.major_unit) {
        (Some(n), unit) => (n, unit.unwrap_or(d.unit)),
        // Past two weeks of days it goes by months.
        (None, _) if d.unit == Unit::Days && skip > 14 => (skip.div_ceil(31), Unit::Months),
        (None, _) => (skip, d.unit),
    };
    if unit == d.unit || d.unit != Unit::Days {
        let times = match (d.unit, unit) {
            (Unit::Months, Unit::Years) => 12,
            _ => 1,
        };
        return (0..d.count).step_by((skip * times).max(1)).collect();
    }
    // The same day of every so many months.
    let (y, m, day) = sg_calc::style::numfmt::serial_to_date(d.first);
    let start = (y - 1900) * 12 + i64::from(m) - 1;
    let months = skip.max(1) as i64 * if unit == Unit::Years { 12 } else { 1 };
    let mut out = Vec::new();
    for n in 0.. {
        let first = super::data::month_start(start + n * months);
        let last = super::data::month_start(start + n * months + 1) - 1;
        let at = (first + i64::from(day) - 1).min(last) - d.first;
        match usize::try_from(at) {
            Ok(at) if at < d.count && out.len() < 1000 => out.push(at),
            _ => break,
        }
    }
    out
}

/// The value at which `axis` crosses a value axis with this scale.
fn crossing(axis: &Axis, s: &Scale) -> f64 {
    match (axis.crosses_at, axis.crosses) {
        (Some(v), _) => s.clamp(v),
        (None, Crossing::Min) => s.min,
        (None, Crossing::Max) => s.max,
        (None, Crossing::Auto) => s.clamp(if s.log.is_some() { s.min } else { 0.0 }),
    }
}

/// Where a part was put by hand, or `rect`.
fn placed(layout: Option<&Layout>, rect: Rect, (w, h): (f64, f64)) -> Rect {
    let Some(l) = layout else {
        return rect;
    };
    Rect::new(
        l.x.map_or(rect.x, |x| x * w),
        l.y.map_or(rect.y, |y| y * h),
        l.w.map_or(rect.w, |v| v * w),
        l.h.map_or(rect.h, |v| v * h),
    )
}

/// The outermost free space, as it is taken.
#[derive(Debug, Clone, Copy)]
struct Free {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Free {
    fn rect(&self) -> Rect {
        let w = (self.right - self.left).max(4.0);
        let h = (self.bottom - self.top).max(4.0);
        Rect::new(self.left, self.top, w, h)
    }
}

/// An entry of a legend.
struct Entry {
    name: String,
    /// The place of its series in the digest, or of its slice.
    series: usize,
    slice: Option<usize>,
}

impl Planner<'_> {
    fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        for (i, s) in self.digest.series.iter().enumerate() {
            let g = &self.spec.groups[s.group];
            if g.kind == Kind::Pie || (g.vary && self.digest.series.len() == 1) {
                for at in 0..s.count().min(2000) {
                    out.push(Entry {
                        name: self.digest.category(at, None),
                        series: i,
                        slice: Some(at),
                    });
                }
            } else {
                out.push(Entry {
                    name: s.name.clone(),
                    series: i,
                    slice: None,
                });
            }
        }
        if let Some(legend) = &self.spec.legend {
            let mut at = 0u32;
            out.retain(|_| {
                at += 1;
                !legend.without.contains(&(at - 1))
            });
            // Beside the chart they are listed as they lie on top of each
            // other.
            let beside = matches!(legend.side, Side::Left | Side::Right | Side::TopRight);
            let piled = self.spec.groups.iter().any(|g| match g.kind {
                Kind::Column => g.grouping != Grouping::Plain,
                Kind::Bar => g.grouping == Grouping::Plain,
                _ => false,
            });
            if beside && piled {
                out.reverse();
            }
        }
        out
    }

    /// Lays out the legend, draws it and takes its room.
    fn legend(&mut self, free: &mut Free, top: f64, (w, h): (f64, f64), over: &mut Draw) {
        let Some(legend) = &self.spec.legend else {
            return;
        };
        let t = self.kind(&legend.style, 10.0, false);
        let mut entries = self.entries();
        if entries.is_empty() {
            return;
        }
        // With a line among them every key is as long as a line's.
        let long = self
            .digest
            .series
            .iter()
            .any(|s| matches!(self.spec.groups[s.group].kind, Kind::Line | Kind::Scatter))
            && self.digest.series.iter().any(|s| {
                let g = &self.spec.groups[s.group];
                g.kind == Kind::Line || joined(&g.series[s.at], g)
            });
        let key = if long { 19.5 } else { t.size * 0.55 };
        // What an entry takes besides its key and name.
        let space = if long { 10.7 } else { 9.8 };
        let beside = matches!(legend.side, Side::Left | Side::Right | Side::TopRight);
        let most = if beside {
            w * 0.4
        } else {
            w - 2.0 * EDGE - 8.0
        } - key
            - space;
        for e in &mut entries {
            e.name = shortened(&e.name, most.max(8.0), &|s| self.wide(&t, s));
        }
        let widths: Vec<f64> = entries.iter().map(|e| self.wide(&t, &e.name)).collect();
        let widest = widths.iter().copied().fold(0.0, f64::max);
        let height = line(t.size);
        let set = legend.layout.and_then(|l| Some((l.w? * w, l.h? * h)));
        // Where each entry's key starts in the box, and its middle down.
        let mut spots: Vec<(f64, f64)> = Vec::new();
        let (bw, bh);
        let as_list = beside && set.is_none_or(|(sw, _)| sw < 2.0 * (widest + key + space));
        if as_list {
            let room = set.map_or(h - top - 2.0 * EDGE, |s| s.1);
            let pitch = height + 5.9;
            let fits = ((room / pitch) + 1e-6).floor().max(1.0) as usize;
            entries.truncate(fits);
            let pitch = set.map_or(pitch, |s| s.1 / entries.len() as f64);
            spots.extend((0..entries.len()).map(|i| (5.0, pitch * (i as f64 + 0.5))));
            bw = widest + key + 11.2;
            bh = pitch * entries.len() as f64;
        } else {
            let room = set.map_or(w - 2.0 * EDGE, |s| s.0);
            let total: f64 = widths.iter().map(|w| w + key + space).sum();
            if total <= room {
                let mut x = 8.0;
                for w in &widths {
                    spots.push((x, (height + 5.9) / 2.0));
                    x += w + key + space;
                }
                bw = total;
                bh = height + 5.9;
            } else {
                let col = widest + key + 5.2;
                let cols = (room / col).floor().max(1.0) as usize;
                let pitch = height + 4.4;
                let most = set.map_or(h * 0.5, |s| s.1);
                let rows = entries.len().div_ceil(cols);
                let rows = rows.min((most / pitch).floor().max(1.0) as usize);
                entries.truncate(rows * cols);
                for i in 0..entries.len() {
                    let (r, c) = (i / cols, i % cols);
                    spots.push((c as f64 * col + 2.0, (r as f64 + 0.5) * pitch + 0.7));
                }
                bw = cols.min(entries.len()) as f64 * col;
                bh = rows as f64 * pitch + 1.5;
            }
        }
        let y = match legend.side {
            Side::Bottom => h - EDGE - bh,
            Side::Top => top + EDGE,
            Side::TopRight => top + EDGE,
            Side::Left | Side::Right => (top + h - bh) / 2.0,
        };
        let x = match legend.side {
            Side::Left => EDGE,
            Side::Right | Side::TopRight => w - EDGE - bw,
            Side::Top | Side::Bottom => (w - bw) / 2.0,
        };
        let area = placed(legend.layout.as_ref(), Rect::new(x, y, bw, bh), (w, h));
        if !legend.overlay && legend.layout.is_none() {
            match legend.side {
                Side::Left => free.left = area.right() + MARGIN,
                Side::Right | Side::TopRight => free.right = area.x - MARGIN,
                Side::Top => free.top = area.bottom() + MARGIN,
                Side::Bottom => free.bottom = area.y - MARGIN,
            }
        }
        let fill = self.colors.fill(&legend.look.fill, None);
        let pen = self.colors.pen(&legend.look.line, None, 0.75);
        over.look(&area, fill, pen.as_ref());
        for (e, (dx, dy)) in entries.iter().zip(spots) {
            let (x, cy) = (area.x + dx, area.y + dy);
            let s = &self.digest.series[e.series];
            let g = &self.spec.groups[s.group];
            let looks = super::marks::Looks::of(self.spec, self.colors, g, &g.series[s.at]);
            looks.key(over, (x, cy, key, t.size * 0.55), e.slice);
            over.text(&t, &e.name, x + key + 2.5, cy, Align::Left);
        }
    }
}

/// Whether the points of a scatter series are joined by a line.
pub fn joined(s: &Series, g: &Group) -> bool {
    match g.kind {
        Kind::Line => true,
        Kind::Scatter => g.joined && s.look.line.paint != Paint::None,
        _ => false,
    }
}

impl Plan {
    /// Lays out a chart `size` points large.
    pub fn of(
        spec: &Spec,
        digest: &Digest,
        links: &[Arc<Points>],
        size: (f64, f64),
        width: Width<'_>,
    ) -> Plan {
        let (w, h) = size;
        let mut p = Planner {
            spec,
            digest,
            links,
            width,
            colors: Colors::of(spec),
            faces: Vec::new(),
        };
        let (mut under, mut over) = (Draw::default(), Draw::default());
        let all = Rect::new(0.0, 0.0, w, h);
        let fill = p.colors.fill(&spec.area.fill, Some(LIGHT));
        let border = p.colors.pen(&spec.area.line, Some(GRAY), 0.75);
        under.look(&all, fill, border.as_ref());
        // Without a series Excel shows nothing else, not even the title.
        if digest.series.is_empty() {
            return Plan {
                size,
                turns: p.colors.turns,
                lanes: spec.groups.iter().map(|_| None).collect(),
                faces: p.faces,
                under: under.items,
                ..Plan::default()
            };
        }

        let mut free = Free {
            left: MARGIN,
            top: MARGIN,
            right: w - MARGIN,
            bottom: h - MARGIN,
        };
        // The title, and where the space under it starts.
        let mut top = 0.0;
        if let Some(title) = &spec.title {
            let t = p.kind(&title.style, 18.0, true);
            let lines = wrap(&p.title_text(title), w * 0.78, &|s| p.wide(&t, s));
            let wide = lines.iter().map(|l| p.wide(&t, l)).fold(0.0, f64::max);
            let tall = line(t.size) * lines.len() as f64 + 3.0;
            let area = Rect::new((w - wide) / 2.0 - 3.0, EDGE, wide + 6.0, tall);
            let area = placed(title.layout.as_ref(), area, size);
            if !title.overlay {
                top = EDGE + tall;
                free.top = top + MARGIN;
            }
            let fill = p.colors.fill(&title.look.fill, None);
            let pen = p.colors.pen(&title.look.line, None, 0.75);
            over.look(&area, fill, pen.as_ref());
            for (i, l) in lines.iter().enumerate() {
                let cy = area.y + 2.6 + line(t.size) * (i as f64 + 0.5);
                over.text(&t, l, area.x + area.w / 2.0, cy, Align::Center);
            }
        }
        p.legend(&mut free, top, size, &mut over);

        let mut plan = Plan {
            size,
            turns: p.colors.turns,
            lanes: spec.groups.iter().map(|_| None).collect(),
            ..Plan::default()
        };
        if spec.groups.iter().any(|g| g.kind == Kind::Pie) {
            p.pie(&mut plan, &free, &mut over);
        } else if !spec.groups.is_empty() {
            p.axes(&mut plan, &free, &mut under, &mut over);
        }
        let digest_series = &digest.series;
        for s in digest_series {
            let series = &spec.groups[s.group].series[s.at];
            let t = series
                .labels
                .any()
                .then(|| p.kind(&series.labels.style, 10.0, false));
            plan.labels.push(t);
        }
        plan.faces = p.faces;
        plan.under = under.items;
        plan.over = over.items;
        plan
    }
}

impl Planner<'_> {
    /// Finds the plot's place among its axes' labels, and draws the axes.
    fn axes(&mut self, plan: &mut Plan, free: &Free, under: &mut Draw, over: &mut Draw) {
        let spec = self.spec;
        let whole = plan.size;
        let inner = spec
            .plot_layout
            .filter(|l| l.inner && l.w.is_some() && l.h.is_some());
        let outer = spec
            .plot_layout
            .filter(|l| !l.inner && l.w.is_some() && l.h.is_some());
        let area = placed(outer.as_ref(), free.rect(), whole);
        let mut plot = placed(inner.as_ref(), area, whole);
        let mut written: Vec<Written<'_>> = Vec::new();
        // Excel picks the steps before category labels take more than a
        // little room.
        let mut basis = plot;
        // Labels need room, which changes the steps, which change the
        // labels: a few rounds settle it.
        for _ in 0..4 {
            written.clear();
            let mut seen: Vec<u32> = Vec::new();
            for g in &spec.groups {
                let lanes = self.lanes(g, &basis);
                let (cat, value) = axes_of(spec, g);
                for (axis, lane, other, other_lane) in [
                    (cat, &lanes.cat, value, &lanes.value),
                    (value, &lanes.value, cat, &lanes.cat),
                ] {
                    let Some(axis) = axis.filter(|a| !seen.contains(&a.id)) else {
                        continue;
                    };
                    seen.push(axis.id);
                    let other = other.map(|o| (o, other_lane));
                    written.push(self.write(axis, lane, other, &plot, whole));
                }
            }
            if inner.is_some() {
                break;
            }
            let next = self.around(&written, &area, &plot, f64::MAX);
            basis = self.around(&written, &area, &plot, 24.0);
            let same = (next.x - plot.x).abs() + (next.y - plot.y).abs() < 0.01
                && (next.w - plot.w).abs() + (next.h - plot.h).abs() < 0.01;
            plot = next;
            if same {
                break;
            }
        }
        if let Some(fill) = self.colors.fill(&spec.plot.fill, None) {
            under.fill(&plot, fill);
        }
        for w in &written {
            self.draw_grid(w, &plot, under);
        }
        if let Some(pen) = self.colors.pen(&spec.plot.line, None, 0.75) {
            under.outline(&plot, &pen);
        }
        for w in &written {
            self.draw_axis(w, &plot, whole, over);
        }
        plan.lanes = spec
            .groups
            .iter()
            .map(|g| Some(self.lanes(g, &basis)))
            .collect();
        plan.plot = Rect0(plot);
    }

    /// `area` without what the labels and titles of the axes take;
    /// categories take at most `most`.
    fn around(&self, written: &[Written<'_>], area: &Rect, plot: &Rect, most: f64) -> Rect {
        let (mut left, mut right, mut top, mut bottom) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for w in written {
            let places = w.lane.scale().is_none();
            let room = self.room(w).min(if places { most } else { f64::MAX });
            match w.outer {
                Side::Left => left = left.max(room),
                Side::Right | Side::TopRight => right = right.max(room),
                Side::Top => top = top.max(room),
                Side::Bottom => bottom = bottom.max(room),
            }
            if !w.lane.across || w.side == Place::Nowhere {
                continue;
            }
            // The first and last labels reach past the plot.
            if w.lane.scale().is_some() {
                let half = |share: f64| {
                    let at = w.labels.iter().find(|l| (l.0 - share).abs() < 1e-6);
                    at.map_or(0.0, |l| self.wide(&w.t, &l.1) / 2.0)
                };
                left = left.max(half(0.0));
                right = right.max(half(1.0));
            } else if w.fit.turn < 0.0 {
                let cos = w.fit.turn.to_radians().cos();
                let reach = (w.widest.min(w.fit.room) + line(w.t.size)) * cos;
                let first = w.labels.iter().map(|l| l.0).fold(1.0, f64::min) * plot.w;
                left = left.max(reach - first - MARGIN.min(area.x));
            }
        }
        let w = (area.w - left - right).max(10.0);
        let h = (area.h - top - bottom).max(5.0);
        Rect::new(area.x + left, area.y + top, w, h)
    }

    /// The lines across the plot.
    fn draw_grid(&self, w: &Written<'_>, plot: &Rect, under: &mut Draw) {
        let Some(grid) = &w.axis.grid else { return };
        let Some(pen) = self.colors.pen(grid, Some(GRAY), 0.75) else {
            return;
        };
        let lines: Vec<[f64; 4]> = self
            .tick_shares(w)
            .into_iter()
            .map(|share| {
                let at = w.lane.point(plot, share);
                if w.lane.across {
                    [at, plot.y, at, plot.bottom()]
                } else {
                    [plot.x, at, plot.right(), at]
                }
            })
            .collect();
        under.lines(&pen, &lines);
    }

    /// Where an axis has its marks.
    fn tick_shares(&self, w: &Written<'_>) -> Vec<f64> {
        match &w.lane.run {
            Run::Value(s) => s.ticks().iter().map(|v| w.lane.share(*v)).collect(),
            Run::Places { count, between } => {
                let skip = w.axis.tick_skip.map_or(w.fit.skip, |n| n as usize).max(1);
                let last = if *between { *count } else { count - 1 };
                (0..=last)
                    .step_by(skip)
                    .map(|i| w.lane.turn(i as f64 / last.max(1) as f64))
                    .collect()
            }
        }
    }

    fn draw_axis(&self, w: &Written<'_>, plot: &Rect, whole: (f64, f64), over: &mut Draw) {
        if w.axis.deleted {
            return;
        }
        let across = w.lane.across;
        // Where the axis is, the other way.
        let at = if across {
            plot.bottom() - w.at * plot.h
        } else {
            plot.x + w.at * plot.w
        };
        if let Some(pen) = self.colors.pen(&w.axis.look.line, Some(GRAY), 0.75) {
            over.lines(
                &pen,
                &[if across {
                    [plot.x, at, plot.right(), at]
                } else {
                    [at, plot.y, at, plot.bottom()]
                }],
            );
            // Out of the plot: away from its middle.
            let away = if w.at > 0.5 { -1.0 } else { 1.0 };
            let (from, to) = match w.axis.ticks {
                Ticks::None => (0.0, 0.0),
                Ticks::In => (-3.0, 0.0),
                Ticks::Out => (0.0, 3.0),
                Ticks::Cross => (-3.0, 3.0),
            };
            if from != to {
                let marks: Vec<[f64; 4]> = self
                    .tick_shares(w)
                    .into_iter()
                    .map(|s| {
                        let p = w.lane.point(plot, s);
                        if across {
                            [p, at + from * away, p, at + to * away]
                        } else {
                            [at - from * away, p, at - to * away, p]
                        }
                    })
                    .collect();
                over.lines(&pen, &marks);
            }
        }
        let edge = match w.side {
            Place::Outside(Side::Bottom) => plot.bottom(),
            Place::Outside(Side::Top) => plot.y,
            Place::Outside(Side::Left) => plot.x,
            Place::Outside(_) => plot.right(),
            _ => at,
        };
        if across {
            self.labels_across(w, plot, edge, over);
        } else {
            let after = matches!(w.side, Place::Outside(Side::Right));
            for (share, text) in &w.labels {
                let y = w.lane.point(plot, *share);
                let text = shortened(text, w.fit.room, &|s| self.wide(&w.t, s));
                if after {
                    over.text(&w.t, &text, edge + 7.4, y, Align::Left);
                } else {
                    over.text(&w.t, &text, edge - 7.4, y, Align::Right);
                }
            }
        }
        self.draw_levels(w, plot, over);
        let Some((text, t, turn)) = &w.title else {
            return;
        };
        let room = self.room(w);
        let half = line(t.size) / 2.0 + 1.5;
        let (x, y) = match w.outer {
            Side::Left => (plot.x - room + half, plot.y + plot.h / 2.0),
            Side::Right | Side::TopRight => (plot.right() + room - half, plot.y + plot.h / 2.0),
            Side::Top => (plot.x + plot.w / 2.0, plot.y - room + half),
            Side::Bottom => (plot.x + plot.w / 2.0, plot.bottom() + room - half),
        };
        let layout = w.axis.title.as_ref().and_then(|t| t.layout);
        let (x, y) = match layout.and_then(|l| Some((l.x?, l.y?))) {
            // The corner of its box was put by hand.
            Some((left, top)) => {
                let long = self.wide(t, text) + 6.0;
                let (bw, bh) = if *turn == 0.0 {
                    (long, 2.0 * half)
                } else {
                    (2.0 * half, long)
                };
                let x = left * whole.0
                    + if *turn == 0.0 && !across {
                        half
                    } else {
                        bw / 2.0
                    };
                (x, top * whole.1 + bh / 2.0)
            }
            None => (x, y),
        };
        if *turn == 0.0 {
            let align = if across { Align::Center } else { Align::Left };
            let x = if across { x } else { x - half };
            for (i, l) in text.lines().enumerate() {
                over.text(t, l, x, y + i as f64 * line(t.size), align);
            }
        } else {
            over.turned(t, text, (x, y), Align::Center, *turn);
        }
    }

    fn labels_across(&self, w: &Written<'_>, plot: &Rect, edge: f64, over: &mut Draw) {
        let above = matches!(w.side, Place::Outside(Side::Top));
        let sign = if above { -1.0 } else { 1.0 };
        let height = line(w.t.size);
        for (share, text) in &w.labels {
            let x = w.lane.point(plot, *share);
            if w.fit.turn == 0.0 {
                let lines = if w.lane.scale().is_some() {
                    vec![text.clone()]
                } else {
                    wrap(text, w.fit.room, &|s| self.wide(&w.t, s))
                };
                let n = lines.len() as f64;
                for (i, l) in lines.iter().enumerate() {
                    if (i + 1) as f64 * height > w.fit.depth + 0.1 {
                        break;
                    }
                    let down = if above { n - 1.0 - i as f64 } else { i as f64 };
                    let y = edge + sign * (5.9 + height * (down + 0.5));
                    let room = w.fit.room.max(self.wide(&w.t, "..."));
                    let l = shortened(l, room, &|s| self.wide(&w.t, s));
                    over.text(&w.t, &l, x, y, Align::Center);
                }
                continue;
            }
            let text = shortened(text, w.fit.room, &|s| self.wide(&w.t, s));
            let (sin, cos) = w.fit.turn.abs().to_radians().sin_cos();
            // The end (or, the other way round, the start) of the text is
            // under its mark.
            let y = edge + sign * (5.4 + height / 2.0 * cos);
            let x = x + if sin > 0.99 {
                0.0
            } else {
                height / 2.0 * sin * 0.5
            };
            let end = (w.fit.turn < 0.0) != above;
            let align = if end { Align::Right } else { Align::Left };
            over.turned(&w.t, &text, (x, y), align, w.fit.turn);
        }
    }

    /// The outer levels of categories, under the labels of the first.
    fn draw_levels(&self, w: &Written<'_>, plot: &Rect, over: &mut Draw) {
        let levels = self.levels(w);
        let Some(cats) = self.digest.cats.as_ref().filter(|_| levels > 0) else {
            return;
        };
        let count = self.digest.places();
        let size = self.level_size(w);
        let pen = self.colors.pen(&w.axis.look.line, Some(GRAY), 0.75);
        let first = if w.lane.across {
            w.fit.depth + 5.4 + 2.0
        } else {
            w.widest.min(w.fit.room) + 10.0
        };
        // The edge of the plot they are beyond, and which way.
        let (edge, sign) = match w.outer {
            Side::Bottom => (plot.bottom(), 1.0),
            Side::Top => (plot.y, -1.0),
            Side::Left => (plot.x, -1.0),
            _ => (plot.right(), 1.0),
        };
        let mut marks: Vec<[f64; 4]> = Vec::new();
        let mut mark = |at: f64, deep: f64| {
            let p = w.lane.point(plot, w.lane.turn(at / count as f64));
            marks.push(if w.lane.across {
                [p, edge, p, edge + sign * deep]
            } else {
                [edge, p, edge + sign * deep, p]
            });
        };
        for (n, level) in cats.levels.iter().enumerate() {
            let middle = edge + sign * (first + size * (n as f64 + 0.5));
            let starts: Vec<usize> = (0..count)
                .filter(|&i| i == 0 || !category_text(level, i, None).is_empty())
                .collect();
            for (k, &from) in starts.iter().enumerate() {
                let to = starts.get(k + 1).copied().unwrap_or(count);
                let mid = w.lane.turn((from + to) as f64 / 2.0 / count as f64);
                let p = w.lane.point(plot, mid);
                let slots = (to - from) as f64 / count as f64;
                let long = if w.lane.across { plot.w } else { size };
                let room = if w.lane.across { slots * long } else { size };
                let text = category_text(level, from, None);
                let text = shortened(&text, room, &|s| self.wide(&w.t, s));
                if w.lane.across {
                    over.text(&w.t, &text, p, middle, Align::Center);
                } else {
                    over.text(&w.t, &text, middle, p, Align::Center);
                }
                mark(from as f64, first + size * (n as f64 + 1.0));
            }
        }
        mark(count as f64, first + size * cats.levels.len() as f64);
        if count <= 400 {
            for i in 0..count {
                mark(i as f64, first);
            }
        }
        if let Some(pen) = pen {
            over.lines(&pen, &marks);
        }
    }

    // ----- Pies ----------------------------------------------------------

    fn pie(&mut self, plan: &mut Plan, free: &Free, over: &mut Draw) {
        let area = match self.spec.plot_layout {
            Some(l) if l.w.is_some() => placed(Some(&l), free.rect(), plan.size),
            _ => free.rect(),
        };
        let Some(s) = self.digest.series.first() else {
            return;
        };
        let g = &self.spec.groups[s.group];
        let series = &g.series[s.at];
        let mut side = area.w.min(area.h);
        let t = self.kind(&series.labels.style, 10.0, false);
        let slices = slices(&s.values, g.start);
        let code = series.labels.code.as_deref();
        let shares = round_shares(&slices, code);
        let texts: Vec<String> = slices
            .iter()
            .zip(shares)
            .map(|(slice, share)| {
                let skip = series.labels.without.contains(&(slice.at as u32));
                if series.labels.any() && !skip && slices.len() <= 500 {
                    label_text(self.digest, &series.labels, s, slice.at, share)
                } else {
                    String::new()
                }
            })
            .collect();
        let room = (plan.size.0 * 0.18).max(30.0);
        let lines: Vec<Vec<String>> = texts
            .iter()
            .map(|text| wrap(text, room, &|s| self.wide(&t, s)))
            .collect();
        let wide = |l: &Vec<String>| l.iter().map(|s| self.wide(&t, s)).fold(0.0, f64::max);
        let outside = series.labels.place == LabelPlace::OutsideEnd;
        if series.labels.any() {
            side -= if outside {
                2.0 * line(t.size) - 3.0
            } else {
                23.8
            };
            if outside {
                let widest = lines.iter().map(wide).fold(0.0, f64::max);
                side = side.min(area.w - 2.0 * widest - 12.0);
            }
        }
        let side = side.max(8.0);
        // Slices pulled out shrink the rest.
        let out = series
            .points
            .iter()
            .filter_map(|p| p.out)
            .fold(series.out, f64::max);
        let pie = Pie {
            x: area.x + area.w / 2.0,
            y: area.y + area.h / 2.0,
            r: side / 2.0 / (1.0 + out.clamp(0.0, 400.0) / 100.0),
        };
        plan.pie = pie;
        plan.plot = Rect0(area);
        for (slice, l) in slices.iter().zip(&lines) {
            if l.iter().all(String::is_empty) {
                continue;
            }
            let middle = (slice.from + slice.to) / 2.0;
            let (sin, cos) = middle.sin_cos();
            let (half_w, half_h) = (wide(l) / 2.0, l.len() as f64 * line(t.size) / 2.0);
            let near = pie.r - 12.5;
            let arc = (slice.to - slice.from) * near;
            let tight = arc < 2.0 * half_w.min(half_h * 1.6);
            let pulled = pulled(series, slice.at) * pie.r;
            let far = pulled
                + match series.labels.place {
                    LabelPlace::Center => pie.r / 2.0,
                    LabelPlace::OutsideEnd => pie.r + 4.0 + half_w * cos.abs() + half_h * sin.abs(),
                    LabelPlace::Auto if tight => {
                        pie.r + 3.0 + half_w * cos.abs() + half_h * sin.abs()
                    }
                    _ => near,
                };
            // Not over the title or the legend.
            let (top, bottom) = (area.y - 7.0 + half_h, area.bottom() + 7.0 - half_h);
            let x = pie.x + far * cos;
            let y = (pie.y + far * sin).max(top).min(bottom.max(top));
            for (i, text) in l.iter().enumerate() {
                let dy = (i as f64 + 0.5) * line(t.size) - half_h;
                over.text(&t, text, x, y + dy, Align::Center);
            }
        }
    }
}

/// How far slice `at` is pulled out, in radii.
pub fn pulled(series: &Series, at: usize) -> f64 {
    let own = series.points.iter().find(|p| p.at as usize == at);
    own.and_then(|p| p.out)
        .unwrap_or(series.out)
        .clamp(0.0, 400.0)
        / 100.0
}

/// A slice of a pie: its value's place, and from where to where it goes,
/// in radians clockwise from the right.
pub struct Slice {
    pub at: usize,
    pub from: f64,
    pub to: f64,
    /// Of the whole.
    pub share: f64,
}

pub fn slices(values: &Points, start: f64) -> Vec<Slice> {
    let value = |n: &f64| if n.is_finite() { n.abs() } else { 0.0 };
    let whole: f64 = values.numbers.iter().map(value).sum();
    if whole <= 0.0 {
        return Vec::new();
    }
    let mut angle = (start - 90.0).to_radians();
    let mut out = Vec::new();
    for (at, n) in values.numbers.iter().enumerate() {
        let share = value(n) / whole;
        if share > 0.0 {
            let to = angle + share * std::f64::consts::TAU;
            out.push(Slice {
                at,
                from: angle,
                to,
                share,
            });
            angle = to;
        }
    }
    out
}

/// The shares of the slices as their labels show them: rounded so that
/// together they are 100%, as Excel does.
fn round_shares(slices: &[Slice], code: Option<&str>) -> Vec<f64> {
    let code = code.filter(|c| c.contains('%')).unwrap_or("0%");
    let after = code.split_once('.').map_or("", |(_, after)| after);
    let digits = after.chars().take_while(|c| matches!(c, '0' | '#')).count();
    let whole = 100.0 * 10f64.powi(i32::try_from(digits.min(9)).unwrap_or(0));
    let mut out: Vec<f64> = slices.iter().map(|s| (s.share * whole).floor()).collect();
    let mut order: Vec<usize> = (0..slices.len()).collect();
    let rest = |i: &usize| slices[*i].share * whole - (slices[*i].share * whole).floor();
    order.sort_by(|a, b| rest(b).total_cmp(&rest(a)));
    let missing = (whole - out.iter().sum::<f64>()).clamp(0.0, 1e6) as usize;
    for i in order.into_iter().take(missing) {
        out[i] += 1.0;
    }
    out.iter().map(|n| n / whole).collect()
}

/// What the label of a point says.
pub fn label_text(
    digest: &Digest,
    labels: &Labels,
    s: &super::data::SeriesData,
    at: usize,
    share: f64,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if labels.series {
        parts.push(s.name.clone());
    }
    if labels.category {
        parts.push(match &s.xs {
            Some(xs) => category_text(xs, at, None),
            None => digest.category(at, None),
        });
    }
    let code = labels.code.as_deref();
    if labels.value {
        let v = s.values.numbers.get(at).copied().unwrap_or(f64::NAN);
        if v.is_finite() {
            parts.push(formatted(code.unwrap_or(&s.values.code), v));
        }
    }
    if labels.percent {
        let code = code.filter(|c| c.contains('%')).unwrap_or("0%");
        parts.push(formatted(code, share));
    }
    parts.join(labels.separator.as_deref().unwrap_or(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_add_up_to_the_whole() {
        let values = Points {
            numbers: vec![120.0, 150.0, 90.0, 170.0, 200.0, 160.0],
            ..Points::default()
        };
        let slices = slices(&values, 0.0);
        let percent = |code| -> Vec<f64> {
            let shares = round_shares(&slices, code);
            shares.iter().map(|s| (s * 1000.0).round() / 10.0).collect()
        };
        // As Excel labels them: 13.48% is 14% here.
        assert_eq!(percent(None), [14.0, 17.0, 10.0, 19.0, 22.0, 18.0]);
        let fine: f64 = percent(Some("0.0%")).iter().sum();
        assert!((fine - 100.0).abs() < 1e-9);
    }

    #[test]
    fn lines_break_between_words() {
        let width = |s: &str| s.chars().count() as f64;
        assert_eq!(wrap("two more words", 8.0, &width), ["two more", "words"]);
        assert_eq!(wrap("unbreakable a", 4.0, &width), ["unbreakable", "a"]);
        assert_eq!(shortened("Office supplies", 9.0, &width), "Office...");
    }
}
