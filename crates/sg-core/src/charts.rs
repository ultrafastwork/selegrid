//! What a chart inserted on a selection shows (M10): which of its cells are
//! names, which are categories and which are values, and whether the series
//! are its rows or its columns. The rules were asked of the installed
//! Excel; its answers are the tests.

use sg_calc::structure::quote_sheet;
use sg_calc::{ValueKind, formula_references, is_date_format};

use crate::address::column_name;
use crate::navigation::{SheetData, current_region};
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{CellRef, MAX_COLS, MAX_ROWS};

/// The most series a chart has.
pub const MAX_SERIES: u64 = 255;

/// What Excel says about more of them.
pub const TOO_MANY_SERIES: &str = "The maximum number of data series per chart is 255.";

/// A series: references without `=`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DataSeries {
    pub name: Option<String>,
    pub cats: Option<String>,
    pub vals: String,
}

/// What a chart takes from a selection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChartData {
    pub series: Vec<DataSeries>,
    /// How many points each has.
    pub points: u64,
    /// The categories are dates.
    pub dates: bool,
}

/// Rows or columns, first to last, with gaps between them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Lines(Vec<(u32, u32)>);

impl Lines {
    fn len(&self) -> u32 {
        self.0.iter().map(|(a, z)| z - a + 1).sum()
    }

    /// Line `n` of them, from 0.
    fn at(&self, n: u32) -> Option<u32> {
        self.each().nth(n as usize)
    }

    fn each(&self) -> impl DoubleEndedIterator<Item = u32> {
        self.0.iter().flat_map(|&(a, z)| a..=z)
    }

    /// The first `n`, and the others.
    fn split(&self, mut n: u32) -> (Lines, Lines) {
        let (mut head, mut rest) = (Vec::new(), Vec::new());
        for &(a, z) in &self.0 {
            let take = n.min(z - a + 1);
            n -= take;
            if take > 0 {
                head.push((a, a + take - 1));
            }
            if a + take <= z {
                rest.push((a + take, z));
            }
        }
        (Lines(head), Lines(rest))
    }

    /// In order, those that touch made one.
    fn joined(mut spans: Vec<(u32, u32)>) -> Lines {
        spans.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (a, z) in spans {
            match out.last_mut() {
                Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(z),
                _ => out.push((a, z)),
            }
        }
        Lines(out)
    }
}

/// Cells in rows and columns.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    rows: Lines,
    cols: Lines,
}

impl Block {
    fn of(r: &CellRange) -> Block {
        Block {
            rows: Lines(vec![(r.top, r.bottom)]),
            cols: Lines(vec![(r.left, r.right)]),
        }
    }
}

/// What is in a cell, as far as it decides what is a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Blank,
    Text,
    Date,
    Other,
}

struct Cells<'a> {
    wb: &'a Workbook,
    sheet: u32,
}

impl Cells<'_> {
    fn at(&self, row: u32, col: u32) -> Holds {
        let engine = self.wb.engine();
        match engine.value_kind(self.sheet, row, col) {
            Ok(ValueKind::Empty) | Err(_) => Holds::Blank,
            Ok(ValueKind::Text) => Holds::Text,
            Ok(ValueKind::Number) => {
                let look = engine.style_look(engine.style_index(self.sheet, row, col));
                if is_date_format(&look.number_format_code) {
                    Holds::Date
                } else {
                    Holds::Other
                }
            }
            Ok(ValueKind::Boolean | ValueKind::Error) => Holds::Other,
        }
    }

    /// How many of the cells `line` starts with are headers: up to the last
    /// text, or the last date unless it ends with one.
    fn headers(&self, line: impl DoubleEndedIterator<Item = (u32, u32)>) -> u32 {
        let mut count = 0;
        let mut dates = None;
        let mut found = 0;
        let mut first = true;
        for (row, col) in line.rev() {
            count += 1;
            if found > 0 {
                continue;
            }
            let holds = self.at(row, col);
            // The last one says whether dates are values here.
            if std::mem::take(&mut first) {
                dates = Some(holds != Holds::Date);
            }
            if holds == Holds::Text || holds == Holds::Date && dates == Some(true) {
                found = count;
            }
        }
        if found == 0 { 0 } else { count - found + 1 }
    }

    /// The rows of names and the columns of categories a block starts with
    /// (or the other way round).
    fn of_block(&self, b: &Block) -> (u32, u32) {
        let (rows, cols) = (b.rows.len(), b.cols.len());
        let (Some(top), Some(left)) = (b.rows.at(0), b.cols.at(0)) else {
            return (0, 0);
        };
        let (Some(bottom), Some(right)) = (b.rows.each().next_back(), b.cols.each().next_back())
        else {
            return (0, 0);
        };
        let mut down = self.headers(b.rows.each().map(|row| (row, right)));
        let mut across = self.headers(b.cols.each().map(|col| (bottom, col)));
        // Nothing in the corner: names above, categories beside.
        if self.at(top, left) == Holds::Blank {
            down = down.max(1);
            across = across.max(1);
        }
        (down.min(rows - 1), across.min(cols - 1))
    }

    /// Whether the cells of a series are numbers that can be another's X.
    fn are_x(&self, rows: &Lines, cols: &Lines) -> bool {
        let mut cells = rows
            .each()
            .rev()
            .flat_map(|row| cols.each().rev().map(move |col| (row, col)));
        let last = cells.find_map(|(row, col)| match self.at(row, col) {
            Holds::Blank => None,
            holds => Some(holds),
        });
        last.is_none_or(|holds| holds == Holds::Other)
    }
}

/// `formula` (with or without `=`) as a chart names cells: every reference
/// with its sheet (`on` where it says none) and with `$`. `None` when it
/// isn't nothing but references.
pub fn chart_reference(formula: &str, on: &str) -> Option<String> {
    let text = formula.trim();
    let text = text.strip_prefix('=').unwrap_or(text).trim();
    let text = text
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or(text);
    let whole = format!("={text}");
    let chars: Vec<char> = whole.chars().collect();
    let mut parts = Vec::new();
    let mut at = 1;
    for r in formula_references(&whole) {
        let between: String = chars.get(at..r.start)?.iter().collect();
        if between.trim() != if at == 1 { "" } else { "," } {
            return None;
        }
        let sheet = quote_sheet(r.sheet.as_deref().unwrap_or(on));
        let a = r.area;
        parts.push(if a.top == 1 && a.bottom == MAX_ROWS {
            let (left, right) = (column_name(a.left), column_name(a.right));
            format!("{sheet}!${left}:${right}")
        } else if a.left == 1 && a.right == MAX_COLS {
            format!("{sheet}!${}:${}", a.top, a.bottom)
        } else {
            let rows = Lines(vec![(a.top, a.bottom)]);
            reference(&sheet, &rows, &Lines(vec![(a.left, a.right)]))
        });
        at = r.end;
    }
    let rest: String = chars.get(at..)?.iter().collect();
    if !rest.trim().is_empty() {
        return None;
    }
    match &parts[..] {
        [] => None,
        [one] => Some(one.clone()),
        _ => Some(format!("({})", parts.join(","))),
    }
}

/// A reference to the cells where `rows` and `cols` cross.
fn reference(sheet: &str, rows: &Lines, cols: &Lines) -> String {
    let mut parts = Vec::new();
    for &(top, bottom) in &rows.0 {
        for &(left, right) in &cols.0 {
            let (a, z) = (column_name(left), column_name(right));
            parts.push(if (top, left) == (bottom, right) {
                format!("{sheet}!${a}${top}")
            } else {
                format!("{sheet}!${a}${top}:${z}${bottom}")
            });
        }
    }
    match &parts[..] {
        [one] => one.clone(),
        _ => format!("({})", parts.join(",")),
    }
}

/// The selection's areas without what is past the data of whole rows and
/// columns; a single cell becomes the data around it. Empty when there is
/// nothing there.
fn areas(wb: &Workbook, sheet: u32, ranges: &[CellRange], active: CellRef) -> Vec<CellRange> {
    let view = wb.sheet(sheet);
    let Some((last_row, last_col)) = view.used_extent() else {
        return match ranges {
            [one] if one.is_single_cell() => Vec::new(),
            _ => clipped(ranges, 0, 0),
        };
    };
    if let [one] = ranges
        && (one.is_single_cell() || wb.merges(sheet).contains(one))
    {
        let mut region = current_region(active, &view);
        // Around a blank cell beside the data, the data only.
        let blank = |r: CellRange| {
            (r.top..=r.bottom).all(|row| (r.left..=r.right).all(|col| view.is_blank(row, col)))
        };
        let edge = |r: CellRange, row: bool, line: u32| {
            let (top, bottom) = if row { (line, line) } else { (r.top, r.bottom) };
            let (left, right) = if row { (r.left, r.right) } else { (line, line) };
            blank(CellRange {
                top,
                left,
                bottom,
                right,
            })
        };
        if blank(CellRange::cell(active)) {
            if region.is_single_cell() {
                return Vec::new();
            }
            region.top += u32::from(edge(region, true, region.top));
            region.bottom -= u32::from(edge(region, true, region.bottom));
            region.left += u32::from(edge(region, false, region.left));
            region.right -= u32::from(edge(region, false, region.right));
        }
        return vec![region];
    }
    clipped(ranges, last_row, last_col)
}

fn clipped(ranges: &[CellRange], last_row: u32, last_col: u32) -> Vec<CellRange> {
    ranges
        .iter()
        .filter_map(|r| {
            let mut r = *r;
            if r.top == 1 && r.bottom == MAX_ROWS {
                r.bottom = last_row;
            }
            if r.left == 1 && r.right == MAX_COLS {
                r.right = last_col;
            }
            (r.top <= r.bottom && r.left <= r.right).then_some(r)
        })
        .collect()
}

/// Areas that share their rows, or their columns, as one block; else each
/// for itself, the first one selected first.
fn blocks(areas: &[CellRange]) -> Vec<Block> {
    let Some(first) = areas.first() else {
        return Vec::new();
    };
    let spans = |f: fn(&CellRange) -> (u32, u32)| areas.iter().map(f).collect::<Vec<_>>();
    if areas
        .iter()
        .all(|r| (r.top, r.bottom) == (first.top, first.bottom))
    {
        return vec![Block {
            rows: Lines(vec![(first.top, first.bottom)]),
            cols: Lines::joined(spans(|r| (r.left, r.right))),
        }];
    }
    if areas
        .iter()
        .all(|r| (r.left, r.right) == (first.left, first.right))
    {
        return vec![Block {
            rows: Lines::joined(spans(|r| (r.top, r.bottom))),
            cols: Lines(vec![(first.left, first.right)]),
        }];
    }
    areas.iter().map(Block::of).collect()
}

/// What a chart on the selected `ranges` of `sheet` shows, as Excel picks
/// it; no series when nothing is selected that could be one. `scatter`: the
/// first series is the others' X when no categories are there.
pub fn chart_data(
    wb: &Workbook,
    sheet: u32,
    ranges: &[CellRange],
    active: CellRef,
    scatter: bool,
) -> Result<ChartData, &'static str> {
    let names = wb.engine().sheet_names();
    let on = names.get(sheet as usize).map(|n| quote_sheet(n));
    let on = on.unwrap_or_default();
    let cells = Cells { wb, sheet };
    let blocks = blocks(&areas(wb, sheet, ranges, active));
    let Some(first) = blocks.first() else {
        return Ok(ChartData::default());
    };
    let (down, across) = cells.of_block(first);
    let (data_rows, data_cols) = (first.rows.len() - down, first.cols.len() - across);
    let by_cols = data_rows > data_cols;
    // Seen along the series: its head (names) and body (values) lie along
    // `along`, one series for each line of `over`.
    let part = |b: &Block| {
        if by_cols {
            (b.rows.clone(), b.cols.clone())
        } else {
            (b.cols.clone(), b.rows.clone())
        }
    };
    let refer = |along: &Lines, over: &Lines| {
        if by_cols {
            reference(&on, along, over)
        } else {
            reference(&on, over, along)
        }
    };
    let (head, beside) = if by_cols {
        (down, across)
    } else {
        (across, down)
    };
    let (along, over) = part(first);
    let (_, body) = along.split(head);
    let (cat_lines, _) = over.split(beside);
    let mut cats = (beside > 0).then(|| refer(&body, &cat_lines));
    let one_level = cat_lines.len() == 1;
    let mut dates = one_level && {
        let at = |n: Option<u32>| match (n, cat_lines.at(0)) {
            (Some(n), Some(line)) if by_cols => cells.at(n, line),
            (Some(n), Some(line)) => cells.at(line, n),
            _ => Holds::Blank,
        };
        at(body.at(0)) == Holds::Date && at(body.each().next_back()) == Holds::Date
    };
    let mut lines: Vec<(Lines, Lines, u32)> = Vec::new();
    let mut count = 0_u64;
    for (i, b) in blocks.iter().enumerate() {
        let (along, over) = part(b);
        // The others' names are as long as the first one's; their cells are
        // all values.
        let (names, body) = along.split(head.min(along.len() - 1));
        let (_, over) = over.split(if i == 0 { beside } else { 0 });
        count += u64::from(over.len());
        if count > MAX_SERIES + 1 {
            return Err(TOO_MANY_SERIES);
        }
        lines.extend(over.each().map(|n| (names.clone(), body.clone(), n)));
    }
    if scatter && cats.is_none() && lines.len() > 1 {
        let (_, body, n) = &lines[0];
        let line = Lines(vec![(*n, *n)]);
        let (rows, cols) = if by_cols {
            (body, &line)
        } else {
            (&line, body)
        };
        if cells.are_x(rows, cols) {
            cats = Some(refer(body, &line));
            dates = false;
            lines.remove(0);
        }
    }
    if lines.len() as u64 > MAX_SERIES {
        return Err(TOO_MANY_SERIES);
    }
    let series = lines
        .iter()
        .map(|(names, body, n)| {
            let line = Lines(vec![(*n, *n)]);
            DataSeries {
                name: (names.len() > 0).then(|| refer(names, &line)),
                cats: cats.clone(),
                vals: refer(body, &line),
            }
        })
        .collect();
    Ok(ChartData {
        series,
        points: u64::from(body.len()),
        dates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(rows: &[&[&str]]) -> Workbook {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, row) in (1..).zip(rows) {
            for (c, text) in (1..).zip(*row) {
                if !text.is_empty() {
                    assert_eq!(wb.set_input(0, r, c, text), Ok(()));
                }
            }
        }
        wb.recalculate();
        wb
    }

    fn picked(wb: &Workbook, selected: &str, scatter: bool) -> Result<ChartData, &'static str> {
        let ranges: Vec<CellRange> = selected
            .split(',')
            .map(|r| CellRange::parse(r).unwrap_or_else(|e| panic!("{e}")))
            .collect();
        let last = ranges[ranges.len() - 1];
        let active = CellRef {
            row: last.top,
            col: last.left,
        };
        chart_data(wb, 0, &ranges, active, scatter)
    }

    /// The series as Excel's SERIES formulas name them, without the sheet:
    /// `name;categories;values`.
    fn series(rows: &[&[&str]], selected: &str, scatter: bool) -> Vec<String> {
        let data = picked(&sheet(rows), selected, scatter).unwrap_or_else(|e| panic!("{e}"));
        data.series
            .iter()
            .map(|s| {
                let text = |t: &Option<String>| t.clone().unwrap_or_default();
                format!("{};{};{}", text(&s.name), text(&s.cats), s.vals)
                    .replace("Sheet1!", "")
                    .replace('$', "")
            })
            .collect()
    }

    const SALES: &[&[&str]] = &[
        &["Month", "A", "B"],
        &["Jan", "1", "4"],
        &["Feb", "2", "5"],
        &["Mar", "3", "6"],
    ];
    const WIDE: &[&[&str]] = &[
        &["k", "Jan", "Feb", "Mar"],
        &["A", "1", "2", "3"],
        &["B", "5", "6", "7"],
        &["C", "5", "6", "7"],
    ];

    /// Every answer of the installed Excel (16.0), for columns.
    #[test]
    fn picks_what_excel_picks() {
        let both = ["B1;A2:A4;B2:B4", "C1;A2:A4;C2:C4"];
        type Case<'a> = (&'a str, &'a [&'a [&'a str]], &'a str, &'a [&'a str]);
        let cases: &[Case] = &[
            ("heads", SALES, "A1:C4", &both),
            (
                "numbers below text heads",
                &[
                    &["Year", "A", "B"],
                    &["2020", "1", "4"],
                    &["2021", "2", "5"],
                    &["2022", "3", "6"],
                ],
                "A1:C4",
                &[";A1:C1;A2:C2", ";A1:C1;A3:C3", ";A1:C1;A4:C4"],
            ),
            (
                "blank corner",
                &[
                    &["", "2020", "2021"],
                    &["2020", "1", "4"],
                    &["2021", "2", "5"],
                    &["2022", "3", "6"],
                ],
                "A1:C4",
                &both,
            ),
            (
                "number heads, text corner",
                &[
                    &["k", "2020", "2021"],
                    &["x", "1", "4"],
                    &["y", "2", "5"],
                    &["z", "3", "6"],
                ],
                "A1:C4",
                &[";A1:A4;B1:B4", ";A1:A4;C1:C4"],
            ),
            (
                "square numbers",
                &[&["1", "2", "3"], &["4", "5", "6"], &["7", "8", "9"]],
                "A1:C3",
                &[";;A1:C1", ";;A2:C2", ";;A3:C3"],
            ),
            (
                "square with heads",
                WIDE,
                "A1:D4",
                &["A2;B1:D1;B2:D2", "A3;B1:D1;B3:D3", "A4;B1:D1;B4:D4"],
            ),
            (
                "one column",
                &[&["1"], &["2"], &["3"]],
                "A1:A3",
                &[";;A1:A3"],
            ),
            (
                "one named column",
                &[&["H"], &["2"], &["3"]],
                "A1:A3",
                &["A1;;A2:A3"],
            ),
            (
                "one named row",
                &[&["H", "2", "3"]],
                "A1:C1",
                &["A1;;B1:C1"],
            ),
            (
                "two columns of categories",
                &[
                    &["Y", "Q", "V"],
                    &["a", "q1", "1"],
                    &["a", "q2", "2"],
                    &["b", "q1", "3"],
                    &["b", "q2", "4"],
                ],
                "A1:C5",
                &["C1;A2:B5;C2:C5"],
            ),
            (
                "two rows of names",
                &[
                    &["", "N", "N"],
                    &["", "x", "y"],
                    &["a", "1", "2"],
                    &["b", "3", "4"],
                    &["c", "5", "6"],
                ],
                "A1:C5",
                &["B1:B2;A3:A5;B3:B5", "C1:C2;A3:A5;C3:C5"],
            ),
            ("a cell inside", SALES, "B2", &both),
            ("a cell beside", SALES, "D3", &both),
            ("a blank cell far off", SALES, "H20", &[]),
            ("two columns", SALES, "A1:A4,C1:C4", &["C1;A2:A4;C2:C4"]),
            (
                "the second first",
                SALES,
                "C1:C4,A1:A4",
                &["C1;A2:A4;C2:C4"],
            ),
            (
                "without categories",
                SALES,
                "B1:B4,C1:C4",
                &["B1;;B2:B4", "C1;;C2:C4"],
            ),
            ("two rows", WIDE, "A1:D1,A3:D3", &["A3;B1:D1;B3:D3"]),
            (
                "rows with a gap",
                WIDE,
                "A1:D2,A4:D4",
                &["A2;B1:D1;B2:D2", "A4;B1:D1;B4:D4"],
            ),
            ("whole columns", SALES, "A:C", &both),
            ("a whole column", SALES, "B:B", &["B1;;B2:B4"]),
            (
                "text among numbers",
                &[
                    &["Month", "A"],
                    &["Jan", "1"],
                    &["Feb", "n/a"],
                    &["Mar", "3"],
                ],
                "A1:B4",
                &["A4;B1:B3;B4"],
            ),
            (
                "blanks after it",
                &[&["Month", "A"], &["Jan", "1"], &["Feb", "2"]],
                "A1:D8",
                &[";;A1:A8", ";;B1:B8", ";;C1:C8", ";;D1:D8"],
            ),
            (
                "a blank row first",
                &[&[], &["Jan", "1"], &["Feb", "2"]],
                "A1:B3",
                &["B1;A2:A3;B2:B3"],
            ),
            (
                "a total without a name",
                &[&["Month", "A"], &["Jan", "1"], &["Feb", "2"], &["", "3"]],
                "A1:B4",
                &["A1;;A2:A4", "B1;;B2:B4"],
            ),
            (
                "one row with heads",
                &[&["k", "A", "B", "C"], &["Jan", "1", "2", "3"]],
                "A1:D2",
                &["A2;B1:D1;B2:D2"],
            ),
            ("nothing", &[], "A1:B3", &["B1;A2:A3;B2:B3"]),
            (
                "areas that don't line up",
                &[
                    &["Month", "A", "B", "C"],
                    &["Jan", "1", "4", "7"],
                    &["Feb", "2", "5", "8"],
                    &["Mar", "3", "6", "9"],
                    &["Apr", "3", "6", "9"],
                ],
                "A1:B3,C4:D5",
                &["B1;A2:A3;B2:B3", "C4;A2:A3;C5", "D4;A2:A3;D5"],
            ),
        ];
        for (what, rows, selected, want) in cases {
            assert_eq!(series(rows, selected, false), *want, "{what}");
        }
    }

    #[test]
    fn dates_are_categories_unless_they_are_the_values() {
        let d = |m: u32| format!("=DATE(2026,{m},1)");
        let (a, b, c) = (d(1), d(2), d(3));
        let rows: &[&[&str]] = &[&["D", "V"], &[&a, "1"], &[&b, "4"], &[&c, "2"]];
        assert_eq!(series(rows, "A1:B4", false), ["B1;A2:A4;B2:B4"]);
        assert_eq!(series(&rows[1..], "A1:B3", false), [";A1:A3;B1:B3"]);
        let data = picked(&sheet(rows), "A1:B4", false);
        assert_eq!(data.map(|d| (d.dates, d.points)), Ok((true, 3)));
        // Tasks with a start and an end.
        let rows: &[&[&str]] = &[
            &["Task", "Start", "End"],
            &["a", &a, &b],
            &["b", &a, &c],
            &["c", &b, &c],
        ];
        let both = ["B1;A2:A4;B2:B4", "C1;A2:A4;C2:C4"];
        assert_eq!(series(rows, "A1:C4", false), both);
        assert_eq!(
            picked(&sheet(rows), "A1:C4", false).map(|d| d.dates),
            Ok(false)
        );
        let rows: &[&[&str]] = &[&[&a, &b], &[&b, &c], &[&c, &c]];
        assert_eq!(series(rows, "A1:B3", false), [";;A1:A3", ";;B1:B3"]);
        assert_eq!(series(rows, "A1:B3", true), [";;A1:A3", ";;B1:B3"]);
        // Dates across the top.
        let rows: &[&[&str]] = &[
            &["k", &a, &b, &c],
            &["a", "1", "2", "3"],
            &["b", "4", "5", "6"],
        ];
        assert_eq!(
            series(rows, "A1:D3", false),
            ["A2;B1:D1;B2:D2", "A3;B1:D1;B3:D3"]
        );
    }

    #[test]
    fn scatter_takes_the_first_numbers_as_x() {
        let numbers: &[&[&str]] = &[&["X", "Y"], &["1", "10"], &["2", "20"], &["3", "30"]];
        assert_eq!(series(numbers, "A1:B4", true), ["B1;A2:A4;B2:B4"]);
        assert_eq!(series(&numbers[1..], "A1:B3", true), [";A1:A3;B1:B3"]);
        assert_eq!(series(&numbers[1..], "A1:A3", true), [";;A1:A3"]);
        assert_eq!(series(SALES, "B1:B4,C1:C4", true), ["C1;B2:B4;C2:C4"]);
        // Text is no X.
        let total: &[&[&str]] = &[&["Month", "A"], &["Jan", "1"], &["Feb", "2"], &["", "3"]];
        assert_eq!(series(total, "A1:B4", true), ["A1;;A2:A4", "B1;;B2:B4"]);
    }

    #[test]
    fn areas_with_gaps_become_one_reference() {
        let rows: &[&[&str]] = &[
            &["k", "A"],
            &["a", "1"],
            &["b", "2"],
            &["c", "3"],
            &["d", "4"],
            &["e", "5"],
        ];
        assert_eq!(
            series(rows, "A1:B3,A5:B6", false),
            ["B1;(A2:A3,A5:A6);(B2:B3,B5:B6)"]
        );
    }

    #[test]
    fn typed_references_are_written_out() {
        let full = |f: &str| chart_reference(f, "My sheet");
        assert_eq!(full("=b2:B5").as_deref(), Some("'My sheet'!$B$2:$B$5"));
        assert_eq!(full("Data!C1").as_deref(), Some("Data!$C$1"));
        assert_eq!(full("=Data!C:C").as_deref(), Some("Data!$C:$C"));
        assert_eq!(full("=Data!3:4").as_deref(), Some("Data!$3:$4"));
        assert_eq!(
            full("=(Data!A1:A2, Data!A4)").as_deref(),
            Some("(Data!$A$1:$A$2,Data!$A$4)")
        );
        for bad in ["", "=", "Sales", "=A1+1", "=SUM(A1:A3)", "={1,2}", "=A1 B2"] {
            assert_eq!(full(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn no_more_than_255_series() {
        let wb = sheet(&[&["1"]]);
        assert_eq!(picked(&wb, "A1:IV300", false), Err(TOO_MANY_SERIES));
        let data = picked(&wb, "A1:IU300", false).map(|d| d.series.len());
        assert_eq!(data, Ok(255));
    }

    #[test]
    fn sheets_are_named_as_formulas_name_them() {
        let mut wb = sheet(SALES);
        assert_eq!(wb.engine_mut().rename_sheet(0, "Sales '26"), Ok(()));
        let data = picked(&wb, "A1:B4", false).unwrap_or_default();
        assert_eq!(data.series[0].vals, "'Sales ''26'!$B$2:$B$4");
    }
}
