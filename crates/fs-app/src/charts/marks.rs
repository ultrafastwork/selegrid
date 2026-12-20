//! The shapes of a chart's series: columns, bars, lines, markers, slices
//! and their data labels. Nothing is measured here, so the shapes of a
//! large chart are made on a worker thread; however many points it has,
//! no more is drawn than its pixels can show.

use std::collections::HashMap;
use std::sync::Arc;

use fs_calc::chart::{
    Blanks, Group, Grouping, Ink, Kind, LabelPlace, Look, Marker, Paint, PointLook, Series, Spec,
    Symbol,
};
use fs_render::scene::{Align, Item, Pen, Rect, Role, Seg};

use super::data::{Digest, SeriesData};
use super::plan::{
    Colors, Draw, Lanes, PX, Plan, joined, label_text, line, pulled, series_ink, slices,
};

/// Above this many, markers are drawn as the pixels they cover.
const MANY_MARKERS: usize = 1_500;
/// The same for the lines of a series whose points are in no order.
const MANY_LINES: usize = 20_000;
/// No one reads more labels than this.
const MANY_LABELS: usize = 2_000;

/// How a series (or one point of it) is drawn.
#[derive(Debug, Clone)]
pub struct Looks<'a> {
    spec: &'a Spec,
    colors: Colors,
    kind: Kind,
    vary: bool,
    joined: bool,
    markers: bool,
    series: &'a Series,
}

/// A marker, worked out. The size is in points.
#[derive(Debug, Clone, PartialEq)]
struct Mark {
    symbol: Symbol,
    size: f64,
    fill: Option<Role>,
    pen: Option<Pen>,
}

impl<'a> Looks<'a> {
    pub fn of(spec: &'a Spec, colors: Colors, g: &Group, series: &'a Series) -> Looks<'a> {
        let alone = g.series.len() == 1 || g.kind == Kind::Pie;
        Looks {
            spec,
            colors,
            kind: g.kind,
            vary: g.vary && alone,
            joined: joined(series, g),
            markers: g.markers,
            series,
        }
    }

    fn point(&self, at: Option<usize>) -> Option<&'a PointLook> {
        let at = at?;
        self.series.points.iter().find(|p| p.at as usize == at)
    }

    /// The color Excel picks for it.
    fn auto(&self, at: Option<usize>) -> Ink {
        let index = match at {
            Some(at) if self.vary => u32::try_from(at).unwrap_or(0),
            _ => self.series.index,
        };
        series_ink(self.spec, index)
    }

    fn look(&self, at: Option<usize>) -> Look {
        let own = self.series.look;
        let Some(p) = self.point(at) else {
            return own;
        };
        let mut look = p.look;
        if look.fill == Paint::Auto {
            look.fill = own.fill;
        }
        if look.line.paint == Paint::Auto {
            look.line = own.line;
        }
        look
    }

    /// The fill and outline of a column or slice.
    fn solid(&self, at: Option<usize>) -> (Option<Role>, Option<Pen>) {
        let look = self.look(at);
        (
            self.colors.fill(&look.fill, Some(self.auto(at))),
            self.colors.pen(&look.line, None, 0.75),
        )
    }

    fn line(&self) -> Option<Pen> {
        if !self.joined {
            return None;
        }
        let auto = Some(self.auto(None));
        let pen = self.colors.pen(&self.series.look.line, auto, 2.25);
        pen.map(|p| Pen { round: true, ..p })
    }

    fn mark(&self, at: Option<usize>) -> Option<Mark> {
        let own: &Marker = &self.series.marker;
        let marker = self
            .point(at)
            .and_then(|p| p.marker.as_ref())
            .unwrap_or(own);
        let symbol = match marker.symbol.or(own.symbol) {
            Some(symbol) => symbol?,
            None if !self.markers => return None,
            None => [
                Symbol::Diamond,
                Symbol::Square,
                Symbol::Triangle,
                Symbol::X,
                Symbol::Star,
                Symbol::Circle,
                Symbol::Plus,
                Symbol::Dot,
                Symbol::Dash,
            ][self.series.index as usize % 9],
        };
        let auto = Some(self.auto(at));
        let open = matches!(symbol, Symbol::X | Symbol::Star | Symbol::Plus);
        Some(Mark {
            symbol,
            size: marker
                .size
                .or(own.size)
                .unwrap_or(if self.spec.plain { 7.0 } else { 5.0 }),
            fill: self.colors.fill(&marker.look.fill, auto.filter(|_| !open)),
            pen: self.colors.pen(&marker.look.line, auto, 0.75),
        })
    }

    /// Its key in the legend: from `x` on, `w` wide and `h` high.
    pub fn key(&self, out: &mut Draw, (x, cy, w, h): (f64, f64, f64, f64), at: Option<usize>) {
        match self.kind {
            Kind::Line | Kind::Scatter => {
                if let Some(pen) = self.line() {
                    out.lines(&pen, &[[x, cy, x + w, cy]]);
                }
                if let Some(m) = self.mark(at) {
                    let mut path = Vec::new();
                    symbol(&mut path, &m, (x + w / 2.0) * PX, cy * PX);
                    out.items.push(shape(path, m.fill, m.pen));
                }
            }
            _ => {
                let (fill, pen) = self.solid(at);
                // Half of a line around it is inside, as around a slice.
                let (left, top) = ((x * PX).round(), ((cy - h / 2.0) * PX).round());
                let (wide, high) = ((w * PX).round(), (h * PX).round());
                let rect = Seg::Rect([left as f32, top as f32, wide as f32, high as f32]);
                out.items.push(shape(vec![rect], fill, pen));
            }
        }
    }
}

fn shape(path: Vec<Seg>, fill: Option<Role>, line: Option<Pen>) -> Item {
    Item::Path {
        path: path.into(),
        fill,
        line,
    }
}

/// Adds a marker around (`x`, `y`), in pixels.
fn symbol(path: &mut Vec<Seg>, m: &Mark, x: f64, y: f64) {
    let r = m.size * PX / 2.0;
    let p = |dx: f64, dy: f64| ((x + dx * r) as f32, (y + dy * r) as f32);
    let polygon = |path: &mut Vec<Seg>, corners: &[(f64, f64)]| {
        for (i, (dx, dy)) in corners.iter().enumerate() {
            let (x, y) = p(*dx, *dy);
            path.push(if i == 0 {
                Seg::Move(x, y)
            } else {
                Seg::Line(x, y)
            });
        }
        path.push(Seg::Close);
    };
    let strokes = |path: &mut Vec<Seg>, lines: &[[f64; 4]]| {
        for [a, b, c, d] in lines {
            let (x0, y0) = p(*a, *b);
            let (x1, y1) = p(*c, *d);
            path.extend([Seg::Move(x0, y0), Seg::Line(x1, y1)]);
        }
    };
    let cross = [[-1.0, -1.0, 1.0, 1.0], [-1.0, 1.0, 1.0, -1.0]];
    match m.symbol {
        Symbol::Circle => {
            path.push(Seg::Move((x + r) as f32, y as f32));
            path.push(Seg::Arc {
                x: x as f32,
                y: y as f32,
                r: r as f32,
                from: 0.0,
                to: std::f32::consts::TAU,
            });
            path.push(Seg::Close);
        }
        Symbol::Square => polygon(path, &[(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]),
        Symbol::Diamond => polygon(path, &[(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]),
        Symbol::Triangle => polygon(path, &[(0.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]),
        Symbol::X => strokes(path, &cross),
        Symbol::Star => {
            strokes(path, &cross);
            strokes(path, &[[0.0, -1.0, 0.0, 1.0]]);
        }
        Symbol::Plus => strokes(path, &[[0.0, -1.0, 0.0, 1.0], [-1.0, 0.0, 1.0, 0.0]]),
        Symbol::Dash => polygon(path, &[(-1.0, -0.3), (1.0, -0.3), (1.0, 0.3), (-1.0, 0.3)]),
        Symbol::Dot => polygon(path, &[(0.0, -0.3), (1.0, -0.3), (1.0, 0.3), (0.0, 0.3)]),
    }
}

/// The pixels of the plot something covers: what is drawn of points too
/// many to draw one by one.
struct Raster {
    x: f64,
    y: f64,
    w: usize,
    h: usize,
    on: Vec<bool>,
}

impl Raster {
    fn over(plot: &Rect) -> Raster {
        // A marker on the edge reaches outside.
        let edge = 8.0;
        let (w, h) = (
            (plot.w + 2.0 * edge).clamp(1.0, 8_000.0) as usize,
            (plot.h + 2.0 * edge).clamp(1.0, 8_000.0) as usize,
        );
        Raster {
            x: plot.x.round() - edge,
            y: plot.y.round() - edge,
            w,
            h,
            on: vec![false; w * h],
        }
    }

    /// The pixels of a disc, around its middle one.
    fn disc(size: f64) -> Vec<(i64, i64)> {
        let r = (size / 2.0).max(0.5);
        let n = r.ceil() as i64;
        let inside = |dx: i64, dy: i64| (dx * dx + dy * dy) as f64 <= r * r;
        (-n..=n)
            .flat_map(|dy| (-n..=n).map(move |dx| (dx, dy)))
            .filter(|(dx, dy)| inside(*dx, *dy))
            .collect()
    }

    fn set(&mut self, x: i64, y: i64) {
        if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
            && x < self.w
            && y < self.h
        {
            self.on[y * self.w + x] = true;
        }
    }

    /// `stamped`: the middles already drawn.
    fn stamp(&mut self, disc: &[(i64, i64)], stamped: &mut [bool], x: f64, y: f64) {
        let (x, y) = ((x - self.x).floor() as i64, (y - self.y).floor() as i64);
        let at = usize::try_from(y)
            .ok()
            .zip(usize::try_from(x).ok())
            .filter(|(y, x)| *x < self.w && *y < self.h)
            .map(|(y, x)| y * self.w + x);
        let Some(at) = at.filter(|at| !stamped[*at]) else {
            return;
        };
        stamped[at] = true;
        for (dx, dy) in disc {
            self.set(x + dx, y + dy);
        }
    }

    /// Rows of pixels side by side, those of equal rows joined.
    fn path(&self) -> Vec<Seg> {
        let mut out = Vec::new();
        let mut open: Vec<(usize, usize, usize)> = Vec::new();
        for y in 0..=self.h {
            let mut runs = Vec::new();
            if y < self.h {
                let row = &self.on[y * self.w..(y + 1) * self.w];
                let mut x = 0;
                while x < self.w {
                    if !row[x] {
                        x += 1;
                        continue;
                    }
                    let from = x;
                    while x < self.w && row[x] {
                        x += 1;
                    }
                    runs.push((from, x));
                }
            }
            let mut still = Vec::with_capacity(runs.len());
            let mut old = open.iter().peekable();
            for (from, to) in runs {
                while old.next_if(|o| o.0 < from).is_some() {}
                let top = old.peek().filter(|o| o.0 == from && o.1 == to);
                still.push((from, to, top.map_or(y, |o| o.2)));
            }
            for (from, to, top) in &open {
                if !still.contains(&(*from, *to, *top)) {
                    out.push(Seg::Rect([
                        (self.x + *from as f64) as f32,
                        (self.y + *top as f64) as f32,
                        (to - from) as f32,
                        (y - top) as f32,
                    ]));
                }
            }
            open = still;
        }
        out
    }
}

/// The shapes of every series, in drawing order, over the plan's `under`.
pub fn draw(spec: &Spec, digest: &Digest, plan: &Plan) -> Vec<Item> {
    let mut out = Draw::default();
    let colors = Colors { turns: plan.turns };
    let plot = plan.plot.0;
    for (n, s) in digest.series.iter().enumerate() {
        let Some(g) = spec.groups.get(s.group) else {
            continue;
        };
        let Some(series) = g.series.get(s.at) else {
            continue;
        };
        let looks = Looks::of(spec, colors, g, series);
        if g.kind == Kind::Pie {
            pie(&mut out, &looks, s, plan, g.start);
            continue;
        }
        let Some(lanes) = plan.lanes.get(s.group).and_then(Option::as_ref) else {
            continue;
        };
        let placed = Placed {
            spec,
            digest,
            s,
            g,
            lanes,
            plot,
        };
        match g.kind {
            Kind::Column | Kind::Bar => placed.columns(&mut out, &looks),
            _ => placed.line(&mut out, &looks),
        }
        let _ = n;
    }
    // Labels over every series.
    for (s, t) in digest.series.iter().zip(&plan.labels) {
        let (Some(t), Some(g)) = (t, spec.groups.get(s.group)) else {
            continue;
        };
        let lanes = plan.lanes.get(s.group).and_then(Option::as_ref);
        if let Some(lanes) = lanes.filter(|_| g.kind != Kind::Pie) {
            let placed = Placed {
                spec,
                digest,
                s,
                g,
                lanes,
                plot,
            };
            placed.labels(&mut out, &g.series[s.at], t);
        }
    }
    out.items
}

fn pie(out: &mut Draw, looks: &Looks<'_>, s: &SeriesData, plan: &Plan, start: f64) {
    let pie = plan.pie;
    let slices = slices(&s.values, start);
    for slice in &slices {
        let (fill, pen) = looks.solid(Some(slice.at));
        let far = pulled(looks.series, slice.at) * pie.r;
        let middle = (slice.from + slice.to) / 2.0;
        let x = ((pie.x + far * middle.cos()) * PX) as f32;
        let y = ((pie.y + far * middle.sin()) * PX) as f32;
        let r = (pie.r * PX) as f32;
        let (from, to) = (slice.from as f32, slice.to as f32);
        let mut path = Vec::with_capacity(4);
        if slices.len() == 1 {
            path.push(Seg::Move(x + r * from.cos(), y + r * from.sin()));
        } else {
            path.push(Seg::Move(x, y));
        }
        path.push(Seg::Arc { x, y, r, from, to });
        path.push(Seg::Close);
        out.items.push(shape(path, fill, pen));
    }
}

/// A series on its axes.
struct Placed<'a> {
    spec: &'a Spec,
    digest: &'a Digest,
    s: &'a SeriesData,
    g: &'a Group,
    lanes: &'a Lanes,
    plot: Rect,
}

impl Placed<'_> {
    /// Where a value is on the value axis, in points along the chart.
    fn value(&self, v: f64) -> f64 {
        let lane = &self.lanes.value;
        lane.point(&self.plot, lane.share(v).clamp(-20.0, 21.0))
    }

    /// Where a place (in categories from the first) or an X is.
    fn along(&self, place: f64) -> f64 {
        let lane = &self.lanes.cat;
        lane.point(&self.plot, lane.share(place).clamp(-20.0, 21.0))
    }

    /// From where to where in its slot a column of this series is: shares
    /// of the slot.
    fn slot(&self) -> (f64, f64) {
        let mine = |s: &&SeriesData| s.group == self.s.group;
        let all = self.digest.series.iter().filter(mine);
        let (count, at) = if self.g.grouping == Grouping::Plain {
            let at = all.clone().take_while(|s| s.at != self.s.at).count();
            (all.count().max(1) as f64, at as f64)
        } else {
            (1.0, 0.0)
        };
        let step = 1.0 - self.g.overlap / 100.0;
        let step = if self.g.grouping == Grouping::Plain {
            step
        } else {
            0.0
        };
        let gap = self.g.gap / 100.0;
        let wide = 1.0 / (1.0 + (count - 1.0) * step + gap);
        let from = wide * (gap / 2.0 + at * step);
        (from, from + wide)
    }

    /// The ends of a column along the value axis, inside the plot.
    fn ends(&self, i: usize) -> Option<(f64, f64)> {
        let (from, to) = self.s.span(i)?;
        let scale = self.lanes.value.scale()?;
        let from = if self.s.stacked.is_some() && from != 0.0 {
            from
        } else {
            self.lanes.base
        };
        if scale.log.is_some() && to <= 0.0 {
            return None;
        }
        Some((scale.clamp(from), scale.clamp(to)))
    }

    fn columns(&self, out: &mut Draw, looks: &Looks<'_>) {
        let (from, to) = self.slot();
        let upright = !self.lanes.value.across;
        let places = self.digest.places() as f64;
        let length = if upright { self.plot.w } else { self.plot.h };
        let wide = ((to - from) * length / places * PX).round().max(1.0);
        // Free at the start of a slot.
        let gap = (to - from) * self.g.gap / 200.0;
        // By look: rectangles as left, top, right, bottom in pixels.
        let mut looked: Vec<Batch> = Vec::new();
        let special: HashMap<usize, ()> = looks
            .series
            .points
            .iter()
            .map(|p| (p.at as usize, ()))
            .collect();
        for i in 0..self.s.count() {
            let Some((a, b)) = self.ends(i) else { continue };
            let Some(place) = self.digest.place(i) else {
                continue;
            };
            if a == b {
                continue;
            }
            let left = if upright && self.g.overlap == 0.0 && !self.lanes.cat.reversed {
                // Side by side without a gap: each starts where the one
                // before it ends.
                let nth = ((from - gap) / (to - from)).round();
                (self.along(place - 0.5 + gap) * PX).round() + nth * wide
            } else {
                let ends = (self.along(place - 0.5 + from), self.along(place - 0.5 + to));
                (ends.0.min(ends.1) * PX).round()
            };
            let (p, q) = ((self.value(a) * PX).round(), (self.value(b) * PX).round());
            let (near, far) = (p.min(q), p.max(q).max(p.min(q) + 1.0));
            let negative = looks.series.invert && self.s.span(i).is_some_and(|s| s.1 < 0.0);
            let own = looks.vary || special.contains_key(&i);
            let key = (own.then_some(i), negative);
            let rect = if upright {
                [left, near, left + wide, far]
            } else {
                [near, left, far, left + wide]
            };
            match looked.iter_mut().rev().take(2).find(|l| l.0 == key) {
                // Columns on the same pixels become one.
                Some((_, rects)) => match rects.last_mut() {
                    Some(last) if upright && last[0] == rect[0] => {
                        last[1] = last[1].min(rect[1]);
                        last[3] = last[3].max(rect[3]);
                    }
                    Some(last) if !upright && last[1] == rect[1] => {
                        last[0] = last[0].min(rect[0]);
                        last[2] = last[2].max(rect[2]);
                    }
                    _ => rects.push(rect),
                },
                None => looked.push((key, vec![rect])),
            }
        }
        for ((at, negative), rects) in looked {
            let (mut fill, pen) = looks.solid(at);
            if negative {
                fill = Some(looks.colors.role(&Ink::neutral(0xff_ff_ff)));
            }
            let path = rects
                .iter()
                .map(|[l, t, r, b]| {
                    Seg::Rect([*l as f32, *t as f32, (r - l) as f32, (b - t) as f32])
                })
                .collect();
            out.items.push(shape(path, fill, pen));
        }
    }

    /// Where point `i` is, in pixels; `Err`: nowhere, and whether the line
    /// goes on past it.
    fn point(&self, i: usize) -> Result<(f64, f64), bool> {
        let x = match &self.s.xs {
            Some(xs) => xs.numbers.get(i).copied().unwrap_or(f64::NAN),
            None if self.g.kind == Kind::Scatter => i as f64 + 1.0,
            None => self.digest.place(i).unwrap_or(f64::NAN),
        };
        let mut y = match &self.s.stacked {
            Some(s) => s.get(i).map_or(f64::NAN, |s| s.1),
            None => self.s.values.numbers.get(i).copied().unwrap_or(f64::NAN),
        };
        if self.s.values.is_na(i) && !self.spec.na_is_blank {
            return Err(true);
        }
        if !y.is_finite() {
            match self.spec.blanks {
                Blanks::Gap => return Err(false),
                Blanks::Span => return Err(true),
                Blanks::Zero => y = 0.0,
            }
        }
        if !x.is_finite() {
            return Err(false);
        }
        let log = self.lanes.value.scale().is_some_and(|s| s.log.is_some());
        if log && y <= 0.0 {
            return Err(false);
        }
        Ok((self.along(x) * PX, self.value(y) * PX))
    }

    /// The points in the order the line takes, and the lines they make.
    fn runs(&self) -> Vec<Vec<(usize, f64, f64)>> {
        let mut order: Vec<usize> = (0..self.s.count()).collect();
        // Along dates, a line goes from the first date to the last.
        if self.g.kind == Kind::Line && self.digest.dates.is_some() {
            order.sort_by(|a, b| {
                let at = |i: &usize| self.digest.place(*i).unwrap_or(f64::MAX);
                at(a).total_cmp(&at(b))
            });
        }
        let mut runs = vec![Vec::new()];
        for i in order {
            match self.point(i) {
                Ok((x, y)) => {
                    if let Some(run) = runs.last_mut() {
                        run.push((i, x, y));
                    }
                }
                Err(true) => {}
                Err(false) => runs.push(Vec::new()),
            }
        }
        runs.retain(|r| !r.is_empty());
        runs
    }

    fn line(&self, out: &mut Draw, looks: &Looks<'_>) {
        let runs = self.runs();
        let r = self.plot;
        let plot = Rect::new(r.x * PX, r.y * PX, r.w * PX, r.h * PX);
        let inside = |x: f64, y: f64| {
            x >= plot.x - 0.5
                && x <= plot.right() + 0.5
                && y >= plot.y - 0.5
                && y <= plot.bottom() + 0.5
        };
        if let Some(pen) = looks.line() {
            let clipped = runs.iter().flatten().any(|p| !inside(p.1, p.2));
            if clipped {
                out.items.push(Item::PushClip(plot));
            }
            self.draw_line(out, &runs, pen, looks.series.smooth, &plot);
            if clipped {
                out.items.push(Item::PopClip);
            }
        }
        let points: Vec<(usize, f64, f64)> = runs
            .into_iter()
            .flatten()
            .filter(|p| inside(p.1, p.2))
            .collect();
        let Some(mark) = looks.mark(None) else {
            // Single points may have one of their own.
            for p in looks.series.points.iter().filter(|p| p.marker.is_some()) {
                let at = p.at as usize;
                let place = points.iter().find(|q| q.0 == at);
                if let (Some(m), Some((_, x, y))) = (looks.mark(Some(at)), place) {
                    let mut path = Vec::new();
                    symbol(&mut path, &m, *x, *y);
                    out.items.push(shape(path, m.fill, m.pen));
                }
            }
            return;
        };
        if points.len() > MANY_MARKERS {
            let mut raster = Raster::over(&plot);
            let disc = Raster::disc(mark.size * PX);
            let mut stamped = vec![false; raster.on.len()];
            for (_, x, y) in &points {
                raster.stamp(&disc, &mut stamped, *x, *y);
            }
            let role = mark.fill.or(mark.pen.map(|p| p.role));
            out.items.push(shape(raster.path(), role, None));
            return;
        }
        let own = |i: usize| looks.vary || looks.point(Some(i)).is_some();
        let mut path = Vec::new();
        let mut special = Vec::new();
        for (i, x, y) in points {
            if own(i) {
                if let Some(m) = looks.mark(Some(i)) {
                    let mut path = Vec::new();
                    symbol(&mut path, &m, x, y);
                    special.push(shape(path, m.fill, m.pen));
                }
            } else {
                symbol(&mut path, &mark, x, y);
            }
        }
        if !path.is_empty() {
            out.items.push(shape(path, mark.fill, mark.pen));
        }
        out.items.append(&mut special);
    }

    fn draw_line(
        &self,
        out: &mut Draw,
        runs: &[Vec<(usize, f64, f64)>],
        pen: Pen,
        smooth: bool,
        plot: &Rect,
    ) {
        let mut path: Vec<Seg> = Vec::new();
        for run in runs {
            let thin = thinned(run, plot.w);
            if smooth && thin.len() == run.len() && thin.len() > 2 {
                curve(&mut path, &thin);
                continue;
            }
            for (i, (x, y)) in thin.iter().enumerate() {
                path.push(if i == 0 {
                    Seg::Move(*x as f32, *y as f32)
                } else {
                    Seg::Line(*x as f32, *y as f32)
                });
            }
        }
        if path.len() <= MANY_LINES {
            if !path.is_empty() {
                out.items.push(shape(path, None, Some(pen)));
            }
            return;
        }
        // A scribble: the pixels it covers.
        let mut raster = Raster::over(plot);
        let disc = Raster::disc(pen.width);
        let mut stamped = vec![false; raster.on.len()];
        let mut last: Option<(f64, f64)> = None;
        for seg in path {
            let (x, y) = match seg {
                Seg::Move(x, y) | Seg::Line(x, y) => (f64::from(x), f64::from(y)),
                _ => continue,
            };
            if let (Seg::Line(..), Some((px, py))) = (seg, last) {
                let steps = (x - px)
                    .abs()
                    .max((y - py).abs())
                    .ceil()
                    .clamp(1.0, 20_000.0);
                for k in 0..=steps as usize {
                    let t = k as f64 / steps;
                    raster.stamp(&disc, &mut stamped, px + (x - px) * t, py + (y - py) * t);
                }
            }
            last = Some((x, y));
        }
        out.items.push(shape(raster.path(), Some(pen.role), None));
    }

    fn labels(&self, out: &mut Draw, series: &Series, t: &super::plan::Type) {
        let labels = &series.labels;
        let half = line(t.size) / 2.0;
        let count = self.s.count().min(MANY_LABELS);
        let column = matches!(self.g.kind, Kind::Column | Kind::Bar);
        let place = match labels.place {
            LabelPlace::Auto if !column => LabelPlace::Right,
            LabelPlace::Auto if self.g.grouping == Grouping::Plain => LabelPlace::OutsideEnd,
            LabelPlace::Auto => LabelPlace::Center,
            p => p,
        };
        let slot = column.then(|| self.slot());
        for i in 0..count {
            if labels.without.contains(&(i as u32)) {
                continue;
            }
            let text = label_text(self.digest, labels, self.s, i, 0.0);
            if text.is_empty() {
                continue;
            }
            let Some((from, to)) = slot else {
                let Ok((x, y)) = self.point(i) else { continue };
                let (x, y) = (x / PX, y / PX);
                let gap = series.marker.size.unwrap_or(5.0) / 2.0 + 3.0;
                let (x, y, align) = match place {
                    LabelPlace::Left => (x - gap - 2.5, y, Align::Right),
                    LabelPlace::Above => (x, y - gap - half, Align::Center),
                    LabelPlace::Below => (x, y + gap + half, Align::Center),
                    LabelPlace::Center => (x, y, Align::Center),
                    _ => (x + gap + 2.5, y, Align::Left),
                };
                out.text(t, &text, x, y, align);
                continue;
            };
            let (Some((a, b)), Some(at)) = (self.ends(i), self.digest.place(i)) else {
                continue;
            };
            let middle = self.along(at - 0.5 + (from + to) / 2.0);
            let (base, end) = (self.value(a), self.value(b));
            // Which way the column goes on the chart.
            let sign = match end - base {
                d if d != 0.0 => d.signum(),
                _ if self.lanes.value.across => 1.0,
                _ => -1.0,
            };
            let (spot, side) = match place {
                LabelPlace::Center => ((base + end) / 2.0, 0.0),
                LabelPlace::InsideEnd => (end, -1.0),
                LabelPlace::InsideBase => (base, 1.0),
                _ => (end, 1.0),
            };
            if self.lanes.value.across {
                let (x, align) = match (side * sign).total_cmp(&0.0) {
                    std::cmp::Ordering::Greater => (spot + 4.0, Align::Left),
                    std::cmp::Ordering::Less => (spot - 4.0, Align::Right),
                    std::cmp::Ordering::Equal => (spot, Align::Center),
                };
                let x = if side == 0.0 { spot } else { x };
                let align = if side == 0.0 { Align::Center } else { align };
                out.text(t, &text, x, middle, align);
            } else {
                let y = spot + side * sign * (half + 2.5);
                out.text(t, &text, middle, y, Align::Center);
            }
        }
    }
}

/// The columns of one look: whose it is, whether they are negative ones
/// drawn the other way round, and where they are.
type Batch = ((Option<usize>, bool), Vec<[f64; 4]>);

/// A line's points without those no one could see: of the many above one
/// pixel only the first, last, highest and lowest.
fn thinned(run: &[(usize, f64, f64)], width: f64) -> Vec<(f64, f64)> {
    let all = || run.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>();
    if (run.len() as f64) < width * 3.0 {
        return all();
    }
    let sorted = run.windows(2).all(|w| w[0].1 <= w[1].1);
    let mut out: Vec<(f64, f64)> = Vec::new();
    if !sorted {
        for (_, x, y) in run {
            let near = |p: &(f64, f64)| (p.0 - x).abs() < 0.5 && (p.1 - y).abs() < 0.5;
            if !out.last().is_some_and(near) {
                out.push((*x, *y));
            }
        }
        return out;
    }
    let mut i = 0;
    while i < run.len() {
        let pixel = run[i].1.floor();
        let end = run[i..].iter().position(|p| p.1.floor() != pixel);
        let bucket = &run[i..end.map_or(run.len(), |e| i + e)];
        i += bucket.len();
        let by = |a: &&(usize, f64, f64), b: &&(usize, f64, f64)| a.2.total_cmp(&b.2);
        let low = bucket.iter().min_by(by);
        let high = bucket.iter().max_by(by);
        let mut keep: Vec<&(usize, f64, f64)> = [bucket.first(), low, high, bucket.last()]
            .into_iter()
            .flatten()
            .collect();
        keep.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        keep.dedup_by_key(|p| p.0);
        out.extend(keep.iter().map(|p| (p.1, p.2)));
    }
    out
}

/// A curve through every point, as Excel's smoothed lines go.
fn curve(path: &mut Vec<Seg>, p: &[(f64, f64)]) {
    let at = |i: usize| p[i.min(p.len() - 1)];
    path.push(Seg::Move(p[0].0 as f32, p[0].1 as f32));
    for i in 0..p.len() - 1 {
        let (a, b, c, d) = (at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2));
        path.push(Seg::Curve([
            (b.0 + (c.0 - a.0) / 6.0) as f32,
            (b.1 + (c.1 - a.1) / 6.0) as f32,
            (c.0 - (d.0 - b.0) / 6.0) as f32,
            (c.1 - (d.1 - b.1) / 6.0) as f32,
            c.0 as f32,
            c.1 as f32,
        ]));
    }
}

/// All of a chart in the order it is drawn.
pub fn whole(plan: &mut Plan, marks: Vec<Item>) -> Vec<Item> {
    let mut items = std::mem::take(&mut plan.under);
    items.extend(marks);
    items.append(&mut plan.over);
    items
}

/// What is shown in place of a chart we can't draw.
pub fn placeholder(what: &str, (w, h): (f64, f64), font: u32) -> Arc<[Item]> {
    let gray = |rgb, alpha| Role::Ink {
        rgb,
        turns: true,
        alpha,
    };
    let (wide, tall) = (w as f32, h as f32);
    let mut items = vec![shape(
        vec![Seg::Rect([0.5, 0.5, wide - 1.0, tall - 1.0])],
        Some(gray(0xf7_f7_f7, 255)),
        Some(Pen {
            role: gray(0xa6_a6_a6, 255),
            width: 1.0,
            dash: vec![4.0, 3.0],
            round: false,
        }),
    )];
    items.push(Item::PushClip(Rect::new(0.0, 0.0, w, h)));
    // Small columns, so it reads as a chart.
    if h > 90.0 && w > 60.0 {
        let (x, y) = ((w / 2.0).round() as f32, (h / 2.0).round() as f32 - 8.0);
        let bars = [(-18.0, 14.0), (-5.0, 26.0), (8.0, 19.0)];
        let path = bars
            .map(|(dx, high)| Seg::Rect([x + dx, y - high, 9.0, high]))
            .to_vec();
        items.push(shape(path, Some(gray(0xa6_a6_a6, 255)), None));
    }
    let middle = if h > 90.0 { h / 2.0 + 14.0 } else { h / 2.0 };
    let mut text = |text: &str, y: f64, size: f64, rgb| {
        items.push(Item::Text {
            text: text.to_owned(),
            x: w / 2.0,
            y: y + size / 2.0,
            align: Align::Center,
            role: gray(rgb, 255),
            font: Some((font, size)),
        });
    };
    text(what, middle, 14.0, 0x26_26_26);
    if h > 60.0 {
        let note = "Can't be shown here yet. It stays in the file.";
        text(note, middle + 18.0, 12.0, 0x59_59_59);
    }
    items.push(Item::PopClip);
    items.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_points_are_thinned_to_what_shows() {
        let run: Vec<(usize, f64, f64)> = (0..100_000)
            .map(|i| (i, i as f64 / 250.0, (i % 100) as f64))
            .collect();
        let thin = thinned(&run, 400.0);
        assert!(thin.len() <= 1_700, "{}", thin.len());
        let highest = thin.iter().map(|p| p.1).fold(0.0, f64::max);
        assert_eq!(highest, 99.0);
        assert_eq!(thin.first(), Some(&(0.0, 0.0)));
        // A few are all kept.
        assert_eq!(thinned(&run[..50], 400.0).len(), 50);
    }

    #[test]
    fn covered_pixels_become_few_rectangles() {
        let mut raster = Raster::over(&Rect::new(0.0, 0.0, 100.0, 50.0));
        let disc = Raster::disc(1.0);
        let mut stamped = vec![false; raster.on.len()];
        for x in 0..20 {
            for y in 0..10 {
                raster.stamp(&disc, &mut stamped, f64::from(x), f64::from(y));
            }
        }
        // Outside: nothing happens.
        raster.stamp(&disc, &mut stamped, 9_999.0, -9_999.0);
        assert_eq!(raster.path(), [Seg::Rect([0.0, 0.0, 20.0, 10.0])]);
    }
}
