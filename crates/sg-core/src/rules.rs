//! Rules of a sheet's cells (M8): the undoable commands that change its
//! conditional formats and its data validation. What rules mean is the
//! engine's (`sg_calc::cond`, `sg_calc::valid`).

use std::sync::Arc;

use sg_calc::{CalcError, CondFormats, PageSetup, PageUndo, RuleSet, Validations};

use crate::command::Command;
use crate::workbook::Workbook;

/// Gives a sheet other conditional formats (a new rule, the rules manager,
/// Clear Rules).
#[derive(Debug)]
pub struct SetCondFormats {
    sheet: u32,
    label: &'static str,
    conds: Arc<CondFormats>,
    before: Option<RuleSet>,
}

impl SetCondFormats {
    pub fn new(sheet: u32, label: &'static str, conds: CondFormats) -> Self {
        Self {
            sheet,
            label,
            conds: Arc::new(conds),
            before: None,
        }
    }
}

impl Command for SetCondFormats {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let before = wb.engine().all_rules();
        wb.engine_mut()
            .set_cond_formats(self.sheet, Some(self.conds.clone()))?;
        self.before = Some(before);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        if let Some(before) = self.before.take() {
            wb.engine_mut().put_rules(&before);
        }
        Ok(())
    }
}

/// Gives a sheet other validations (the Data Validation window, Clear All,
/// Paste Special > Validation).
#[derive(Debug)]
pub struct SetValidations {
    sheet: u32,
    label: &'static str,
    valids: Arc<Validations>,
    before: Option<RuleSet>,
}

impl SetValidations {
    pub fn new(sheet: u32, label: &'static str, valids: Validations) -> Self {
        Self {
            sheet,
            label,
            valids: Arc::new(valids),
            before: None,
        }
    }
}

impl Command for SetValidations {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let before = wb.engine().all_rules();
        wb.engine_mut()
            .set_validations(self.sheet, Some(self.valids.clone()))?;
        self.before = Some(before);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        if let Some(before) = self.before.take() {
            wb.engine_mut().put_rules(&before);
        }
        Ok(())
    }
}

/// Gives a sheet another page setup (the Page Layout tab, the Page Setup
/// window).
#[derive(Debug)]
pub struct SetPageSetup {
    sheet: u32,
    label: &'static str,
    page: PageSetup,
    undo: Option<PageUndo>,
}

impl SetPageSetup {
    pub fn new(sheet: u32, label: &'static str, page: PageSetup) -> Self {
        Self {
            sheet,
            label,
            page,
            undo: None,
        }
    }
}

impl Command for SetPageSetup {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.undo = Some(wb.engine_mut().set_page_setup(self.sheet, &self.page)?);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        if let Some(undo) = self.undo.take() {
            wb.engine_mut().unset_page_setup(undo);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{MoveCells, PasteCells};
    use crate::fill::{FillCells, FillDirection, FillKind};
    use crate::format::{FormatCells, Formatting, copy_formats};
    use crate::{CellRange, History};
    use sg_calc::cond::CellOp;
    use sg_calc::style::FormatChange;
    use sg_calc::{CellArea, CondKind, CondRule, PasteOptions};

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn area(a1: &str) -> CellArea {
        crate::clipboard::area(&range(a1))
    }

    fn name(a: &CellArea) -> String {
        let at = |row, col| crate::CellRef { row, col }.to_string();
        let (first, last) = (at(a.top, a.left), at(a.bottom, a.right));
        if first == last {
            first
        } else {
            format!("{first}:{last}")
        }
    }

    fn see(wb: &Workbook, sheet: u32) -> Vec<String> {
        wb.engine()
            .cond_formats(sheet)
            .iter()
            .flat_map(|c| &c.rules)
            .map(|r| {
                let areas: Vec<String> = r.areas().iter().map(name).collect();
                format!("{} {}", areas.join(" "), r.kind().title())
            })
            .collect()
    }

    #[test]
    fn a_page_setup_is_undone_and_redone() {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        let before = wb.engine().page_setup(0);
        let mut page = before.clone();
        page.landscape = true;
        page.area = vec![area("B2:D9")];
        page.title_rows = Some((1, 2));
        page.row_breaks = vec![5];
        let mut history = History::new();
        let set = SetPageSetup::new(0, "Page Setup", page.clone());
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        for _ in 0..2 {
            assert_eq!(wb.engine().page_setup(0), page);
            assert!(history.undo(&mut wb).is_ok());
            assert_eq!(wb.engine().page_setup(0), before);
            assert!(history.redo(&mut wb).is_ok());
        }
    }

    #[test]
    fn every_edit_takes_the_rules_along_and_undo_puts_them_back() {
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        for row in 1..=3 {
            assert_eq!(wb.set_input(0, row, 1, &row.to_string()), Ok(()));
        }
        let greater = CondKind::Cell {
            op: CellOp::Greater,
            a: "B1".to_owned(),
            b: None,
        };
        let rule = CondRule::new(vec![area("A1:A3")], greater, None);
        let conds = CondFormats { rules: vec![rule] };
        let mut history = History::new();
        let set = SetCondFormats::new(0, "Conditional Formatting", conds);
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        let start = ["A1:A3 Cell Value > =B1"];
        assert_eq!(see(&wb, 0), start);

        let copied = wb
            .engine()
            .copy_block(0, area("A1:A2"), false)
            .unwrap_or_else(|e| panic!("{e}"));
        let painted = copy_formats(&wb, 0, &range("A2")).unwrap_or_else(|| panic!("no formats"));
        let steps: Vec<(Box<dyn Command>, &[&str])> = vec![
            (
                Box::new(PasteCells::new(
                    0,
                    Arc::new(copied),
                    range("D5:D6"),
                    PasteOptions::default(),
                )),
                &["D5:D6 Cell Value > =E5", "A1:A3 Cell Value > =B1"],
            ),
            (
                Box::new(FillCells::new(
                    0,
                    range("A1:A3"),
                    range("A4:A9"),
                    FillDirection::Down,
                    FillKind::Auto,
                )),
                &["A1:A9 Cell Value > =B1"],
            ),
            (
                Box::new(FormatCells::new(0, vec![range("F1:F2")], painted)),
                &["F1:F2 Cell Value > =G1", "A1:A3 Cell Value > =B1"],
            ),
            (
                Box::new(FormatCells::new(
                    0,
                    vec![range("A2")],
                    Formatting::Change(FormatChange::Clear),
                )),
                &["A1 A3 Cell Value > =B1"],
            ),
            (
                Box::new(MoveCells::new(0, range("A3"), (3, 7))),
                &["G3 Cell Value > =B3", "A1:A2 Cell Value > =B1"],
            ),
        ];
        for (command, after) in steps {
            assert_eq!(history.run(&mut wb, command), Ok(()));
            assert_eq!(see(&wb, 0), after);
            assert_eq!(history.undo(&mut wb), Ok(true));
            assert_eq!(see(&wb, 0), start);
            assert_eq!(history.redo(&mut wb), Ok(true));
            assert_eq!(see(&wb, 0), after);
            assert_eq!(history.undo(&mut wb), Ok(true));
        }
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert!(see(&wb, 0).is_empty());
    }

    #[test]
    fn validations_follow_the_cells_but_not_their_formats() {
        use sg_calc::PasteWhat;
        let mut wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        let mut rule = sg_calc::Validation::default();
        rule.kind = sg_calc::ValidKind::Custom;
        rule.a = "A1>B1".to_owned();
        let valids = Validations::default().with(rule.at_areas(vec![area("A1:A3")]));
        let seen = |wb: &Workbook| -> Vec<(String, String)> {
            let valids = wb.engine().validations(0).unwrap_or_default();
            let cells = |r: &sg_calc::Validation| {
                let each: Vec<String> = r.areas().iter().map(name).collect();
                each.join(" ")
            };
            valids
                .rules
                .iter()
                .map(|r| (cells(r), r.a.clone()))
                .collect()
        };
        let mut history = History::new();
        let set = SetValidations::new(0, "Data Validation", valids);
        assert_eq!(history.run(&mut wb, Box::new(set)), Ok(()));
        let start = seen(&wb);
        assert_eq!(start.len(), 1);
        let copied = wb
            .engine()
            .copy_block(0, area("A1"), false)
            .unwrap_or_else(|e| panic!("{e}"));
        let copied = Arc::new(copied);
        let paste = |what| {
            let options = PasteOptions {
                what,
                ..PasteOptions::default()
            };
            Box::new(PasteCells::new(0, copied.clone(), range("D5"), options))
        };
        let painted = copy_formats(&wb, 0, &range("A1")).unwrap_or_else(|| panic!("no formats"));
        let clear = Formatting::Change(FormatChange::Clear);
        type Step<'a> = (Box<dyn Command>, &'a [(&'a str, &'a str)]);
        let steps: Vec<Step<'_>> = vec![
            (paste(PasteWhat::All), &[("A1:A3 D5", "A1>B1")]),
            (paste(PasteWhat::Values), &[("A1:A3", "A1>B1")]),
            (
                Box::new(FormatCells::new(0, vec![range("F1")], painted)),
                &[("A1:A3", "A1>B1")],
            ),
            (
                Box::new(FormatCells::new(0, vec![range("A1:A3")], clear)),
                &[("A1:A3", "A1>B1")],
            ),
            (
                Box::new(MoveCells::new(0, range("A3"), (3, 7))),
                &[("G3", "G3>B3"), ("A1:A2", "A1>B1")],
            ),
        ];
        for (command, after) in steps {
            assert_eq!(history.run(&mut wb, command), Ok(()));
            let now = seen(&wb);
            let now: Vec<(&str, &str)> = now.iter().map(|(a, f)| (&**a, &**f)).collect();
            assert_eq!(now, after);
            assert_eq!(history.undo(&mut wb), Ok(true));
            assert_eq!(seen(&wb), start);
        }
    }
}
