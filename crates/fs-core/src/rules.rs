//! Rules of a sheet's cells (M8): the undoable command that changes its
//! conditional formats. What rules mean is the engine's (`fs_calc::cond`).

use std::sync::Arc;

use fs_calc::{CalcError, CondFormats, CondSet};

use crate::command::Command;
use crate::workbook::Workbook;

/// Gives a sheet other conditional formats (a new rule, the rules manager,
/// Clear Rules).
#[derive(Debug)]
pub struct SetCondFormats {
    sheet: u32,
    label: &'static str,
    conds: Arc<CondFormats>,
    before: Option<CondSet>,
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
        let before = wb.engine().all_cond_formats();
        wb.engine_mut()
            .set_cond_formats(self.sheet, Some(self.conds.clone()))?;
        self.before = Some(before);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        if let Some(before) = self.before.take() {
            wb.engine_mut().put_cond_formats(&before);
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
    use fs_calc::cond::CellOp;
    use fs_calc::style::FormatChange;
    use fs_calc::{CellArea, CondKind, CondRule, PasteOptions};

    fn range(a1: &str) -> CellRange {
        CellRange::parse(a1).unwrap_or_else(|e| panic!("{a1}: {e}"))
    }

    fn area(a1: &str) -> CellArea {
        crate::clipboard::area(&range(a1))
    }

    fn see(wb: &Workbook, sheet: u32) -> Vec<String> {
        let name = |a: &CellArea| {
            let at = |row, col| crate::CellRef { row, col }.to_string();
            let (first, last) = (at(a.top, a.left), at(a.bottom, a.right));
            if first == last {
                first
            } else {
                format!("{first}:{last}")
            }
        };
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
}
