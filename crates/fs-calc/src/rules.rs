//! What conditional formats and data validation have in common: rules over
//! some cells of a sheet, whose formulas are written for the top-left cell
//! of those cells. Inserting and deleting lines, copying, cutting and
//! clearing change the cells; the formulas then change so that each cell
//! still gets the formula it had.

use std::collections::HashMap;
use std::sync::Arc;

use crate::clip::{column_number, shift_reference_text, shifted_text};
use crate::filter::area_text;
use crate::structure::{Axis, LineShift, rewrite_references, shift_formula_text};
use crate::{CellArea, MAX_COLS, MAX_ROWS};

/// A rule over some cells.
pub(crate) trait Ruled: Clone {
    fn areas(&self) -> &[CellArea];
    /// Puts the rule on `areas`, its formulas as they are.
    fn put_areas(&mut self, areas: Vec<CellArea>);
    /// Replaces each formula by what `f` makes of it.
    fn map_formulas(&mut self, f: &mut dyn FnMut(&str) -> String);

    /// The cell its formulas are written for.
    fn anchor(&self) -> (u32, u32) {
        anchor_of(self.areas())
    }

    fn covers(&self, row: u32, col: u32) -> bool {
        self.areas().iter().any(|a| contains(a, row, col))
    }

    /// Puts the rule on other cells; cells it had and keeps read what they
    /// read before.
    fn change_areas(&mut self, areas: Vec<CellArea>) {
        let from = self.anchor();
        let to = anchor_of(&areas);
        if from != to {
            let by = (
                i64::from(to.0) - i64::from(from.0),
                i64::from(to.1) - i64::from(from.1),
            );
            self.map_formulas(&mut |f| shifted_text(f, by, false));
        }
        self.put_areas(areas);
    }

    /// The rule without the cells of `hole`; `None` when nothing is left.
    fn without(&self, hole: &CellArea) -> Option<Self> {
        if !self.areas().iter().any(|a| overlap(a, hole).is_some()) {
            return Some(self.clone());
        }
        let left: Vec<CellArea> = self
            .areas()
            .iter()
            .flat_map(|a| subtract(a, hole))
            .collect();
        if left.is_empty() {
            return None;
        }
        let mut rule = self.clone();
        rule.change_areas(left);
        Some(rule)
    }

    /// The rule on its cells inside `part` only.
    fn within(&self, part: &CellArea) -> Option<Self> {
        let areas: Vec<CellArea> = self
            .areas()
            .iter()
            .filter_map(|a| overlap(a, part))
            .collect();
        if areas.is_empty() {
            return None;
        }
        let mut rule = self.clone();
        rule.change_areas(areas);
        Some(rule)
    }

    /// The rule after `shift` on sheet `target`, for a rule of sheet
    /// `here`; `None` when its cells are gone.
    fn shifted(&self, here: &str, target: &str, shift: &LineShift) -> Option<Self> {
        let mut rule = self.clone();
        if here.eq_ignore_ascii_case(target) {
            let areas: Vec<CellArea> = self
                .areas()
                .iter()
                .flat_map(|a| shifted_areas(a, shift))
                .collect();
            if areas.is_empty() {
                return None;
            }
            if !self.areas().iter().all(|a| shift.covers_area(a)) {
                rule.map_formulas(&mut |f| shift_formula_text(f, here, target, shift));
                rule.change_areas(areas);
                return Some(rule);
            }
            // Lines that stay: the formula is read from the first of them
            // where it loses no reference. (Excel cuts the rule up, with
            // #REF! on the cells whose references are gone.)
            let lines = |a: &CellArea| match shift.axis {
                Axis::Rows => (a.top, a.bottom),
                Axis::Cols => (a.left, a.right),
            };
            let stays = |p: &u32| shift.line(*p).is_some();
            let each = || self.areas().iter().map(lines);
            let first = each().filter_map(|(a, b)| (a..=b).find(stays)).min()?;
            let last = each()
                .filter_map(|(a, b)| (a..=b).rev().find(stays))
                .max()?;
            let middle = (first..=last)
                .skip(((last - first) / 2) as usize)
                .find(stays);
            let line = |at: (u32, u32)| match shift.axis {
                Axis::Rows => at.0,
                Axis::Cols => at.1,
            };
            let (before, after) = (line(self.anchor()), line(anchor_of(&areas)));
            let along = |text: &str, from: u32, to: u32| {
                let by = i64::from(to) - i64::from(from);
                let by = match shift.axis {
                    Axis::Rows => (by, 0),
                    Axis::Cols => (0, by),
                };
                shifted_text(text, by, false)
            };
            let lost = |text: &str| text.matches("#REF!").count();
            rule.map_formulas(&mut |f| {
                let read_at = |p: u32| {
                    let there = shift_formula_text(&along(f, before, p), here, target, shift);
                    along(&there, shift.line(p).unwrap_or(p), after)
                };
                let fits = |text: &String| lost(text) <= lost(f);
                [Some(first), Some(last), middle]
                    .into_iter()
                    .flatten()
                    .map(read_at)
                    .find(fits)
                    .unwrap_or_else(|| read_at(first))
            });
            rule.put_areas(areas);
            return Some(rule);
        }
        rule.map_formulas(&mut |f| shift_formula_text(f, here, target, shift));
        Some(rule)
    }
}

/// A sheet's rules of one sort.
pub(crate) trait RuleList: Clone + PartialEq + Default {
    type Rule: Ruled;

    fn rules(&self) -> &Vec<Self::Rule>;
    fn rules_mut(&mut self) -> &mut Vec<Self::Rule>;

    fn with_rules(&self, rules: Vec<Self::Rule>) -> Self {
        let mut new = self.clone();
        *new.rules_mut() = rules;
        new
    }

    /// The rules without the cells of `areas`.
    fn cut_out(&self, areas: &[CellArea]) -> Self {
        let left = |r: &Self::Rule| areas.iter().try_fold(r.clone(), |r, a| r.without(a));
        self.with_rules(self.rules().iter().filter_map(left).collect())
    }

    /// The rules on the cells of `area` only.
    fn within(&self, area: &CellArea) -> Vec<Self::Rule> {
        self.rules().iter().filter_map(|r| r.within(area)).collect()
    }

    /// The rules of sheet `here` after `shift` on sheet `target`.
    fn shifted(&self, here: &str, target: &str, shift: &LineShift) -> Self {
        let moved = |r: &Self::Rule| r.shifted(here, target, shift);
        self.with_rules(self.rules().iter().filter_map(moved).collect())
    }
}

/// Rules by sheet id.
pub(crate) type BySheet<L> = HashMap<u32, Arc<L>>;

/// The rules of every sheet (`sheets`: id and name) after `shift` on sheet
/// `target`.
pub(crate) fn shift_all<L: RuleList>(
    all: &mut BySheet<L>,
    sheets: &[(u32, String)],
    target: &str,
    shift: &LineShift,
) {
    for (id, here) in sheets {
        if let Some(list) = all.get_mut(id) {
            *list = Arc::new(list.shifted(here, target, shift));
        }
    }
    all.retain(|_, l| !l.rules().is_empty());
}

/// Replaces every rule's formulas by what `f` makes of them.
pub(crate) fn change_all<L: RuleList>(all: &mut BySheet<L>, f: &dyn Fn(&str) -> String) {
    for list in all.values_mut() {
        for rule in Arc::make_mut(list).rules_mut() {
            rule.map_formulas(&mut |text| f(text));
        }
    }
}

/// Cut cells take their rules along: those of `from` on sheet `here` go to
/// the same cells `by` rows and columns further on sheet `there`, over the
/// rules there; every formula reading the cells follows.
pub(crate) fn move_all<L: RuleList>(
    all: &mut BySheet<L>,
    sheets: &[(u32, String)],
    (here, there): (&str, &str),
    from: &CellArea,
    by: (i64, i64),
) {
    let id_of = |name: &str| sheets.iter().find(|(_, n)| n == name).map(|(id, _)| *id);
    let (Some(here_id), Some(there_id)) = (id_of(here), id_of(there)) else {
        return;
    };
    if all.is_empty() {
        return;
    }
    let go = |p: u32, by: i64| u32::try_from(i64::from(p) + by).unwrap_or(1);
    let moved_area = |a: &CellArea| CellArea {
        top: go(a.top, by.0),
        left: go(a.left, by.1),
        bottom: go(a.bottom, by.0),
        right: go(a.right, by.1),
    };
    let mut moving = all
        .get(&here_id)
        .map(|l| l.within(from))
        .unwrap_or_default();
    for rule in &mut moving {
        rule.map_formulas(&mut |f| cut_text(f, (here, there), (here, there), from, by));
        let areas = rule.areas().iter().map(moved_area).collect();
        rule.put_areas(areas);
    }
    for (id, name) in sheets {
        let Some(list) = all.get_mut(id) else {
            continue;
        };
        let mut new = if *id == here_id {
            list.cut_out(&[*from])
        } else {
            (**list).clone()
        };
        for rule in new.rules_mut() {
            rule.map_formulas(&mut |f| cut_text(f, (name, name), (here, there), from, by));
        }
        if new != **list {
            *list = Arc::new(new);
        }
    }
    let target = all.entry(there_id).or_default();
    let mut new = target.cut_out(&[moved_area(from)]);
    new.rules_mut().splice(0..0, moving);
    *target = Arc::new(new);
    all.retain(|_, l| !l.rules().is_empty());
}

pub(crate) fn anchor_of(areas: &[CellArea]) -> (u32, u32) {
    (
        areas.iter().map(|a| a.top).min().unwrap_or(1),
        areas.iter().map(|a| a.left).min().unwrap_or(1),
    )
}

pub(crate) fn contains(a: &CellArea, row: u32, col: u32) -> bool {
    (a.top..=a.bottom).contains(&row) && (a.left..=a.right).contains(&col)
}

/// The cells `a` and `b` share.
pub(crate) fn overlap(a: &CellArea, b: &CellArea) -> Option<CellArea> {
    let both = CellArea {
        top: a.top.max(b.top),
        left: a.left.max(b.left),
        bottom: a.bottom.min(b.bottom),
        right: a.right.min(b.right),
    };
    (both.top <= both.bottom && both.left <= both.right).then_some(both)
}

/// `a` without `hole`: up to four areas.
pub(crate) fn subtract(a: &CellArea, hole: &CellArea) -> Vec<CellArea> {
    let Some(h) = overlap(a, hole) else {
        return vec![*a];
    };
    let mut out = Vec::new();
    if h.top > a.top {
        out.push(CellArea {
            bottom: h.top - 1,
            ..*a
        });
    }
    let middle = CellArea {
        top: h.top,
        bottom: h.bottom,
        ..*a
    };
    if h.left > a.left {
        out.push(CellArea {
            right: h.left - 1,
            ..middle
        });
    }
    if h.right < a.right {
        out.push(CellArea {
            left: h.right + 1,
            ..middle
        });
    }
    if h.bottom < a.bottom {
        out.push(CellArea {
            top: h.bottom + 1,
            ..*a
        });
    }
    out
}

/// Where the cells of `a` go: in pieces when only some of them shift.
fn shifted_areas(a: &CellArea, shift: &LineShift) -> Vec<CellArea> {
    if shift.covers_area(a) {
        return shift.moved_area(a).into_iter().collect();
    }
    let reach = shift.reach();
    let mut out = subtract(a, &reach);
    if let Some(inside) = overlap(a, &reach) {
        out.extend(shift.moved_area(&inside));
    }
    out
}

/// The areas a `sqref` lists (`A1:B2 D5`, also `A:A` and `3:4`).
pub(crate) fn parse_sqref(text: &str) -> Vec<CellArea> {
    text.split([' ', ',', '\n', '\t'])
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            crate::filter::parse_area(p).or_else(|| {
                let (a, b) = p.split_once(':').unwrap_or((p, p));
                let (a, b) = (a.replace('$', ""), b.replace('$', ""));
                if let (Some(a), Some(b)) = (column_number(&a), column_number(&b)) {
                    return Some(CellArea {
                        top: 1,
                        left: a.min(b),
                        bottom: MAX_ROWS,
                        right: a.max(b),
                    });
                }
                let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
                let (top, bottom) = (a.min(b), a.max(b));
                (top >= 1 && bottom <= MAX_ROWS).then_some(CellArea {
                    top,
                    left: 1,
                    bottom,
                    right: MAX_COLS,
                })
            })
        })
        .collect()
}

pub(crate) fn sqref_text(areas: &[CellArea]) -> String {
    let parts: Vec<String> = areas.iter().map(area_text).collect();
    parts.join(" ")
}

/// The cells the copied rule's `areas` (cells of `block`) come to when the
/// block repeats over `target` from `from` (its top-left corner).
pub(crate) fn repeated(
    areas: &[CellArea],
    block: &CellArea,
    target: &CellArea,
    from: (u32, u32),
    transpose: bool,
) -> Vec<CellArea> {
    // Offsets inside the block, as (first, last) rows and columns.
    let (mut high, mut wide) = (block.bottom - block.top + 1, block.right - block.left + 1);
    if transpose {
        std::mem::swap(&mut high, &mut wide);
    }
    let mut out = Vec::new();
    for a in areas {
        let mut rows = (a.top - block.top, a.bottom - block.top);
        let mut cols = (a.left - block.left, a.right - block.left);
        if transpose {
            std::mem::swap(&mut rows, &mut cols);
        }
        for (top, bottom) in tiles(rows, high, from.0, (target.top, target.bottom)) {
            for (left, right) in tiles(cols, wide, from.1, (target.left, target.right)) {
                out.push(CellArea {
                    top,
                    left,
                    bottom,
                    right,
                });
            }
        }
    }
    out
}

/// Where offsets `part` of a pattern `size` long fall in `target` when it
/// repeats through `from`.
fn tiles(part: (u32, u32), size: u32, from: u32, target: (u32, u32)) -> Vec<(u32, u32)> {
    if part == (0, size - 1) {
        return vec![target];
    }
    let size = i64::from(size.max(1));
    let first = i64::from(target.0);
    let last = i64::from(target.1);
    // The repeat that covers the target's first line.
    let mut start = i64::from(from) + (first - i64::from(from)).div_euclid(size) * size;
    let mut out = Vec::new();
    while start <= last {
        let a = (start + i64::from(part.0)).max(first);
        let b = (start + i64::from(part.1)).min(last);
        if let (true, Ok(a), Ok(b)) = (a <= b, u32::try_from(a), u32::try_from(b)) {
            out.push((a, b));
        }
        start += size;
    }
    out
}

/// Formula `text` after the cells `from` of `sheet` were cut to `by` rows
/// and columns further, on sheet `to_sheet`: references into them follow.
/// The formula belongs to sheet `here`, and is now on `now`.
pub(crate) fn cut_text(
    text: &str,
    (here, now): (&str, &str),
    (sheet, to_sheet): (&str, &str),
    from: &CellArea,
    by: (i64, i64),
) -> String {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    rewrite_references(text, |r, token| {
        let on = r.sheet.as_deref().unwrap_or(here);
        let plain = token.rfind('!').map_or(token, |i| &token[i + 1..]);
        let inside = same(on, sheet) && overlap(&r.area, from).is_some_and(|o| o == r.area);
        let (on, plain) = if inside {
            let moved = shift_reference_text(plain, by.0, by.1);
            (to_sheet, moved.unwrap_or_else(|| "#REF!".to_owned()))
        } else {
            (on, plain.to_owned())
        };
        Some(if same(on, now) && r.sheet.is_none() {
            plain
        } else {
            format!("{}!{plain}", crate::structure::quote_sheet(on))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(text: &str) -> CellArea {
        parse_sqref(text)
            .first()
            .copied()
            .unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn areas_without_a_hole() {
        let left = subtract(&a("A1:D9"), &a("B3:C4"));
        assert_eq!(sqref_text(&left), "A1:D2 A3:A4 D3:D4 A5:D9");
        assert_eq!(subtract(&a("A1:B2"), &a("D1:D9")), vec![a("A1:B2")]);
        assert!(subtract(&a("A1:B2"), &a("A1:C9")).is_empty());
    }

    #[test]
    fn whole_lines_in_a_sqref() {
        assert_eq!(a("C:B"), a("B1:C1048576"));
        assert_eq!(a("3:4"), a("A3:XFD4"));
    }

    #[test]
    fn a_pattern_repeats_over_a_target() {
        // The whole block: one area, however often it repeats.
        let all = repeated(&[a("B2:C3")], &a("B2:C3"), &a("F1:G90"), (1, 6), false);
        assert_eq!(sqref_text(&all), "F1:G90");
        let first = repeated(&[a("B2:C2")], &a("B2:C3"), &a("F1:G5"), (1, 6), false);
        assert_eq!(sqref_text(&first), "F1:G1 F3:G3 F5:G5");
        let turned = repeated(&[a("B2:C2")], &a("B2:C3"), &a("F1:G2"), (1, 6), true);
        assert_eq!(sqref_text(&turned), "F1:F2");
        // A fill upwards: the pattern runs through the source below.
        let up = repeated(&[a("A9")], &a("A9:A10"), &a("A4:A8"), (9, 1), false);
        assert_eq!(sqref_text(&up), "A5 A7");
    }

    #[test]
    fn formulas_follow_a_cut() {
        let cut = |f: &str| cut_text(f, ("S", "S"), ("S", "S"), &a("A1:B2"), (4, 0));
        assert_eq!(cut("A1+$B$2+C1"), "A5+$B$6+C1");
        let names = ("First", "Second");
        let other = cut_text("A1+C1", names, names, &a("A1:B2"), (4, 0));
        assert_eq!(other, "A5+First!C1");
    }
}
