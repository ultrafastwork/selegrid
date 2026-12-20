//! Copy, cut and paste inside the workbook (M5), as undoable commands.
//!
//! A copy is a [`fs_calc::Block`]: the cells as they were when copied. A
//! paste writes it over the target ([`PasteCells`], one undo step however
//! big), repeated when the target is a multiple of it, as Excel does. A cut
//! moves cells ([`MoveCells`]): formulas that pointed at them follow.

use std::collections::HashMap;
use std::sync::Arc;

use fs_calc::style::FormatChange;
use fs_calc::{
    Block, CalcError, CellArea, CellSnapshot, CondCopy, CondSet, ForeignBlock, ForeignInput,
    PasteOptions, PasteWhat, r1c1_to_a1, r1c1_to_a1_transposed,
};

use crate::command::Command;
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{MAX_COLS, MAX_ROWS};

/// How many cells `a` holds.
pub(crate) fn area_cells(a: &CellArea) -> u64 {
    u64::from(a.bottom - a.top + 1) * u64::from(a.right - a.left + 1)
}

/// Why a paste can't be made, in Excel's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteRefused {
    /// The selection is neither one cell nor a multiple of what was copied.
    SizeMismatch,
    /// The copied cells don't fit between the target and the sheet's edge.
    DoesNotFit,
    /// The paste would cover part of a merged cell.
    PartOfMerge,
    /// Several blocks are selected.
    MultipleSelections,
}

impl PasteRefused {
    pub fn message(&self) -> &'static str {
        match self {
            PasteRefused::SizeMismatch => {
                "The information can't be pasted because the Copy area and the paste area aren't the same size and shape."
            }
            PasteRefused::DoesNotFit => {
                "We can't paste because the Copy area and paste area aren't the same size. Select one cell in the paste area, or an area that's the same size, and try pasting again."
            }
            PasteRefused::PartOfMerge => "We can't do that to a merged cell.",
            PasteRefused::MultipleSelections => "This action won't work on multiple selections.",
        }
    }
}

pub(crate) fn area(r: &CellRange) -> CellArea {
    CellArea {
        top: r.top,
        left: r.left,
        bottom: r.bottom,
        right: r.right,
    }
}

pub(crate) fn range(a: &CellArea) -> CellRange {
    CellRange {
        top: a.top,
        left: a.left,
        bottom: a.bottom,
        right: a.right,
    }
}

/// Where a copy of `rows` × `cols` cells goes when pasted onto `target`
/// (the selection): the target itself when it is a multiple of the copy
/// (the copy repeats over it, as in Excel), else the copy's size from the
/// target's top-left corner when the target is one cell (or one merged
/// cell, `merged`).
pub fn paste_area(
    rows: u32,
    cols: u32,
    target: &CellRange,
    merged: bool,
) -> Result<CellRange, PasteRefused> {
    let t_rows = target.bottom - target.top + 1;
    let t_cols = target.right - target.left + 1;
    // A whole column (row) copied onto a whole column (row): the lines.
    let fits_lines = (rows == MAX_ROWS && target.is_whole_cols() && t_cols.is_multiple_of(cols))
        || (cols == MAX_COLS && target.is_whole_rows() && t_rows.is_multiple_of(rows));
    if fits_lines || (t_rows.is_multiple_of(rows) && t_cols.is_multiple_of(cols)) {
        return Ok(*target);
    }
    if target.is_single_cell() || merged || target.is_whole_cols() || target.is_whole_rows() {
        let bottom = u64::from(target.top) + u64::from(rows) - 1;
        let right = u64::from(target.left) + u64::from(cols) - 1;
        if bottom > u64::from(MAX_ROWS) || right > u64::from(MAX_COLS) {
            return Err(PasteRefused::DoesNotFit);
        }
        return Ok(CellRange {
            top: target.top,
            left: target.left,
            bottom: u32::try_from(bottom).unwrap_or(MAX_ROWS),
            right: u32::try_from(right).unwrap_or(MAX_COLS),
        });
    }
    Err(PasteRefused::SizeMismatch)
}

/// Whether `target` would cut through a merged area (cover part of it).
pub fn cuts_a_merge(merges: &[CellRange], target: &CellRange) -> bool {
    merges.iter().any(|m| {
        let overlaps = m.top <= target.bottom
            && m.bottom >= target.top
            && m.left <= target.right
            && m.right >= target.left;
        let inside = m.top >= target.top
            && m.bottom <= target.bottom
            && m.left >= target.left
            && m.right <= target.right;
        overlaps && !inside
    })
}

/// What a paste or move took away, to put back.
#[derive(Debug, Clone)]
struct Before {
    /// The cells of the areas it wrote over, in the order taken.
    blocks: Vec<Block>,
    /// Merged areas inside them.
    merges: Vec<CellArea>,
    /// Every sheet's conditional formats.
    conds: CondSet,
}

impl Before {
    fn take(wb: &Workbook, sheet: u32, areas: &[CellArea]) -> Result<Before, CalcError> {
        let mut blocks = Vec::with_capacity(areas.len());
        for a in areas {
            blocks.push(wb.engine().copy_block(sheet, *a, true)?);
        }
        let merges = wb
            .engine()
            .merged_areas(sheet)
            .into_iter()
            .filter(|m| areas.iter().any(|a| overlaps(a, m)))
            .collect();
        Ok(Before {
            blocks,
            merges,
            conds: wb.engine().all_cond_formats(),
        })
    }

    fn put_back(&self, wb: &mut Workbook, sheet: u32) -> Result<(), CalcError> {
        for b in &self.blocks {
            wb.engine_mut().unmerge(sheet, b.area())?;
        }
        for b in self.blocks.iter().rev() {
            wb.engine_mut().restore_block(b)?;
        }
        for m in &self.merges {
            wb.engine_mut().merge(sheet, *m)?;
        }
        wb.engine_mut().put_cond_formats(&self.conds);
        wb.mark_dirty();
        Ok(())
    }
}

fn overlaps(a: &CellArea, b: &CellArea) -> bool {
    a.top <= b.bottom && a.bottom >= b.top && a.left <= b.right && a.right >= b.left
}

/// Pastes copied cells (Ctrl+V, Paste Special, the fill handle's copies).
#[derive(Debug)]
pub struct PasteCells {
    sheet: u32,
    label: &'static str,
    block: Arc<Block>,
    /// Where it goes, and where its top-left corner sits (the pattern
    /// repeats from there).
    target: CellArea,
    anchor: (u32, u32),
    options: PasteOptions,
    before: Option<Before>,
}

impl PasteCells {
    /// Pastes `block` over `target` (from [`paste_area`]), from its
    /// top-left corner.
    pub fn new(sheet: u32, block: Arc<Block>, target: CellRange, options: PasteOptions) -> Self {
        let label = match options.what {
            PasteWhat::All => "Paste",
            PasteWhat::Formulas | PasteWhat::Values => "Paste Special",
        };
        Self {
            sheet,
            label,
            block,
            target: area(&target),
            anchor: (target.top, target.left),
            options,
            before: None,
        }
    }

    /// Repeats `block` over `target` from `anchor` (a fill).
    pub(crate) fn repeat(
        sheet: u32,
        block: Arc<Block>,
        target: CellArea,
        anchor: (u32, u32),
        label: &'static str,
    ) -> Self {
        Self {
            sheet,
            label,
            block,
            target,
            anchor,
            options: PasteOptions {
                fill: true,
                ..PasteOptions::default()
            },
            before: None,
        }
    }

    /// Where it pastes.
    pub fn target(&self) -> CellRange {
        range(&self.target)
    }

    fn write(&self, wb: &mut Workbook) -> Result<(), CalcError> {
        let sheet = self.sheet;
        let (top, left) = self.anchor;
        if self.options.what == PasteWhat::All && !self.options.skip_blanks {
            wb.engine_mut().unmerge(sheet, self.target)?;
        }
        wb.engine_mut()
            .paste_block(sheet, self.target, top, left, &self.block, self.options)?;
        wb.mark_dirty();
        if self.options.what != PasteWhat::All || self.block.merges().is_empty() {
            return Ok(());
        }
        // The copied merges, wherever a whole copy of them lands.
        let (h, w) = if self.options.transpose {
            (self.block.cols(), self.block.rows())
        } else {
            (self.block.rows(), self.block.cols())
        };
        for m in self.block.merges() {
            let (mt, ml, mb, mr) = if self.options.transpose {
                (m.left, m.top, m.right, m.bottom)
            } else {
                (m.top, m.left, m.bottom, m.right)
            };
            let mut row = top;
            while row <= self.target.bottom {
                let mut col = left;
                while col <= self.target.right {
                    let at = CellArea {
                        top: row + mt,
                        left: col + ml,
                        bottom: row + mb,
                        right: col + mr,
                    };
                    let inside = at.top >= self.target.top
                        && at.bottom <= self.target.bottom
                        && at.left >= self.target.left
                        && at.right <= self.target.right;
                    if inside {
                        wb.engine_mut().merge(sheet, at)?;
                    }
                    col += w;
                }
                row += h;
            }
        }
        Ok(())
    }
}

impl Command for PasteCells {
    fn label(&self) -> &'static str {
        self.label
    }

    fn cells(&self) -> u64 {
        area_cells(&self.target)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let before = Before::take(wb, self.sheet, &[self.target])?;
        if let Err(err) = self.write(wb) {
            if let Err(back) = before.put_back(wb, self.sheet) {
                log::error!("could not take back a failed paste: {back}");
            }
            return Err(err);
        }
        self.before = Some(before);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        match &self.before {
            Some(before) => before.put_back(wb, self.sheet),
            None => Ok(()),
        }
    }
}

/// Pastes cells from another program (Excel, a web page, text): typed in
/// as a person would type them, with their formats. One undo step.
#[derive(Debug)]
pub struct PasteForeign {
    sheet: u32,
    block: Arc<ForeignBlock>,
    target: CellArea,
    options: PasteOptions,
    /// Paste Special › Formats: only the formats.
    formats_only: bool,
    before: Option<Before>,
}

impl PasteForeign {
    /// Pastes `block` over `target` (from [`paste_area`] with the block's
    /// size, swapped when transposing).
    pub fn new(
        sheet: u32,
        block: Arc<ForeignBlock>,
        target: CellRange,
        options: PasteOptions,
        formats_only: bool,
    ) -> Self {
        Self {
            sheet,
            block,
            target: area(&target),
            options,
            formats_only,
            before: None,
        }
    }

    /// Where it pastes.
    pub fn target(&self) -> CellRange {
        range(&self.target)
    }

    fn write(&self, wb: &mut Workbook) -> Result<(), CalcError> {
        let sheet = self.sheet;
        let t = self.target;
        let opts = self.options;
        let all = !self.formats_only && opts.what == PasteWhat::All;
        let formats = all || self.formats_only;
        if formats && !opts.skip_blanks {
            wb.engine_mut().unmerge(sheet, t)?;
            if !self.block.looks.is_empty() {
                // Formatted cells bring none of their own.
                let none = CondCopy {
                    area: t,
                    ..CondCopy::default()
                };
                wb.engine_mut().paste_cond_formats(sheet, t, &none)?;
            }
        }
        if !opts.skip_blanks {
            if all {
                wb.engine_mut().clear_block(sheet, t)?;
            } else if self.formats_only {
                for (r, c, s) in wb.engine().existing_cells(sheet, t)? {
                    let plain = wb.engine_mut().style_with(s, &FormatChange::Clear)?;
                    if plain != s {
                        wb.engine_mut().set_style_index(sheet, r, c, plain)?;
                    }
                }
            } else {
                wb.engine_mut().clear_values(sheet, t)?;
            }
        }
        let b = &self.block;
        let (h, w) = if opts.transpose {
            (b.cols, b.rows)
        } else {
            (b.rows, b.cols)
        };
        let (h, w) = (h.max(1), w.max(1));
        let mut styles: HashMap<(u32, usize), u32> = HashMap::new();
        let mut top = t.top;
        while top <= t.bottom {
            let mut left = t.left;
            while left <= t.right {
                for cell in &b.cells {
                    let (dr, dc) = if opts.transpose {
                        (cell.col, cell.row)
                    } else {
                        (cell.row, cell.col)
                    };
                    let (r, c) = (top + dr, left + dc);
                    if r > t.bottom || c > t.right {
                        continue;
                    }
                    if opts.skip_blanks && cell.input == ForeignInput::None {
                        continue;
                    }
                    if !self.formats_only {
                        match &cell.input {
                            ForeignInput::None => {}
                            ForeignInput::Typed(text) => wb.set_input(sheet, r, c, text)?,
                            ForeignInput::Formula { value, .. }
                                if opts.what == PasteWhat::Values =>
                            {
                                wb.set_input(sheet, r, c, value)?;
                            }
                            ForeignInput::Formula { r1c1, .. } => {
                                let a1 = if opts.transpose {
                                    r1c1_to_a1_transposed(r1c1, r, c)
                                } else {
                                    r1c1_to_a1(r1c1, r, c)
                                };
                                wb.set_input(sheet, r, c, &a1)?;
                            }
                        }
                    }
                    let Some(look) = cell.look.filter(|_| formats) else {
                        continue;
                    };
                    let base = wb.engine().style_index(sheet, r, c);
                    let style = match styles.get(&(base, look)) {
                        Some(&s) => s,
                        None => {
                            let mut s = base;
                            for change in b.looks.get(look).into_iter().flatten() {
                                s = wb.engine_mut().style_with(s, change)?;
                            }
                            styles.insert((base, look), s);
                            s
                        }
                    };
                    if style != base {
                        wb.engine_mut().set_style_index(sheet, r, c, style)?;
                    }
                }
                if formats {
                    for m in &b.merges {
                        let (mt, ml, mb, mr) = if opts.transpose {
                            (m.left, m.top, m.right, m.bottom)
                        } else {
                            (m.top, m.left, m.bottom, m.right)
                        };
                        let at = CellArea {
                            top: top + mt,
                            left: left + ml,
                            bottom: top + mb,
                            right: left + mr,
                        };
                        if at.bottom <= t.bottom && at.right <= t.right {
                            wb.engine_mut().merge(sheet, at)?;
                        }
                    }
                }
                left = match left.checked_add(w) {
                    Some(l) => l,
                    None => break,
                };
            }
            top = match top.checked_add(h) {
                Some(t) => t,
                None => break,
            };
        }
        wb.mark_dirty();
        Ok(())
    }
}

impl Command for PasteForeign {
    fn label(&self) -> &'static str {
        if self.formats_only || self.options != PasteOptions::default() {
            "Paste Special"
        } else {
            "Paste"
        }
    }

    fn cells(&self) -> u64 {
        area_cells(&self.target)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let before = Before::take(wb, self.sheet, &[self.target])?;
        if let Err(err) = self.write(wb) {
            if let Err(back) = before.put_back(wb, self.sheet) {
                log::error!("could not take back a failed paste: {back}");
            }
            return Err(err);
        }
        self.before = Some(before);
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        match &self.before {
            Some(before) => before.put_back(wb, self.sheet),
            None => Ok(()),
        }
    }
}

/// Moves cut cells (Ctrl+X, then Ctrl+V): the cells go to the target and
/// formulas pointing at them follow; the cells cut are left empty.
#[derive(Debug)]
pub struct MoveCells {
    sheet: u32,
    from: CellArea,
    /// The sheet the cells go to.
    to_sheet: u32,
    to: (u32, u32),
    /// What the move wrote over, by sheet.
    before: Vec<(u32, Before)>,
    /// Formulas elsewhere that pointed into the cut cells: where, as they
    /// were, and as they are after the move.
    followers: Vec<(u32, u32, u32, CellSnapshot, String)>,
}

impl MoveCells {
    pub fn new(sheet: u32, from: CellRange, to: (u32, u32)) -> Self {
        Self::between(sheet, from, sheet, to)
    }

    /// Cut cells of sheet `sheet` pasted on sheet `to_sheet`.
    pub fn between(sheet: u32, from: CellRange, to_sheet: u32, to: (u32, u32)) -> Self {
        Self {
            sheet,
            from: area(&from),
            to_sheet,
            to,
            before: Vec::new(),
            followers: Vec::new(),
        }
    }

    /// The sheet the cells go to.
    pub fn to_sheet(&self) -> u32 {
        self.to_sheet
    }

    fn target(&self) -> CellArea {
        CellArea {
            top: self.to.0,
            left: self.to.1,
            bottom: self.to.0 + (self.from.bottom - self.from.top),
            right: self.to.1 + (self.from.right - self.from.left),
        }
    }

    pub fn target_range(&self) -> CellRange {
        range(&self.target())
    }

    fn write(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let sheet = self.sheet;
        let to_sheet = self.to_sheet;
        let target = self.target();
        let block = wb.engine().copy_block(sheet, self.from, false)?;
        let followers: Vec<(u32, u32, u32, String)> = wb
            .engine()
            .references_into(sheet, self.from, to_sheet, self.to.0, self.to.1)
            .into_iter()
            // A formula the cells land on is gone anyway.
            .filter(|(s, r, c, _)| {
                !(*s == to_sheet
                    && (target.top..=target.bottom).contains(r)
                    && (target.left..=target.right).contains(c))
            })
            .collect();
        let mut kept = Vec::with_capacity(followers.len());
        for (s, r, c, text) in followers {
            let old = wb.engine().snapshot(s, r, c)?;
            kept.push((s, r, c, old, text));
        }
        wb.engine_mut().unmerge(sheet, self.from)?;
        wb.engine_mut().unmerge(to_sheet, target)?;
        wb.engine_mut().clear_block(sheet, self.from)?;
        wb.engine_mut()
            .move_block(to_sheet, self.to.0, self.to.1, &block)?;
        for m in block.merges() {
            let at = CellArea {
                top: target.top + m.top,
                left: target.left + m.left,
                bottom: target.top + m.bottom,
                right: target.left + m.right,
            };
            wb.engine_mut().merge(to_sheet, at)?;
        }
        let by = |to: u32, from: u32| i64::from(to) - i64::from(from);
        let by = (
            by(target.top, self.from.top),
            by(target.left, self.from.left),
        );
        wb.engine_mut()
            .move_cond_formats(sheet, self.from, to_sheet, by)?;
        for (s, r, c, _, text) in &kept {
            wb.set_input(*s, *r, *c, text)?;
        }
        wb.mark_dirty();
        self.followers = kept;
        Ok(())
    }
}

impl Command for MoveCells {
    fn label(&self) -> &'static str {
        "Paste"
    }

    fn cells(&self) -> u64 {
        area_cells(&self.from)
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let target = self.target();
        let before = if self.to_sheet != self.sheet {
            vec![
                (self.sheet, Before::take(wb, self.sheet, &[self.from])?),
                (self.to_sheet, Before::take(wb, self.to_sheet, &[target])?),
            ]
        } else if overlaps(&self.from, &target) {
            let whole = CellArea {
                top: self.from.top.min(target.top),
                left: self.from.left.min(target.left),
                bottom: self.from.bottom.max(target.bottom),
                right: self.from.right.max(target.right),
            };
            vec![(self.sheet, Before::take(wb, self.sheet, &[whole])?)]
        } else {
            vec![(
                self.sheet,
                Before::take(wb, self.sheet, &[self.from, target])?,
            )]
        };
        if let Err(err) = self.write(wb) {
            self.put_back(wb, &before);
            return Err(err);
        }
        self.before = before;
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for (s, r, c, old, _) in self.followers.iter().rev() {
            wb.restore(*s, *r, *c, old)?;
        }
        for (sheet, before) in self.before.iter().rev() {
            before.put_back(wb, *sheet)?;
        }
        Ok(())
    }
}

impl MoveCells {
    fn put_back(&self, wb: &mut Workbook, before: &[(u32, Before)]) {
        for (s, r, c, old, _) in self.followers.iter().rev() {
            if let Err(err) = wb.restore(*s, *r, *c, old) {
                log::error!("could not put back a formula after a failed move: {err}");
            }
        }
        for (sheet, before) in before.iter().rev() {
            if let Err(err) = before.put_back(wb, *sheet) {
                log::error!("could not take back a failed move: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellRef;
    use crate::command::History;
    use crate::selection::CellRange;

    fn wb() -> Workbook {
        Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"))
    }

    fn set(wb: &mut Workbook, row: u32, col: u32, input: &str) {
        wb.set_input(0, row, col, input)
            .unwrap_or_else(|e| panic!("{e}"));
    }

    fn content(wb: &Workbook, row: u32, col: u32) -> String {
        wb.engine().content(0, row, col).unwrap_or_default()
    }

    fn r(a: (u32, u32), b: (u32, u32)) -> CellRange {
        CellRange::from_corners(
            CellRef { row: a.0, col: a.1 },
            CellRef { row: b.0, col: b.1 },
        )
    }

    fn copy(wb: &Workbook, range: CellRange) -> Arc<Block> {
        Arc::new(
            wb.engine()
                .copy_block(0, area(&range), false)
                .unwrap_or_else(|e| panic!("{e}")),
        )
    }

    #[test]
    fn paste_areas_follow_excel() {
        // One cell copied onto a block fills it.
        assert_eq!(
            paste_area(1, 1, &r((1, 1), (5, 3)), false),
            Ok(r((1, 1), (5, 3)))
        );
        // A 2×2 copy onto one cell takes 2×2; onto 4×2 repeats; onto 3×3 fails.
        assert_eq!(
            paste_area(2, 2, &r((3, 3), (3, 3)), false),
            Ok(r((3, 3), (4, 4)))
        );
        assert_eq!(
            paste_area(2, 2, &r((1, 1), (4, 2)), false),
            Ok(r((1, 1), (4, 2)))
        );
        assert_eq!(
            paste_area(2, 2, &r((1, 1), (3, 3)), false),
            Err(PasteRefused::SizeMismatch)
        );
        assert_eq!(
            paste_area(3, 1, &r((MAX_ROWS - 1, 1), (MAX_ROWS - 1, 1)), false),
            Err(PasteRefused::DoesNotFit)
        );
        // A whole column onto a whole column.
        let column = CellRange::cols(2, 2);
        assert_eq!(paste_area(MAX_ROWS, 1, &column, false), Ok(column));
        assert!(cuts_a_merge(&[r((1, 1), (1, 3))], &r((1, 2), (5, 2))));
        assert!(!cuts_a_merge(&[r((1, 1), (1, 3))], &r((1, 1), (5, 3))));
    }

    #[test]
    fn paste_is_one_undo_step_and_repeats() {
        let mut wb = wb();
        let mut history = History::new();
        set(&mut wb, 1, 1, "1");
        set(&mut wb, 1, 2, "=A1*10");
        set(&mut wb, 7, 2, "keep me");
        let block = copy(&wb, r((1, 1), (1, 2)));
        let target = r((5, 1), (7, 2));
        let cmd = PasteCells::new(0, block, target, PasteOptions::default());
        history
            .run(&mut wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(content(&wb, 5, 2), "=A5*10");
        assert_eq!(content(&wb, 7, 2), "=A7*10", "repeated three times");
        assert_eq!(content(&wb, 6, 1), "1");
        assert!(wb.needs_recalc());
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(content(&wb, 5, 2), "");
        assert_eq!(content(&wb, 7, 2), "keep me");
        assert_eq!(history.redo(&mut wb), Ok(true));
        assert_eq!(content(&wb, 7, 2), "=A7*10");
    }

    #[test]
    fn paste_brings_merged_cells() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "title");
        wb.engine_mut()
            .merge(0, area(&r((1, 1), (1, 3))))
            .unwrap_or_else(|e| panic!("{e}"));
        let block = copy(&wb, r((1, 1), (1, 3)));
        let cmd = PasteCells::new(0, block, r((4, 2), (4, 4)), PasteOptions::default());
        let mut history = History::new();
        history
            .run(&mut wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(wb.merges(0).contains(&r((4, 2), (4, 4))));
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert!(!wb.merges(0).contains(&r((4, 2), (4, 4))));
        assert!(wb.merges(0).contains(&r((1, 1), (1, 3))));
    }

    fn code(wb: &Workbook, row: u32, col: u32) -> String {
        let s = wb.engine().style_index(0, row, col);
        wb.engine().style_look(s).number_format_code
    }

    fn paste_foreign(
        wb: &mut Workbook,
        history: &mut History,
        block: ForeignBlock,
        at: (u32, u32),
    ) {
        let target = paste_area(block.rows, block.cols, &r(at, at), false)
            .unwrap_or_else(|e| panic!("{}", e.message()));
        let cmd = PasteForeign::new(0, Arc::new(block), target, PasteOptions::default(), false);
        history
            .run(wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn pastes_from_excel_and_undoes() {
        let mut wb = wb();
        let mut history = History::new();
        set(&mut wb, 7, 2, "under the merge");
        let xml = include_str!("../../fs-io/tests/clipboard/excel/xmlss.xml");
        let block = fs_io::clipboard::read_xml(xml).unwrap_or_default();
        paste_foreign(&mut wb, &mut history, block, (2, 2));
        assert_eq!(content(&wb, 2, 2), "Name");
        assert_eq!(content(&wb, 3, 3), "1234.5");
        assert_eq!(code(&wb, 3, 3), "#,##0.00");
        assert_eq!(content(&wb, 3, 4), "=DATE(2026,1,31)");
        assert_eq!(code(&wb, 3, 4), "m/d/yyyy");
        assert_eq!(content(&wb, 3, 5), "=C3*2");
        assert_eq!(content(&wb, 4, 5), "=SUM($B$2:C4)");
        assert_eq!(content(&wb, 4, 2), "Line one\nline two");
        assert_eq!(content(&wb, 5, 4), "'007");
        assert_eq!(content(&wb, 5, 3), "TRUE");
        assert_eq!(content(&wb, 6, 2), "Merged title");
        assert!(wb.merges(0).contains(&r((6, 2), (6, 4))));
        let bold = wb.engine().style_look(wb.engine().style_index(0, 2, 2));
        assert!(bold.font.bold);
        assert_eq!(bold.fill, Some(0xFFFF00));
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(content(&wb, 2, 2), "");
        assert_eq!(content(&wb, 7, 2), "under the merge");
        assert!(!wb.merges(0).contains(&r((6, 2), (6, 4))));
    }

    #[test]
    fn our_copies_read_back_through_every_format() {
        let mut wb = wb();
        set(&mut wb, 1, 1, "2");
        set(&mut wb, 1, 2, "=A1*3");
        set(&mut wb, 2, 1, "two\nlines");
        set(&mut wb, 2, 2, "25%");
        set(&mut wb, 3, 1, "'007");
        set(&mut wb, 3, 2, "1/31/2026");
        wb.recalculate();
        let block = copy(&wb, r((1, 1), (3, 2)));
        let data = wb
            .engine()
            .block_data(&block)
            .unwrap_or_else(|e| panic!("{e}"));
        let formats = fs_io::clipboard::write_all(&data);
        let mut history = History::new();
        // XML Spreadsheet keeps formulas.
        let xml = formats.xml.as_deref().unwrap_or("");
        let back = fs_io::clipboard::read_xml(xml).unwrap_or_default();
        paste_foreign(&mut wb, &mut history, back, (11, 3));
        assert_eq!(content(&wb, 11, 4), "=C11*3");
        assert_eq!(content(&wb, 12, 3), "two\nlines");
        assert_eq!(content(&wb, 12, 4), "0.25");
        assert_eq!(code(&wb, 12, 4), "0%");
        assert_eq!(content(&wb, 13, 3), "'007");
        assert_eq!(code(&wb, 13, 4), code(&wb, 3, 2));
        // HTML carries values and formats.
        let html = formats.html.as_deref().unwrap_or("");
        let back = fs_io::clipboard::read_html(html).unwrap_or_default();
        paste_foreign(&mut wb, &mut history, back, (21, 3));
        assert_eq!(content(&wb, 21, 4), "6");
        assert_eq!(content(&wb, 22, 3), "two\nlines");
        assert_eq!(code(&wb, 22, 4), "0%");
        // Text: what the cells show.
        let back = fs_io::clipboard::read_text(&formats.text);
        assert_eq!((back.rows, back.cols), (3, 2));
        paste_foreign(&mut wb, &mut history, back, (31, 3));
        assert_eq!(content(&wb, 31, 4), "6");
        assert_eq!(content(&wb, 32, 3), "two\nlines");
        assert_eq!(content(&wb, 32, 4), "0.25");
    }

    #[test]
    fn cut_moves_and_undo_brings_everything_back() {
        let mut wb = wb();
        let mut history = History::new();
        set(&mut wb, 1, 1, "5");
        set(&mut wb, 2, 1, "=A1+1");
        set(&mut wb, 1, 3, "=A1*2");
        set(&mut wb, 4, 2, "under");
        let cmd = MoveCells::new(0, r((1, 1), (2, 1)), (3, 2));
        history
            .run(&mut wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(content(&wb, 1, 1), "");
        assert_eq!(content(&wb, 3, 2), "5");
        assert_eq!(content(&wb, 4, 2), "=B3+1");
        assert_eq!(content(&wb, 1, 3), "=B3*2");
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(content(&wb, 1, 1), "5");
        assert_eq!(content(&wb, 2, 1), "=A1+1");
        assert_eq!(content(&wb, 1, 3), "=A1*2");
        assert_eq!(content(&wb, 4, 2), "under");
        assert_eq!(content(&wb, 3, 2), "");
        // Overlapping move: one row down.
        let cmd = MoveCells::new(0, r((1, 1), (2, 1)), (2, 1));
        history
            .run(&mut wb, Box::new(cmd))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(content(&wb, 2, 1), "5");
        assert_eq!(content(&wb, 3, 1), "=A2+1");
        assert_eq!(content(&wb, 1, 1), "");
        assert_eq!(history.undo(&mut wb), Ok(true));
        assert_eq!(content(&wb, 2, 1), "=A1+1");
    }
}
