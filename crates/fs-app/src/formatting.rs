//! The Home tab's formatting on top of [`GridModel`]: what the toolbar's
//! buttons and Excel's format shortcuts do to the selection. Plain Rust,
//! tested without a window.

use fs_calc::style::{FormatChange, HAlign, Underline, VAlign};
use fs_core::format::{
    self, BlockBorders, BorderPreset, Formatting, MergeCells, MergeKind, UnmergeCells, codes,
    copy_formats, merge_loses_values,
};
use fs_core::{CellRange, CellRef};

use crate::editing::Alert;
use crate::model::GridModel;

/// The most indent Excel allows.
pub const MAX_INDENT: u32 = 250;

/// A formatting button or shortcut.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatAction {
    /// The same change on every selected cell.
    Set(FormatChange),
    Borders(BorderPreset),
    /// The Format Cells window's OK.
    Cells {
        changes: Vec<FormatChange>,
        borders: BlockBorders,
    },
    /// On or off by the active cell, as Excel's toggle buttons.
    Bold,
    Italic,
    Underline(Underline),
    Strike,
    Wrap,
    /// Left, Center, Right: back to General when the active cell already
    /// has it.
    Align(HAlign),
    VAlign(VAlign),
    /// Increase (+1) or Decrease (-1) Indent.
    Indent(i32),
    /// Increase (true) or Decrease Decimal.
    Decimals(bool),
    /// A cell style by name.
    Style(String),
    /// Merge & Center (unmerges when the active cell is merged), Merge
    /// Across, Merge Cells.
    Merge(MergeKind),
    /// The user said OK to losing values.
    MergeConfirmed(MergeKind),
    Unmerge,
    /// The format painter takes the selection's formats; `keep`
    /// (double-click) paints until Escape.
    PainterStart {
        keep: bool,
    },
    PainterCancel,
}

/// The format painter, armed.
#[derive(Debug, Clone, PartialEq)]
pub struct Painter {
    pub formatting: Formatting,
    pub keep: bool,
}

impl GridModel {
    /// Runs a formatting action. Ignored while a cell is edited (Excel
    /// formats the edited text; we have no rich text yet).
    pub fn format_action(&mut self, action: FormatAction) {
        if self.editor.is_some() {
            return;
        }
        let look = self.active_look();
        let set = |c| Some(Formatting::Change(c));
        let formatting = match action {
            FormatAction::Set(change) => set(change),
            FormatAction::Borders(preset) => Some(Formatting::Borders(preset)),
            FormatAction::Cells { changes, borders } => (!changes.is_empty()
                || !borders.is_empty())
            .then_some(Formatting::Cells { changes, borders }),
            FormatAction::Bold => set(FormatChange::Bold(!look.font.bold)),
            FormatAction::Italic => set(FormatChange::Italic(!look.font.italic)),
            FormatAction::Underline(kind) => {
                set(FormatChange::Underline(if look.font.underline == kind {
                    Underline::None
                } else {
                    kind
                }))
            }
            FormatAction::Strike => set(FormatChange::Strike(!look.font.strike)),
            FormatAction::Wrap => set(FormatChange::Wrap(!look.alignment.wrap)),
            FormatAction::Align(h) => {
                set(FormatChange::HAlign(if look.alignment.horizontal == h {
                    HAlign::General
                } else {
                    h
                }))
            }
            FormatAction::VAlign(v) => set(FormatChange::VAlign(v)),
            FormatAction::Indent(step) => {
                let indent = look
                    .alignment
                    .indent
                    .saturating_add_signed(step)
                    .min(MAX_INDENT);
                if indent == look.alignment.indent {
                    None
                } else {
                    // Excel aligns General and Center text left to indent it.
                    if !matches!(
                        look.alignment.horizontal,
                        HAlign::Left | HAlign::Right | HAlign::Distributed
                    ) {
                        self.format(Formatting::Change(FormatChange::HAlign(HAlign::Left)));
                    }
                    set(FormatChange::Indent(indent))
                }
            }
            FormatAction::Decimals(more) => {
                let a = self.selection.active();
                let shown = self
                    .workbook
                    .engine()
                    .display_value(self.sheet, a.row, a.col)
                    .unwrap_or_default();
                let code = &look.number_format_code;
                let new = if more {
                    format::more_decimals(code, &shown)
                } else {
                    format::fewer_decimals(code, &shown)
                };
                (new != *code).then_some(Formatting::Change(FormatChange::NumberFormat(new)))
            }
            FormatAction::Style(name) => match self.workbook.engine_mut().named_style(&name) {
                Some(change) => set(change),
                None => {
                    self.message = Some(format!("There is no cell style named {name}."));
                    None
                }
            },
            FormatAction::Merge(kind) => {
                self.merge(kind, false);
                None
            }
            FormatAction::MergeConfirmed(kind) => {
                self.merge(kind, true);
                None
            }
            FormatAction::Unmerge => {
                self.run(Box::new(UnmergeCells::new(
                    self.sheet,
                    self.selection.ranges().to_vec(),
                )));
                None
            }
            FormatAction::PainterStart { keep } => {
                self.start_painter(keep);
                None
            }
            FormatAction::PainterCancel => {
                self.painter = None;
                None
            }
        };
        if let Some(f) = formatting {
            self.format(f);
        }
    }

    /// Merge & Center toggles: a selection inside a merge comes apart.
    fn merge(&mut self, kind: MergeKind, confirmed: bool) {
        let ranges = self.selection.ranges().to_vec();
        if kind == MergeKind::Center && !confirmed {
            let a = self.selection.active();
            if self
                .workbook
                .merges(self.sheet)
                .iter()
                .any(|m| m.contains(a))
            {
                self.run(Box::new(UnmergeCells::new(self.sheet, ranges)));
                return;
            }
        }
        if !confirmed {
            match merge_loses_values(&self.workbook, self.sheet, &ranges, kind) {
                Ok(true) => {
                    self.alerts.push_back(Alert::MergeLosesValues(kind));
                    return;
                }
                Ok(false) => {}
                Err(err) => {
                    self.message = Some(format!("Merge failed: {err}"));
                    return;
                }
            }
        }
        self.run(Box::new(MergeCells::new(self.sheet, ranges, kind)));
        let merges = self.workbook.merges(self.sheet);
        self.selection.fit_merges(&merges);
    }

    /// The painter copies the last selected block's formats.
    fn start_painter(&mut self, keep: bool) {
        let range = self.selection.last();
        match copy_formats(&self.workbook, self.sheet, &range) {
            Some(formatting) => self.painter = Some(Painter { formatting, keep }),
            None => {
                self.message =
                    Some("The format painter copies at most 1,000,000 cells.".to_owned());
            }
        }
    }

    /// After a selection drag ends: the armed painter paints it.
    pub(crate) fn paint_selection(&mut self) {
        let Some(painter) = self.painter.clone() else {
            return;
        };
        if !painter.keep {
            self.painter = None;
        }
        // The copied block repeats over a bigger target, or fills a single
        // cell's block of its size, as in Excel.
        if let Formatting::Paste { rows, cols, .. } = &painter.formatting {
            let last = self.selection.last();
            if last.is_single_cell() {
                let a = self.selection.active();
                let to = CellRef {
                    row: (a.row + rows - 1).min(fs_calc::MAX_ROWS),
                    col: (a.col + cols - 1).min(fs_calc::MAX_COLS),
                };
                self.selection.select_cell(a);
                self.selection.extend_to(to);
            }
        }
        self.format(painter.formatting);
    }

    /// Whether the format painter is armed (the toolbar shows it pressed).
    pub fn painting(&self) -> bool {
        self.painter.is_some()
    }

    /// The selection as one block, for tests and the merge warning.
    pub fn selected_ranges(&self) -> Vec<CellRange> {
        self.selection.ranges().to_vec()
    }
}

/// Excel's number format shortcuts (Ctrl+Shift+~ ! # $ % @ ^).
pub fn shortcut_code(key: char) -> Option<&'static str> {
    Some(match key {
        '~' => codes::GENERAL,
        '!' => codes::NUMBER_GROUPED,
        '#' => codes::DATE_SHORTCUT,
        '$' => codes::CURRENCY_SHORTCUT,
        '%' => codes::PERCENT,
        '@' => codes::TIME_SHORTCUT,
        '^' => codes::SCIENTIFIC,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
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

    #[test]
    fn toggles_follow_the_active_cell() {
        let mut m = model(&[(1, 1, "a"), (1, 2, "b")]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(1, 2));
        m.format_action(FormatAction::Bold);
        assert!(m.active_look().font.bold);
        m.selection.select_cell(c(1, 2));
        assert!(m.active_look().font.bold);
        m.format_action(FormatAction::Bold);
        assert!(!m.active_look().font.bold);
        m.format_action(FormatAction::Align(HAlign::Center));
        assert_eq!(m.active_look().alignment.horizontal, HAlign::Center);
        m.format_action(FormatAction::Align(HAlign::Center));
        assert_eq!(m.active_look().alignment.horizontal, HAlign::General);
    }

    #[test]
    fn all_then_thick_outside_borders_keep_the_inner_lines() {
        let mut m = model(&[(5, 3, "Fill"), (6, 3, "12.5")]);
        m.selection.select_cell(c(5, 3));
        m.selection.extend_to(c(7, 5));
        m.format_action(FormatAction::VAlign(VAlign::Center));
        m.undo();
        m.format_action(FormatAction::Set(FormatChange::Fill(Some(
            fs_calc::style::Color::Argb(0xFFFF_FF00),
        ))));
        m.format_action(FormatAction::Borders(BorderPreset::All));
        m.format_action(FormatAction::Borders(BorderPreset::ThickOutside));
        let scene = m.scene();
        let mut lines = Vec::new();
        for item in &scene.items {
            if let fs_render::scene::Item::Strokes {
                width, segments, ..
            } = item
            {
                for s in segments {
                    lines.push((*width, *s));
                }
            }
        }
        // Inner horizontal lines: between rows 5 and 6, and 6 and 7.
        let horizontal: Vec<_> = lines.iter().filter(|(_, s)| s[1] == s[3]).collect();
        assert_eq!(horizontal.len(), 4, "{lines:?}");
        // On a fill, automatic lines stay black in dark appearance too.
        let roles: Vec<_> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                fs_render::scene::Item::Strokes { role, .. } => Some(*role),
                _ => None,
            })
            .collect();
        assert!(
            roles.iter().all(|r| *r == fs_render::scene::Role::Rgb(0)),
            "{roles:?}"
        );
    }

    #[test]
    fn number_formats_widen_default_columns_like_excel() {
        // Found on screen: "$" on 1234.5 showed ####.
        let mut m = model(&[(1, 1, "1234.5"), (1, 2, "1234.5")]);
        let default = m.layout.cols.size(1);
        // Column B was sized by hand: it keeps its width (and shows ####).
        m.selection.select_cell(c(1, 2));
        m.autofit_cols(2);
        let b = m.layout.cols.size(2);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(1, 2));
        m.format_action(FormatAction::Set(FormatChange::NumberFormat(
            codes::ACCOUNTING.to_owned(),
        )));
        assert!(m.layout.cols.size(1) > default);
        assert_eq!(m.layout.cols.size(2), b);
        let shown: Vec<String> = m
            .scene()
            .items
            .iter()
            .filter_map(|i| match i {
                fs_render::scene::Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(shown.iter().any(|t| t.contains("1,234.50")), "{shown:?}");
        // One undo takes back the format and the width.
        m.undo();
        assert_eq!(m.layout.cols.size(1), default);
        assert_eq!(m.active_look().number_format_code, "General");
    }

    #[test]
    fn decimals_and_number_shortcuts() {
        let mut m = model(&[(1, 1, "1.5")]);
        m.selection.select_cell(c(1, 1));
        m.format_action(FormatAction::Decimals(true));
        assert_eq!(m.active_look().number_format_code, "0.00");
        m.format_action(FormatAction::Set(FormatChange::NumberFormat(
            shortcut_code('%').unwrap_or_default().to_owned(),
        )));
        assert_eq!(m.active_look().number_format_code, "0%");
        assert_eq!(
            m.workbook.engine().display_value(0, 1, 1).as_deref(),
            Ok("150%")
        );
    }

    #[test]
    fn merging_asks_before_dropping_values() {
        let mut m = model(&[(1, 1, "keep"), (1, 2, "lose")]);
        m.selection.select_cell(c(1, 1));
        m.selection.extend_to(c(1, 3));
        m.format_action(FormatAction::Merge(MergeKind::Center));
        assert_eq!(
            m.alerts.pop_front(),
            Some(Alert::MergeLosesValues(MergeKind::Center))
        );
        assert!(m.workbook.merges(0).is_empty());
        m.input(Input::Format(FormatAction::MergeConfirmed(
            MergeKind::Center,
        )));
        while let Some(job) = m.take_job() {
            m.finish_recalc(job.run());
        }
        assert_eq!(
            m.workbook.engine().display_value(0, 1, 2).as_deref(),
            Ok("")
        );
        assert_eq!(m.workbook.merges(0).len(), 1);
        assert_eq!(m.active_look().alignment.horizontal, HAlign::Center);
        // Merge & Center again takes it apart.
        m.format_action(FormatAction::Merge(MergeKind::Center));
        assert!(m.workbook.merges(0).is_empty());
    }

    #[test]
    fn the_painter_paints_the_next_selection_once() {
        let mut m = model(&[(1, 1, "x")]);
        m.selection.select_cell(c(1, 1));
        m.format_action(FormatAction::Italic);
        m.format_action(FormatAction::PainterStart { keep: false });
        assert!(m.painting());
        m.selection.select_cell(c(3, 3));
        m.paint_selection();
        assert!(!m.painting());
        assert!(m.active_look().font.italic);
        m.selection.select_cell(c(4, 4));
        m.paint_selection();
        assert!(!m.active_look().font.italic);
    }
}
