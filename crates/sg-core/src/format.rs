//! Formatting edits: cell formats, borders, the format painter, merging,
//! and the number formats of Excel's menus and shortcuts.
//!
//! Formatting whole columns (or rows) works as in Excel: the columns get a
//! format of their own, which cells without one show; cells that exist in
//! them change too, and so do the cells where they cross rows with a
//! format of their own (those rows' format would hide the column's).

use std::collections::{HashMap, HashSet};

use sg_calc::style::{Edge, FormatChange, LineStyle};
use sg_calc::{CalcError, CellArea, CellSnapshot, CondCopy, RuleSet};

use crate::command::Command;
use crate::selection::CellRange;
use crate::workbook::Workbook;
use crate::{MAX_COLS, MAX_ROWS};

/// Excel's border menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorderPreset {
    Bottom,
    Top,
    Left,
    Right,
    None,
    All,
    Outside,
    ThickOutside,
    BottomDouble,
    ThickBottom,
    TopAndBottom,
    TopAndThickBottom,
    TopAndDoubleBottom,
}

impl BorderPreset {
    /// The menu, in Excel's order, with Excel's names.
    pub const ALL: [(BorderPreset, &'static str); 13] = [
        (BorderPreset::Bottom, "Bottom Border"),
        (BorderPreset::Top, "Top Border"),
        (BorderPreset::Left, "Left Border"),
        (BorderPreset::Right, "Right Border"),
        (BorderPreset::None, "No Border"),
        (BorderPreset::All, "All Borders"),
        (BorderPreset::Outside, "Outside Borders"),
        (BorderPreset::ThickOutside, "Thick Outside Borders"),
        (BorderPreset::BottomDouble, "Bottom Double Border"),
        (BorderPreset::ThickBottom, "Thick Bottom Border"),
        (BorderPreset::TopAndBottom, "Top and Bottom Border"),
        (
            BorderPreset::TopAndThickBottom,
            "Top and Thick Bottom Border",
        ),
        (
            BorderPreset::TopAndDoubleBottom,
            "Top and Double Bottom Border",
        ),
    ];

    /// The sides a cell gets, by where it is in the block.
    fn edges(self, at: Place) -> FormatChange {
        let line = |style| Some(edge(style));
        let thin = line(LineStyle::Thin);
        let none = line(LineStyle::None);
        let pick = |on: bool, e: Option<Edge>| if on { e } else { None };
        let (left, top, right, bottom) = match self {
            BorderPreset::Bottom => (None, None, None, pick(at.bottom, thin)),
            BorderPreset::Top => (None, pick(at.top, thin), None, None),
            BorderPreset::Left => (pick(at.left, thin), None, None, None),
            BorderPreset::Right => (None, None, pick(at.right, thin), None),
            BorderPreset::None => (none, none, none, none),
            BorderPreset::All => (thin, thin, thin, thin),
            BorderPreset::Outside | BorderPreset::ThickOutside => {
                let e = if self == BorderPreset::Outside {
                    thin
                } else {
                    line(LineStyle::Thick)
                };
                (
                    pick(at.left, e),
                    pick(at.top, e),
                    pick(at.right, e),
                    pick(at.bottom, e),
                )
            }
            BorderPreset::BottomDouble => {
                (None, None, None, pick(at.bottom, line(LineStyle::Double)))
            }
            BorderPreset::ThickBottom => {
                (None, None, None, pick(at.bottom, line(LineStyle::Thick)))
            }
            BorderPreset::TopAndBottom => (None, pick(at.top, thin), None, pick(at.bottom, thin)),
            BorderPreset::TopAndThickBottom => (
                None,
                pick(at.top, thin),
                None,
                pick(at.bottom, line(LineStyle::Thick)),
            ),
            BorderPreset::TopAndDoubleBottom => (
                None,
                pick(at.top, thin),
                None,
                pick(at.bottom, line(LineStyle::Double)),
            ),
        };
        if self == BorderPreset::None {
            return FormatChange::NoBorders;
        }
        FormatChange::Edges {
            left,
            top,
            right,
            bottom,
        }
    }
}

fn edge(style: LineStyle) -> Edge {
    Edge { style, color: None }
}

/// Where a cell is in a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    top: bool,
    bottom: bool,
    left: bool,
    right: bool,
}

impl Place {
    fn of(range: &CellRange, row: u32, col: u32) -> Place {
        Place {
            top: row == range.top,
            bottom: row == range.bottom,
            left: col == range.left,
            right: col == range.right,
        }
    }
}

/// The lines the Format Cells window draws: around the block and between
/// its cells (`None`: as they are).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BlockBorders {
    pub left: Option<Edge>,
    pub top: Option<Edge>,
    pub right: Option<Edge>,
    pub bottom: Option<Edge>,
    /// Between columns.
    pub vertical: Option<Edge>,
    /// Between rows.
    pub horizontal: Option<Edge>,
}

impl BlockBorders {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn edges(&self, at: Place) -> FormatChange {
        let pick = |outer: bool, a, b| if outer { a } else { b };
        FormatChange::Edges {
            left: pick(at.left, self.left, self.vertical),
            top: pick(at.top, self.top, self.horizontal),
            right: pick(at.right, self.right, self.vertical),
            bottom: pick(at.bottom, self.bottom, self.horizontal),
        }
    }
}

/// What a [`FormatCells`] does to each cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Formatting {
    /// The same change everywhere.
    Change(FormatChange),
    Borders(BorderPreset),
    /// The Format Cells window: these changes one after another, and lines.
    Cells {
        changes: Vec<FormatChange>,
        borders: BlockBorders,
    },
    /// The format painter: the copied block's formats (row by row,
    /// `rows` × `cols`), repeated over the target.
    Paste {
        rows: u32,
        cols: u32,
        styles: Vec<u32>,
        /// Its conditional formats; `None` leaves the target's.
        conds: Option<CondCopy>,
    },
}

/// The format a cell gets, from the one it has and where it is; asks the
/// engine once per distinct question.
struct Targets<'a> {
    formatting: &'a Formatting,
    known: HashMap<(u32, Option<Place>), u32>,
    /// The rows a filter hides, which keep their formats.
    skip: Vec<(u32, u32)>,
}

impl Targets<'_> {
    /// Whether a filter hides `row`.
    fn skips(&self, row: u32) -> bool {
        let at = self.skip.partition_point(|s| s.1 < row);
        self.skip.get(at).is_some_and(|s| s.0 <= row)
    }

    fn get(
        &mut self,
        wb: &mut Workbook,
        old: u32,
        range: &CellRange,
        row: u32,
        col: u32,
    ) -> Result<u32, CalcError> {
        let place = match self.formatting {
            Formatting::Change(_) => None,
            Formatting::Borders(_) => Some(Place::of(range, row, col)),
            Formatting::Cells { borders, .. } => {
                (!borders.is_empty()).then(|| Place::of(range, row, col))
            }
            Formatting::Paste {
                rows, cols, styles, ..
            } => {
                let r = (row - range.top) % (*rows).max(1);
                let c = (col - range.left) % (*cols).max(1);
                let i = usize::try_from(r * cols + c).unwrap_or(usize::MAX);
                return Ok(styles.get(i).copied().unwrap_or(0));
            }
        };
        if let Some(&new) = self.known.get(&(old, place)) {
            return Ok(new);
        }
        let new = match (self.formatting, place) {
            (Formatting::Borders(preset), Some(at)) => {
                wb.engine_mut().style_with(old, &preset.edges(at))?
            }
            (Formatting::Change(change), _) => wb.engine_mut().style_with(old, change)?,
            (Formatting::Cells { changes, borders }, at) => {
                let mut style = old;
                for change in changes {
                    style = wb.engine_mut().style_with(style, change)?;
                }
                match at {
                    Some(at) => wb.engine_mut().style_with(style, &borders.edges(at))?,
                    None => style,
                }
            }
            _ => old,
        };
        self.known.insert((old, place), new);
        Ok(new)
    }
}

/// What a [`FormatCells`] changed, to put back.
#[derive(Debug, Clone, PartialEq, Default)]
struct Undo {
    /// (row, column, its own format before, whether it existed).
    cells: Vec<(u32, u32, u32, bool)>,
    rows: Vec<(u32, Option<u32>)>,
    cols: Vec<(u32, u32, Option<u32>)>,
    /// Every sheet's rules, when it changes the conditional formats.
    rules: Option<RuleSet>,
}

/// Formats the selected cells (Home tab buttons, shortcuts, the painter,
/// Clear Formats, cell styles).
#[derive(Debug, Clone, PartialEq)]
pub struct FormatCells {
    sheet: u32,
    label: &'static str,
    ranges: Vec<CellRange>,
    formatting: Formatting,
    undo: Undo,
}

impl FormatCells {
    pub fn new(sheet: u32, ranges: Vec<CellRange>, formatting: Formatting) -> Self {
        let label = match &formatting {
            Formatting::Change(FormatChange::Clear) => "Clear",
            Formatting::Change(FormatChange::NamedStyle(_)) => "Style",
            Formatting::Change(FormatChange::NumberFormat(_)) => "Number Format",
            Formatting::Change(_) | Formatting::Cells { .. } => "Format Cells",
            Formatting::Borders(_) => "Borders",
            Formatting::Paste { .. } => "Paste Formatting",
        };
        Self {
            sheet,
            label,
            ranges,
            formatting,
            undo: Undo::default(),
        }
    }

    fn run(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        // Pasted formats cover hidden rows too, as pasted cells do.
        let pasted = matches!(self.formatting, Formatting::Paste { .. });
        let skip = if pasted {
            Vec::new()
        } else {
            wb.engine().filtered_rows(self.sheet)
        };
        let mut ranges = Vec::with_capacity(self.ranges.len());
        for range in &self.ranges {
            if pasted || range.is_whole_cols() {
                ranges.push(*range);
            } else {
                ranges.extend(crate::filter::visible_parts(wb, self.sheet, &[*range]));
            }
        }
        let mut targets = Targets {
            formatting: &self.formatting,
            known: HashMap::new(),
            skip,
        };
        let undo = &mut self.undo;
        let clears = matches!(self.formatting, Formatting::Change(FormatChange::Clear));
        let copied = match &self.formatting {
            Formatting::Paste { conds, .. } => conds.as_ref(),
            _ => None,
        };
        if clears || copied.is_some() {
            undo.rules = Some(wb.engine().all_rules());
        }
        for range in &ranges {
            let cells = area(range);
            if let Some(copy) = copied {
                wb.engine_mut()
                    .paste_cond_formats(self.sheet, cells, copy)?;
            } else if clears {
                let none = CondCopy {
                    area: cells,
                    ..CondCopy::default()
                };
                wb.engine_mut()
                    .paste_cond_formats(self.sheet, cells, &none)?;
            }
            let whole_cols = range.is_whole_cols();
            let whole_rows = range.is_whole_rows();
            if whole_cols {
                format_columns(wb, self.sheet, range, whole_rows, &mut targets, undo)?;
            } else if whole_rows {
                format_rows(wb, self.sheet, range, &mut targets, undo)?;
            } else {
                format_block(wb, self.sheet, range, range, &mut targets, undo)?;
            }
        }
        Ok(())
    }

    fn put_back(&self, wb: &mut Workbook) -> Result<(), CalcError> {
        let engine = wb.engine_mut();
        if let Some(rules) = &self.undo.rules {
            engine.put_rules(rules);
        }
        for &(row, col, old, existed) in self.undo.cells.iter().rev() {
            if existed {
                engine.set_style_index(self.sheet, row, col, old)?;
            } else {
                engine.drop_empty_cell(self.sheet, row, col)?;
            }
        }
        for &(row, old) in self.undo.rows.iter().rev() {
            engine.set_row_format(self.sheet, row, old)?;
        }
        for &(first, last, old) in self.undo.cols.iter().rev() {
            engine.set_column_format(self.sheet, first, last, old)?;
        }
        Ok(())
    }
}

impl Command for FormatCells {
    fn label(&self) -> &'static str {
        self.label
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.undo = Undo::default();
        if let Err(err) = self.run(wb) {
            if let Err(back) = self.put_back(wb) {
                log::error!("could not take back a failed format: {back}");
            }
            return Err(err);
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.put_back(wb)
    }
}

fn area(range: &CellRange) -> CellArea {
    CellArea {
        top: range.top,
        left: range.left,
        bottom: range.bottom,
        right: range.right,
    }
}

/// Formats every cell of `block` (part of `range`, which places borders).
fn format_block(
    wb: &mut Workbook,
    sheet: u32,
    range: &CellRange,
    block: &CellRange,
    targets: &mut Targets,
    undo: &mut Undo,
) -> Result<(), CalcError> {
    let existing: HashMap<(u32, u32), u32> = wb
        .engine()
        .existing_cells(sheet, area(block))?
        .into_iter()
        .map(|(r, c, s)| ((r, c), s))
        .collect();
    for row in block.top..=block.bottom {
        for col in block.left..=block.right {
            let own = existing.get(&(row, col)).copied();
            let old = match own {
                Some(s) => s,
                None => wb.engine().style_index(sheet, row, col),
            };
            let new = targets.get(wb, old, range, row, col)?;
            if new == old {
                continue;
            }
            wb.engine_mut().set_style_index(sheet, row, col, new)?;
            undo.cells.push((row, col, own.unwrap_or(0), own.is_some()));
        }
    }
    Ok(())
}

/// The formats of lines `first..=last` from the sorted pieces `formats`,
/// gaps as `None`.
fn pieces_between(
    formats: &[(u32, u32, u32)],
    first: u32,
    last: u32,
) -> Vec<(u32, u32, Option<u32>)> {
    let mut out = Vec::new();
    let mut at = first;
    for &(a, b, s) in formats {
        if b < first || a > last {
            continue;
        }
        let (a, b) = (a.max(first), b.min(last));
        if a > at {
            out.push((at, a - 1, None));
        }
        out.push((a, b, Some(s)));
        at = b + 1;
    }
    if at <= last {
        out.push((at, last, None));
    }
    out
}

/// A row in the middle of a block: no top or bottom edge.
fn middle_row(range: &CellRange) -> u32 {
    if range.bottom > range.top + 1 {
        range.top + 1
    } else {
        range.top
    }
}

fn middle_col(range: &CellRange) -> u32 {
    if range.right > range.left + 1 {
        range.left + 1
    } else {
        range.left
    }
}

fn format_columns(
    wb: &mut Workbook,
    sheet: u32,
    range: &CellRange,
    whole_sheet: bool,
    targets: &mut Targets,
    undo: &mut Undo,
) -> Result<(), CalcError> {
    let (left, right) = (range.left, range.right);
    let old = pieces_between(&wb.engine().column_formats(sheet), left, right);
    // The columns' own formats, grouped where they come out alike.
    let row = middle_row(range);
    let mut runs: Vec<(u32, u32, u32)> = Vec::new();
    for &(a, b, s) in &old {
        for col in a..=b {
            let new = targets.get(wb, s.unwrap_or(0), range, row, col)?;
            match runs.last_mut() {
                Some(run) if run.1 + 1 == col && run.2 == new => run.1 = col,
                _ => runs.push((col, col, new)),
            }
            // Columns alike in every way need only be asked about once.
            if !matches!(targets.formatting, Formatting::Change(_)) {
                continue;
            }
            if let Some(run) = runs.last_mut() {
                run.1 = b;
            }
            break;
        }
    }
    undo.cols.extend(old.iter().copied());
    for &(a, b, s) in &runs {
        wb.engine_mut().set_column_format(sheet, a, b, Some(s))?;
    }

    let rows = wb.engine().row_formats(sheet);
    if whole_sheet {
        // Rows with a format of their own take the change too.
        let col = middle_col(range);
        for &(r, s) in &rows {
            if targets.skips(r) {
                continue;
            }
            let new = targets.get(wb, s, range, r, col)?;
            if new != s {
                wb.engine_mut().set_row_format(sheet, r, Some(new))?;
                undo.rows.push((r, Some(s)));
            }
        }
    }

    // Cells that exist, and where the columns cross formatted rows.
    let cells = wb.engine().existing_cells(sheet, area(range))?;
    let mut seen = HashSet::with_capacity(cells.len());
    for (r, c, s) in cells {
        seen.insert((r, c));
        if targets.skips(r) {
            continue;
        }
        let new = targets.get(wb, s, range, r, c)?;
        if new != s {
            wb.engine_mut().set_style_index(sheet, r, c, new)?;
            undo.cells.push((r, c, s, true));
        }
    }
    if !whole_sheet {
        for &(r, s) in &rows {
            for c in left..=right {
                if seen.contains(&(r, c)) || targets.skips(r) {
                    continue;
                }
                let new = targets.get(wb, s, range, r, c)?;
                if new != s {
                    wb.engine_mut().set_style_index(sheet, r, c, new)?;
                    undo.cells.push((r, c, 0, false));
                }
            }
        }
    }
    edge_lines(wb, sheet, range, targets, undo)
}

fn format_rows(
    wb: &mut Workbook,
    sheet: u32,
    range: &CellRange,
    targets: &mut Targets,
    undo: &mut Undo,
) -> Result<(), CalcError> {
    let rows: HashMap<u32, u32> = wb.engine().row_formats(sheet).into_iter().collect();
    let col = middle_col(range);
    for r in range.top..=range.bottom {
        let old = rows.get(&r).copied();
        let new = targets.get(wb, old.unwrap_or(0), range, r, col)?;
        if old != Some(new) {
            wb.engine_mut().set_row_format(sheet, r, Some(new))?;
            undo.rows.push((r, old));
        }
    }
    let cells = wb.engine().existing_cells(sheet, area(range))?;
    let mut seen = HashSet::with_capacity(cells.len());
    for (r, c, s) in cells {
        seen.insert((r, c));
        let new = targets.get(wb, s, range, r, c)?;
        if new != s {
            wb.engine_mut().set_style_index(sheet, r, c, new)?;
            undo.cells.push((r, c, s, true));
        }
    }
    for (a, b, s) in wb.engine().column_formats(sheet) {
        for c in a..=b {
            for r in range.top..=range.bottom {
                if seen.contains(&(r, c)) || rows.contains_key(&r) {
                    continue;
                }
                let new = targets.get(wb, s, range, r, c)?;
                if new != s {
                    wb.engine_mut().set_style_index(sheet, r, c, new)?;
                    undo.cells.push((r, c, 0, false));
                }
            }
        }
    }
    edge_lines(wb, sheet, range, targets, undo)
}

/// Borders on whole lines: their first and last cells get the outer
/// sides, which a line's own format can't hold.
fn edge_lines(
    wb: &mut Workbook,
    sheet: u32,
    range: &CellRange,
    targets: &mut Targets,
    undo: &mut Undo,
) -> Result<(), CalcError> {
    let lines = match targets.formatting {
        Formatting::Borders(_) => true,
        Formatting::Cells { borders, .. } => !borders.is_empty(),
        _ => false,
    };
    if !lines {
        return Ok(());
    }
    let mut blocks = Vec::new();
    if range.is_whole_cols() {
        blocks.push(CellRange {
            bottom: 1,
            ..*range
        });
        blocks.push(CellRange {
            top: MAX_ROWS,
            ..*range
        });
    }
    if range.is_whole_rows() {
        blocks.push(CellRange { right: 1, ..*range });
        blocks.push(CellRange {
            left: MAX_COLS,
            ..*range
        });
    }
    for block in blocks {
        format_block(wb, sheet, range, &block, targets, undo)?;
    }
    Ok(())
}

/// Excel's merge buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeKind {
    /// Merge & Center.
    Center,
    /// Merge Across: each row of the selection on its own.
    Across,
    /// Merge Cells.
    Cells,
}

/// Merges each selected block (Merge & Center, Merge Across, Merge Cells).
/// Only the top-left cell's value stays (ask first: [`merge_loses_values`]);
/// the whole area takes its format.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeCells {
    sheet: u32,
    ranges: Vec<CellRange>,
    kind: MergeKind,
    /// Cells as they were.
    old: Vec<(u32, u32, CellSnapshot)>,
    /// Merged areas taken apart to make room.
    removed: Vec<CellArea>,
    added: Vec<CellArea>,
}

/// The blocks a merge makes.
fn merge_areas(ranges: &[CellRange], kind: MergeKind) -> Vec<CellRange> {
    let mut out = Vec::new();
    for range in ranges {
        if kind == MergeKind::Across {
            for row in range.top..=range.bottom {
                out.push(CellRange {
                    top: row,
                    bottom: row,
                    ..*range
                });
            }
        } else {
            out.push(*range);
        }
    }
    out.retain(|r| !r.is_single_cell());
    out
}

/// Whether merging would drop values (other cells than the top-left one
/// of a block hold something): Excel asks first.
pub fn merge_loses_values(
    wb: &Workbook,
    sheet: u32,
    ranges: &[CellRange],
    kind: MergeKind,
) -> Result<bool, CalcError> {
    for block in merge_areas(ranges, kind) {
        for (r, c, _) in wb.engine().existing_cells(sheet, area(&block))? {
            if (r, c) != (block.top, block.left) && !wb.engine().is_blank(sheet, r, c)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl MergeCells {
    pub fn new(sheet: u32, ranges: Vec<CellRange>, kind: MergeKind) -> Self {
        Self {
            sheet,
            ranges,
            kind,
            old: Vec::new(),
            removed: Vec::new(),
            added: Vec::new(),
        }
    }

    fn run(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let sheet = self.sheet;
        for block in merge_areas(&self.ranges, self.kind) {
            let a = area(&block);
            for m in wb.engine().merged_areas(sheet) {
                if overlaps(&m, &a) {
                    self.removed.push(m);
                }
            }
            let mut style = wb.engine().style_index(sheet, block.top, block.left);
            if self.kind == MergeKind::Center {
                style = wb
                    .engine_mut()
                    .style_with(style, &FormatChange::HAlign(sg_calc::style::HAlign::Center))?;
            }
            // Every cell takes the top-left one's format; the others are
            // emptied. Cells with nothing and no format to take stay away.
            let existing: HashSet<(u32, u32)> = wb
                .engine()
                .existing_cells(sheet, a)?
                .into_iter()
                .map(|(r, c, _)| (r, c))
                .collect();
            for row in block.top..=block.bottom {
                for col in block.left..=block.right {
                    let anchor = (row, col) == (block.top, block.left);
                    if !existing.contains(&(row, col)) && style == 0 && !anchor {
                        continue;
                    }
                    self.old
                        .push((row, col, wb.engine().snapshot(sheet, row, col)?));
                    if !anchor
                        && existing.contains(&(row, col))
                        && !wb.engine().is_blank(sheet, row, col)?
                    {
                        wb.set_input(sheet, row, col, "")?;
                    }
                    wb.engine_mut().set_style_index(sheet, row, col, style)?;
                }
            }
            wb.engine_mut().merge(sheet, a)?;
            self.added.push(a);
        }
        Ok(())
    }

    fn put_back(&self, wb: &mut Workbook) -> Result<(), CalcError> {
        for a in self.added.iter().rev() {
            wb.engine_mut().unmerge(self.sheet, *a)?;
        }
        for (row, col, old) in self.old.iter().rev() {
            wb.restore(self.sheet, *row, *col, old)?;
        }
        for a in &self.removed {
            wb.engine_mut().merge(self.sheet, *a)?;
        }
        Ok(())
    }
}

fn overlaps(a: &CellArea, b: &CellArea) -> bool {
    a.top <= b.bottom && b.top <= a.bottom && a.left <= b.right && b.left <= a.right
}

impl Command for MergeCells {
    fn label(&self) -> &'static str {
        "Merge Cells"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.old.clear();
        self.removed.clear();
        self.added.clear();
        if let Err(err) = self.run(wb) {
            if let Err(back) = self.put_back(wb) {
                log::error!("could not take back a failed merge: {back}");
            }
            return Err(err);
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        self.put_back(wb)
    }
}

/// Unmerge Cells: takes apart the merged areas the selection touches.
#[derive(Debug, Clone, PartialEq)]
pub struct UnmergeCells {
    sheet: u32,
    ranges: Vec<CellRange>,
    removed: Vec<CellArea>,
}

impl UnmergeCells {
    pub fn new(sheet: u32, ranges: Vec<CellRange>) -> Self {
        Self {
            sheet,
            ranges,
            removed: Vec::new(),
        }
    }
}

impl Command for UnmergeCells {
    fn label(&self) -> &'static str {
        "Unmerge Cells"
    }

    fn apply(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        let merged = wb.engine().merged_areas(self.sheet);
        self.removed = merged
            .into_iter()
            .filter(|m| self.ranges.iter().any(|r| overlaps(m, &area(r))))
            .collect();
        for m in &self.removed {
            wb.engine_mut().unmerge(self.sheet, *m)?;
        }
        Ok(())
    }

    fn revert(&mut self, wb: &mut Workbook) -> Result<(), CalcError> {
        for m in &self.removed {
            wb.engine_mut().merge(self.sheet, *m)?;
        }
        Ok(())
    }
}

/// The formats the format painter copies from `range` (its first block):
/// row by row. `None` when the block is too big to copy cell by cell.
pub fn copy_formats(wb: &Workbook, sheet: u32, range: &CellRange) -> Option<Formatting> {
    // Whole columns or rows: their first row (column) stands for them.
    let rows = if range.is_whole_cols() {
        1
    } else {
        range.bottom - range.top + 1
    };
    let cols = if range.is_whole_rows() {
        1
    } else {
        range.right - range.left + 1
    };
    if u64::from(rows) * u64::from(cols) > 1_000_000 {
        return None;
    }
    let mut styles = Vec::with_capacity(usize::try_from(rows * cols).unwrap_or(0));
    for r in 0..rows {
        for c in 0..cols {
            styles.push(
                wb.engine()
                    .style_index(sheet, range.top + r, range.left + c),
            );
        }
    }
    Some(Formatting::Paste {
        rows,
        cols,
        styles,
        conds: Some(wb.engine().copy_cond_formats(sheet, area(range))),
    })
}

/// Number formats of Excel's menu and shortcuts (en-US).
pub mod codes {
    pub const GENERAL: &str = "General";
    pub const NUMBER: &str = "0.00";
    /// Ctrl+Shift+!
    pub const NUMBER_GROUPED: &str = "#,##0.00";
    pub const CURRENCY: &str = "\"$\"#,##0.00";
    /// Ctrl+Shift+$
    pub const CURRENCY_SHORTCUT: &str = "\"$\"#,##0.00_);(\"$\"#,##0.00)";
    pub const ACCOUNTING: &str =
        "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)";
    /// The Comma Style button.
    pub const COMMA: &str = "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)";
    pub const SHORT_DATE: &str = "m/d/yyyy";
    pub const LONG_DATE: &str = "[$-x-sysdate]dddd, mmmm d, yyyy";
    pub const TIME: &str = "[$-x-systime]h:mm:ss AM/PM";
    /// Ctrl+Shift+#
    pub const DATE_SHORTCUT: &str = "d-mmm-yy";
    /// Ctrl+Shift+@
    pub const TIME_SHORTCUT: &str = "h:mm AM/PM";
    pub const PERCENTAGE: &str = "0.00%";
    /// The Percent Style button, Ctrl+Shift+%
    pub const PERCENT: &str = "0%";
    pub const FRACTION: &str = "# ?/?";
    pub const SCIENTIFIC: &str = "0.00E+00";
    pub const TEXT: &str = "@";

    /// The Number Format menu: names and codes.
    pub const MENU: [(&str, &str); 11] = [
        ("General", GENERAL),
        ("Number", NUMBER),
        ("Currency", CURRENCY),
        ("Accounting", ACCOUNTING),
        ("Short Date", SHORT_DATE),
        ("Long Date", LONG_DATE),
        ("Time", TIME),
        ("Percentage", PERCENTAGE),
        ("Fraction", FRACTION),
        ("Scientific", SCIENTIFIC),
        ("Text", TEXT),
    ];
}

/// Increase Decimal: `code` with one more decimal; `shown` is how the
/// active cell looks now (General shows as many decimals as fit).
pub fn more_decimals(code: &str, shown: &str) -> String {
    if code.eq_ignore_ascii_case("general") {
        let decimals = shown.trim().split_once('.').map_or(0, |(_, d)| {
            d.chars().take_while(char::is_ascii_digit).count()
        });
        return format!("0.{}", "0".repeat(decimals + 1));
    }
    map_sections(code, |s| change_decimals(s, true))
}

/// Decrease Decimal.
pub fn fewer_decimals(code: &str, shown: &str) -> String {
    if code.eq_ignore_ascii_case("general") {
        let decimals = shown.trim().split_once('.').map_or(0, |(_, d)| {
            d.chars().take_while(char::is_ascii_digit).count()
        });
        return match decimals {
            0 | 1 => "0".to_owned(),
            n => format!("0.{}", "0".repeat(n - 1)),
        };
    }
    map_sections(code, |s| change_decimals(s, false))
}

/// Applies `f` to each `;` section, quotes and brackets left alone.
fn map_sections(code: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut bracket = false;
    let mut escaped = false;
    for (i, ch) in code.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !quoted => escaped = true,
            '"' => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            ';' if !quoted && !bracket => {
                out.push(f(&code[start..i]));
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(f(&code[start..]));
    out.join(";")
}

/// One more (or fewer) decimal in a section's number, if it has digits
/// and is not a date.
fn change_decimals(section: &str, more: bool) -> String {
    // Byte positions of the number's placeholders, outside quotes.
    let mut digits = Vec::new();
    let mut point = None;
    let mut quoted = false;
    let mut bracket = false;
    let mut skip = false;
    for (i, ch) in section.char_indices() {
        if skip {
            skip = false;
            continue;
        }
        match ch {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' => bracket = true,
            ']' => bracket = false,
            _ if bracket => {}
            '\\' | '_' | '*' => skip = true,
            'E' | 'e' if !digits.is_empty() => break,
            '/' => return section.to_owned(),
            '0' | '#' | '?' => digits.push(i),
            '.' if point.is_none() => point = Some(i),
            'y' | 'm' | 'd' | 'h' | 's' | 'Y' | 'M' | 'D' | 'H' | 'S' => {
                return section.to_owned();
            }
            _ => {}
        }
    }
    let Some(&last) = digits.last() else {
        return section.to_owned();
    };
    let mut out = section.to_owned();
    // Accounting's zero section ("-"??): Excel keeps it lined up with the
    // decimals by one `?` more or less.
    if point.is_none() && digits.iter().all(|&d| section.as_bytes()[d] == b'?') {
        if more {
            out.insert(last + 1, '?');
        } else {
            out.remove(last);
        }
        return out;
    }
    match (more, point) {
        (true, Some(_)) => out.insert(last + 1, '0'),
        (true, None) => out.insert_str(last + 1, ".0"),
        (false, Some(p)) => {
            let after = digits.iter().filter(|&&d| d > p).count();
            if after == 0 {
                return out;
            }
            out.remove(last);
            if after == 1 {
                out.remove(p);
            }
        }
        (false, None) => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::History;
    use sg_calc::style::{HAlign, LineStyle};

    fn wb() -> Workbook {
        match Workbook::new_empty() {
            Ok(wb) => wb,
            Err(err) => panic!("{err}"),
        }
    }

    fn run(wb: &mut Workbook, h: &mut History, c: impl Command + 'static) {
        if let Err(err) = h.run(wb, Box::new(c)) {
            panic!("{err}");
        }
    }

    fn block(top: u32, left: u32, bottom: u32, right: u32) -> CellRange {
        CellRange {
            top,
            left,
            bottom,
            right,
        }
    }

    fn bold(wb: &Workbook, r: u32, c: u32) -> bool {
        wb.engine()
            .style_look(wb.engine().style_index(0, r, c))
            .font
            .bold
    }

    fn undo(wb: &mut Workbook, h: &mut History) {
        assert_eq!(h.undo(wb), Ok(true));
    }

    #[test]
    fn formats_a_block_and_undoes() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(wb.set_input(0, 1, 1, "x"), Ok(()));
        let c = FormatCells::new(
            0,
            vec![block(1, 1, 2, 2)],
            Formatting::Change(FormatChange::Bold(true)),
        );
        run(&mut wb, &mut h, c);
        assert!(bold(&wb, 1, 1) && bold(&wb, 2, 2));
        assert!(!bold(&wb, 3, 3));
        assert_eq!(h.undo_label(), Some("Format Cells"));
        undo(&mut wb, &mut h);
        assert!(!bold(&wb, 1, 1) && !bold(&wb, 2, 2));
        assert_eq!(
            wb.engine().existing_cells(
                0,
                CellArea {
                    top: 1,
                    left: 1,
                    bottom: 2,
                    right: 2
                }
            ),
            Ok(vec![(1, 1, 0)]),
            "formatted empty cells went away"
        );
        assert_eq!(h.redo(&mut wb), Ok(true));
        assert!(bold(&wb, 2, 1));
    }

    #[test]
    fn whole_columns_and_rows() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(wb.set_input(0, 50, 2, "x"), Ok(()));
        let fill = Formatting::Change(FormatChange::Fill(Some(sg_calc::style::Color::rgb(
            0xFF0000,
        ))));
        run(
            &mut wb,
            &mut h,
            FormatCells::new(0, vec![CellRange::rows(4, 4)], fill),
        );
        run(
            &mut wb,
            &mut h,
            FormatCells::new(
                0,
                vec![CellRange::cols(2, 3)],
                Formatting::Change(FormatChange::Bold(true)),
            ),
        );
        assert!(bold(&wb, 1_000_000, 3), "the column's format");
        assert!(bold(&wb, 50, 2), "a cell that existed");
        assert!(bold(&wb, 4, 2), "where the column crosses a formatted row");
        let look = wb.engine().style_look(wb.engine().style_index(0, 4, 2));
        assert_eq!(look.fill, Some(0xFF0000), "and keeps the row's fill");
        assert!(!bold(&wb, 4, 5));
        undo(&mut wb, &mut h);
        assert!(!bold(&wb, 4, 2) && !bold(&wb, 9, 2) && !bold(&wb, 50, 2));
        assert_eq!(wb.engine().column_formats(0), vec![]);
        undo(&mut wb, &mut h);
        assert_eq!(wb.engine().row_formats(0), vec![]);
    }

    #[test]
    fn border_presets_go_by_place() {
        let mut wb = wb();
        let mut h = History::new();
        run(
            &mut wb,
            &mut h,
            FormatCells::new(
                0,
                vec![block(2, 2, 4, 4)],
                Formatting::Borders(BorderPreset::ThickOutside),
            ),
        );
        let edges = |wb: &Workbook, r, c| {
            wb.engine()
                .style_look(wb.engine().style_index(0, r, c))
                .edges
        };
        let wb_ref = &wb;
        let edges_now = |r, c| edges(wb_ref, r, c);
        assert_eq!(edges_now(2, 2)[0].0, LineStyle::Thick);
        assert_eq!(edges_now(2, 2)[1].0, LineStyle::Thick);
        assert_eq!(edges_now(2, 2)[2].0, LineStyle::None);
        assert_eq!(edges_now(3, 3), [(LineStyle::None, 0); 5]);
        assert_eq!(edges_now(4, 4)[3].0, LineStyle::Thick);
        run(
            &mut wb,
            &mut h,
            FormatCells::new(
                0,
                vec![block(2, 2, 4, 4)],
                Formatting::Borders(BorderPreset::None),
            ),
        );
        assert_eq!(edges(&wb, 2, 2), [(LineStyle::None, 0); 5]);
    }

    #[test]
    fn the_format_window_changes_several_things_at_once() {
        let mut w = wb();
        let mut h = History::new();
        let line = |style| Some(edge(style));
        let window = Formatting::Cells {
            changes: vec![
                FormatChange::Bold(true),
                FormatChange::NumberFormat("0.0%".to_owned()),
            ],
            borders: BlockBorders {
                left: line(LineStyle::Medium),
                horizontal: line(LineStyle::Hair),
                ..BlockBorders::default()
            },
        };
        let cells = block(2, 2, 4, 3);
        run(&mut w, &mut h, FormatCells::new(0, vec![cells], window));
        let look = |w: &Workbook, r, c| w.engine().style_look(w.engine().style_index(0, r, c));
        let first = look(&w, 2, 2);
        assert!(first.font.bold);
        assert_eq!(first.number_format_code, "0.0%");
        // Left, top, right, bottom.
        assert_eq!(first.edges[0].0, LineStyle::Medium);
        assert_eq!(first.edges[1].0, LineStyle::None);
        assert_eq!(first.edges[3].0, LineStyle::Hair);
        let last = look(&w, 4, 3);
        assert_eq!(last.edges[0].0, LineStyle::None);
        assert_eq!(last.edges[1].0, LineStyle::Hair);
        assert_eq!(last.edges[3].0, LineStyle::None);
        undo(&mut w, &mut h);
        assert!(!bold(&w, 2, 2));
        assert_eq!(look(&w, 2, 2).edges[0].0, LineStyle::None);
    }

    #[test]
    fn the_painter_repeats_the_copied_block() {
        let mut wb = wb();
        let mut h = History::new();
        run(
            &mut wb,
            &mut h,
            FormatCells::new(
                0,
                vec![block(1, 1, 1, 1)],
                Formatting::Change(FormatChange::Bold(true)),
            ),
        );
        let Some(copied) = copy_formats(&wb, 0, &block(1, 1, 2, 1)) else {
            panic!("small blocks copy");
        };
        run(
            &mut wb,
            &mut h,
            FormatCells::new(0, vec![block(1, 3, 4, 3)], copied),
        );
        assert!(bold(&wb, 1, 3) && !bold(&wb, 2, 3) && bold(&wb, 3, 3) && !bold(&wb, 4, 3));
    }

    #[test]
    fn merging_keeps_the_top_left_value() {
        let mut wb = wb();
        let mut h = History::new();
        assert_eq!(wb.set_input(0, 1, 1, "a"), Ok(()));
        assert_eq!(wb.set_input(0, 1, 2, "b"), Ok(()));
        let ranges = vec![block(1, 1, 2, 3)];
        assert_eq!(
            merge_loses_values(&wb, 0, &ranges, MergeKind::Center),
            Ok(true)
        );
        run(
            &mut wb,
            &mut h,
            MergeCells::new(0, ranges.clone(), MergeKind::Center),
        );
        assert_eq!(wb.engine().merged_areas(0), vec![area(&ranges[0])]);
        assert_eq!(wb.engine().display_value(0, 1, 2), Ok(String::new()));
        let look = wb.engine().style_look(wb.engine().style_index(0, 2, 3));
        assert_eq!(look.alignment.horizontal, HAlign::Center);
        undo(&mut wb, &mut h);
        assert_eq!(wb.engine().merged_areas(0), vec![]);
        assert_eq!(wb.engine().display_value(0, 1, 2), Ok("b".to_owned()));
        assert_eq!(wb.engine().style_index(0, 2, 3), 0);

        run(
            &mut wb,
            &mut h,
            MergeCells::new(0, ranges.clone(), MergeKind::Across),
        );
        assert_eq!(wb.engine().merged_areas(0).len(), 2);
        run(
            &mut wb,
            &mut h,
            UnmergeCells::new(0, vec![block(2, 2, 2, 2)]),
        );
        assert_eq!(wb.engine().merged_areas(0).len(), 1);
        undo(&mut wb, &mut h);
        assert_eq!(wb.engine().merged_areas(0).len(), 2);
    }

    #[test]
    fn decimals_go_up_and_down_like_excel() {
        assert_eq!(more_decimals("General", "1.5"), "0.00");
        assert_eq!(more_decimals("General", "12"), "0.0");
        assert_eq!(fewer_decimals("General", "1.25"), "0.0");
        assert_eq!(more_decimals("0", ""), "0.0");
        assert_eq!(more_decimals("#,##0.00", ""), "#,##0.000");
        assert_eq!(fewer_decimals("0.0%", ""), "0%");
        assert_eq!(
            more_decimals(codes::COMMA, ""),
            "_(* #,##0.000_);_(* \\(#,##0.000\\);_(* \"-\"???_);_(@_)"
        );
        assert_eq!(
            more_decimals("\"$\"#,##0_);[Red](\"$\"#,##0)", ""),
            "\"$\"#,##0.0_);[Red](\"$\"#,##0.0)"
        );
        assert_eq!(more_decimals("m/d/yyyy", ""), "m/d/yyyy");
        assert_eq!(more_decimals("0.00E+00", ""), "0.000E+00");
    }
}
