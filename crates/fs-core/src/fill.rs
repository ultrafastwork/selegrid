//! Filling (M5): the fill handle, Ctrl+D and Ctrl+R, as Excel does them.
//!
//! The cells filled first get copies of the source block (values, formulas
//! with their references shifted, formats), repeating; then, unless the
//! fill only copies, each line (a column when filling down or up, a row
//! when filling across) whose source cells make a series continues it:
//! numbers (a linear trend), dates (days, months or years), texts ending in
//! a number (`Item 1`, `Item 2`) and Excel's lists (Jan, January, Sun,
//! Sunday).

use std::sync::Arc;

use fs_calc::style::numfmt::serial_to_date;
use fs_calc::{BlockData, CalcError, CellArea, CellValue};

use crate::clipboard::{PasteCells, area, range};
use crate::command::Command;
use crate::navigation::SheetData;
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{MAX_COLS, MAX_ROWS};

/// Which way a fill goes from its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillDirection {
    Down,
    Up,
    Right,
    Left,
}

/// What a fill does with its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillKind {
    /// The fill handle: series where Excel makes them (one number is copied).
    Auto,
    /// Copies only (Ctrl+D, Ctrl+R, Copy Cells).
    Copy,
    /// A series even from one number (Fill Series, Ctrl while dragging).
    Series,
}

/// Fills `target` (next to `source`, in `direction`) from `source`.
#[derive(Debug)]
pub struct FillCells {
    sheet: u32,
    source: CellArea,
    target: CellArea,
    direction: FillDirection,
    kind: FillKind,
    paste: Option<PasteCells>,
    /// Series cells written over the copies: (row, column, value).
    series: Vec<(u32, u32, CellValue)>,
}

impl FillCells {
    pub fn new(
        sheet: u32,
        source: CellRange,
        target: CellRange,
        direction: FillDirection,
        kind: FillKind,
    ) -> Self {
        Self {
            sheet,
            source: area(&source),
            target: area(&target),
            direction,
            kind,
            paste: None,
            series: Vec::new(),
        }
    }

    /// The source and target together (what is selected afterwards).
    pub fn filled(&self) -> CellRange {
        let a = &self.source;
        let b = &self.target;
        CellRange {
            top: a.top.min(b.top),
            left: a.left.min(b.left),
            bottom: a.bottom.max(b.bottom),
            right: a.right.max(b.right),
        }
    }
}

impl Command for FillCells {
    fn label(&self) -> &'static str {
        "Fill"
    }

    fn cells(&self) -> u64 {
        crate::clipboard::area_cells(&self.target)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let block = Arc::new(wb.engine().copy_block(self.sheet, self.source, false)?);
        if self.series.is_empty() && self.kind != FillKind::Copy {
            let data = wb.engine().block_data(&block)?;
            self.series =
                series_cells(&data, &self.source, &self.target, self.direction, self.kind);
        }
        let mut paste = PasteCells::repeat(
            self.sheet,
            block,
            self.target,
            (self.source.top, self.source.left),
            "Fill",
        );
        paste.apply(wb)?;
        for (row, col, value) in &self.series {
            if let Err(err) = wb.engine_mut().set_value(self.sheet, *row, *col, value) {
                if let Err(back) = paste.revert(wb) {
                    log::error!("could not take back a failed fill: {back}");
                }
                return Err(err);
            }
        }
        wb.mark_dirty();
        self.paste = Some(paste);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        match &mut self.paste {
            Some(paste) => paste.revert(wb),
            None => Ok(()),
        }
    }
}

/// Fill Down (Ctrl+D), Right (Ctrl+R), Up or Left: the selection's first
/// row or column on the side it fills from copied over the rest of it, or,
/// when one row (column) is selected, the one beside it copied into it.
/// `None` at the sheet's edge.
pub fn fill_from_edge(
    selection: &CellRange,
    direction: FillDirection,
) -> Option<(CellRange, CellRange)> {
    let s = *selection;
    let one = match direction {
        FillDirection::Down | FillDirection::Up => s.top == s.bottom,
        FillDirection::Right | FillDirection::Left => s.left == s.right,
    };
    let mut source = s;
    let mut target = s;
    match direction {
        FillDirection::Down if one => {
            let row = s.top.checked_sub(1).filter(|&r| r > 0)?;
            (source.top, source.bottom) = (row, row);
        }
        FillDirection::Down => {
            source.bottom = s.top;
            target.top = s.top + 1;
        }
        FillDirection::Up if one => {
            let row = (s.bottom < MAX_ROWS).then_some(s.bottom + 1)?;
            (source.top, source.bottom) = (row, row);
        }
        FillDirection::Up => {
            source.top = s.bottom;
            target.bottom = s.bottom - 1;
        }
        FillDirection::Right if one => {
            let col = s.left.checked_sub(1).filter(|&c| c > 0)?;
            (source.left, source.right) = (col, col);
        }
        FillDirection::Right => {
            source.right = s.left;
            target.left = s.left + 1;
        }
        FillDirection::Left if one => {
            let col = (s.right < MAX_COLS).then_some(s.right + 1)?;
            (source.left, source.right) = (col, col);
        }
        FillDirection::Left => {
            source.left = s.right;
            target.right = s.right - 1;
        }
    }
    Some((source, target))
}
/// Where dragging the fill handle of `source` to `to` fills: the direction
/// and the cells beyond the source (Excel follows the longer way out of
/// the block). `None` when `to` is inside the source.
pub fn drag_target(source: &CellRange, to: (u32, u32)) -> Option<(FillDirection, CellRange)> {
    let (row, col) = to;
    let below = i64::from(row) - i64::from(source.bottom);
    let above = i64::from(source.top) - i64::from(row);
    let right = i64::from(col) - i64::from(source.right);
    let left = i64::from(source.left) - i64::from(col);
    let vertical = below.max(above);
    let horizontal = right.max(left);
    if vertical <= 0 && horizontal <= 0 {
        return None;
    }
    Some(if vertical >= horizontal {
        if below > 0 {
            (
                FillDirection::Down,
                CellRange {
                    top: source.bottom + 1,
                    bottom: row.min(MAX_ROWS),
                    ..*source
                },
            )
        } else {
            (
                FillDirection::Up,
                CellRange {
                    top: row.max(1),
                    bottom: source.top - 1,
                    ..*source
                },
            )
        }
    } else if right > 0 {
        (
            FillDirection::Right,
            CellRange {
                left: source.right + 1,
                right: col.min(MAX_COLS),
                ..*source
            },
        )
    } else {
        (
            FillDirection::Left,
            CellRange {
                left: col.max(1),
                right: source.left - 1,
                ..*source
            },
        )
    })
}

/// Double-clicking the fill handle: down to the last row of the data in
/// the column left of the source (else right of it), as Excel does.
/// `None` when there is nothing to follow.
pub fn double_click_target(sheet: &impl SheetData, source: &CellRange) -> Option<CellRange> {
    let start = source.bottom + 1;
    if start > MAX_ROWS {
        return None;
    }
    let mut columns = Vec::new();
    if source.left > 1 {
        columns.push(source.left - 1);
    }
    if source.right < MAX_COLS {
        columns.push(source.right + 1);
    }
    let limit = sheet.used_extent().map_or(0, |(r, _)| r);
    for col in columns {
        if sheet.is_blank(start, col) {
            continue;
        }
        let mut last = start;
        while last < limit && !sheet.is_blank(last + 1, col) {
            last += 1;
        }
        return Some(CellRange {
            top: start,
            bottom: last,
            ..*source
        });
    }
    None
}

/// The series values a fill writes over its copies.
fn series_cells(
    data: &BlockData,
    source: &CellArea,
    target: &CellArea,
    direction: FillDirection,
    kind: FillKind,
) -> Vec<(u32, u32, CellValue)> {
    let vertical = matches!(direction, FillDirection::Down | FillDirection::Up);
    let (lines, n) = if vertical {
        (data.cols, data.rows)
    } else {
        (data.rows, data.cols)
    };
    let count = if vertical {
        target.bottom - target.top + 1
    } else {
        target.right - target.left + 1
    };
    let mut out = Vec::new();
    for line in 0..lines {
        let mut seeds = Vec::with_capacity(n as usize);
        for i in 0..n {
            let (r, c) = if vertical { (i, line) } else { (line, i) };
            seeds.push(seed(data, r, c));
        }
        let Some(series) = Series::of(&seeds, kind) else {
            continue;
        };
        for j in 0..count {
            // k counts from the source's first cell (negative going up/left).
            let k = match direction {
                FillDirection::Down | FillDirection::Right => i64::from(n) + i64::from(j),
                FillDirection::Up | FillDirection::Left => -1 - i64::from(j),
            };
            let Some(value) = series.at(k) else {
                continue;
            };
            let (row, col) = match direction {
                FillDirection::Down => (target.top + j, source.left + line),
                FillDirection::Up => (target.bottom - j, source.left + line),
                FillDirection::Right => (source.top + line, target.left + j),
                FillDirection::Left => (source.top + line, target.right - j),
            };
            out.push((row, col, value));
        }
    }
    out
}

/// What a source cell gives a series.
#[derive(Debug, Clone, PartialEq)]
enum Seed {
    Number(f64),
    Date(f64),
    /// A text ending in a number: prefix, number, its digits (zero padding).
    Numbered(String, i64, usize),
    /// An entry of one of Excel's lists: list, position, case.
    Listed(usize, i64, Case),
    /// Anything else (or a formula): no series.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Title,
    Upper,
    Lower,
}

const LISTS: [&[&str]; 4] = [
    &["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    &[
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ],
    &[
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    &[
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
];

fn seed(data: &BlockData, row: u32, col: u32) -> Seed {
    let Some(cell) = data.cells.iter().find(|c| c.row == row && c.col == col) else {
        return Seed::Other;
    };
    if cell.formula.is_some() {
        return Seed::Other;
    }
    match &cell.value {
        CellValue::Number(v) => {
            let date = data
                .looks
                .get(&cell.style)
                .is_some_and(|l| l.number_format.is_date());
            if date {
                Seed::Date(*v)
            } else {
                Seed::Number(*v)
            }
        }
        CellValue::Text(t) => text_seed(t),
        _ => Seed::Other,
    }
}

fn text_seed(t: &str) -> Seed {
    for (i, list) in LISTS.iter().enumerate() {
        if let Some(at) = list.iter().position(|e| e.eq_ignore_ascii_case(t)) {
            let case = if t.chars().all(|c| !c.is_lowercase()) && t.chars().count() > 1 {
                Case::Upper
            } else if t.chars().all(|c| !c.is_uppercase()) {
                Case::Lower
            } else {
                Case::Title
            };
            return Seed::Listed(i, at as i64, case);
        }
    }
    let digits = t.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 15 {
        return Seed::Other;
    }
    let (prefix, number) = t.split_at(t.len() - digits);
    match number.parse::<i64>() {
        Ok(n) => Seed::Numbered(prefix.to_owned(), n, digits),
        Err(_) => Seed::Other,
    }
}

/// A series found in a line's source cells.
#[derive(Debug, Clone, PartialEq)]
enum Series {
    /// value = start + step × k.
    Linear { start: f64, step: f64, date: bool },
    /// Dates moving by whole months from the first.
    Months { first: f64, months: i64 },
    Numbered {
        prefix: String,
        start: i64,
        step: i64,
        width: usize,
    },
    Listed {
        list: usize,
        start: i64,
        step: i64,
        case: Case,
    },
}

impl Series {
    fn of(seeds: &[Seed], kind: FillKind) -> Option<Series> {
        let first = seeds.first()?;
        let n = seeds.len();
        match first {
            Seed::Number(_) => {
                let values: Option<Vec<f64>> = seeds
                    .iter()
                    .map(|s| match s {
                        Seed::Number(v) => Some(*v),
                        _ => None,
                    })
                    .collect();
                let values = values?;
                if n == 1 {
                    // One number is copied, unless a series is asked for.
                    return (kind == FillKind::Series).then_some(Series::Linear {
                        start: values[0],
                        step: 1.0,
                        date: false,
                    });
                }
                let (start, step) = trend(&values);
                Some(Series::Linear {
                    start,
                    step,
                    date: false,
                })
            }
            Seed::Date(_) => {
                let values: Option<Vec<f64>> = seeds
                    .iter()
                    .map(|s| match s {
                        Seed::Date(v) => Some(*v),
                        _ => None,
                    })
                    .collect();
                let values = values?;
                if n == 1 {
                    return Some(Series::Linear {
                        start: values[0],
                        step: 1.0,
                        date: true,
                    });
                }
                if let Some(months) = month_step(&values) {
                    return Some(Series::Months {
                        first: values[0],
                        months,
                    });
                }
                let (start, step) = trend(&values);
                Some(Series::Linear {
                    start,
                    step,
                    date: true,
                })
            }
            Seed::Numbered(prefix, start, width) => {
                let mut numbers = Vec::with_capacity(n);
                for s in seeds {
                    match s {
                        Seed::Numbered(p, v, _) if p == prefix => numbers.push(*v),
                        _ => return None,
                    }
                }
                let step = if n == 1 {
                    1
                } else {
                    let total = numbers[n - 1] - numbers[0];
                    let gaps = i64::try_from(n - 1).unwrap_or(1);
                    if total % gaps == 0 { total / gaps } else { 1 }
                };
                Some(Series::Numbered {
                    prefix: prefix.clone(),
                    start: *start,
                    step,
                    width: *width,
                })
            }
            Seed::Listed(list, start, case) => {
                let mut at = Vec::with_capacity(n);
                for s in seeds {
                    match s {
                        Seed::Listed(l, i, _) if l == list => at.push(*i),
                        _ => return None,
                    }
                }
                let len = LISTS[*list].len() as i64;
                let step = if n == 1 {
                    1
                } else {
                    (at[1] - at[0]).rem_euclid(len)
                };
                Some(Series::Listed {
                    list: *list,
                    start: *start,
                    step,
                    case: *case,
                })
            }
            Seed::Other => None,
        }
    }

    /// The value `k` cells from the first source cell.
    fn at(&self, k: i64) -> Option<CellValue> {
        Some(match self {
            Series::Linear { start, step, date } => {
                let v = start + step * k as f64;
                if *date && v < 0.0 {
                    return None;
                }
                CellValue::Number(round15(v))
            }
            Series::Months { first, months } => CellValue::Number(add_months(*first, months * k)?),
            Series::Numbered {
                prefix,
                start,
                step,
                width,
            } => {
                let v = (start + step * k).abs();
                CellValue::Text(format!("{prefix}{v:0width$}"))
            }
            Series::Listed {
                list,
                start,
                step,
                case,
            } => {
                let entries = LISTS[*list];
                let len = entries.len() as i64;
                let i = usize::try_from((start + step * k).rem_euclid(len)).unwrap_or(0);
                let entry = entries.get(i)?;
                CellValue::Text(match case {
                    Case::Title => (*entry).to_owned(),
                    Case::Upper => entry.to_uppercase(),
                    Case::Lower => entry.to_lowercase(),
                })
            }
        })
    }
}

/// The least-squares line through `values` at 0, 1, 2…: (value at 0, step),
/// as Excel's AutoFill extends numbers.
fn trend(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean_x = (n - 1.0) / 2.0;
    let mean_y = values.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (i, y) in values.iter().enumerate() {
        let dx = i as f64 - mean_x;
        num += dx * (y - mean_y);
        den += dx * dx;
    }
    let step = if den == 0.0 { 0.0 } else { num / den };
    (mean_y - step * mean_x, step)
}

/// Drops the float noise a trend leaves (0.1 + 0.2), as Excel shows 15
/// significant digits.
fn round15(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let digits = 15 - (v.abs().log10().floor() as i32) - 1;
    let factor = 10f64.powi(digits.clamp(-300, 300));
    (v * factor).round() / factor
}

/// Whether dates move by a whole number of months each step (same day of
/// the month, no time): the months per step.
fn month_step(values: &[f64]) -> Option<i64> {
    let ymd: Vec<(i64, u32, u32)> = values
        .iter()
        .map(|v| {
            if v.fract() != 0.0 {
                return None;
            }
            Some(serial_to_date(*v as i64))
        })
        .collect::<Option<_>>()?;
    let day = ymd[0].2;
    if ymd.iter().any(|d| d.2 != day) {
        return None;
    }
    let month = |d: &(i64, u32, u32)| d.0 * 12 + i64::from(d.1);
    let step = month(&ymd[1]) - month(&ymd[0]);
    if step == 0 {
        return None;
    }
    for pair in ymd.windows(2) {
        if month(&pair[1]) - month(&pair[0]) != step {
            return None;
        }
    }
    Some(step)
}

/// Serial date `first` moved by `months`, the day kept (or the month's last
/// day when it has fewer).
fn add_months(first: f64, months: i64) -> Option<f64> {
    let (y, m, d) = serial_to_date(first.floor() as i64);
    let total = y * 12 + i64::from(m) - 1 + months;
    let (y, m) = (
        total.div_euclid(12),
        u32::try_from(total.rem_euclid(12) + 1).ok()?,
    );
    let d = d.min(days_in_month(y, m));
    let serial = date_to_serial(y, m, d);
    (serial >= 1).then_some(serial as f64 + first.fract())
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Excel's serial number of a date (1900 system, after February 1900).
fn date_to_serial(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let unix_days = era * 146_097 + doe - 719_468;
    unix_days + 25_569
}

/// The fill's area, for the app (the copies' target).
pub fn target_range(fill: &FillCells) -> CellRange {
    range(&fill.target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellRef;
    use crate::command::History;
    use crate::format::{FormatCells, Formatting};
    use fs_calc::style::FormatChange;

    fn wb() -> Workbook {
        Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"))
    }

    fn set(wb: &mut Workbook, row: u32, col: u32, input: &str) {
        wb.set_input(0, row, col, input)
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn shown(wb: &mut Workbook, row: u32, col: u32) -> String {
        wb.recalculate();
        wb.engine().display_value(0, row, col).unwrap_or_default()
    }

    fn r(a: (u32, u32), b: (u32, u32)) -> CellRange {
        CellRange::from_corners(
            CellRef { row: a.0, col: a.1 },
            CellRef { row: b.0, col: b.1 },
        )
    }

    fn fill(wb: &mut Workbook, source: CellRange, to: (u32, u32), kind: FillKind) -> History {
        let mut history = History::new();
        let Some((dir, target)) = drag_target(&source, to) else {
            panic!("no fill");
        };
        let cmd = FillCells::new(0, source, target, dir, kind);
        history
            .run(wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
        history
    }

    #[test]
    fn numbers_extend_their_trend_and_one_number_copies() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "1");
        set(&mut wb, 2, 1, "3");
        set(&mut wb, 1, 2, "7");
        fill(&mut wb, r((1, 1), (2, 2)), (5, 2), FillKind::Auto);
        assert_eq!(shown(&mut wb, 3, 1), "5");
        assert_eq!(shown(&mut wb, 5, 1), "9");
        // B has 7 then a blank: not a series, copied.
        assert_eq!(shown(&mut wb, 3, 2), "7");
        assert_eq!(shown(&mut wb, 4, 2), "");
        let mut wb2 = self::wb();
        set(&mut wb2, 1, 1, "7");
        fill(&mut wb2, r((1, 1), (1, 1)), (3, 1), FillKind::Auto);
        assert_eq!(shown(&mut wb2, 3, 1), "7");
        fill(&mut wb2, r((1, 1), (1, 1)), (1, 3), FillKind::Series);
        assert_eq!(shown(&mut wb2, 1, 3), "9");
        // 0.1, 0.2 → 0.3 exactly, not 0.30000000000000004.
        set(&mut wb2, 10, 1, "0.1");
        set(&mut wb2, 11, 1, "0.2");
        fill(&mut wb2, r((10, 1), (11, 1)), (12, 1), FillKind::Auto);
        assert_eq!(wb2.engine().content(0, 12, 1).unwrap_or_default(), "0.3");
    }

    #[test]
    fn filling_up_and_left_goes_backwards() {
        let mut wb = wb();
        set(&mut wb, 5, 1, "10");
        set(&mut wb, 6, 1, "20");
        fill(&mut wb, r((5, 1), (6, 1)), (3, 1), FillKind::Auto);
        assert_eq!(shown(&mut wb, 4, 1), "0");
        assert_eq!(shown(&mut wb, 3, 1), "-10");
        set(&mut wb, 1, 5, "Item 3");
        fill(&mut wb, r((1, 5), (1, 5)), (1, 3), FillKind::Auto);
        assert_eq!(shown(&mut wb, 1, 4), "Item 2");
        assert_eq!(shown(&mut wb, 1, 3), "Item 1");
    }

    #[test]
    fn texts_with_numbers_and_lists() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "Item 1");
        set(&mut wb, 1, 2, "Jan");
        set(&mut wb, 1, 3, "MONDAY");
        set(&mut wb, 1, 4, "Q-007");
        set(&mut wb, 1, 5, "Plain");
        fill(&mut wb, r((1, 1), (1, 5)), (4, 5), FillKind::Auto);
        assert_eq!(shown(&mut wb, 3, 1), "Item 3");
        assert_eq!(shown(&mut wb, 4, 2), "Apr");
        assert_eq!(shown(&mut wb, 2, 3), "TUESDAY");
        assert_eq!(shown(&mut wb, 4, 4), "Q-010");
        assert_eq!(shown(&mut wb, 4, 5), "Plain");
        set(&mut wb, 10, 1, "Nov");
        set(&mut wb, 10, 2, "Jan");
        fill(&mut wb, r((10, 1), (10, 2)), (10, 4), FillKind::Auto);
        assert_eq!(
            shown(&mut wb, 10, 3),
            "Mar",
            "steps of two months, wrapping"
        );
    }

    #[test]
    fn dates_go_by_days_or_months() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "1/31/2026");
        fill(&mut wb, r((1, 1), (1, 1)), (3, 1), FillKind::Auto);
        assert_eq!(shown(&mut wb, 2, 1), "2/01/2026");
        set(&mut wb, 1, 2, "1/31/2026");
        set(&mut wb, 2, 2, "2/28/2026");
        // Not the same day: by days (28 a step).
        fill(&mut wb, r((1, 2), (2, 2)), (3, 2), FillKind::Auto);
        assert_eq!(shown(&mut wb, 3, 2), "3/28/2026");
        set(&mut wb, 1, 3, "1/15/2026");
        set(&mut wb, 2, 3, "3/15/2026");
        fill(&mut wb, r((1, 3), (2, 3)), (4, 3), FillKind::Auto);
        assert_eq!(shown(&mut wb, 3, 3), "5/15/2026");
        assert_eq!(shown(&mut wb, 4, 3), "7/15/2026");
        assert_eq!(date_to_serial(1900, 3, 1), 61);
        assert_eq!(
            add_months(date_to_serial(2026, 1, 31) as f64, 1),
            Some(date_to_serial(2026, 2, 28) as f64)
        );
    }

    #[test]
    fn formulas_and_formats_are_copied_and_undone_at_once() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "2");
        set(&mut wb, 1, 2, "=A1*$A$1");
        let bold = FormatCells::new(
            0,
            vec![r((1, 2), (1, 2))],
            Formatting::Change(FormatChange::Bold(true)),
        );
        let mut h = History::new();
        h.run(&mut wb, Box::new(bold))
            .unwrap_or_else(|e| panic!("{e}"));
        set(&mut wb, 2, 1, "3");
        set(&mut wb, 3, 1, "4");
        let mut history = fill(&mut wb, r((1, 2), (1, 2)), (3, 2), FillKind::Auto);
        assert_eq!(wb.engine().content(0, 3, 2).unwrap_or_default(), "=A3*$A$1");
        assert_eq!(shown(&mut wb, 3, 2), "8");
        let style = wb.engine().style_index(0, 3, 2);
        assert!(wb.engine().style_look(style).font.bold);
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(wb.engine().content(0, 3, 2).unwrap_or_default(), "");
    }

    #[test]
    fn ctrl_d_and_ctrl_r_sources() {
        let sel = r((2, 1), (5, 3));
        assert_eq!(
            fill_from_edge(&sel, FillDirection::Down),
            Some((r((2, 1), (2, 3)), r((3, 1), (5, 3))))
        );
        let row = r((4, 2), (4, 6));
        assert_eq!(
            fill_from_edge(&row, FillDirection::Down),
            Some((r((3, 2), (3, 6)), row))
        );
        assert_eq!(
            fill_from_edge(&r((1, 1), (1, 1)), FillDirection::Down),
            None
        );
        assert_eq!(
            fill_from_edge(&sel, FillDirection::Right),
            Some((r((2, 1), (5, 1)), r((2, 2), (5, 3))))
        );
    }

    #[test]
    fn dragging_picks_the_longer_way_out() {
        let source = r((3, 3), (4, 4));
        assert_eq!(drag_target(&source, (4, 4)), None);
        assert_eq!(
            drag_target(&source, (10, 5)),
            Some((FillDirection::Down, r((5, 3), (10, 4))))
        );
        assert_eq!(
            drag_target(&source, (3, 1)),
            Some((FillDirection::Left, r((3, 1), (4, 2))))
        );
    }

    #[test]
    fn double_click_follows_the_neighbouring_column() {
        let mut wb = wb();
        for row in 1..=6 {
            set(&mut wb, row, 1, "x");
        }
        set(&mut wb, 1, 2, "=A1");
        assert_eq!(
            double_click_target(&wb.sheet(0), &r((1, 2), (1, 2))),
            Some(r((2, 2), (6, 2)))
        );
        assert_eq!(double_click_target(&wb.sheet(0), &r((1, 5), (1, 5))), None);
    }
}
