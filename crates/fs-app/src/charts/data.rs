//! What a chart shows, worked out of its cells: names, categories, dates,
//! stacked values and the ends of each axis. No text is measured here, so a
//! large chart is worked out on a worker thread.

use std::sync::Arc;

use fs_calc::chart::{Axis, AxisKind, Blanks, Group, Grouping, Kind, Points, Source, Spec, Unit};
use fs_calc::style::numfmt::{NumberFormat, serial_to_date};

/// One series with its numbers.
#[derive(Debug, Clone)]
pub struct SeriesData {
    /// Its group and place in [`Spec::groups`].
    pub group: usize,
    pub at: usize,
    pub name: String,
    pub values: Arc<Points>,
    /// Scatter charts: X, or nothing (1, 2, 3...).
    pub xs: Option<Arc<Points>>,
    /// Stacked: where each value starts and ends.
    pub stacked: Option<Vec<(f64, f64)>>,
}

impl SeriesData {
    pub fn count(&self) -> usize {
        self.values.len()
    }

    /// Where the point's value starts and ends (`None`: it isn't there).
    pub fn span(&self, i: usize) -> Option<(f64, f64)> {
        match &self.stacked {
            Some(s) => s.get(i).copied().filter(|s| s.1.is_finite()),
            None => {
                let v = *self.values.numbers.get(i)?;
                v.is_finite().then_some((0.0, v))
            }
        }
    }
}

/// Dates along an axis.
#[derive(Debug, Clone)]
pub struct Dates {
    pub unit: Unit,
    /// Units from the first date to each point's; NaN for none.
    pub at: Vec<f64>,
    /// How many units there are.
    pub count: usize,
    /// The first date: a day, or a month or year since 1900.
    pub first: i64,
}

impl Dates {
    /// The date `n` units after the first, as Excel numbers days.
    pub fn serial(&self, n: i64) -> f64 {
        let day = match self.unit {
            Unit::Days => self.first + n,
            Unit::Months => month_start(self.first + n),
            Unit::Years => month_start((self.first + n) * 12),
        };
        day as f64
    }
}

/// The day number of the first of a month, counted from January 1900.
pub fn month_start(month: i64) -> i64 {
    let (y, m) = (1900 + month.div_euclid(12), month.rem_euclid(12) + 1);
    // Days from civil, with March first.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy;
    // 1899-12-30 is day 0 (and before March 1900 Excel is a day ahead).
    let serial = days - 693_899;
    if serial < 61 { serial - 1 } else { serial }
}

fn month_of(serial: f64) -> i64 {
    let (y, m, _) = serial_to_date(serial.floor() as i64);
    (y - 1900) * 12 + i64::from(m) - 1
}

/// A chart's data.
#[derive(Debug, Clone, Default)]
pub struct Digest {
    /// In drawing order, hidden ones left out.
    pub series: Vec<SeriesData>,
    /// The categories of the first series that has any.
    pub cats: Option<Arc<Points>>,
    /// How many categories.
    pub count: usize,
    pub dates: Option<Dates>,
    /// By axis id: the smallest and largest value.
    pub extents: Vec<(u32, (f64, f64))>,
}

fn source(s: &Source, links: &[Arc<Points>]) -> Option<Arc<Points>> {
    match s {
        Source::Link(i) => links.get(*i).cloned(),
        Source::Values(p) => Some(p.clone()),
        Source::Text(_) | Source::None => None,
    }
}

/// A number as its format shows it in a chart.
pub fn formatted(code: &str, value: f64) -> String {
    NumberFormat::parse(code).format_number(value).text
}

/// The text of a name or title.
pub fn text_of(s: &Source, links: &[Arc<Points>]) -> Option<String> {
    match s {
        Source::Text(t) => Some(t.to_string()),
        Source::None => None,
        _ => Some(source(s, links)?.joined(&formatted)),
    }
}

/// How many points `spec` draws with these values.
pub fn size(spec: &Spec, links: &[Arc<Points>]) -> usize {
    let of = |s: &Source| match s {
        Source::Link(i) => links.get(*i).map_or(0, |p| p.len()),
        Source::Values(p) => p.len(),
        _ => 0,
    };
    spec.series().map(|s| of(&s.vals)).sum()
}

/// The category (or X) axis and the value axis of a group.
pub fn axes_of<'a>(spec: &'a Spec, group: &Group) -> (Option<&'a Axis>, Option<&'a Axis>) {
    use fs_calc::chart::Side;
    let mine: Vec<&Axis> = group
        .axes
        .iter()
        .filter_map(|id| spec.axes.iter().find(|a| a.id == *id))
        .collect();
    let is_cat = |a: &Axis| match group.kind {
        Kind::Scatter => matches!(a.side, Side::Bottom | Side::Top),
        _ => a.kind != AxisKind::Value,
    };
    let cat = mine.iter().copied().find(|a| is_cat(a));
    let value = mine
        .iter()
        .copied()
        .find(|a| cat.is_none_or(|c| c.id != a.id));
    (cat, value)
}

impl Digest {
    pub fn of(spec: &Spec, links: &[Arc<Points>]) -> Digest {
        let mut out = Digest::default();
        for (group, g) in spec.groups.iter().enumerate() {
            let first = out.series.len();
            for (at, s) in g.series.iter().enumerate() {
                let Some(values) = source(&s.vals, links) else {
                    continue;
                };
                // Every cell of it is hidden: it is gone.
                if values.hidden && spec.visible_only {
                    continue;
                }
                let cats = source(&s.cats, links).filter(|c| !c.broken && !c.is_empty());
                let name =
                    text_of(&s.name, links).unwrap_or_else(|| format!("Series{}", s.order + 1));
                if g.kind != Kind::Scatter {
                    out.count = out.count.max(values.len());
                    if out.cats.is_none() {
                        out.cats = cats.clone();
                    }
                }
                out.series.push(SeriesData {
                    group,
                    at,
                    name,
                    values,
                    // Text among the X: they count 1, 2, 3... as Excel's.
                    xs: cats.filter(|c| g.kind == Kind::Scatter && c.all_numbers()),
                    stacked: None,
                });
                if g.kind == Kind::Pie {
                    // A pie shows its first series.
                    break;
                }
            }
            if g.grouping != Grouping::Plain && !matches!(g.kind, Kind::Pie | Kind::Scatter) {
                stack(
                    &mut out.series[first..],
                    g.grouping == Grouping::Percent,
                    g.kind,
                );
            }
        }
        if let Some(c) = &out.cats {
            out.count = out.count.max(c.len());
        }
        out.dates = out.read_dates(spec);
        out.measure(spec);
        out
    }

    /// The dates along the category axis, when it is one of dates.
    fn read_dates(&self, spec: &Spec) -> Option<Dates> {
        let group = spec
            .groups
            .iter()
            .find(|g| !matches!(g.kind, Kind::Pie | Kind::Scatter))?;
        let axis = axes_of(spec, group).0?;
        let cats = self.cats.as_ref()?;
        let usable = cats.levels.is_empty()
            && cats.all_numbers()
            && cats.numbers.iter().any(|n| n.is_finite());
        let dated = || NumberFormat::parse(&cats.code).is_date();
        let wanted = match axis.kind {
            AxisKind::Date => usable,
            AxisKind::Category(auto) => auto && usable && dated(),
            AxisKind::Value => false,
        };
        if !wanted {
            return None;
        }
        let days: Vec<f64> = cats.numbers.iter().map(|n| n.floor()).collect();
        let unit = axis.base.unwrap_or_else(|| {
            let mut sorted: Vec<f64> = days.iter().copied().filter(|d| d.is_finite()).collect();
            sorted.sort_by(f64::total_cmp);
            let gaps = sorted.windows(2).map(|w| w[1] - w[0]);
            match gaps.filter(|g| *g > 0.0).fold(f64::MAX, f64::min) {
                g if g == f64::MAX || g < 28.0 => Unit::Days,
                g if g < 365.0 => Unit::Months,
                _ => Unit::Years,
            }
        });
        let units = |d: f64| match unit {
            Unit::Days => d,
            Unit::Months => month_of(d) as f64,
            Unit::Years => month_of(d).div_euclid(12) as f64,
        };
        let at: Vec<f64> = days
            .iter()
            .map(|d| if d.is_finite() { units(*d) } else { f64::NAN })
            .collect();
        let ends = |from: f64, f: fn(f64, f64) -> f64| {
            at.iter().copied().filter(|v| v.is_finite()).fold(from, f)
        };
        let first = axis.min.map_or_else(|| ends(f64::MAX, f64::min), units);
        let last = axis.max.map_or_else(|| ends(f64::MIN, f64::max), units);
        Some(Dates {
            unit,
            at: at.iter().map(|v| v - first).collect(),
            count: (last - first).clamp(0.0, 1e7) as usize + 1,
            first: first as i64,
        })
    }

    /// The ends of the values on each axis.
    fn measure(&mut self, spec: &Spec) {
        let mut extents: Vec<(u32, (f64, f64))> = Vec::new();
        let mut add = |id: u32, lo: f64, hi: f64| {
            if lo > hi {
                return;
            }
            match extents.iter_mut().find(|e| e.0 == id) {
                Some((_, e)) => *e = (e.0.min(lo), e.1.max(hi)),
                None => extents.push((id, (lo, hi))),
            }
        };
        let of = |numbers: &mut dyn Iterator<Item = f64>| {
            numbers
                .filter(|n| n.is_finite())
                .fold((f64::MAX, f64::MIN), |(a, b), n| (a.min(n), b.max(n)))
        };
        for s in &self.series {
            let g = &spec.groups[s.group];
            let (cat, value) = axes_of(spec, g);
            // On a logarithmic axis only what is above zero counts.
            let floor = match value {
                Some(a) if a.log.is_some() => 0.0,
                _ => f64::NEG_INFINITY,
            };
            let (lo, hi) = match &s.stacked {
                Some(spans) => of(&mut spans.iter().map(|s| s.1).filter(|v| *v > floor)),
                None => of(&mut s.values.numbers.iter().copied().filter(|v| *v > floor)),
            };
            if let Some(a) = value {
                add(a.id, lo, hi);
                let blank = s.values.numbers.iter().any(|n| n.is_nan());
                if blank && spec.blanks == Blanks::Zero && g.kind != Kind::Scatter {
                    add(a.id, 0.0, 0.0);
                }
            }
            if g.kind == Kind::Scatter
                && let Some(a) = cat
            {
                let (lo, hi) = match &s.xs {
                    Some(xs) => of(&mut xs.numbers.iter().copied()),
                    None => (1.0, s.count().max(1) as f64),
                };
                add(a.id, lo, hi);
            }
        }
        self.extents = extents;
    }

    pub fn extent(&self, id: u32) -> (f64, f64) {
        let found = self.extents.iter().find(|e| e.0 == id);
        found.map_or((f64::NAN, f64::NAN), |e| e.1)
    }

    /// Where point `i` stands along the category axis, in places from its
    /// start.
    pub fn place(&self, i: usize) -> Option<f64> {
        match &self.dates {
            Some(d) => {
                let at = *d.at.get(i)?;
                (at >= 0.0 && at < d.count as f64).then_some(at)
            }
            None => Some(i as f64),
        }
    }

    /// How many places the category axis has.
    pub fn places(&self) -> usize {
        self.dates.as_ref().map_or(self.count, |d| d.count).max(1)
    }

    /// The text of category `i`.
    pub fn category(&self, i: usize, code: Option<&str>) -> String {
        let Some(cats) = &self.cats else {
            return (i + 1).to_string();
        };
        category_text(cats, i, code)
    }
}

pub fn category_text(cats: &Points, i: usize, code: Option<&str>) -> String {
    match (cats.text(i), cats.numbers.get(i)) {
        (Some(t), _) => t.to_string(),
        (None, Some(n)) if n.is_finite() => formatted(code.unwrap_or(&cats.code), *n),
        _ => String::new(),
    }
}

/// Puts the values of `series` on top of each other: above zero and below
/// it apart, except for lines.
fn stack(series: &mut [SeriesData], percent: bool, kind: Kind) {
    let count = series.iter().map(SeriesData::count).max().unwrap_or(0);
    let value = |s: &SeriesData, i: usize| {
        let v = s.values.numbers.get(i).copied().unwrap_or(f64::NAN);
        if v.is_finite() { v } else { 0.0 }
    };
    let whole: Vec<f64> = if percent {
        (0..count)
            .map(|i| series.iter().map(|s| value(s, i).abs()).sum())
            .collect()
    } else {
        Vec::new()
    };
    let mut above = vec![0.0; count];
    let mut below = vec![0.0; count];
    for s in series.iter_mut() {
        let spans = (0..count)
            .map(|i| {
                let mut v = value(s, i);
                if percent {
                    v = if whole[i] == 0.0 { 0.0 } else { v / whole[i] };
                }
                let pile = if v < 0.0 && kind != Kind::Line {
                    &mut below[i]
                } else {
                    &mut above[i]
                };
                let from = *pile;
                *pile += v;
                (from, *pile)
            })
            .collect();
        s.stacked = Some(spans);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_have_their_first_day() {
        // 2026-01-01 is day 46023, 1900-01-01 day 1, 1900-03-01 day 61.
        assert_eq!(month_start(126 * 12), 46_023);
        assert_eq!(month_start(0), 1);
        assert_eq!(month_start(2), 61);
        assert_eq!(month_of(46_023.5), 126 * 12);
        assert_eq!(month_of(46_022.0), 126 * 12 - 1);
    }

    fn series(values: &[f64]) -> SeriesData {
        SeriesData {
            group: 0,
            at: 0,
            name: String::new(),
            values: Arc::new(Points {
                numbers: values.to_vec(),
                ..Points::default()
            }),
            xs: None,
            stacked: None,
        }
    }

    #[test]
    fn values_pile_up_away_from_zero() {
        let mut s = [
            series(&[1.0, -2.0]),
            series(&[3.0, 4.0]),
            series(&[f64::NAN, -4.0]),
        ];
        stack(&mut s, false, Kind::Column);
        let spans = |s: &SeriesData| s.stacked.clone().unwrap_or_default();
        assert_eq!(spans(&s[1]), [(1.0, 4.0), (0.0, 4.0)]);
        assert_eq!(spans(&s[2]), [(4.0, 4.0), (-2.0, -6.0)]);
        stack(&mut s, true, Kind::Column);
        assert_eq!(spans(&s[1]), [(0.25, 1.0), (0.0, 0.4)]);
        // Lines add up as they are.
        stack(&mut s, false, Kind::Line);
        assert_eq!(spans(&s[2]), [(4.0, 4.0), (2.0, -2.0)]);
    }
}
