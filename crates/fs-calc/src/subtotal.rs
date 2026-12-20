//! `SUBTOTAL` as Excel computes it: rows a filter hides never count, rows
//! hidden by hand count for functions 1–11 and not for 101–111, and cells
//! with a `SUBTOTAL` of their own are left out.
//!
//! IronCalc's looks every row up in a list (quadratic: minutes over a
//! filtered million rows) and doesn't know AutoFilters. So for the time of
//! a recalculation each `SUBTOTAL` of plain ranges is replaced by its
//! number, worked out here from the cells' values, and worked out again
//! afterwards: when a value it covers changed, the workbook recalculates
//! once more with the new numbers. Usually none did (a filter changes no
//! cell), and typing into a covered cell is seen before the first pass.

use std::collections::HashSet;
use std::sync::Arc;

use ironcalc::base::expressions::parser::Node;
use ironcalc::base::expressions::parser::static_analysis::StaticResult;
use ironcalc::base::expressions::token::Error;
use ironcalc::base::types::{Cell, FormulaValue, SpillValue};

use crate::structure::Axis;
use crate::{CellArea, IronCalcEngine, to_u32};

/// Recalculations after which values that keep changing are left alone.
const MOST_PASSES: usize = 8;

/// A formula cell with a `SUBTOTAL` in it.
struct Place {
    sheet: usize,
    row: i32,
    col: i32,
    f: i32,
}

/// What a sheet's rows mean to `SUBTOTAL`.
struct SheetRows {
    /// The rows with cells, sorted.
    rows: Vec<i32>,
    hidden: HashSet<i32>,
    filtered: HashSet<i32>,
    /// The formulas with a `SUBTOTAL`, by index.
    own: HashSet<i32>,
}

/// A `SUBTOTAL`'s result.
#[derive(Debug, Clone, PartialEq)]
enum Total {
    Number(f64),
    Error(Error),
}

fn has_subtotal(text: &str) -> bool {
    text.contains("SUBTOTAL(")
}

#[derive(Default)]
struct Tally {
    numbers: Vec<f64>,
    filled: usize,
    error: Option<Error>,
}

impl Tally {
    fn add(&mut self, cell: &Cell) {
        let mut number = |n: f64| self.numbers.push(n);
        match cell {
            Cell::EmptyCell { .. } => return,
            Cell::NumberCell { v, .. } => number(*v),
            Cell::BooleanCell { .. } | Cell::SharedString { .. } => {}
            Cell::ErrorCell { ei, .. } => self.error = self.error.take().or(Some(ei.clone())),
            Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => match v {
                FormulaValue::Number(n) => number(*n),
                FormulaValue::Error { ei, .. } if *ei == Error::CIRC => number(0.0),
                FormulaValue::Error { ei, .. } => {
                    self.error = self.error.take().or(Some(ei.clone()));
                }
                _ => {}
            },
            Cell::SpillCell { v, .. } => match v {
                SpillValue::Number(n) => number(*n),
                SpillValue::Error(ei) => self.error = self.error.take().or(Some(ei.clone())),
                _ => {}
            },
        }
        self.filled += 1;
    }

    fn total(self, function: u32) -> Total {
        let n = self.numbers.len();
        let count = n as f64;
        match function {
            2 => return Total::Number(count),
            3 => return Total::Number(self.filled as f64),
            _ => {}
        }
        if let Some(error) = self.error {
            return Total::Error(error);
        }
        let sum: f64 = self.numbers.iter().sum();
        let spread = || {
            let mean = sum / count;
            self.numbers.iter().map(|v| (v - mean) * (v - mean)).sum()
        };
        let over = |of: f64, by: f64| {
            if by > 0.0 {
                Total::Number(of / by)
            } else {
                Total::Error(Error::DIV)
            }
        };
        let root = |t: Total| match t {
            Total::Number(v) => Total::Number(v.sqrt()),
            error => error,
        };
        let best = |pick: fn(f64, f64) -> f64| {
            Total::Number(self.numbers.iter().copied().reduce(pick).unwrap_or(0.0))
        };
        match function {
            1 => over(sum, count),
            4 => best(f64::max),
            5 => best(f64::min),
            6 if n == 0 => Total::Number(0.0),
            6 => Total::Number(self.numbers.iter().product()),
            7 => root(over(spread(), count - 1.0)),
            8 => root(over(spread(), count)),
            9 => Total::Number(sum),
            10 => over(spread(), count - 1.0),
            _ => over(spread(), count),
        }
    }
}

/// The sheet and cells a plain reference or range covers, seen from the
/// cell at (`row`, `col`).
fn covered(node: &Node, row: i32, col: i32) -> Option<(usize, CellArea)> {
    let place = |absolute: bool, at: i32, base: i32| if absolute { at } else { at + base };
    let (sheet, r1, c1, r2, c2) = match node {
        Node::ReferenceKind {
            sheet_index,
            absolute_row,
            absolute_column,
            row: r,
            column: c,
            ..
        } => {
            let r = place(*absolute_row, *r, row);
            let c = place(*absolute_column, *c, col);
            (*sheet_index, r, c, r, c)
        }
        Node::RangeKind {
            sheet_index,
            absolute_row1,
            absolute_column1,
            row1,
            column1,
            absolute_row2,
            absolute_column2,
            row2,
            column2,
            ..
        } => (
            *sheet_index,
            place(*absolute_row1, *row1, row),
            place(*absolute_column1, *column1, col),
            place(*absolute_row2, *row2, row),
            place(*absolute_column2, *column2, col),
        ),
        _ => return None,
    };
    if r1.min(r2) < 1 || c1.min(c2) < 1 {
        return None;
    }
    let area = CellArea {
        top: to_u32(r1.min(r2)),
        left: to_u32(c1.min(c2)),
        bottom: to_u32(r1.max(r2)),
        right: to_u32(c1.max(c2)),
    };
    Some((usize::try_from(sheet).ok()?, area))
}

/// IronCalc doesn't let its list of functions be named from outside.
fn is_subtotal(kind: &impl std::fmt::Debug) -> bool {
    format!("{kind:?}") == "Subtotal"
}

/// The same result again (it can't be cloned).
fn same(result: &StaticResult) -> StaticResult {
    match result {
        StaticResult::Scalar => StaticResult::Scalar,
        StaticResult::Array(r, c) => StaticResult::Array(*r, *c),
        StaticResult::Range(r, c) => StaticResult::Range(*r, *c),
        StaticResult::Unknown => StaticResult::Unknown,
    }
}

/// Replaces the `SUBTOTAL`s in `node` by what `total` gives for them.
fn replace(node: &mut Node, total: &mut impl FnMut(&[Node]) -> Option<Total>) {
    match node {
        Node::FunctionKind { kind, args } if is_subtotal(kind) => {
            if let Some(t) = total(args) {
                *node = match t {
                    Total::Number(n) => Node::NumberKind(n),
                    Total::Error(e) => Node::ErrorKind(e),
                };
            }
        }
        Node::FunctionKind { args, .. } | Node::NamedFunctionKind { args, .. } => {
            args.iter_mut().for_each(|a| replace(a, total));
        }
        Node::OpRangeKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            replace(left, total);
            replace(right, total);
        }
        Node::UnaryKind { right, .. } => replace(right, total),
        Node::ImplicitIntersection { child, .. } | Node::SpillRangeOperator { child } => {
            replace(child, total);
        }
        Node::LambdaDefKind { body, .. } => replace(body, total),
        Node::LambdaCallKind { lambda, args } => {
            replace(lambda, total);
            args.iter_mut().for_each(|a| replace(a, total));
        }
        _ => {}
    }
}

impl IronCalcEngine {
    /// Whether a formula has a `SUBTOTAL`.
    pub(crate) fn has_subtotals(&self) -> bool {
        self.model
            .workbook
            .worksheets
            .iter()
            .any(|ws| ws.shared_formulas.iter().any(|f| has_subtotal(f)))
    }

    /// Whether formula `f` of a sheet is a `SUBTOTAL` and nothing else.
    pub(crate) fn is_total(&self, sheet: u32, f: i32) -> bool {
        let node = usize::try_from(sheet)
            .ok()
            .and_then(|s| self.model.parsed_formulas.get(s))
            .zip(usize::try_from(f).ok())
            .and_then(|(parsed, f)| parsed.get(f));
        matches!(node.map(|n| &*n.0), Some(Node::FunctionKind { kind, .. }) if is_subtotal(kind))
    }

    /// Recalculates the workbook.
    pub(crate) fn recalculate(&mut self) {
        if !self.has_subtotals() {
            self.model.evaluate();
            return;
        }
        let sheets = self.subtotal_rows();
        let places = self.subtotal_places(&sheets);
        let lengths: Vec<usize> = self.model.parsed_formulas.iter().map(Vec::len).collect();
        let mut totals = self.subtotals(&sheets, &places);
        for _ in 0..MOST_PASSES {
            self.stand_in(&places, &totals);
            self.model.evaluate();
            // The formulas themselves again.
            for p in &places {
                self.point_at(p, p.f);
            }
            for (parsed, len) in self.model.parsed_formulas.iter_mut().zip(&lengths) {
                parsed.truncate(*len);
            }
            let again = self.subtotals(&sheets, &places);
            if again == totals {
                break;
            }
            totals = again;
        }
    }

    fn subtotal_rows(&self) -> Vec<SheetRows> {
        let sheets = &self.model.workbook.worksheets;
        (0_u32..)
            .zip(sheets)
            .map(|(i, ws)| {
                let mut rows = ws.sheet_data.rows();
                rows.sort_unstable();
                let hidden: HashSet<i32> = self
                    .hidden_lines(i, Axis::Rows)
                    .into_iter()
                    .filter_map(|r| i32::try_from(r).ok())
                    .collect();
                let mut filtered: HashSet<i32> = self
                    .filtered_out(i)
                    .into_iter()
                    .flat_map(|(a, b)| a..=b)
                    .filter_map(|r| i32::try_from(r).ok())
                    .collect();
                // A filtered table's hidden rows.
                for t in self.model.workbook.tables.values() {
                    if t.has_filters
                        && t.sheet_name.eq_ignore_ascii_case(&ws.name)
                        && let Some(a) = crate::filter::parse_area(&t.reference)
                    {
                        let inside = a.top..=a.bottom;
                        filtered.extend(hidden.iter().filter(|r| inside.contains(&to_u32(**r))));
                    }
                }
                let own = (0_i32..)
                    .zip(&ws.shared_formulas)
                    .filter(|(_, text)| has_subtotal(text))
                    .map(|(f, _)| f)
                    .collect();
                SheetRows {
                    rows,
                    hidden,
                    filtered,
                    own,
                }
            })
            .collect()
    }

    fn subtotal_places(&self, sheets: &[SheetRows]) -> Vec<Place> {
        let mut places = Vec::new();
        for (sheet, ws) in self.model.workbook.worksheets.iter().enumerate() {
            let own = &sheets[sheet].own;
            if own.is_empty() {
                continue;
            }
            for (row, col, cell) in ws.sheet_data.cells() {
                if let Cell::CellFormula { f, .. } = &*cell
                    && own.contains(f)
                {
                    places.push(Place {
                        sheet,
                        row,
                        col,
                        f: *f,
                    });
                }
            }
        }
        places
    }

    /// Every `SUBTOTAL` of each place, in the order [`replace`] meets them
    /// (`None`: left to IronCalc).
    fn subtotals(&self, sheets: &[SheetRows], places: &[Place]) -> Vec<Vec<Option<Total>>> {
        places
            .iter()
            .map(|p| {
                let mut found = Vec::new();
                if let Some(mut node) = self.formula_node(p) {
                    replace(&mut node, &mut |args| {
                        found.push(self.subtotal(sheets, p, args));
                        None
                    });
                }
                found
            })
            .collect()
    }

    fn formula_node(&self, p: &Place) -> Option<Node> {
        let parsed = self.model.parsed_formulas.get(p.sheet)?;
        let formula = parsed.get(usize::try_from(p.f).ok()?)?;
        Some((*formula.0).clone())
    }

    fn subtotal(&self, sheets: &[SheetRows], p: &Place, args: &[Node]) -> Option<Total> {
        let Some((Node::NumberKind(function), areas)) = args.split_first() else {
            return None;
        };
        let function = *function as u32;
        let (function, all_hidden) = match function {
            1..=11 => (function, false),
            101..=111 => (function - 100, true),
            _ => return None,
        };
        if areas.is_empty() {
            return None;
        }
        let mut tally = Tally::default();
        for node in areas {
            let (sheet, area) = covered(node, p.row, p.col)?;
            let inside = (area.top..=area.bottom).contains(&to_u32(p.row))
                && (area.left..=area.right).contains(&to_u32(p.col));
            if sheet == p.sheet && inside {
                // A circular reference: IronCalc tells.
                return None;
            }
            let rows = sheets.get(sheet)?;
            let skip = if all_hidden {
                &rows.hidden
            } else {
                &rows.filtered
            };
            let data = &self.model.workbook.worksheets.get(sheet)?.sheet_data;
            let (top, bottom) = (
                i32::try_from(area.top).ok()?,
                i32::try_from(area.bottom).ok()?,
            );
            let (left, right) = (
                i32::try_from(area.left).ok()?,
                i32::try_from(area.right).ok()?,
            );
            let from = rows.rows.partition_point(|r| *r < top);
            for &row in rows.rows[from..].iter().take_while(|r| **r <= bottom) {
                if skip.contains(&row) {
                    continue;
                }
                let mut add = |cell: &Cell| {
                    if !cell.get_formula().is_some_and(|f| rows.own.contains(&f)) {
                        tally.add(cell);
                    }
                };
                if left == right {
                    if let Some(cell) = data.cell(row, left) {
                        add(&cell);
                    }
                } else {
                    for (_, cell) in data.cells_in_row_between(row, left, right) {
                        add(&cell);
                    }
                }
            }
        }
        Some(tally.total(function))
    }

    /// Points each place at a formula with its totals in it.
    fn stand_in(&mut self, places: &[Place], totals: &[Vec<Option<Total>>]) {
        for (p, totals) in places.iter().zip(totals) {
            if totals.iter().all(Option::is_none) {
                continue;
            }
            let Some(mut node) = self.formula_node(p) else {
                continue;
            };
            let mut next = totals.iter();
            replace(&mut node, &mut |_| next.next().cloned().flatten());
            let Some(parsed) = self.model.parsed_formulas.get_mut(p.sheet) else {
                continue;
            };
            let Some(result) = usize::try_from(p.f)
                .ok()
                .and_then(|f| parsed.get(f))
                .map(|(_, result)| same(result))
            else {
                continue;
            };
            let Ok(at) = i32::try_from(parsed.len()) else {
                continue;
            };
            parsed.push((Arc::new(node), result));
            self.point_at(p, at);
        }
    }

    fn point_at(&mut self, p: &Place, formula: i32) {
        if let Some(ws) = self.model.workbook.worksheets.get_mut(p.sheet)
            && let Some(Cell::CellFormula { f, .. }) = ws.sheet_data.cell_mut(p.row, p.col)
        {
            *f = formula;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::filter::{Compare, Test};
    use crate::{AutoFilter, CellArea, Criteria, Engine, IronCalcEngine, structure::Axis};

    fn engine(cells: &[(u32, u32, &str)]) -> IronCalcEngine {
        let mut e = IronCalcEngine::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for (r, c, v) in cells {
            assert_eq!(e.set_input(0, *r, *c, v), Ok(()));
        }
        e.evaluate();
        e
    }

    fn shown(e: &IronCalcEngine, row: u32, col: u32) -> String {
        e.display(0, row, col).map(|s| s.text).unwrap_or_default()
    }

    #[test]
    fn skips_rows_as_excel_does() {
        let mut e = engine(&[
            (1, 1, "Name"),
            (1, 2, "Qty"),
            (2, 1, "a"),
            (2, 2, "1"),
            (3, 1, "b"),
            (3, 2, "2"),
            (4, 1, "a"),
            (4, 2, "=B2*4"),
            (5, 1, "b"),
            (5, 2, "8"),
            (6, 2, "=SUBTOTAL(9,B2:B5)"),
            (7, 2, "=SUBTOTAL(109,B2:B5)"),
            // A total of totals counts nothing twice, and formulas around it.
            (8, 2, "=SUBTOTAL(9,B2:B6)+100"),
            (9, 2, "=B8*2"),
            (10, 2, "=SUBTOTAL(1,B2:B5)"),
            (11, 2, "=SUBTOTAL(3,A2:A5)"),
        ]);
        let all = |e: &IronCalcEngine| (6..=11).map(|r| shown(e, r, 2)).collect::<Vec<_>>();
        assert_eq!(all(&e), ["15", "15", "115", "230", "3.75", "4"]);
        // Hidden by hand: only 109 skips it.
        assert!(e.set_lines_hidden(0, Axis::Rows, &[(3, 3)], true).is_ok());
        e.evaluate();
        assert_eq!(all(&e), ["15", "13", "115", "230", "3.75", "4"]);
        assert!(e.set_lines_hidden(0, Axis::Rows, &[(3, 3)], false).is_ok());
        let f = AutoFilter::new(CellArea {
            top: 1,
            left: 1,
            bottom: 5,
            right: 2,
        })
        .with_criteria(
            1,
            Some(Criteria::Custom {
                and: false,
                tests: vec![Test {
                    compare: Compare::Equal,
                    value: "a".to_owned(),
                }],
            }),
        );
        e.set_filter(0, Some(f)).unwrap_or_else(|e| panic!("{e}"));
        e.evaluate();
        // Row 6 joined the range and is filtered out: its own total goes on.
        assert_eq!(all(&e)[1..], ["5", "105", "210", "2.5", "2"]);
        // A covered formula that changes is counted with its new value.
        assert_eq!(e.set_input(0, 2, 2, "10"), Ok(()));
        e.evaluate();
        assert_eq!(all(&e)[1..], ["50", "150", "300", "25", "2"]);
        assert_eq!(e.content(0, 7, 2), Ok("=SUBTOTAL(109,B2:B5)".to_owned()));
    }

    #[test]
    fn errors_and_empty_ranges() {
        let e = engine(&[
            (1, 1, "=1/0"),
            (2, 1, "3"),
            (1, 2, "=SUBTOTAL(9,A1:A2)"),
            (2, 2, "=SUBTOTAL(2,A1:A2)"),
            (3, 2, "=SUBTOTAL(1,D1:D9)"),
            (4, 2, "=SUBTOTAL(9,D:D)"),
            (5, 2, "=SUBTOTAL(103,A:A)"),
            (6, 2, "=IF(SUBTOTAL(102,A2)=1,\"one\",\"no\")"),
        ]);
        let all: Vec<String> = (1..=6).map(|r| shown(&e, r, 2)).collect();
        assert_eq!(all, ["#DIV/0!", "1", "#DIV/0!", "0", "2", "one"]);
    }
}
