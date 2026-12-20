//! Copy, cut, paste and fill on top of [`GridModel`] (M5), as Excel does
//! them: Ctrl+C marks the cells with marching ants until Escape, typing or
//! another edit; Ctrl+V pastes them (Enter pastes once and ends it); a cut
//! moves them. The Windows clipboard gets text, HTML and XML Spreadsheet
//! written on a worker thread ([`ClipTask`]); a paste of something another
//! program copied is read there too. Plain Rust, tested without a window.

use std::sync::Arc;

use fs_calc::{Block, BlockData, CellArea, ForeignBlock, PasteOptions, PasteWhat};
use fs_core::clipboard::{
    MoveCells, PasteCells, PasteForeign, PasteRefused, cuts_a_merge, paste_area,
};
use fs_core::command::{Batch, Command};
use fs_core::fill::{
    FillCells, FillDirection, FillKind, double_click_target, drag_target, fill_from_edge,
};
use fs_core::filter::{fill_visible, hides_rows_of, visible_parts};
use fs_core::format::{FormatCells, Formatting, copy_formats};
use fs_core::rules::SetValidations;
use fs_core::{CellRange, CellRef, Workbook};

use crate::editing::Alert;
use crate::model::{Drag, GridModel, MAX_REFIT_ROWS, Mods};
use crate::pictures::PictureWrite;

/// What Paste Special pastes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PasteKind {
    /// Everything (Ctrl+V).
    #[default]
    All,
    Formulas,
    Values,
    /// Formats only.
    Formats,
    /// Data validation only.
    Validation,
}

/// A paste: what, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PasteSpecial {
    pub what: PasteKind,
    pub transpose: bool,
    pub skip_blanks: bool,
}

impl PasteSpecial {
    fn options(self) -> PasteOptions {
        PasteOptions {
            what: match self.what {
                PasteKind::Formulas => PasteWhat::Formulas,
                PasteKind::Values => PasteWhat::Values,
                PasteKind::All | PasteKind::Formats | PasteKind::Validation => PasteWhat::All,
            },
            transpose: self.transpose,
            skip_blanks: self.skip_blanks,
            fill: false,
        }
    }
}

/// Cells copied or cut, shown with marching ants.
#[derive(Debug, Clone)]
pub struct CopyMode {
    pub sheet: u32,
    pub range: CellRange,
    pub cut: bool,
    /// The rows of it that showed (a filter hides the others).
    pub parts: Vec<CellRange>,
    /// The cells as they were when copied.
    pub block: Arc<Block>,
    /// Which copy this is (the clipboard write reports back by it).
    pub id: u64,
    /// The Windows clipboard's sequence number once our write is on it;
    /// `None` while it is being written.
    pub seq: Option<u32>,
}

/// Clipboard work for the view to do on a worker thread.
#[derive(Debug)]
pub enum ClipTask {
    /// Put copy `id`'s cells on the clipboard.
    Write { id: u64, data: BlockData },
    /// Draw copy `id`'s pictures and put them on it.
    WritePictures { id: u64, pictures: PictureWrite },
    /// Read what another program copied, then paste it.
    Read { special: PasteSpecial },
}

/// How near (view points) to the fill handle's middle a press takes it.
const HANDLE_GRAB: f64 = 4.0;

/// The formats of `parts` under each other, to paste.
fn formats_of(wb: &Workbook, sheet: u32, parts: &[CellRange]) -> Option<Formatting> {
    if let [one] = parts {
        return copy_formats(wb, sheet, one);
    }
    let (mut all, mut wide, mut looks) = (0, 0, Vec::new());
    for part in parts {
        let Some(Formatting::Paste {
            rows, cols, styles, ..
        }) = copy_formats(wb, sheet, part)
        else {
            return None;
        };
        all += rows;
        wide = cols;
        looks.extend(styles);
        if looks.len() > 1_000_000 {
            return None;
        }
    }
    Some(Formatting::Paste {
        rows: all,
        cols: wide,
        styles: looks,
        conds: None,
    })
}

fn area(r: &CellRange) -> CellArea {
    CellArea {
        top: r.top,
        left: r.left,
        bottom: r.bottom,
        right: r.right,
    }
}

impl GridModel {
    /// Ctrl+C (`cut`: Ctrl+X): marks the selection and puts it on the
    /// clipboard.
    pub fn copy(&mut self, cut: bool) {
        if self.editor.is_some() || self.copy_pictures(cut) {
            return;
        }
        if self.selection.ranges().len() > 1 {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::MultipleSelections));
            return;
        }
        let range = self.selection.last();
        let engine = self.workbook.engine();
        // Copying takes only the rows that show; cutting takes them all.
        let filtered = !cut && hides_rows_of(&self.workbook, self.sheet, &range);
        let parts = if filtered {
            visible_parts(&self.workbook, self.sheet, &[range])
        } else {
            vec![range]
        };
        if parts.is_empty() {
            self.message = Some("The selected rows are filtered out.".to_owned());
            return;
        }
        let block = if filtered {
            let hidden = engine.filtered_rows(self.sheet);
            engine.copy_visible(self.sheet, area(&range), &hidden)
        } else {
            engine.copy_block(self.sheet, area(&range), false)
        };
        let copied = block.and_then(|block| engine.block_data(&block).map(|data| (block, data)));
        let (block, data) = match copied {
            Ok(c) => c,
            Err(err) => {
                self.message = Some(format!("Copy failed: {err}"));
                return;
            }
        };
        self.forget_copied_pictures();
        self.copies += 1;
        let id = self.copies;
        self.copied = Some(CopyMode {
            sheet: self.sheet,
            range,
            parts,
            cut,
            block: Arc::new(block),
            id,
            seq: None,
        });
        self.clip_task = Some(ClipTask::Write { id, data });
        self.message = None;
    }

    /// Escape: the marching ants go (the clipboard keeps the cells).
    pub fn cancel_copy(&mut self) {
        self.copied = None;
    }

    /// The clipboard write of copy `id` is done: `seq` is the clipboard's
    /// sequence number after it, or why it failed.
    pub fn clipboard_written(&mut self, id: u64, result: Result<u32, String>) {
        match result {
            Ok(seq) => {
                if let Some(c) = &mut self.copied
                    && c.id == id
                {
                    c.seq = Some(seq);
                }
                self.pictures_written(id, seq);
            }
            Err(why) => self.message = Some(format!("Couldn't use the clipboard: {why}")),
        }
    }

    /// Whether a paste now pastes our own copy: the clipboard still holds
    /// what we wrote (`current` is its sequence number), or is being written.
    pub fn clipboard_is_ours(&self, current: Option<u32>) -> bool {
        match &self.copied {
            Some(c) => c.seq.is_none() || c.seq == current,
            None => self.pictures_are_ours(current),
        }
    }

    /// Clipboard work for the view, if any.
    pub fn take_clip_task(&mut self) -> Option<ClipTask> {
        self.clip_task.take()
    }

    /// Ctrl+V, Paste Special: our copy when `ours`, else what another
    /// program copied (read on a worker first).
    pub fn paste(&mut self, special: PasteSpecial, ours: bool) {
        if self.editor.is_some() {
            return;
        }
        if ours && self.copied.is_some() {
            self.unpick_pictures();
            self.paste_ours(special);
        } else if ours && self.paste_pictures() {
        } else {
            self.copied = None;
            self.clip_task = Some(ClipTask::Read { special });
        }
    }

    /// Where a paste of `rows` × `cols` goes, or the alert why it can't.
    fn paste_target(&mut self, rows: u32, cols: u32) -> Option<CellRange> {
        if self.selection.ranges().len() > 1 {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::MultipleSelections));
            return None;
        }
        let sel = self.selection.last();
        let merges = self.workbook.merges(self.sheet);
        let merged = merges.contains(&sel);
        match paste_area(rows, cols, &sel, merged) {
            Ok(t) => Some(t),
            Err(why) => {
                self.alerts.push_back(Alert::Paste(why));
                None
            }
        }
    }

    /// Selects what was pasted and fits its rows.
    fn after_paste(&mut self, target: CellRange) {
        self.selection.select_cell(CellRef {
            row: target.top,
            col: target.left,
        });
        self.selection.extend_to(CellRef {
            row: target.bottom,
            col: target.right,
        });
        let rows = u64::from(target.bottom - target.top) + 1;
        if rows <= MAX_REFIT_ROWS as u64
            && self.message.is_none()
            && !self.workbook.is_calculating()
        {
            self.refit_rows(target.top..=target.bottom);
        }
        self.reveal(CellRef {
            row: target.top,
            col: target.left,
        });
    }

    fn paste_ours(&mut self, special: PasteSpecial) {
        let Some(copy) = self.copied.clone() else {
            return;
        };
        let (mut rows, mut cols) = (copy.block.rows(), copy.block.cols());
        if special.transpose {
            (rows, cols) = (cols, rows);
        }
        if copy.cut {
            if special != PasteSpecial::default() {
                self.message = Some("Paste Special doesn't work on cut cells.".to_owned());
                return;
            }
            let sel = self.selection.last();
            let same = sel.bottom - sel.top + 1 == rows && sel.right - sel.left + 1 == cols;
            if self.selection.ranges().len() > 1 {
                self.alerts
                    .push_back(Alert::Paste(PasteRefused::MultipleSelections));
                return;
            }
            let merged = self.workbook.merges(self.sheet).contains(&sel);
            if !(same || sel.is_single_cell() || merged) {
                self.alerts
                    .push_back(Alert::Paste(PasteRefused::SizeMismatch));
                return;
            }
            let mv = if copy.sheet == self.sheet {
                MoveCells::new(copy.sheet, copy.range, (sel.top, sel.left))
            } else {
                MoveCells::between(copy.sheet, copy.range, self.sheet, (sel.top, sel.left))
            };
            let target = mv.target_range();
            if target.bottom > fs_calc::MAX_ROWS || target.right > fs_calc::MAX_COLS {
                self.alerts
                    .push_back(Alert::Paste(PasteRefused::DoesNotFit));
                return;
            }
            if cuts_a_merge(&self.workbook.merges(self.sheet), &target) {
                self.alerts
                    .push_back(Alert::Paste(PasteRefused::PartOfMerge));
                return;
            }
            self.run(Box::new(mv));
            self.copied = None;
            self.after_paste(target);
            return;
        }
        let Some(target) = self.paste_target(rows, cols) else {
            return;
        };
        if special.what == PasteKind::Validation {
            let new = self.sheet_validations().pasted(
                &area(&target),
                (target.top, target.left),
                &copy.block.valids(special.transpose),
            );
            if let Some(new) = new {
                self.run(Box::new(SetValidations::new(
                    self.sheet,
                    "Paste Special",
                    new,
                )));
            }
            return;
        }
        if special.what != PasteKind::Values
            && special.what != PasteKind::Formulas
            && !special.skip_blanks
            && cuts_a_merge(&self.workbook.merges(self.sheet), &target)
        {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::PartOfMerge));
            return;
        }
        if special.what == PasteKind::Formats {
            let Some(mut formatting) = formats_of(&self.workbook, copy.sheet, &copy.parts) else {
                self.message = Some("Formats paste at most 1,000,000 cells.".to_owned());
                return;
            };
            if let Formatting::Paste {
                rows,
                cols,
                styles,
                conds,
            } = &mut formatting
            {
                *conds = Some(copy.block.conds(special.transpose));
                if special.transpose {
                    let wide = (*cols).max(1) as usize;
                    *styles = (0..wide)
                        .flat_map(|c| styles.iter().skip(c).step_by(wide).copied())
                        .collect();
                    std::mem::swap(rows, cols);
                }
            }
            self.run(Box::new(FormatCells::new(
                self.sheet,
                vec![target],
                formatting,
            )));
        } else {
            let paste =
                |target| PasteCells::new(self.sheet, copy.block.clone(), target, special.options());
            // One row repeated down a filtered range fills only the rows
            // that show, as in Excel.
            if rows == 1
                && target.bottom > target.top
                && hides_rows_of(&self.workbook, self.sheet, &target)
            {
                let parts = visible_parts(&self.workbook, self.sheet, &[target]);
                let each = parts
                    .into_iter()
                    .map(|p| Box::new(paste(p)) as Box<dyn Command>)
                    .collect();
                self.run(Box::new(Batch::new("Paste", each)));
            } else {
                let cmd = paste(target);
                self.run(Box::new(cmd));
            }
        }
        // The ants stay: the copy can be pasted again.
        self.copied = Some(copy);
        self.after_paste(target);
    }

    /// Pastes what another program copied (read on a worker).
    pub fn paste_foreign(&mut self, block: &Arc<ForeignBlock>, special: PasteSpecial) {
        if block.is_empty() {
            self.message = Some("There's nothing on the clipboard to paste.".to_owned());
            return;
        }
        if special.what == PasteKind::Validation {
            self.message = Some("Only cells copied here have validation to paste.".to_owned());
            return;
        }
        let (mut rows, mut cols) = (block.rows.max(1), block.cols.max(1));
        if special.transpose {
            (rows, cols) = (cols, rows);
        }
        let Some(target) = self.paste_target(rows, cols) else {
            return;
        };
        let formats = matches!(special.what, PasteKind::All | PasteKind::Formats);
        if formats
            && !special.skip_blanks
            && cuts_a_merge(&self.workbook.merges(self.sheet), &target)
        {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::PartOfMerge));
            return;
        }
        let cmd = PasteForeign::new(
            self.sheet,
            block.clone(),
            target,
            special.options(),
            special.what == PasteKind::Formats,
        );
        self.run(Box::new(cmd));
        self.after_paste(target);
    }

    /// Enter in copy mode: pastes once and ends it, as Excel does.
    pub(crate) fn paste_with_enter(&mut self) {
        if let Some(c) = &self.copied {
            let cut = c.cut;
            self.paste_ours(PasteSpecial::default());
            if !cut {
                self.copied = None;
            }
        }
    }

    // ----- Fill ----------------------------------------------------------

    /// Ctrl+D, Ctrl+R, and the Fill menu's Up and Left.
    pub fn fill_from(&mut self, direction: FillDirection) {
        if self.selection.ranges().len() > 1 {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::MultipleSelections));
            return;
        }
        let sel = self.selection.last();
        if let Some((source, target)) = fill_from_edge(&sel, direction) {
            self.run_fill(source, target, direction, FillKind::Copy, false);
        }
    }
    fn run_fill(
        &mut self,
        source: CellRange,
        target: CellRange,
        direction: FillDirection,
        kind: FillKind,
        select: bool,
    ) {
        if cuts_a_merge(&self.workbook.merges(self.sheet), &target) {
            self.alerts
                .push_back(Alert::Paste(PasteRefused::PartOfMerge));
            return;
        }
        let fill = FillCells::new(self.sheet, source, target, direction, kind);
        let filled = fill.filled();
        match fill_visible(&self.workbook, self.sheet, source, target, direction, kind) {
            Ok(Some(visible)) => self.run(visible),
            Ok(None) => self.run(Box::new(fill)),
            Err(err) => {
                self.message = Some(format!("Fill failed: {err}"));
                return;
            }
        }
        if select {
            self.selection.select_cell(CellRef {
                row: filled.top,
                col: filled.left,
            });
            self.selection.extend_to(CellRef {
                row: filled.bottom,
                col: filled.right,
            });
        }
        let rows = u64::from(target.bottom - target.top) + 1;
        if rows <= MAX_REFIT_ROWS as u64 && !self.workbook.is_calculating() {
            self.refit_rows(target.top..=target.bottom);
        }
    }

    /// Whether (`x`, `y`) is on the fill handle.
    pub fn on_fill_handle(&self, x: f64, y: f64) -> bool {
        if self.selection.ranges().len() != 1 || self.editor.is_some() {
            return false;
        }
        let b = self.selection.last();
        let vp = self.fitted_viewport();
        let row = self.layout.visible_rows(&vp);
        let col = self.layout.visible_cols(&vp);
        let (Some(r), Some(c)) = (
            row.lines().find(|l| l.index == b.bottom),
            col.lines().find(|l| l.index == b.right),
        ) else {
            return false;
        };
        let grab = HANDLE_GRAB * vp.unit;
        (x - c.end()).abs() < grab && (y - r.end()).abs() < grab
    }

    /// A press on the fill handle: a drag that fills, or a double-click
    /// that fills down along the data beside it.
    pub(crate) fn press_fill_handle(&mut self, clicks: u32, mods: Mods) {
        let source = self.selection.last();
        if clicks >= 2 {
            let data = self.workbook.sheet(self.sheet);
            let target = double_click_target(&data, &source);
            if let Some(target) = target {
                let kind = self.fill_kind(&source, mods.ctrl);
                self.run_fill(source, target, FillDirection::Down, kind, true);
            }
            return;
        }
        self.drag_mods = mods;
        self.drag = Some(Drag::Fill {
            source,
            target: None,
        });
    }

    /// The fill a drag reaches at the pointer.
    pub(crate) fn fill_to_pointer(&mut self) {
        let Some(Drag::Fill { source, .. }) = self.drag else {
            return;
        };
        let to = self.cell_at_pointer();
        self.drag = Some(Drag::Fill {
            source,
            target: drag_target(&source, to),
        });
    }

    /// The button came up on a fill drag: fills, Ctrl switching between a
    /// series and copies.
    pub(crate) fn finish_fill(
        &mut self,
        source: CellRange,
        target: Option<(FillDirection, CellRange)>,
    ) {
        let Some((direction, target)) = target else {
            return;
        };
        let kind = self.fill_kind(&source, self.drag_mods.ctrl);
        self.run_fill(source, target, direction, kind, true);
    }

    /// The fill handle fills series where Excel would; Ctrl turns one
    /// number into a series and anything else into copies.
    fn fill_kind(&self, source: &CellRange, ctrl: bool) -> FillKind {
        if !ctrl {
            return FillKind::Auto;
        }
        let one_number = source.is_single_cell()
            && self
                .workbook
                .engine()
                .value_kind(self.sheet, source.top, source.left)
                == Ok(fs_calc::ValueKind::Number);
        if one_number {
            FillKind::Series
        } else {
            FillKind::Copy
        }
    }

    /// The source and target of the fill being dragged, for the scene.
    pub(crate) fn fill_preview(&self) -> Option<CellRange> {
        match self.drag {
            Some(Drag::Fill {
                source,
                target: Some((_, t)),
            }) => Some(CellRange {
                top: source.top.min(t.top),
                left: source.left.min(t.left),
                bottom: source.bottom.max(t.bottom),
                right: source.right.max(t.right),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use crate::model::GridKey;
    use fs_calc::{Engine, IronCalcEngine};
    use fs_core::Workbook;

    fn model(inputs: &[(u32, u32, &str)]) -> GridModel {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, |_, t| {
            t.chars().count() as f64 * 7.0
        });
        m.resize(1000.0, 600.0);
        m
    }

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    fn content(m: &GridModel, row: u32, col: u32) -> String {
        m.workbook.engine().content(0, row, col).unwrap_or_default()
    }

    fn settle(m: &mut GridModel) {
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
    }

    fn select(m: &mut GridModel, a: (u32, u32), b: (u32, u32)) {
        m.selection.select_cell(c(a.0, a.1));
        m.selection.extend_to(c(b.0, b.1));
    }

    #[test]
    fn formats_paste_transposed() {
        let mut m = model(&[(1, 1, "1"), (1, 2, "50%"), (1, 3, "$3")]);
        select(&mut m, (1, 1), (1, 3));
        m.input(Input::Copy { cut: false });
        select(&mut m, (3, 1), (3, 1));
        m.paste_ours(PasteSpecial {
            what: PasteKind::Formats,
            transpose: true,
            ..PasteSpecial::default()
        });
        settle(&mut m);
        let style = |row, col| m.workbook.engine().style_index(0, row, col);
        for i in 1..=3 {
            assert_eq!(style(2 + i, 1), style(1, i), "cell {i}");
        }
        assert_ne!(style(4, 1), style(3, 1));
        assert_eq!(style(3, 2), 0, "only down");
    }

    #[test]
    fn copy_paste_keeps_the_ants_and_escape_ends_them() {
        let mut m = model(&[(1, 1, "2"), (1, 2, "=A1*3")]);
        select(&mut m, (1, 1), (1, 2));
        m.input(Input::Copy { cut: false });
        assert!(matches!(
            m.take_clip_task(),
            Some(ClipTask::Write { id: 1, .. })
        ));
        assert!(m.selection_view().copied.is_some());
        assert!(m.clipboard_is_ours(None), "while it is written");
        m.input(Input::ClipboardWritten {
            id: 1,
            result: Ok(42),
        });
        assert!(m.clipboard_is_ours(Some(42)));
        assert!(
            !m.clipboard_is_ours(Some(43)),
            "another program copied since"
        );
        m.selection.select_cell(c(5, 3));
        m.input(Input::Paste {
            special: PasteSpecial::default(),
            ours: true,
        });
        settle(&mut m);
        assert_eq!(content(&m, 5, 4), "=C5*3");
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(5, 3), c(5, 4))
        );
        assert!(m.copied.is_some(), "Ctrl+V keeps copy mode");
        m.input(Input::Key(GridKey::Escape, Mods::default()));
        assert!(m.copied.is_none());
        m.undo();
        assert_eq!(content(&m, 5, 4), "");
    }

    #[test]
    fn enter_pastes_once_and_typing_ends_copy_mode() {
        let mut m = model(&[(1, 1, "x")]);
        m.selection.select_cell(c(1, 1));
        m.copy(false);
        m.selection.select_cell(c(3, 1));
        m.input(Input::Key(
            GridKey::Advance(fs_core::Advance::Down),
            Mods::default(),
        ));
        settle(&mut m);
        assert_eq!(content(&m, 3, 1), "x");
        assert!(m.copied.is_none());
        m.copy(false);
        m.input(Input::Type("y".into()));
        assert!(m.copied.is_none());
    }

    #[test]
    fn cut_moves_and_follows_references() {
        let mut m = model(&[(1, 1, "5"), (2, 1, "=A1+1")]);
        m.selection.select_cell(c(1, 1));
        m.copy(true);
        m.selection.select_cell(c(4, 4));
        m.paste(PasteSpecial::default(), true);
        settle(&mut m);
        assert_eq!(content(&m, 1, 1), "");
        assert_eq!(content(&m, 4, 4), "5");
        assert_eq!(content(&m, 2, 1), "=D4+1");
        assert!(m.copied.is_none(), "a cut pastes once");
        // Paste Special values and transpose.
        let mut m2 = model(&[(1, 1, "1"), (1, 2, "=A1+1")]);
        m2.workbook.recalculate();
        select(&mut m2, (1, 1), (1, 2));
        m2.copy(false);
        m2.selection.select_cell(c(3, 1));
        m2.paste(
            PasteSpecial {
                what: PasteKind::Values,
                transpose: true,
                skip_blanks: false,
            },
            true,
        );
        settle(&mut m2);
        assert_eq!(content(&m2, 3, 1), "1");
        assert_eq!(content(&m2, 4, 1), "2");
    }

    #[test]
    fn refusals_become_alerts() {
        let mut m = model(&[(1, 1, "a"), (2, 1, "b")]);
        select(&mut m, (1, 1), (2, 1));
        m.copy(false);
        select(&mut m, (1, 3), (3, 3));
        m.paste(PasteSpecial::default(), true);
        assert_eq!(
            m.alerts.pop_front(),
            Some(Alert::Paste(PasteRefused::SizeMismatch))
        );
    }

    #[test]
    fn other_programs_paste_through_a_read() {
        let mut m = model(&[]);
        m.selection.select_cell(c(2, 2));
        m.paste(PasteSpecial::default(), false);
        assert!(matches!(m.take_clip_task(), Some(ClipTask::Read { .. })));
        let block = Arc::new(fs_io::clipboard::read_text("1\t=A1+1\r\nx\t\r\n"));
        m.input(Input::PasteForeign {
            block,
            special: PasteSpecial::default(),
        });
        settle(&mut m);
        assert_eq!(content(&m, 2, 2), "1");
        assert_eq!(content(&m, 2, 3), "=A1+1");
        assert_eq!(content(&m, 3, 2), "x");
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(2, 2), c(3, 3))
        );
    }

    /// What copy, paste and fill of a 1,000,000-cell block cost, by part:
    /// `cargo test -p fs-app --profile dev-release -- --ignored --nocapture
    /// clipboard_cost`.
    #[test]
    #[ignore = "measurement"]
    fn clipboard_cost() {
        use std::time::Instant;
        let (engine, took) = match crate::bench::filled_engine(250_000, 4, true) {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        println!("filled 1,000,000 formatted cells in {took:?}");
        let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, |_, t| {
            t.chars().count() as f64 * 7.0
        });
        m.resize(1200.0, 640.0);
        select(&mut m, (1, 1), (250_000, 4));

        let t = Instant::now();
        m.copy(false);
        println!(
            "Ctrl+C on the UI thread (cells and their values): {:?}",
            t.elapsed()
        );
        let Some(ClipTask::Write { data, .. }) = m.take_clip_task() else {
            panic!("no clipboard write")
        };
        let t = Instant::now();
        let text = fs_io::clipboard::write_text(&data);
        println!("  text {:?}", t.elapsed());
        let t = Instant::now();
        let html = fs_io::clipboard::write_html(&data);
        println!("  html {:?}", t.elapsed());
        let t = Instant::now();
        let xml = fs_io::clipboard::write_xml(&data);
        println!("  xml {:?}", t.elapsed());
        drop((text, html, xml));
        let t = Instant::now();
        let formats = fs_io::clipboard::write_all(&data);
        println!(
            "clipboard formats on the worker: {:?} (text {} MB, html {}, xml {})",
            t.elapsed(),
            formats.text.len() / 1_000_000,
            formats.html.as_ref().map_or(0, |h| h.len() / 1_000_000),
            formats.xml.as_ref().map_or(0, |x| x.len() / 1_000_000),
        );

        m.selection.select_cell(c(1, 8));
        let t = Instant::now();
        m.paste(PasteSpecial::default(), true);
        println!("Ctrl+V of 1,000,000 cells (UI thread): {:?}", t.elapsed());
        assert!(m.alerts.is_empty() && m.message.is_none(), "{:?}", m.alerts);
        let t = Instant::now();
        settle(&mut m);
        println!(
            "  the paste and its recalculation (worker): {:?}",
            t.elapsed()
        );
        let t = Instant::now();
        m.undo();
        settle(&mut m);
        println!("undo (worker): {:?}", t.elapsed());

        let t = Instant::now();
        let block = Arc::new(fs_io::clipboard::read_text(&formats.text));
        println!(
            "reading 1,000,000 cells of text (worker): {:?}",
            t.elapsed()
        );
        m.selection.select_cell(c(1, 8));
        let t = Instant::now();
        m.paste_foreign(&block, PasteSpecial::default());
        println!(
            "pasting them from another program (UI thread): {:?}",
            t.elapsed()
        );
        let t = Instant::now();
        settle(&mut m);
        println!(
            "  the paste and its recalculation (worker): {:?}",
            t.elapsed()
        );
        if let Some(xml) = &formats.xml {
            let t = Instant::now();
            let block = fs_io::clipboard::read_xml(xml);
            println!(
                "reading them as XML Spreadsheet (worker): {:?} ({} cells)",
                t.elapsed(),
                block.map_or(0, |b| b.cells.len())
            );
        }

        select(&mut m, (1, 1), (250_000, 3));
        let t = Instant::now();
        m.fill_from(FillDirection::Right);
        println!("Ctrl+R of A1:A250000 into two columns: {:?}", t.elapsed());
        settle(&mut m);

        // A whole column holding 250,000 cells.
        m.selection.select_cell(c(1, 2));
        m.selection.to_whole_cols();
        let t = Instant::now();
        m.copy(false);
        println!("Ctrl+C of a whole column: {:?}", t.elapsed());
        m.selection.select_cell(c(1, 9));
        let t = Instant::now();
        m.paste(PasteSpecial::default(), true);
        println!("Ctrl+V of a whole column: {:?}", t.elapsed());
    }

    #[test]
    fn big_pastes_run_on_the_worker() {
        let mut m = model(&[]);
        let text: String = (1..=60_000).map(|i| format!("{i}\r\n")).collect();
        let block = Arc::new(fs_io::clipboard::read_text(&text));
        m.selection.select_cell(c(1, 2));
        m.input(Input::PasteForeign {
            block,
            special: PasteSpecial::default(),
        });
        assert!(m.workbook.is_calculating(), "the worker has the engine");
        assert_eq!(m.busy_label, Some("Pasting..."));
        m.input(Input::Key(
            GridKey::Nav(fs_core::navigation::NavKey::Home),
            Mods::default(),
        ));
        assert_eq!(m.selection.last().bottom, 60_000, "keys wait for the paste");
        settle(&mut m);
        assert_eq!(content(&m, 60_000, 2), "60000");
        assert_eq!(m.history.undo_label(), Some("Paste"));
        assert_eq!(m.selection.active(), c(1, 1), "the waiting key ran after");
        m.undo();
        assert!(m.workbook.is_calculating(), "a big undo runs there too");
        settle(&mut m);
        assert_eq!(content(&m, 60_000, 2), "");
        m.redo();
        settle(&mut m);
        assert_eq!(content(&m, 60_000, 2), "60000");
        assert_eq!(m.busy_label, None);
    }

    #[test]
    fn fill_down_and_the_fill_handle() {
        let mut m = model(&[(1, 1, "Item 1"), (1, 2, "=A1&\"!\"")]);
        select(&mut m, (1, 1), (4, 2));
        m.input(Input::Key(GridKey::FillDown, Mods::default()));
        settle(&mut m);
        assert_eq!(content(&m, 4, 1), "Item 1", "Ctrl+D copies");
        assert_eq!(content(&m, 4, 2), "=A4&\"!\"");
        // The handle: drag A1 down to A5 makes a series.
        m.selection.select_cell(c(1, 1));
        assert!(m.selection_view().fill_handle);
        let vp = m.fitted_viewport();
        let rows = m.layout.visible_rows(&vp);
        let cols = m.layout.visible_cols(&vp);
        let corner = |row: u32, col: u32| {
            let r = rows
                .lines()
                .find(|l| l.index == row)
                .map_or(0.0, |l| l.end());
            let c = cols
                .lines()
                .find(|l| l.index == col)
                .map_or(0.0, |l| l.end());
            (c, r)
        };
        let (x, y) = corner(1, 1);
        assert!(m.on_fill_handle(x, y));
        m.input(Input::Press {
            x,
            y,
            mods: Mods::default(),
            clicks: 1,
        });
        let (x5, y5) = corner(5, 1);
        m.input(Input::DragTo(x5 - 10.0, y5 - 5.0));
        assert!(m.selection_view().fill_preview.is_some());
        m.input(Input::Release(x5 - 10.0, y5 - 5.0));
        settle(&mut m);
        assert_eq!(content(&m, 5, 1), "Item 5");
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(1, 1), c(5, 1))
        );
    }
}
