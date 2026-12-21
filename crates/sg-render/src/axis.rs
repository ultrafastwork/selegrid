//! The sizes of the rows or the columns of a sheet, with fast offsets.
//!
//! A sheet has 1,048,576 rows, almost all of them the default height, so an
//! axis keeps the default size plus a sorted list of the lines that differ.
//! Offsets are a binary search in that list (O(log k) for k custom sizes),
//! and finding the line at an offset is a binary search over lines on top
//! (O(log n · log k)). Positions are `f64`: a million 20-point rows are 20
//! million points, past what `f32` holds to the point.

/// Sizes of the rows (or columns) `1..=count`, in points.
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    count: u32,
    default_size: f64,
    /// Lines whose size is not the default, sorted by index, with their size.
    custom: Vec<(u32, f64)>,
    /// `prefix[i]`: the sum of `size - default_size` over `custom[..i]`.
    prefix: Vec<f64>,
}

impl Axis {
    /// `count` lines of `default_size` points each. A negative or non-finite
    /// size counts as 0.
    pub fn new(count: u32, default_size: f64) -> Self {
        Self {
            count,
            default_size: sanitize(default_size),
            custom: Vec::new(),
            prefix: vec![0.0],
        }
    }

    /// The same lines, each as large as `size` makes it.
    #[must_use]
    pub fn resized(&self, size: impl Fn(f64) -> f64) -> Axis {
        let mut out = Axis::new(self.count, size(self.default_size));
        let custom: Vec<(u32, f64)> = self.custom.iter().map(|&(i, s)| (i, size(s))).collect();
        out.set_sizes(&custom);
        out
    }

    /// How many lines there are.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The size of a line that was never resized.
    pub fn default_size(&self) -> f64 {
        self.default_size
    }

    /// The size of line `index` (1-based). Lines outside `1..=count` have
    /// size 0.
    pub fn size(&self, index: u32) -> f64 {
        if index == 0 || index > self.count {
            return 0.0;
        }
        match self.custom.binary_search_by_key(&index, |&(i, _)| i) {
            Ok(at) => self.custom[at].1,
            Err(_) => self.default_size,
        }
    }

    /// Whether line `index` has a size of its own.
    pub fn is_custom(&self, index: u32) -> bool {
        self.custom
            .binary_search_by_key(&index, |&(i, _)| i)
            .is_ok()
    }

    /// The lines with a size of their own, sorted by index.
    pub fn custom_sizes(&self) -> &[(u32, f64)] {
        &self.custom
    }

    /// Sets the size of line `index`; the default size makes it a default
    /// line again. Indexes outside `1..=count` are ignored.
    pub fn set_size(&mut self, index: u32, size: f64) {
        if index == 0 || index > self.count {
            return;
        }
        let size = sanitize(size);
        let at = match self.custom.binary_search_by_key(&index, |&(i, _)| i) {
            Ok(at) if size == self.default_size => {
                self.custom.remove(at);
                at
            }
            Ok(at) => {
                self.custom[at].1 = size;
                at
            }
            Err(_) if size == self.default_size => return,
            Err(at) => {
                self.custom.insert(at, (index, size));
                at
            }
        };
        self.rebuild_prefix_from(at);
    }

    /// As [`Axis::set_size`] for many lines at once, sorted by index: one
    /// pass, however many there are.
    pub fn set_sizes(&mut self, sizes: &[(u32, f64)]) {
        let old = std::mem::take(&mut self.custom);
        self.custom = Vec::with_capacity(old.len() + sizes.len());
        let mut old = old.into_iter().peekable();
        for &(index, size) in sizes {
            while let Some(line) = old.next_if(|l| l.0 < index) {
                self.custom.push(line);
            }
            old.next_if(|l| l.0 == index);
            let size = sanitize(size);
            if index > 0 && index <= self.count && size != self.default_size {
                self.custom.push((index, size));
            }
        }
        self.custom.extend(old);
        self.rebuild_prefix_from(0);
    }

    /// Puts line `index` back to the default size.
    pub fn reset_size(&mut self, index: u32) {
        let default = self.default_size;
        self.set_size(index, default);
    }

    fn rebuild_prefix_from(&mut self, at: usize) {
        self.prefix.truncate(at + 1);
        let mut sum = self.prefix[at];
        for &(_, size) in &self.custom[at..] {
            sum += size - self.default_size;
            self.prefix.push(sum);
        }
    }

    /// Where line `index` starts, in points from the start of line 1.
    /// `start(count + 1)` is the total size; larger indexes clamp to it.
    pub fn start(&self, index: u32) -> f64 {
        let index = index.clamp(1, self.count.saturating_add(1));
        let before = self.custom.partition_point(|&(i, _)| i < index);
        f64::from(index - 1) * self.default_size + self.prefix[before]
    }

    /// Where line `index` ends.
    pub fn end(&self, index: u32) -> f64 {
        self.start(index.saturating_add(1))
    }

    /// The size of all lines together.
    pub fn total(&self) -> f64 {
        self.start(self.count.saturating_add(1))
    }

    /// The line at `offset` points from the start of line 1: the last line
    /// starting at or before it. Offsets before the start give line 1, past
    /// the end the last line; lines of size 0 (hidden) are never returned
    /// unless every line before the offset is hidden. `None` for an empty
    /// axis.
    pub fn index_at(&self, offset: f64) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        if self.start(1) > offset {
            return Some(1);
        }
        let index = self.last_starting_by(1, offset);
        if index == 1 || self.size(index) > 0.0 {
            return Some(index);
        }
        // Trailing hidden lines: the shown one before them is the last that
        // starts before they do.
        let start = self.start(index);
        let (mut lo, mut hi) = (1u32, index);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.start(mid) < start {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        Some(lo)
    }

    /// The last line from `from` on that starts at or before `offset`
    /// (`from` when it starts after it).
    fn last_starting_by(&self, from: u32, offset: f64) -> u32 {
        let (mut lo, mut hi) = (from, self.count.max(from));
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.start(mid) <= offset {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    }

    /// The first line from `from` on that isn't hidden, however many are
    /// (a filter may hide a million): `None` when the rest is.
    pub fn next_shown(&self, from: u32) -> Option<u32> {
        if from == 0 || from > self.count {
            return None;
        }
        if self.size(from) > 0.0 {
            return Some(from);
        }
        if let Some(near) = self.shown_near(from, 1) {
            return Some(near);
        }
        // Hidden lines start where the shown one after them does.
        let next = self.last_starting_by(from, self.start(from));
        (self.size(next) > 0.0).then_some(next)
    }

    /// The last line up to `from` that isn't hidden: `None` when all of
    /// them are.
    pub fn prev_shown(&self, from: u32) -> Option<u32> {
        if from == 0 || from > self.count {
            return None;
        }
        if self.size(from) > 0.0 {
            return Some(from);
        }
        if let Some(near) = self.shown_near(from, -1) {
            return Some(near);
        }
        // The last line that starts before the hidden ones do.
        let start = self.start(from);
        let (mut lo, mut hi) = (0u32, from);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.start(mid) < start {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        (lo > 0).then_some(lo)
    }

    /// The shown line next to a short run of hidden ones, looking from the
    /// hidden `from` on (`step` 1) or back (-1). A filter leaves hundreds
    /// of thousands of such runs; `None`: look further.
    fn shown_near(&self, from: u32, step: i64) -> Option<u32> {
        if self.default_size <= 0.0 {
            return None;
        }
        let at = self.custom.binary_search_by_key(&from, |&(i, _)| i).ok()?;
        for k in 0..64 {
            let line = u32::try_from(i64::from(from) + k * step).ok()?;
            if line == 0 || line > self.count {
                return None;
            }
            let known = usize::try_from(i64::try_from(at).ok()? + k * step)
                .ok()
                .and_then(|i| self.custom.get(i));
            match known {
                Some(&(i, size)) if i == line => {
                    if size > 0.0 {
                        return Some(line);
                    }
                }
                _ => return Some(line),
            }
        }
        None
    }
}

fn sanitize(size: f64) -> f64 {
    if size.is_finite() && size > 0.0 {
        size
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_sizes_at_once_are_as_one_by_one() {
        let mut one = Axis::new(1000, 20.0);
        for (i, s) in [(3, 30.0), (5, 10.0), (9, 12.0)] {
            one.set_size(i, s);
        }
        let mut all = one.clone();
        let sizes = [(1, 0.0), (5, 20.0), (6, 0.0), (9, 0.0), (1001, 5.0)];
        for (i, s) in sizes {
            one.set_size(i, s);
        }
        all.set_sizes(&sizes);
        assert_eq!(all, one);
        assert_eq!(
            all.custom_sizes(),
            [(1, 0.0), (3, 30.0), (6, 0.0), (9, 0.0)]
        );
    }

    #[test]
    fn long_hidden_runs_are_jumped() {
        let mut axis = Axis::new(1000, 20.0);
        let hidden: Vec<(u32, f64)> = (1..=1000)
            .filter(|i| !matches!(i, 5 | 6 | 700))
            .map(|i| (i, 0.0))
            .collect();
        axis.set_sizes(&hidden);
        assert_eq!(axis.next_shown(1), Some(5));
        assert_eq!(axis.next_shown(5), Some(5));
        assert_eq!(axis.next_shown(7), Some(700));
        assert_eq!(axis.next_shown(701), None);
        assert_eq!(axis.next_shown(1001), None);
        assert_eq!(axis.prev_shown(1000), Some(700));
        assert_eq!(axis.prev_shown(699), Some(6));
        assert_eq!(axis.prev_shown(6), Some(6));
        assert_eq!(axis.prev_shown(4), None);
        assert_eq!(axis.prev_shown(0), None);
        assert_eq!(axis.index_at(0.0), Some(5));
        assert_eq!(axis.index_at(25.0), Some(6));
        assert_eq!(axis.index_at(40.0), Some(700));
        assert_eq!(axis.index_at(500.0), Some(700));
        axis.set_sizes(&[(5, 0.0), (6, 0.0), (700, 0.0)]);
        assert_eq!(axis.index_at(0.0), Some(1));
    }

    #[test]
    fn short_hidden_runs_are_stepped_over() {
        let mut axis = Axis::new(10, 20.0);
        axis.set_sizes(&[(1, 0.0), (2, 0.0), (4, 30.0), (5, 0.0), (9, 0.0), (10, 0.0)]);
        let next: Vec<_> = (1..=10).map(|i| axis.next_shown(i).unwrap_or(0)).collect();
        assert_eq!(next, [3, 3, 3, 4, 6, 6, 7, 8, 0, 0]);
        let prev: Vec<_> = (1..=10).map(|i| axis.prev_shown(i).unwrap_or(0)).collect();
        assert_eq!(prev, [0, 0, 3, 4, 4, 6, 7, 8, 8, 8]);
    }

    #[test]
    fn default_offsets() {
        let axis = Axis::new(1_048_576, 20.0);
        assert_eq!(axis.start(1), 0.0);
        assert_eq!(axis.start(2), 20.0);
        assert_eq!(axis.end(1), 20.0);
        assert_eq!(axis.total(), 20_971_520.0);
        assert_eq!(axis.start(1_048_576), 20_971_500.0);
        assert_eq!(axis.index_at(0.0), Some(1));
        assert_eq!(axis.index_at(19.9), Some(1));
        assert_eq!(axis.index_at(20.0), Some(2));
        assert_eq!(axis.index_at(20_971_510.0), Some(1_048_576));
        assert_eq!(axis.index_at(1e12), Some(1_048_576));
        assert_eq!(axis.index_at(-5.0), Some(1));
    }

    #[test]
    fn custom_sizes_shift_later_lines() {
        let mut axis = Axis::new(100, 20.0);
        axis.set_size(3, 50.0);
        axis.set_size(10, 5.0);
        assert_eq!(axis.size(3), 50.0);
        assert_eq!(axis.start(3), 40.0);
        assert_eq!(axis.start(4), 90.0);
        assert_eq!(axis.start(11), 20.0 * 10.0 + 30.0 - 15.0);
        assert_eq!(axis.total(), 20.0 * 100.0 + 30.0 - 15.0);
        assert_eq!(axis.index_at(89.0), Some(3));
        assert_eq!(axis.index_at(90.0), Some(4));
        // Back to the default removes the custom entry.
        axis.set_size(3, 20.0);
        assert!(!axis.is_custom(3));
        assert_eq!(axis.start(4), 60.0);
        axis.reset_size(10);
        assert_eq!(axis.custom_sizes(), &[]);
        assert_eq!(axis.total(), 2000.0);
    }

    #[test]
    fn hidden_lines_are_skipped_by_index_at() {
        let mut axis = Axis::new(10, 20.0);
        axis.set_size(2, 0.0);
        axis.set_size(3, 0.0);
        assert_eq!(axis.start(2), 20.0);
        assert_eq!(axis.start(4), 20.0);
        assert_eq!(axis.index_at(20.0), Some(4));
        assert_eq!(axis.index_at(19.0), Some(1));
        axis.set_size(10, 0.0);
        assert_eq!(axis.index_at(1e9), Some(9));
    }

    #[test]
    fn bad_sizes_and_indexes() {
        let mut axis = Axis::new(5, 20.0);
        axis.set_size(0, 30.0);
        axis.set_size(6, 30.0);
        assert_eq!(axis.custom_sizes(), &[]);
        axis.set_size(2, f64::NAN);
        assert_eq!(axis.size(2), 0.0);
        axis.set_size(2, -4.0);
        assert_eq!(axis.size(2), 0.0);
        assert_eq!(axis.size(0), 0.0);
        assert_eq!(axis.size(6), 0.0);
        assert_eq!(Axis::new(0, 20.0).index_at(5.0), None);
    }

    #[test]
    fn matches_a_naive_sum() {
        let mut axis = Axis::new(500, 20.0);
        let mut sizes = vec![20.0; 501];
        // A deterministic mix of resized and hidden lines.
        for i in (1..=500u32).filter(|i| i % 7 == 0 || i % 11 == 3) {
            let size = f64::from(i % 5) * 9.0;
            axis.set_size(i, size);
            sizes[i as usize] = size;
        }
        let mut offset = 0.0;
        for i in 1..=500u32 {
            assert_eq!(axis.start(i), offset, "start({i})");
            if sizes[i as usize] > 0.0 {
                assert_eq!(axis.index_at(offset), Some(i), "index_at start of {i}");
                assert_eq!(axis.index_at(offset + sizes[i as usize] / 2.0), Some(i));
            }
            offset += sizes[i as usize];
        }
        assert_eq!(axis.total(), offset);
    }
}
