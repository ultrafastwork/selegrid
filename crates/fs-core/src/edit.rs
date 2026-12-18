//! The cell editor: the text being typed into a cell and Excel's modes for
//! it.
//!
//! * **Enter**: started by typing on the grid. Arrow keys commit and move,
//!   or, in a formula where a reference can go, start pointing.
//! * **Edit**: started by F2, a double-click or a click in the formula bar.
//!   Arrow keys move the caret.
//! * **Point**: arrow keys or clicks on the grid write a reference into the
//!   formula at the caret; the next one replaces it. Typing ends pointing.
//!
//! Positions are character offsets (not bytes, not UTF-16 units).

use fs_calc::{CellArea, cycle_reference, formula_references};

use crate::CellRef;
use crate::selection::{CellRange, offset};

/// The editor's mode, as the status bar names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Enter,
    Edit,
    Point,
}

impl EditMode {
    /// The status bar's word for it.
    pub fn label(self) -> &'static str {
        match self {
            EditMode::Enter => "Enter",
            EditMode::Edit => "Edit",
            EditMode::Point => "Point",
        }
    }
}

/// The reference being pointed: where it is written and what it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointed {
    /// Its characters in the text, end exclusive.
    pub start: usize,
    pub end: usize,
    /// The fixed corner and the moving one.
    pub anchor: CellRef,
    pub focus: CellRef,
}

impl Pointed {
    pub fn range(&self) -> CellRange {
        CellRange::from_corners(self.anchor, self.focus)
    }
}

/// A cell being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellEditor {
    cell: CellRef,
    text: String,
    /// Selection: the fixed end and the caret, in characters.
    anchor: usize,
    caret: usize,
    /// Enter or Edit: what pointing returns to.
    base: EditMode,
    point: Option<Pointed>,
    in_formula_bar: bool,
}

impl CellEditor {
    /// Typing on the grid: `text` replaces the cell's content (Enter mode).
    pub fn typing(cell: CellRef, text: &str) -> Self {
        Self::new(cell, text, EditMode::Enter, false)
    }

    /// F2, a double-click (`in_formula_bar` false) or a click in the
    /// formula bar: edits the cell's content with the caret at its end.
    pub fn editing(cell: CellRef, content: &str, in_formula_bar: bool) -> Self {
        Self::new(cell, content, EditMode::Edit, in_formula_bar)
    }

    fn new(cell: CellRef, text: &str, base: EditMode, in_formula_bar: bool) -> Self {
        let end = text.chars().count();
        Self {
            cell,
            text: text.to_owned(),
            anchor: end,
            caret: end,
            base,
            point: None,
            in_formula_bar,
        }
    }

    pub fn cell(&self) -> CellRef {
        self.cell
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The selection as (fixed end, caret).
    pub fn selection(&self) -> (usize, usize) {
        (self.anchor, self.caret)
    }

    /// The selection as (start, end), start first.
    fn span(&self) -> (usize, usize) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }

    pub fn mode(&self) -> EditMode {
        if self.point.is_some() {
            EditMode::Point
        } else {
            self.base
        }
    }

    pub fn pointed(&self) -> Option<Pointed> {
        self.point
    }

    /// The user is typing in the formula bar, not in the cell.
    pub fn in_formula_bar(&self) -> bool {
        self.in_formula_bar
    }

    /// A click in the formula bar (true) or in the in-cell editor: Excel
    /// switches to Edit mode.
    pub fn focus_moved(&mut self, in_formula_bar: bool) {
        self.in_formula_bar = in_formula_bar;
        self.base = EditMode::Edit;
        self.point = None;
    }

    /// F2 while editing: switches between Enter and Edit modes.
    pub fn toggle_mode(&mut self) {
        self.point = None;
        self.base = match self.base {
            EditMode::Edit => EditMode::Enter,
            _ => EditMode::Edit,
        };
    }

    pub fn is_formula(&self) -> bool {
        self.text.starts_with('=')
    }

    /// The text box changed (typing, paste, cut): takes its text and
    /// selection. Ends pointing.
    pub fn text_changed(&mut self, text: &str, anchor: usize, caret: usize) {
        if text != self.text {
            self.text = text.to_owned();
            self.point = None;
        }
        self.select(anchor, caret);
    }

    /// The text box's selection changed.
    pub fn selection_changed(&mut self, anchor: usize, caret: usize) {
        self.select(anchor, caret);
    }

    fn select(&mut self, anchor: usize, caret: usize) {
        let len = self.text.chars().count();
        self.anchor = anchor.min(len);
        self.caret = caret.min(len);
    }

    /// Replaces the selection with `s` (Alt+Enter, and typing that reaches
    /// the editor some other way), caret after it. Ends pointing.
    pub fn insert(&mut self, s: &str) {
        let (start, end) = self.span();
        self.replace(start, end, s);
        self.point = None;
        let caret = start + s.chars().count();
        self.anchor = caret;
        self.caret = caret;
    }

    fn replace(&mut self, start: usize, end: usize, s: &str) {
        let from = byte_at(&self.text, start);
        let to = byte_at(&self.text, end);
        self.text.replace_range(from..to, s);
    }

    /// Whether a click on the grid would write a reference (pointing, or a
    /// formula with the caret where a reference can go).
    pub fn can_point(&self) -> bool {
        if self.point.is_some() {
            return true;
        }
        let (start, end) = self.span();
        self.is_formula() && start == end && takes_reference(&self.text, start)
    }

    /// Whether arrow keys point instead of moving the caret or committing:
    /// in Enter mode (or already pointing) where a reference can go.
    pub fn arrows_point(&self) -> bool {
        self.point.is_some() || (self.base == EditMode::Enter && self.can_point())
    }

    /// Writes a reference to the block from `anchor` to `focus` (a click or
    /// a drag on the grid), replacing the one being pointed, if any.
    pub fn point_to(&mut self, anchor: CellRef, focus: CellRef) {
        let range = CellRange::from_corners(anchor, focus);
        let name = if range.is_single_cell() {
            anchor.to_string()
        } else {
            format!(
                "{}:{}",
                CellRef {
                    row: range.top,
                    col: range.left
                },
                CellRef {
                    row: range.bottom,
                    col: range.right
                }
            )
        };
        let (start, end) = match self.point {
            Some(p) => (p.start, p.end),
            None => self.span(),
        };
        self.replace(start, end, &name);
        let end = start + name.chars().count();
        self.point = Some(Pointed {
            start,
            end,
            anchor,
            focus,
        });
        self.anchor = end;
        self.caret = end;
    }

    /// An arrow key while pointing (`extend`: with Shift): moves the
    /// pointed reference, or grows it. The first one starts from the cell
    /// being edited.
    pub fn point_by(&mut self, rows: i64, cols: i64, extend: bool) {
        let (anchor, focus) = match self.point {
            Some(p) => (p.anchor, p.focus),
            None => (self.cell, self.cell),
        };
        if extend {
            self.point_to(anchor, offset(focus, rows, cols));
        } else {
            let to = offset(focus, rows, cols);
            self.point_to(to, to);
        }
    }

    /// F4: cycles the references at the caret through `$` forms.
    pub fn cycle_reference(&mut self) {
        if !self.is_formula() {
            return;
        }
        let (start, end) = self.span();
        let (text, new_start, new_end) = cycle_reference(&self.text, start, end);
        if text == self.text {
            return;
        }
        let grew = text.chars().count() as i64 - self.text.chars().count() as i64;
        self.text = text;
        if let Some(p) = &mut self.point {
            // The pointed reference is the one at the caret: it grew.
            p.end = usize::try_from(p.end as i64 + grew).unwrap_or(p.start);
        }
        if start == end {
            self.anchor = new_end;
            self.caret = new_end;
        } else {
            self.anchor = new_start;
            self.caret = new_end;
        }
    }

    /// What to put in the cell: the text, with the closing parentheses a
    /// formula is missing added, as Excel does.
    pub fn input(&self) -> String {
        if !self.is_formula() {
            return self.text.clone();
        }
        let mut open = 0usize;
        let mut in_string = false;
        for c in self.text.chars() {
            match c {
                '"' => in_string = !in_string,
                '(' if !in_string => open += 1,
                ')' if !in_string => open = open.saturating_sub(1),
                _ => {}
            }
        }
        let mut input = self.text.clone();
        if !in_string {
            input.extend(std::iter::repeat_n(')', open));
        }
        input
    }

    /// The references in the formula on this sheet, each with its color
    /// (an index into the editor's color list; the same reference written
    /// twice keeps its color), for outlining on the grid.
    pub fn references(&self) -> Vec<(CellRange, usize)> {
        let mut seen: Vec<CellArea> = Vec::new();
        let mut refs = Vec::new();
        for r in formula_references(&self.text) {
            if r.sheet.is_some() {
                continue;
            }
            let color = match seen.iter().position(|a| *a == r.area) {
                Some(i) => i,
                None => {
                    seen.push(r.area);
                    seen.len() - 1
                }
            };
            let range = CellRange {
                top: r.area.top,
                left: r.area.left,
                bottom: r.area.bottom,
                right: r.area.right,
            };
            refs.push((range, color));
        }
        refs
    }
}

/// The byte offset of character `n` of `s` (its length past the end).
fn byte_at(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map_or(s.len(), |(i, _)| i)
}

/// Whether a reference can be written at character `at` of a formula:
/// after `=`, an operator, `(` or `,`, and before the end, an operator, `)`
/// or `,`; not inside a string.
fn takes_reference(formula: &str, at: usize) -> bool {
    let chars: Vec<char> = formula.chars().collect();
    let at = at.min(chars.len());
    let quotes = chars[..at].iter().filter(|&&c| c == '"').count();
    if quotes % 2 == 1 {
        return false;
    }
    let before = chars[..at].iter().rev().find(|c| !c.is_whitespace());
    let after = chars[at..].iter().find(|c| !c.is_whitespace());
    let operators = ['+', '-', '*', '/', '^', '&', '<', '>', '='];
    let before_ok = matches!(before, Some(c) if operators.contains(c) || *c == '(' || *c == ',');
    let after_ok = match after {
        None => true,
        Some(c) => operators.contains(c) || *c == ')' || *c == ',',
    };
    before_ok && after_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    #[test]
    fn typing_and_editing_start_with_the_caret_at_the_end() {
        let e = CellEditor::typing(c(1, 1), "5");
        assert_eq!(e.mode(), EditMode::Enter);
        assert_eq!(e.selection(), (1, 1));
        let e = CellEditor::editing(c(1, 1), "héllo", false);
        assert_eq!(e.mode(), EditMode::Edit);
        assert_eq!(e.selection(), (5, 5), "characters, not bytes");
        assert_eq!(e.input(), "héllo");
    }

    #[test]
    fn where_references_go() {
        for (text, at, ok) in [
            ("=", 1, true),
            ("=A1+", 4, true),
            ("=SUM(", 5, true),
            ("=SUM(A1, ", 9, true),
            ("=SUM()", 5, true),
            ("=A1", 3, false),
            ("=1", 2, false),
            ("=\"a+", 4, false),
            ("=\"a\"&", 5, true),
            ("=+A1", 1, true),
            ("=A1+", 2, false),
            ("=(B2", 2, false),
            ("abc", 3, false),
        ] {
            let mut e = CellEditor::typing(c(1, 1), text);
            e.selection_changed(at, at);
            assert_eq!(e.can_point(), ok, "{text:?} at {at}");
        }
    }

    #[test]
    fn arrows_point_in_enter_mode_only() {
        let e = CellEditor::typing(c(5, 5), "=");
        assert!(e.arrows_point());
        let e = CellEditor::editing(c(5, 5), "=", false);
        assert!(!e.arrows_point());
        assert!(e.can_point(), "a click still points in Edit mode");
        let mut e = CellEditor::editing(c(5, 5), "=", false);
        e.toggle_mode();
        assert!(e.arrows_point());
    }

    #[test]
    fn pointing_with_keys() {
        let mut e = CellEditor::typing(c(3, 2), "=");
        e.point_by(1, 0, false);
        assert_eq!(e.text(), "=B4");
        assert_eq!(e.mode(), EditMode::Point);
        e.point_by(0, 1, false);
        assert_eq!(e.text(), "=C4");
        e.point_by(2, 1, true);
        assert_eq!(e.text(), "=C4:D6");
        assert_eq!(
            e.pointed().map(|p| p.range()),
            Some(CellRange::from_corners(c(4, 3), c(6, 4)))
        );
        e.point_by(-5, -5, true);
        assert_eq!(e.text(), "=A1:C4", "flips around the anchor, clamped");
        assert_eq!(e.selection(), (6, 6));
        // Typing an operator ends pointing; the next arrow starts again
        // from the edited cell.
        e.text_changed("=A1:C4+", 7, 7);
        assert_eq!(e.mode(), EditMode::Enter);
        e.point_by(-1, 0, false);
        assert_eq!(e.text(), "=A1:C4+B2");
    }

    #[test]
    fn pointing_with_the_mouse_replaces_inside_the_formula() {
        let mut e = CellEditor::typing(c(1, 1), "=SUM()*2");
        e.selection_changed(5, 5);
        assert!(e.can_point());
        e.point_to(c(2, 2), c(2, 2));
        assert_eq!(e.text(), "=SUM(B2)*2");
        e.point_to(c(2, 2), c(9, 3));
        assert_eq!(e.text(), "=SUM(B2:C9)*2");
        assert_eq!(e.selection(), (10, 10));
        assert_eq!(e.input(), "=SUM(B2:C9)*2");
    }

    #[test]
    fn f4_cycles_and_keeps_pointing() {
        let mut e = CellEditor::typing(c(1, 1), "=");
        e.point_by(1, 0, false);
        e.cycle_reference();
        assert_eq!(e.text(), "=$A$2");
        assert_eq!(e.selection(), (5, 5));
        assert_eq!(e.pointed().map(|p| (p.start, p.end)), Some((1, 5)));
        e.point_by(1, 0, false);
        assert_eq!(e.text(), "=A3", "a new reference is relative again");
        let mut plain = CellEditor::typing(c(1, 1), "abc");
        plain.cycle_reference();
        assert_eq!(plain.text(), "abc");
    }

    #[test]
    fn closes_parentheses_on_commit() {
        let e = CellEditor::typing(c(1, 1), "=SUM(A1,MAX(B1");
        assert_eq!(e.input(), "=SUM(A1,MAX(B1))");
        let e = CellEditor::typing(c(1, 1), "=\"(\"&(1");
        assert_eq!(e.input(), "=\"(\"&(1)");
        let e = CellEditor::typing(c(1, 1), "(not a formula");
        assert_eq!(e.input(), "(not a formula");
    }

    #[test]
    fn alt_enter_inserts_a_line_break() {
        let mut e = CellEditor::typing(c(1, 1), "ab");
        e.selection_changed(1, 1);
        e.insert("\n");
        assert_eq!(e.text(), "a\nb");
        assert_eq!(e.selection(), (2, 2));
    }

    #[test]
    fn references_get_colors() {
        let e = CellEditor::typing(c(1, 1), "=A1+B2:C3*A1+Sheet2!D4+$B$2:C3");
        let refs = e.references();
        let b2c3 = CellRange::from_corners(c(2, 2), c(3, 3));
        assert_eq!(
            refs,
            vec![
                (CellRange::cell(c(1, 1)), 0),
                (b2c3, 1),
                (CellRange::cell(c(1, 1)), 0),
                (b2c3, 1),
            ]
        );
    }

    #[test]
    fn focus_moves_switch_to_edit_mode() {
        let mut e = CellEditor::typing(c(1, 1), "=");
        e.point_by(1, 0, false);
        e.focus_moved(true);
        assert!(e.in_formula_bar());
        assert_eq!(e.mode(), EditMode::Edit);
    }
}
