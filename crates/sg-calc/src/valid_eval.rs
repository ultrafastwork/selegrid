//! Whether a cell's content fits its validation, and the items its list
//! offers. The answers are Excel's (asked by script, with
//! `Validation.Value`), odd ones included:
//!
//! - with Ignore Blank on, a limit or custom formula naming a blank cell
//!   accepts anything, and so does a list that is a *name* for cells with a
//!   blank one among them;
//! - a typed list compares texts exactly (also with the cell's shown text);
//!   a list read from cells compares values, upper and lower case alike;
//! - Between with its limits the wrong way round accepts nothing.

use std::cmp::Ordering;

use crate::cond::CellOp;
use crate::cond_eval::{Operand, Val, compare, meets};
use crate::filter::typed_number;
use crate::structure::rewrite_references;
use crate::valid::{ValidKind, Validation};
use crate::{
    CalcError, CellArea, Engine, IronCalcEngine, column_letters, formula_references, to_u32,
};

/// The most items a list shows, as in Excel.
const MAX_ITEMS: usize = 32_767;
/// A formula reading more cells than this is taken to read formulas.
const MANY_CELLS: u64 = 10_000;

/// An item of a cell's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub shown: String,
    /// What to enter for it.
    pub input: String,
}

/// What keeps a rule from working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidProblem {
    /// Its first (`false`) or second formula comes to an error now.
    Error { second: bool },
    /// Its list is neither one row nor one column.
    NotALine,
}

/// Where a list is read from.
struct Source {
    sheet: u32,
    area: CellArea,
    /// Through a name.
    named: bool,
}

/// `formula` (without `=`) with every reference absolute.
fn pinned(formula: &str) -> String {
    rewrite_references(formula, |r, token| {
        let at = |row: u32, col: u32| format!("${}${row}", column_letters(col));
        let a = &r.area;
        let sheet = token.rfind('!').map_or("", |i| &token[..=i]);
        let first = at(a.top, a.left);
        Some(if (a.top, a.left) == (a.bottom, a.right) {
            format!("{sheet}{first}")
        } else {
            format!("{sheet}{first}:{}", at(a.bottom, a.right))
        })
    })
}

impl IronCalcEngine {
    fn sheet_named(&self, name: &str) -> Option<u32> {
        let sheets = &self.model.workbook.worksheets;
        let at = sheets
            .iter()
            .position(|w| w.name.eq_ignore_ascii_case(name))?;
        u32::try_from(at).ok()
    }

    /// The cells `formula` (without `=`, on `sheet`) is, when it is just a
    /// reference.
    fn reference(&self, sheet: u32, formula: &str) -> Option<(u32, CellArea)> {
        let full = format!("={formula}");
        let refs = formula_references(&full);
        let [r] = refs.as_slice() else { return None };
        if r.start != 1 || r.end != full.chars().count() {
            return None;
        }
        let on = match &r.sheet {
            Some(name) => self.sheet_named(name)?,
            None => sheet,
        };
        Some((on, r.area))
    }

    /// What the name `name` stands for on `sheet`.
    fn name_formula(&self, sheet: u32, name: &str) -> Option<String> {
        let book = &self.model.workbook;
        let id = book.worksheet(sheet).ok()?.sheet_id;
        let of = |scope: Option<u32>| {
            book.defined_names
                .iter()
                .find(|n| n.sheet_id == scope && n.name.eq_ignore_ascii_case(name))
                .map(|n| n.formula.trim_start_matches('=').to_owned())
        };
        of(Some(id)).or_else(|| of(None))
    }

    /// The cells a list is read from when its `formula` is a reference or a
    /// name for one; else the formula to work out, on `sheet`.
    fn plain_source(&self, sheet: u32, formula: &str) -> Result<Source, (String, bool)> {
        let mut text = formula.trim().to_owned();
        let mut named = false;
        // A name may stand for another one.
        for _ in 0..8 {
            if let Some((sheet, area)) = self.reference(sheet, &text) {
                return Ok(Source { sheet, area, named });
            }
            match self.name_formula(sheet, &text) {
                Some(formula) => {
                    text = formula.trim().to_owned();
                    named = true;
                }
                None => break,
            }
        }
        Err((text, named))
    }

    /// The cells a list is read from; its `formula` (without `=`) as a cell
    /// of `sheet` reads it.
    fn list_source(&mut self, sheet: u32, formula: &str) -> Option<Source> {
        match self.plain_source(sheet, formula) {
            Ok(source) => Some(source),
            Err((text, named)) => {
                let (sheet, area) = self.worked_out(sheet, &text)?;
                Some(Source { sheet, area, named })
            }
        }
    }

    /// [`pinned`], with ranges cut off where their sheet's cells end:
    /// `COUNTA(Lists!$A:$A)` would go through a million cells for every
    /// question. Not where a formula counts the cells themselves.
    fn pinned_to_used(&self, sheet: u32, formula: &str) -> String {
        let upper = formula.to_uppercase();
        if ["ROWS(", "COLUMNS(", "COUNTBLANK("]
            .iter()
            .any(|f| upper.contains(f))
        {
            return pinned(formula);
        }
        let cut = rewrite_references(formula, |r, token| {
            let a = &r.area;
            let on = match &r.sheet {
                Some(name) => self.sheet_named(name)?,
                None => sheet,
            };
            let (rows, cols) = self.used_extent(on).ok()?.unwrap_or((1, 1));
            let (bottom, right) = (a.bottom.min(rows.max(a.top)), a.right.min(cols.max(a.left)));
            if (bottom, right) == (a.bottom, a.right) {
                return None;
            }
            let at = |row: u32, col: u32| format!("${}${row}", column_letters(col));
            let on = token.rfind('!').map_or("", |i| &token[..=i]);
            Some(format!("{on}{}:{}", at(a.top, a.left), at(bottom, right)))
        });
        pinned(&cut)
    }

    /// The cells a formula comes to (`OFFSET(…)`, `INDIRECT(…)`). The
    /// engine only answers yes or no for a cell, so it is asked for the
    /// answer bit by bit, in the cells of a small block.
    fn worked_out(&mut self, sheet: u32, formula: &str) -> Option<(u32, CellArea)> {
        const BITS: u32 = 21;
        const PARTS: u32 = 4;
        let f = self.pinned_to_used(sheet, formula);
        let ask = format!(
            "MOD(INT(CHOOSE(COLUMN(),MIN(ROW({f})),MIN(COLUMN({f})),ROWS({f}),COLUMNS({f}))/2^(ROW()-1)),2)=1"
        );
        let cells: Vec<(u32, u32)> = (1..=PARTS)
            .flat_map(|c| (1..=BITS).map(move |r| (r, c)))
            .collect();
        let bits = self.ask(sheet, &ask, (1, 1), &cells);
        let part = |p: usize| {
            bits.iter()
                .skip(p * BITS as usize)
                .take(BITS as usize)
                .rev()
                .fold(0_u32, |n, &bit| n * 2 + u32::from(bit))
        };
        let (top, left, rows, cols) = (part(0), part(1), part(2), part(3));
        if top == 0 || left == 0 || rows == 0 || cols == 0 {
            return None;
        }
        let area = CellArea {
            top,
            left,
            bottom: top + rows - 1,
            right: left + cols - 1,
        };
        Some((self.sheet_of(sheet, &f)?, area))
    }

    /// The sheet of the cells `formula` comes to: the one whose A1 makes a
    /// range with them (the engine's `SHEET` only knows plain references).
    fn sheet_of(&mut self, sheet: u32, formula: &str) -> Option<u32> {
        let names: Vec<String> = self
            .model
            .workbook
            .worksheets
            .iter()
            .map(|w| w.name.replace('\'', "''"))
            .collect();
        // The sheets the formula names first, then its own.
        let mut order: Vec<u32> = formula_references(&format!("={formula}"))
            .iter()
            .filter_map(|r| self.sheet_named(r.sheet.as_deref()?))
            .collect();
        order.push(sheet);
        order.extend((0_u32..).zip(&names).map(|(i, _)| i));
        let mut asked = Vec::new();
        for on in order {
            if asked.contains(&on) {
                continue;
            }
            asked.push(on);
            let name = names.get(on as usize)?;
            let ask = format!("ISNUMBER(COUNTA(OFFSET({formula},0,0,1,1):'{name}'!$A$1))");
            if self.ask(sheet, &ask, (1, 1), &[(1, 1)]) == [true] {
                return Some(on);
            }
        }
        None
    }

    /// [`Self::formula_holds`] for a workbook whose values may still be the
    /// file's: they stay.
    fn ask(
        &mut self,
        sheet: u32,
        formula: &str,
        anchor: (u32, u32),
        cells: &[(u32, u32)],
    ) -> Vec<bool> {
        if !self.unproven() {
            return self.formula_holds(sheet, formula, anchor, cells);
        }
        let sheets = &self.model.workbook.worksheets;
        let saved: Vec<_> = sheets.iter().map(|w| w.sheet_data.clone()).collect();
        let held = self.formula_holds(sheet, formula, anchor, cells);
        for (ws, data) in self.model.workbook.worksheets.iter_mut().zip(saved) {
            ws.sheet_data = data;
        }
        held
    }

    /// Whether one of the single cells `formula` names is blank (not those
    /// of ranges, however small).
    fn names_a_blank(&self, sheet: u32, formula: &str) -> bool {
        let mut cells = Vec::new();
        rewrite_references(formula, |r, token| {
            if !token.contains(':') {
                cells.push((r.sheet.clone(), r.area.top, r.area.left));
            }
            None
        });
        cells.into_iter().any(|(on, row, col)| {
            let on = match on {
                Some(name) => self.sheet_named(&name),
                None => Some(sheet),
            };
            on.is_some_and(|on| self.with_val(on, row, col, |v| matches!(v, Val::Blank)))
        })
    }
    /// Whether `formula` names a cell holding a formula, other than `at`.
    fn reads_formulas(&self, sheet: u32, formula: &str, at: (u32, u32)) -> bool {
        formula_references(&format!("={formula}")).iter().any(|r| {
            let a = &r.area;
            let cells = u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1);
            let on = match &r.sheet {
                Some(name) => self.sheet_named(name),
                None => Some(sheet),
            };
            let is_formula = |row: u32, col: u32| {
                (row, col) != at
                    && on.is_some_and(|on| {
                        self.content(on, row, col)
                            .is_ok_and(|text| text.starts_with('='))
                    })
            };
            cells > MANY_CELLS
                || (a.top..=a.bottom).any(|r| (a.left..=a.right).any(|c| is_formula(r, c)))
        })
    }

    /// Whether what the cell holds fits `rule`.
    fn fits(&mut self, sheet: u32, at: (u32, u32), rule: &Validation) -> bool {
        let value = self.with_val(sheet, at.0, at.1, Operand::of);
        if value == Operand::Blank
            && (rule.allow_blank || !matches!(rule.kind, ValidKind::TextLength | ValidKind::Custom))
        {
            return rule.allow_blank;
        }
        let (a, b) = rule.formulas_at(at);
        match rule.kind {
            ValidKind::Any => true,
            ValidKind::List => self.in_list(sheet, at, rule, &a, &value),
            ValidKind::Custom => {
                (rule.allow_blank && self.names_a_blank(sheet, &a))
                    || self.ask(sheet, &a, at, &[at]) == [true]
            }
            kind => {
                let value = match (kind, value) {
                    (_, Operand::Err(_)) => return false,
                    (ValidKind::TextLength, v) => {
                        let text = Self::text_of(&v.val()).unwrap_or_default();
                        // As Excel counts: UTF-16 units.
                        Operand::Num(text.encode_utf16().count() as f64)
                    }
                    (_, Operand::Text(_)) => return false,
                    (ValidKind::Whole, Operand::Num(n)) if n.fract() != 0.0 => return false,
                    (ValidKind::Whole, Operand::Bool(_)) => return false,
                    (_, v) => v,
                };
                let b = matches!(rule.op, CellOp::Between | CellOp::NotBetween).then_some(b);
                self.within_limits(sheet, at, rule, &value, &a, b.as_deref())
            }
        }
    }

    fn within_limits(
        &mut self,
        sheet: u32,
        at: (u32, u32),
        rule: &Validation,
        value: &Operand,
        a: &str,
        b: Option<&str>,
    ) -> bool {
        if rule.allow_blank
            && [Some(a), b]
                .into_iter()
                .flatten()
                .any(|f| self.names_a_blank(sheet, f))
        {
            return true;
        }
        let limit = |text: &str| self.operand(sheet, &pinned(text));
        let (x, y) = (limit(a), b.map(limit));
        if x == Operand::Formula || y == Some(Operand::Formula) {
            let v = match value {
                Operand::Num(n) => n.to_string(),
                Operand::Bool(b) => b.to_string().to_uppercase(),
                _ => return false,
            };
            let b = b.unwrap_or("0");
            let ask = match rule.op {
                CellOp::Between => format!("AND({v}>=({a}),{v}<=({b}))"),
                CellOp::NotBetween => format!("OR({v}<({a}),{v}>({b}))"),
                CellOp::Equal => format!("{v}=({a})"),
                CellOp::NotEqual => format!("{v}<>({a})"),
                CellOp::Greater => format!("{v}>({a})"),
                CellOp::Less => format!("{v}<({a})"),
                CellOp::GreaterEqual => format!("{v}>=({a})"),
                CellOp::LessEqual => format!("{v}<=({a})"),
            };
            return self.ask(sheet, &ask, at, &[at]) == [true];
        }
        let (v, x) = (value.val(), x.val());
        match (rule.op, &y) {
            // Not turned round, unlike a conditional format's.
            (CellOp::Between, Some(y)) => {
                let (low, high) = (compare(&v, &x), compare(&v, &y.val()));
                low.is_some_and(Ordering::is_ge) && high.is_some_and(Ordering::is_le)
            }
            (CellOp::NotBetween, Some(y)) => {
                let (low, high) = (compare(&v, &x), compare(&v, &y.val()));
                low.is_some_and(Ordering::is_lt) || high.is_some_and(Ordering::is_gt)
            }
            (op, _) => meets(op, &v, &x, None),
        }
    }

    fn in_list(
        &mut self,
        sheet: u32,
        (row, col): (u32, u32),
        rule: &Validation,
        formula: &str,
        value: &Operand,
    ) -> bool {
        if let Some(items) = rule.typed_items() {
            let shown = self.display(sheet, row, col).map(|s| s.text);
            let plain = Self::text_of(&value.val());
            return [shown.ok(), plain]
                .into_iter()
                .flatten()
                .any(|t| items.iter().any(|i| i == t.trim_start()));
        }
        let Some(source) = self.list_source(sheet, formula) else {
            return false;
        };
        let a = source.area;
        let (mut filled, mut found) = (0_u64, false);
        self.each_val(source.sheet, &[a], |v| {
            if !matches!(v, Val::Blank) {
                filled += 1;
                found = found
                    || compare(&value.val(), v) == Some(Ordering::Equal)
                        && std::mem::discriminant(&value.val()) == std::mem::discriminant(v);
            }
        });
        let cells = u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1);
        found || (rule.allow_blank && source.named && filled < cells)
    }

    /// Whether the cell's content fits its validation (Excel's
    /// `Validation.Value`).
    pub(crate) fn cell_is_valid(&mut self, sheet: u32, row: u32, col: u32) -> bool {
        match self.valid_rule(sheet, row, col) {
            Some(rule) => self.fits(sheet, (row, col), &rule),
            None => true,
        }
    }

    fn valid_rule(&self, sheet: u32, row: u32, col: u32) -> Option<Validation> {
        self.validations_of(sheet)?.at(row, col).cloned()
    }

    /// The rule that judges `input` typed in the cell, if one does.
    fn judge(&self, (sheet, row, col): (u32, u32, u32), input: &str) -> Option<Validation> {
        let rule = self.valid_rule(sheet, row, col)?;
        let judges = rule.kind != ValidKind::Any
            && rule.show_error
            && !(input.is_empty() && rule.allow_blank);
        judges.then_some(rule)
    }

    /// Whether only a calculation can tell if the cell accepts `input`.
    pub(crate) fn input_takes_calculating(&self, cell: (u32, u32, u32), input: &str) -> bool {
        let Some(rule) = self.judge(cell, input) else {
            return false;
        };
        let (sheet, at) = (cell.0, (cell.1, cell.2));
        let (a, b) = rule.formulas_at(at);
        let reads = |f: &String| self.reads_formulas(sheet, f, at);
        input.starts_with('=')
            || match rule.kind {
                ValidKind::Custom => true,
                ValidKind::List => {
                    rule.typed_items().is_none()
                        && (reads(&a) || self.plain_source(sheet, &a).is_err())
                }
                _ => [&a, &b].into_iter().any(|f| {
                    !f.is_empty()
                        && (reads(f) || self.operand(sheet, &pinned(f)) == Operand::Formula)
                }),
            }
    }

    /// Whether the cell's validation accepts `input`.
    pub(crate) fn input_is_valid(
        &mut self,
        (sheet, row, col): (u32, u32, u32),
        input: &str,
    ) -> Result<bool, CalcError> {
        let Some(rule) = self.judge((sheet, row, col), input) else {
            return Ok(true);
        };
        let (a, b) = rule.formulas_at((row, col));
        // A typed formula, or one the rule reads, has another value then.
        let calculate = input.starts_with('=')
            || (rule.typed_items().is_none()
                && [&a, &b]
                    .iter()
                    .any(|f| self.reads_formulas(sheet, f, (row, col))));
        let before = self.snapshot(sheet, row, col)?;
        self.set_input(sheet, row, col, input)?;
        if calculate {
            self.recalculate();
        }
        let fits = self.fits(sheet, (row, col), &rule);
        self.restore(sheet, row, col, &before)?;
        if calculate {
            self.recalculate();
        }
        Ok(fits)
    }

    /// What is wrong with a rule someone asks for, if anything.
    pub(crate) fn rule_problem(&mut self, sheet: u32, rule: &Validation) -> Option<ValidProblem> {
        let at = rule.first_cell();
        let wrong = |second| Some(ValidProblem::Error { second });
        match rule.kind {
            ValidKind::Any => None,
            ValidKind::List if rule.typed_items().is_some() => None,
            ValidKind::List => match self.list_source(sheet, &rule.a) {
                None => wrong(false),
                Some(Source { area, .. }) => {
                    let line = area.top == area.bottom || area.left == area.right;
                    (!line).then_some(ValidProblem::NotALine)
                }
            },
            _ => {
                for (f, second) in [(&rule.a, false), (&rule.b, true)] {
                    if !f.is_empty()
                        && self.operand(sheet, f) == Operand::Formula
                        && self.ask(sheet, &format!("ISERROR({f})"), at, &[at]) == [true]
                    {
                        return wrong(second);
                    }
                }
                None
            }
        }
    }

    /// Whether the cell's list has to be worked out by a calculation.
    pub(crate) fn items_take_calculating(&self, sheet: u32, row: u32, col: u32) -> bool {
        self.valid_rule(sheet, row, col).is_some_and(|r| {
            r.kind == ValidKind::List
                && r.typed_items().is_none()
                && self
                    .plain_source(sheet, &r.formulas_at((row, col)).0)
                    .is_err()
        })
    }

    /// What the cell's list offers; empty without one.
    pub(crate) fn items_of(&mut self, sheet: u32, row: u32, col: u32) -> Vec<ListItem> {
        let Some(rule) = self
            .valid_rule(sheet, row, col)
            .filter(|r| r.kind == ValidKind::List)
        else {
            return Vec::new();
        };
        if let Some(items) = rule.typed_items() {
            return items
                .into_iter()
                .map(|shown| ListItem {
                    input: shown.clone(),
                    shown,
                })
                .collect();
        }
        let (a, _) = rule.formulas_at((row, col));
        let Some(source) = self.list_source(sheet, &a) else {
            return Vec::new();
        };
        let area = source.area;
        let Ok(ws) = self.model.workbook.worksheet(source.sheet) else {
            return Vec::new();
        };
        // Whole columns: up to the last cell that holds something.
        let last = ws.sheet_data.rows().last().map_or(0, |r| to_u32(*r));
        let last = last.min(area.bottom);
        let mut items = Vec::new();
        'rows: for r in area.top..=last {
            for c in area.left..=area.right {
                if items.len() == MAX_ITEMS {
                    break 'rows;
                }
                items.push(self.item(source.sheet, r, c));
            }
        }
        while items.last().is_some_and(|i| i.shown.is_empty()) {
            items.pop();
        }
        items
    }

    fn item(&self, sheet: u32, row: u32, col: u32) -> ListItem {
        let shown = self
            .display(sheet, row, col)
            .map(|s| s.text)
            .unwrap_or_default();
        let input = match self.with_val(sheet, row, col, Operand::of) {
            Operand::Num(n) => {
                // A date or percentage is entered as it is shown, when that
                // is all there is to it, to bring its format along.
                let same = !shown.contains(':')
                    && typed_number(&shown)
                        .is_some_and(|t| (t - n).abs() <= f64::EPSILON * n.abs());
                if same { shown.clone() } else { n.to_string() }
            }
            Operand::Text(t) => {
                let reads_else = typed_number(&t).is_some()
                    || t.starts_with(['=', '\'', '+', '-', '@'])
                    || ["true", "false"].contains(&t.to_lowercase().as_str());
                if reads_else { format!("'{t}") } else { t }
            }
            _ => shown.clone(),
        };
        ListItem { shown, input }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Validations;
    use crate::rules::parse_sqref;
    use std::sync::Arc;

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    /// The sheet Excel was asked about: F1 blank, F2 a text, F4 10, F5 1,
    /// and a list with a blank in G1:G5.
    fn book() -> IronCalcEngine {
        let mut e = ok(IronCalcEngine::new_empty());
        for (row, col, text) in [
            (2, 6, "text"),
            (4, 6, "10"),
            (5, 6, "1"),
            (1, 7, "Red"),
            (2, 7, "5"),
            (4, 7, "Blue"),
            (5, 7, "TRUE"),
            (1, 8, "'7"),
            (2, 8, "x y"),
        ] {
            ok(e.set_input(0, row, col, text));
        }
        let names = [
            ("Named", "Sheet1!$G$1:$G$5"),
            ("Full", "Sheet1!$G$1:$G$2"),
            ("Off", "OFFSET(Sheet1!$G$1,0,0,5,1)"),
        ];
        for (name, formula) in names {
            let defined = ironcalc::base::types::DefinedName {
                name: name.to_owned(),
                formula: formula.to_owned(),
                sheet_id: None,
            };
            e.model.workbook.defined_names.push(defined);
        }
        ok(e.rebuild());
        e.recalculate();
        e
    }

    fn rule(kind: ValidKind, op: CellOp, a: &str, b: &str) -> Validation {
        Validation {
            kind,
            op,
            a: a.to_owned(),
            b: b.to_owned(),
            ..Validation::default()
        }
        .at_areas(parse_sqref("A1:A9"))
    }

    /// What A1 accepts of `inputs` under `rule`.
    fn accepted<'a>(e: &mut IronCalcEngine, rule: Validation, inputs: &[&'a str]) -> Vec<&'a str> {
        e.put_validations(0, Some(Arc::new(Validations::default().with(rule))));
        inputs
            .iter()
            .copied()
            .filter(|i| ok(e.input_is_valid((0, 1, 1), i)))
            .collect()
    }

    /// Checks `rule` with Ignore Blank on and off.
    fn both(rule: &Validation, inputs: &[&str], on: &[&str], off: &[&str]) {
        let mut e = book();
        assert_eq!(accepted(&mut e, rule.clone(), inputs), on, "{rule:?}");
        let strict = Validation {
            allow_blank: false,
            ..rule.clone()
        };
        assert_eq!(accepted(&mut e, strict, inputs), off, "strict {rule:?}");
        assert_eq!(e.content(0, 1, 1).as_deref(), Ok(""), "nothing stays");
    }

    #[test]
    fn limits_are_read_as_excel_reads_them() {
        use CellOp::{Between, Greater, Less, LessEqual, NotBetween};
        let whole = |op, a: &str, b: &str| rule(ValidKind::Whole, op, a, b);
        let all = ["5", "0", "5.5", "'5", "TRUE", "", "abc", "=1/0", "=2+3"];
        both(
            &whole(Between, "1", "10"),
            &all,
            &["5", "", "=2+3"],
            &["5", "=2+3"],
        );
        both(&whole(Between, "$F$4", "$F$5"), &["5", "10", "1"], &[], &[]);
        let outside = whole(NotBetween, "$F$4", "$F$5");
        both(&outside, &["5", "0"], &["5", "0"], &["5", "0"]);
        let blank = whole(Greater, "$F$1", "");
        both(&blank, &["5", "-5", "abc"], &["5", "-5"], &["5"]);
        both(
            &whole(Greater, "F1+1", ""),
            &["-5", "5"],
            &["-5", "5"],
            &["5"],
        );
        both(
            &whole(Greater, "SUM(F1:F1)", ""),
            &["-5", "5"],
            &["5"],
            &["5"],
        );
        both(&whole(Less, "$F$2", ""), &["5"], &["5"], &["5"]);
        both(&whole(Greater, "$F$3/0", ""), &["5"], &["5"], &[]);
        let decimal = rule(ValidKind::Decimal, Greater, "5", "");
        both(
            &decimal,
            &["TRUE", "5.5", "x"],
            &["TRUE", "5.5"],
            &["TRUE", "5.5"],
        );
        let length = rule(ValidKind::TextLength, LessEqual, "3", "");
        let texts = ["abc", "abcd", "123", "1234", "0.333333333", "TRUE", ""];
        both(&length, &texts, &["abc", "123", ""], &["abc", "123", ""]);
        let date = rule(ValidKind::Date, CellOp::GreaterEqual, "45292", "");
        both(
            &date,
            &["1/5/2024", "1/5/2023", "x"],
            &["1/5/2024"],
            &["1/5/2024"],
        );
    }

    #[test]
    fn lists_are_read_as_excel_reads_them() {
        let list = |a: &str| rule(ValidKind::List, CellOp::Between, a, "");
        let typed = list("\"Red, b,c ,5,1/5/2024,50%\"");
        both(
            &typed,
            &[
                "Red", "red", "b", " b", "c", "5", "'5", "1/5/2024", "50%", "0.5", "",
            ],
            &["Red", "b", " b", "5", "'5", "1/5/2024", "50%", ""],
            &["Red", "b", " b", "5", "'5", "1/5/2024", "50%"],
        );
        let cells = ["Red", "RED", "zzz", "5", "'5", "TRUE", ""];
        both(
            &list("$G$1:$G$5"),
            &cells,
            &["Red", "RED", "5", "TRUE", ""],
            &["Red", "RED", "5", "TRUE"],
        );
        both(&list("Named"), &["Red", "zzz"], &["Red", "zzz"], &["Red"]);
        both(&list("Full"), &["Red", "zzz"], &["Red"], &["Red"]);
        both(&list("Off"), &["red", "zzz"], &["red", "zzz"], &["red"]);
        let offset = list("OFFSET($G$1,0,0,5,1)");
        both(&offset, &["red", "zzz"], &["red"], &["red"]);
        let indirect = list("INDIRECT(\"G1:G5\")");
        both(&indirect, &["red", "zzz"], &["red"], &["red"]);
        both(
            &list("$H$1:$H$2"),
            &["7", "'7", "x y"],
            &["'7", "x y"],
            &["'7", "x y"],
        );
    }

    #[test]
    fn custom_formulas_are_read_as_excel_reads_them() {
        let custom = |a: &str| rule(ValidKind::Custom, CellOp::Between, a, "");
        both(
            &custom("A1>2"),
            &["3", "1", "", "abc"],
            &["3", "", "abc"],
            &["3", "abc"],
        );
        both(&custom("A1"), &["3", "0", "abc"], &["3"], &["3"]);
        both(&custom("A1>F1"), &["-3", "3"], &["-3", "3"], &["3"]);
        both(
            &custom("AND(A1>2,F1=\"\")"),
            &["1", "3"],
            &["1", "3"],
            &["3"],
        );
        both(&custom("SUM($F$4:$F$5)>1000"), &["1"], &[], &[]);
        both(
            &custom("COUNTIF($F$1:$F$9,A1)=0"),
            &["1", "2"],
            &["2"],
            &["2"],
        );
    }

    #[test]
    fn a_rule_reads_formulas_that_follow_the_cell() {
        let mut e = book();
        // B1 totals A1:A3; the rule limits the total.
        ok(e.set_input(0, 2, 1, "60"));
        ok(e.set_input(0, 1, 2, "=SUM(A1:A3)"));
        e.recalculate();
        let total = rule(ValidKind::Custom, CellOp::Between, "$B$1<=100", "");
        assert_eq!(
            accepted(&mut e, total, &["40", "41", "=20*2"]),
            ["40", "=20*2"]
        );
        assert_eq!(e.display_value(0, 1, 2).as_deref(), Ok("60"));
    }

    #[test]
    fn what_takes_calculating_and_what_is_wrong() {
        let mut e = book();
        ok(e.set_input(0, 9, 9, "=F4"));
        e.recalculate();
        let kinds = [
            (ValidKind::Whole, "5", false, None),
            (ValidKind::Whole, "$F$4", false, None),
            (ValidKind::Whole, "$I$9", true, None),
            (ValidKind::Whole, "F4*2", true, None),
            (
                ValidKind::Whole,
                "1/0",
                true,
                Some(ValidProblem::Error { second: false }),
            ),
            (ValidKind::List, "\"a,b\"", false, None),
            (ValidKind::List, "$G$1:$G$5", false, None),
            (ValidKind::List, "Named", false, None),
            (ValidKind::List, "Off", true, None),
            (
                ValidKind::List,
                "$F$1:$G$5",
                false,
                Some(ValidProblem::NotALine),
            ),
            (
                ValidKind::List,
                "NOPE",
                true,
                Some(ValidProblem::Error { second: false }),
            ),
            (ValidKind::Custom, "A1>2", true, None),
            (
                ValidKind::Custom,
                "A1>NOPE",
                true,
                Some(ValidProblem::Error { second: false }),
            ),
        ];
        for (kind, a, calculates, problem) in kinds {
            let r = rule(kind, CellOp::Greater, a, "");
            assert_eq!(e.rule_problem(0, &r), problem, "{a}");
            e.put_validations(0, Some(Arc::new(Validations::default().with(r))));
            assert_eq!(e.input_takes_calculating((0, 1, 1), "5"), calculates, "{a}");
            assert!(e.input_takes_calculating((0, 1, 1), "=F4"), "{a}");
            assert!(!e.input_takes_calculating((0, 1, 1), ""), "{a}");
            assert!(!e.input_takes_calculating((0, 1, 2), "=F4"), "no rule");
        }
    }

    #[test]
    fn a_list_worked_out_on_another_sheet() {
        let mut e = book();
        ok(e.add_sheet(1, "It's a list"));
        for (row, text) in (1..).zip(["one", "two", "three"]) {
            ok(e.set_input(1, row, 1, text));
        }
        e.recalculate();
        let of = "'It''s a list'!";
        for formula in [
            format!("OFFSET({of}$A$1,0,0,COUNTA({of}$A:$A),1)"),
            format!("INDIRECT(\"{of}A1:A3\")"),
        ] {
            let r = rule(ValidKind::List, CellOp::Between, &formula, "");
            e.put_validations(0, Some(Arc::new(Validations::default().with(r))));
            let items: Vec<String> = e.list_items(0, 1, 1).into_iter().map(|i| i.shown).collect();
            assert_eq!(items, ["one", "two", "three"], "{formula}");
        }
    }

    #[test]
    fn a_list_offers_its_items() {
        let mut e = book();
        let mut offers = |a: &str, at: (u32, u32)| -> Vec<(String, String)> {
            let list = rule(ValidKind::List, CellOp::Between, a, "");
            e.put_validations(0, Some(Arc::new(Validations::default().with(list))));
            let items = e.items_of(0, at.0, at.1);
            items.into_iter().map(|i| (i.shown, i.input)).collect()
        };
        let pair = |s: &str| (s.to_owned(), s.to_owned());
        assert_eq!(offers("\"a, b\"", (1, 1)), [pair("a"), pair("b")]);
        let named = [pair("Red"), pair("5"), pair(""), pair("Blue"), pair("TRUE")];
        assert_eq!(offers("Named", (1, 1)), named);
        assert_eq!(offers("$G:$G", (1, 1)), named, "to the last one");
        assert_eq!(offers("OFFSET($G$1,1,0,3,1)", (3, 1)), named[1..4]);
        // A text that reads as a number is entered as the text it is.
        assert_eq!(offers("$H$1", (1, 1)), [("7".to_owned(), "'7".to_owned())]);
        // A relative reference moves with the cell.
        assert_eq!(offers("G1", (2, 1)), [pair("5")]);
        assert!(offers("NOPE", (1, 1)).is_empty());
    }
}
