//! The scale of a value axis: where it starts and ends and its steps, as
//! Excel picks them (asked of the installed Excel for 52 ranges of values
//! in five shapes of chart).

/// A value axis, worked out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// The base of a logarithmic axis.
    pub log: Option<f64>,
}

/// What the file or the chart's kind says of an axis.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rules {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub log: Option<f64>,
    /// Columns, bars and lines leave half the range free under values far
    /// from zero; scatter charts next to nothing.
    pub wide: bool,
    /// Shares of a whole: nothing is added to the ends.
    pub percent: bool,
}

/// The most steps an axis `length` points long has room for, with text
/// lines `line` points high; `across`: it lies along the chart.
pub fn most_steps(length: f64, line: f64, across: bool) -> f64 {
    let n = if across {
        ((length + 12.0) / 34.0).floor()
    } else {
        ((length - 9.4) / line.max(1.0)).floor()
    };
    n.clamp(1.0, 10.0)
}

/// The smallest of 1, 2 and 5 times a power of ten that is at least `least`.
fn round_step(least: f64) -> f64 {
    if !(least.is_finite() && least > 0.0) {
        return 1.0;
    }
    let power = 10f64.powf(least.log10().floor());
    let near = 1.0 - 1e-9;
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * power)
        .find(|s| *s >= least * near)
        .unwrap_or(power * 10.0)
}

impl Scale {
    /// For values from `lo` to `hi` (NaN: none), with room for `most` steps.
    pub fn of(lo: f64, hi: f64, rules: &Rules, most: f64) -> Scale {
        let (lo, hi) = if lo.is_finite() && hi.is_finite() {
            (lo, hi)
        } else {
            (0.0, 0.0)
        };
        if let Some(base) = rules.log {
            return Scale::log(lo, hi, base, rules);
        }
        let range = hi - lo;
        let part = if rules.wide { 0.5 } else { 0.05 };
        // From zero, unless the values are far from it and near each other.
        let (mut from, mut to) = if rules.percent {
            (lo.min(0.0), hi.max(0.0))
        } else if lo == 0.0 && hi == 0.0 {
            (0.0, 1.0 / 1.05)
        } else if lo >= 0.0 {
            if range > hi / 6.0 || range == 0.0 {
                (0.0, hi * 1.05)
            } else {
                (lo - range * part, hi + range * 0.05)
            }
        } else if hi <= 0.0 {
            if range > -lo / 6.0 || range == 0.0 {
                (lo * 1.05, 0.0)
            } else {
                (lo - range * 0.05, hi + range * part)
            }
        } else {
            (lo - range * 0.05, hi + range * 0.05)
        };
        if let Some(min) = rules.min {
            from = min;
        }
        if let Some(max) = rules.max {
            to = max;
        }
        if to <= from {
            // Ends that leave nothing between them.
            if rules.max.is_some() && rules.min.is_none() {
                from = to - 1.0;
            } else {
                to = from + 1.0;
            }
        }
        let step = rules.step.unwrap_or_else(|| round_step((to - from) / most));
        let min = match rules.min {
            Some(min) => min,
            None => (from / step + 1e-9).floor() * step,
        };
        let max = match rules.max {
            Some(max) => max,
            None => (to / step - 1e-9).ceil() * step,
        };
        Scale {
            min,
            max: if max > min { max } else { min + step },
            step,
            log: None,
        }
    }

    fn log(lo: f64, hi: f64, base: f64, rules: &Rules) -> Scale {
        let power = |v: f64| v.max(f64::MIN_POSITIVE).log(base);
        let lo = if lo > 0.0 { lo } else { 1.0 };
        let hi = if hi > lo { hi } else { lo };
        let min = rules.min.filter(|m| *m > 0.0).unwrap_or_else(|| {
            let least = base.powf((power(lo) + 1e-9).floor());
            least.min(1.0)
        });
        let max = rules.max.filter(|m| *m > min).unwrap_or_else(|| {
            let most = base.powf((power(hi) - 1e-9).ceil());
            most.max(min * base)
        });
        Scale {
            min,
            max,
            step: base,
            log: Some(base),
        }
    }

    /// Where `v` is: 0 at the start, 1 at the end (outside for values
    /// outside).
    pub fn at(&self, v: f64) -> f64 {
        match self.log {
            Some(_) => {
                let l = |v: f64| v.max(f64::MIN_POSITIVE).ln();
                ((l(v) - l(self.min)) / (l(self.max) - l(self.min))).max(-1.0)
            }
            None => (v - self.min) / (self.max - self.min),
        }
    }

    /// The values with a label, from the start on.
    pub fn ticks(&self) -> Vec<f64> {
        let mut out = Vec::new();
        if self.log.is_some() {
            let mut v = self.min;
            while v <= self.max * (1.0 + 1e-9) && out.len() < 400 {
                out.push(v);
                v *= self.step;
            }
            return out;
        }
        let count = ((self.max - self.min) / self.step + 1e-9)
            .floor()
            .min(1000.0) as u32;
        for i in 0..=count {
            let v = self.min + f64::from(i) * self.step;
            // 0.30000000000000004 is 0.3, and the sum's noise around 0 is 0.
            let digits = (3.0 - self.step.log10().floor()).clamp(0.0, 15.0);
            let power = 10f64.powf(digits);
            let round = (v * power).round() / power;
            out.push(if round == 0.0 { 0.0 } else { round });
        }
        out
    }

    /// `v`, kept inside the axis.
    pub fn clamp(&self, v: f64) -> f64 {
        v.clamp(self.min, self.max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_are_excels() {
        // Smallest and largest value -> start, end, step, in a column chart
        // and in a scatter chart of 360 x 216 points.
        let column = [
            (0.0, 1.0, 0.0, 1.2, 0.2),
            (0.0, 9.5, 0.0, 10.0, 1.0),
            (0.0, 9.6, 0.0, 12.0, 2.0),
            (0.0, 19.0, 0.0, 20.0, 2.0),
            (0.0, 20.0, 0.0, 25.0, 5.0),
            (0.0, 47.0, 0.0, 50.0, 5.0),
            (0.0, 48.0, 0.0, 60.0, 10.0),
            (0.0, 1234.0, 0.0, 1400.0, 200.0),
            (0.0, 98_765.0, 0.0, 120_000.0, 20_000.0),
            (0.0, 0.037, 0.0, 0.04, 0.005),
            (5.0, 6.0, 4.4, 6.2, 0.2),
            (83.0, 100.0, 0.0, 120.0, 20.0),
            (84.0, 100.0, 75.0, 105.0, 5.0),
            (90.0, 100.0, 84.0, 102.0, 2.0),
            (99.0, 100.0, 98.4, 100.2, 0.2),
            (120.0, 200.0, 0.0, 250.0, 50.0),
            (-20.0, 200.0, -50.0, 250.0, 50.0),
            (-5.0, 5.0, -6.0, 6.0, 2.0),
            (-100.0, 3.0, -120.0, 20.0, 20.0),
            (-100.0, -90.0, -102.0, -84.0, 2.0),
            (-100.0, -50.0, -120.0, 0.0, 20.0),
            (3.0, 3.0, 0.0, 3.5, 0.5),
            (0.0, 0.0, 0.0, 1.0, 0.1),
            (-4.0, -4.0, -4.5, 0.0, 0.5),
            (45_000.0, 46_500.0, 44_000.0, 47_000.0, 500.0),
            (0.2, 0.9, 0.0, 1.0, 0.1),
            (-33.0, 47.0, -40.0, 60.0, 10.0),
            (12.0, 13.7, 11.0, 14.0, 0.5),
        ];
        let scatter = [
            (5.0, 6.0, 4.8, 6.2, 0.2),
            (84.0, 100.0, 82.0, 102.0, 2.0),
            (1000.0, 1010.0, 998.0, 1012.0, 2.0),
            (-100.0, -90.0, -102.0, -88.0, 2.0),
            (12.0, 13.7, 11.8, 13.8, 0.2),
        ];
        let most = most_steps(155.7, 11.0, false);
        for (wide, cases) in [(true, &column[..]), (false, &scatter[..])] {
            let rules = Rules {
                wide,
                ..Rules::default()
            };
            for &(lo, hi, min, max, step) in cases {
                let s = Scale::of(lo, hi, &rules, most);
                let near = |a: f64, b: f64| (a - b).abs() < 1e-6 * b.abs().max(1.0);
                assert!(
                    near(s.min, min) && near(s.max, max) && near(s.step, step),
                    "{lo}..{hi}: {s:?}, Excel {min} {max} {step}"
                );
            }
        }
    }

    #[test]
    fn little_room_gives_few_steps() {
        let rules = Rules {
            wide: true,
            ..Rules::default()
        };
        // A chart 110 points high.
        let most = most_steps(28.0, 11.0, false);
        for (lo, hi, min, max, step) in [
            (0.0, 1.0, 0.0, 2.0, 2.0),
            (84.0, 100.0, 50.0, 150.0, 50.0),
            (-5.0, 5.0, -20.0, 20.0, 20.0),
        ] {
            let s = Scale::of(lo, hi, &rules, most);
            assert_eq!((s.min, s.max, s.step), (min, max, step));
        }
        // Along the chart labels need more room.
        let s = Scale::of(0.0, 19.0, &rules, most_steps(320.0, 11.0, true));
        assert_eq!(s.step, 5.0);
    }

    #[test]
    fn set_ends_and_logarithms() {
        let rules = Rules {
            min: Some(0.0),
            max: Some(240.0),
            step: Some(60.0),
            ..Rules::default()
        };
        let s = Scale::of(45.0, 200.0, &rules, 10.0);
        assert_eq!(s.ticks(), [0.0, 60.0, 120.0, 180.0, 240.0]);
        let log = Rules {
            log: Some(10.0),
            ..Rules::default()
        };
        let s = Scale::of(45.0, 200.0, &log, 10.0);
        assert_eq!(s.ticks(), [1.0, 10.0, 100.0, 1000.0]);
        assert!((s.at(100.0) - 2.0 / 3.0).abs() < 1e-9);
        let s = Scale::of(0.0, 0.25, &Rules::default(), 10.0);
        assert!(s.ticks().contains(&0.15), "{:?}", s.ticks());
    }
}
