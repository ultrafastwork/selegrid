//! Pictures over the cells (M9): the undoable command behind every change
//! of them, and the changes themselves as plain functions of a sheet's
//! list. Where a picture lies and how it follows its cells is the engine's
//! (`sg_calc::drawing`).

use std::sync::Arc;

use sg_calc::drawing::{Drawings, Drawn, Frame, Grid, Placement};
use sg_calc::{CalcError, RuleSet};

use crate::command::Command;
use crate::workbook::Workbook;

/// Gives sheets other lists of pictures: inserting, moving, resizing,
/// deleting, pasting, ordering, and how they follow cells.
#[derive(Debug)]
pub struct SetDrawings {
    label: &'static str,
    sheets: Vec<(u32, Drawings)>,
    before: Option<RuleSet>,
}

impl SetDrawings {
    pub fn new(sheet: u32, label: &'static str, drawn: Vec<Drawn>) -> Self {
        Self::on(label, vec![(sheet, drawn)])
    }

    /// The same for several sheets at once (a cut pasted on another).
    pub fn on(label: &'static str, sheets: Vec<(u32, Vec<Drawn>)>) -> Self {
        Self {
            label,
            sheets: sheets.into_iter().map(|(s, d)| (s, Arc::new(d))).collect(),
            before: None,
        }
    }
}

impl Command for SetDrawings {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let before = wb.engine().all_rules();
        for (sheet, drawn) in &self.sheets {
            if let Err(err) = wb.engine_mut().set_drawings(*sheet, Some(drawn.clone())) {
                wb.engine_mut().put_rules(&before);
                return Err(err);
            }
        }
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

/// `drawn` with the objects `ids` changed by `change`; `None` when that
/// changes nothing.
pub fn changed(
    drawn: &[Drawn],
    ids: &[u64],
    change: impl Fn(&Drawn) -> Drawn,
) -> Option<Vec<Drawn>> {
    let new: Vec<Drawn> = drawn
        .iter()
        .map(|d| {
            if ids.contains(&d.id) {
                change(d)
            } else {
                d.clone()
            }
        })
        .collect();
    (new != drawn).then_some(new)
}

/// Without the objects `ids`.
pub fn without(drawn: &[Drawn], ids: &[u64]) -> Vec<Drawn> {
    drawn
        .iter()
        .filter(|d| !ids.contains(&d.id))
        .cloned()
        .collect()
}

/// With the objects `ids` above all others (`front`), or below them, in
/// their own order.
pub fn ordered(drawn: &[Drawn], ids: &[u64], front: bool) -> Vec<Drawn> {
    let (mut named, mut others): (Vec<Drawn>, Vec<Drawn>) =
        drawn.iter().cloned().partition(|d| ids.contains(&d.id));
    if front {
        others.append(&mut named);
        others
    } else {
        named.append(&mut others);
        named
    }
}

/// `d` following its cells as `placement` says, where it is.
pub fn placed(d: &Drawn, placement: Placement, grid: &dyn Grid) -> Drawn {
    if d.anchor.placement() == placement {
        return d.clone();
    }
    d.at_frame(d.frame(grid), placement, grid)
}

/// `d` moved by (`dx`, `dy`) EMU, not past the sheet's top or left edge.
pub fn moved(d: &Drawn, dx: i64, dy: i64, grid: &dyn Grid) -> Drawn {
    let f = d.frame(grid);
    let to = Frame {
        x: f.x + dx,
        y: f.y + dy,
        ..f
    };
    d.at_frame(to, d.anchor.placement(), grid)
}

/// `d` made `factor` times as large around its middle, not past the sheet's
/// top or left edge.
pub fn scaled(d: &Drawn, factor: f64, grid: &dyn Grid) -> Drawn {
    let f = d.frame(grid);
    let by = |size: i64| ((size as f64 * factor).round() as i64).max(1);
    let (w, h) = (by(f.w), by(f.h));
    let to = Frame {
        x: (f.x - (w - f.w) / 2).max(0),
        y: (f.y - (h - f.h) / 2).max(0),
        w,
        h,
    };
    d.at_frame(to, d.anchor.placement(), grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    use sg_calc::drawing::{Anchor, EMU_PER_PX, Media, NewImage, Piece, Sizes, Turn};

    fn ok<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
        r.unwrap_or_else(|e| panic!("{e}"))
    }

    fn frame(x: i64, y: i64, w: i64, h: i64) -> Frame {
        Frame {
            x: x * EMU_PER_PX,
            y: y * EMU_PER_PX,
            w: w * EMU_PER_PX,
            h: h * EMU_PER_PX,
        }
    }

    fn picture(name: &str, at: Frame, placement: Placement, grid: &Sizes) -> Drawn {
        let image = Media::New(NewImage::new("png", vec![1, 2, 3]));
        Drawn::picture(
            name,
            Anchor::new(placement, at, grid),
            Turn::default(),
            Piece::whole(image, None),
        )
    }

    fn on(wb: &Workbook, sheet: u32) -> Vec<Drawn> {
        wb.engine()
            .drawings(sheet)
            .map(|d| d.to_vec())
            .unwrap_or_default()
    }

    fn book() -> (Workbook, History, Sizes) {
        let wb = ok(Workbook::new_empty());
        let sizes = ok(wb.engine().sizes(0));
        (wb, History::new(), sizes)
    }

    #[test]
    fn every_change_is_undone_and_redone() {
        let (mut wb, mut history, sizes) = book();
        let a = picture("Picture 1", frame(10, 10, 100, 50), Placement::Move, &sizes);
        let b = picture("Picture 2", frame(50, 30, 40, 40), Placement::Move, &sizes);
        let (ida, idb) = (a.id, b.id);
        let both = vec![a, b];
        ok(history.run(
            &mut wb,
            Box::new(SetDrawings::new(0, "Insert Picture", both.clone())),
        ));
        assert_eq!(on(&wb, 0), both);

        let far = changed(&both, &[ida], |d| moved(d, 64 * EMU_PER_PX, 0, &sizes));
        let Some(far) = far else {
            panic!("nothing moved")
        };
        assert_eq!(far[0].frame(&sizes), frame(74, 10, 100, 50));
        ok(history.run(
            &mut wb,
            Box::new(SetDrawings::new(0, "Move Picture", far.clone())),
        ));
        let less = without(&far, &[idb]);
        ok(history.run(
            &mut wb,
            Box::new(SetDrawings::new(0, "Delete Picture", less.clone())),
        ));
        assert_eq!(on(&wb, 0), less);
        for now in [&far, &both] {
            assert!(ok(history.undo(&mut wb)));
            assert_eq!(&on(&wb, 0), now);
        }
        assert!(ok(history.undo(&mut wb)));
        assert!(on(&wb, 0).is_empty());
        for now in [&both, &far, &less] {
            assert!(ok(history.redo(&mut wb)));
            assert_eq!(&on(&wb, 0), now);
        }
    }

    #[test]
    fn a_sheet_that_is_not_there_changes_nothing() {
        let (mut wb, mut history, sizes) = book();
        let a = picture("Picture 1", frame(0, 0, 10, 10), Placement::Move, &sizes);
        let cmd = SetDrawings::on("Paste", vec![(0, vec![a.clone()]), (7, vec![a])]);
        assert!(history.run(&mut wb, Box::new(cmd)).is_err());
        assert!(on(&wb, 0).is_empty());
        assert_eq!(history.undo_label(), None);
    }

    #[test]
    fn placements_keep_the_place_and_order_keeps_the_rest() {
        let (_, _, sizes) = book();
        let names = |d: &[Drawn]| d.iter().map(|d| d.name.to_string()).collect::<Vec<_>>();
        let all: Vec<Drawn> = ["a", "b", "c"]
            .into_iter()
            .map(|n| picture(n, frame(70, 25, 90, 45), Placement::Move, &sizes))
            .collect();
        for to in [Placement::MoveAndSize, Placement::Free, Placement::Move] {
            let d = placed(&all[0], to, &sizes);
            assert_eq!(d.anchor.placement(), to);
            assert_eq!(d.frame(&sizes), frame(70, 25, 90, 45));
        }
        assert_eq!(names(&ordered(&all, &[all[0].id], true)), ["b", "c", "a"]);
        assert_eq!(names(&ordered(&all, &[all[2].id], false)), ["c", "a", "b"]);
        assert!(changed(&all, &[all[1].id], Drawn::clone).is_none());
        // The sheet's edge stops it.
        // As Shift+Right does in Excel: 10% more, in place.
        let d = scaled(&all[0], 1.1, &sizes).frame(&sizes);
        let wide = frame(0, 0, 99, 0).w;
        assert_eq!(
            (d.w, d.x),
            (
                wide,
                frame(70, 0, 0, 0).x - (wide - frame(0, 0, 90, 0).w) / 2
            )
        );
        let back = scaled(&scaled(&all[0], 1.1, &sizes), 1.0 / 1.1, &sizes);
        assert_eq!(back.frame(&sizes), frame(70, 25, 90, 45));
        let d = moved(&all[0], -500 * EMU_PER_PX, -500 * EMU_PER_PX, &sizes);
        assert_eq!(d.frame(&sizes), frame(0, 0, 90, 45));
    }
}
