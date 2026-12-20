//! The Page Layout tab's commands on [`GridModel`], and what the Page Setup
//! window holds. Plain Rust, tested without a window.

use std::sync::Arc;

use fs_calc::page::{Margins, PageSetup, SCALE_RANGE};
use fs_calc::{Axis, MAX_COLS, MAX_ROWS, column_letters};
use fs_core::rules::SetPageSetup;

use crate::data::Dialog;
use crate::model::GridModel;
use crate::printing::heads;
use crate::rules::{applies_text, parse_applies};

/// What an edit is called in Undo.
const LABEL: &str = "Page Setup";

/// The most pages "Fit to" takes.
const MOST_PAGES: u32 = 32_767;

/// The pages of the Page Setup window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Page,
    Margins,
    HeadFoot,
    Sheet,
}

/// A Page Layout command, for the active sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum PageAction {
    /// Opens the Page Setup window.
    Open(Part),
    /// The window's OK.
    Apply(Box<PageDraft>),
    Margins(Margins),
    Landscape(bool),
    Paper(u32),
    /// The print area is what is selected; or it goes into it.
    SetArea,
    AddArea,
    ClearArea,
    /// Above and left of the active cell.
    InsertBreak,
    RemoveBreak,
    ResetBreaks,
    /// Pages wide, and tall; 0: as many as it takes.
    FitWide(u32),
    FitTall(u32),
    /// Percent.
    Scale(u32),
    /// No scaling, one page, one page wide, one page tall.
    Fit(Option<(u32, u32)>),
    Gridlines,
    Headings,
}

/// Which pages a header and footer are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadKind {
    Usual,
    Even,
    First,
}

/// A sheet's page breaks as they were after a change: the workbook, the
/// sheet and the change, then rows and columns.
pub(crate) type PageMarks = ((u64, u32, u64), [Arc<[u32]>; 2]);

/// A header's or footer's left, middle and right part, as shown.
pub type Parts = [String; 3];

/// What the Page Setup window holds: numbers and cells as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct PageDraft {
    pub sheet: u32,
    pub part: Part,
    /// What is picked, not typed.
    pub setup: PageSetup,
    pub scale: String,
    pub wide: String,
    pub tall: String,
    /// "Auto", or a number.
    pub first_page: String,
    /// Left, right, top, bottom, header, footer, in inches.
    pub margins: [String; 6],
    pub area: String,
    pub title_rows: String,
    pub title_cols: String,
    /// The header and the footer of the usual, the even and the first pages.
    pub heads: [[Parts; 2]; 3],
    pub own_even: bool,
    pub own_first: bool,
}

/// A number as typed: no more digits than needed.
fn shown(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    format!("{rounded}")
}

fn pages(n: u32) -> String {
    if n == 0 { String::new() } else { n.to_string() }
}

/// Print titles as Excel shows them: `$1:$2`, `$A:$B`.
fn rows_text(lines: Option<(u32, u32)>) -> String {
    lines.map_or_else(String::new, |(a, b)| format!("${a}:${b}"))
}

fn cols_text(lines: Option<(u32, u32)>) -> String {
    let name = column_letters;
    lines.map_or_else(String::new, |(a, b)| format!("${}:${}", name(a), name(b)))
}

/// The rows or columns typed for the titles. Cells stand for their rows or
/// columns.
fn titles(text: &str, axis: Axis) -> Result<Option<(u32, u32)>, String> {
    let wrong = || {
        "The reference for the print titles isn't valid: type it as $1:$2 (rows) or $A:$B (columns).".to_owned()
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let areas = parse_applies(text).ok_or_else(wrong)?;
    let [a] = areas[..] else { return Err(wrong()) };
    let (whole_rows, whole_cols) = (
        a.left == 1 && a.right == MAX_COLS,
        a.top == 1 && a.bottom == MAX_ROWS,
    );
    match axis {
        Axis::Rows if !whole_cols => Ok(Some((a.top, a.bottom))),
        Axis::Cols if !whole_rows => Ok(Some((a.left, a.right))),
        _ => Err(wrong()),
    }
}

impl PageDraft {
    pub fn new(sheet: u32, part: Part, setup: PageSetup) -> PageDraft {
        let m = &setup.margins;
        let hf = &setup.head_foot;
        let both = |pair: (&str, &str)| [heads::split(pair.0), heads::split(pair.1)];
        let usual = both((&hf.header, &hf.footer));
        // What isn't set yet starts as the usual one, as in Excel.
        let other = |own: &Option<(String, String)>| {
            own.as_ref()
                .map_or_else(|| usual.clone(), |(h, f)| both((h, f)))
        };
        PageDraft {
            sheet,
            part,
            scale: setup.scale.to_string(),
            wide: pages(setup.fit_wide),
            tall: pages(setup.fit_tall),
            first_page: setup
                .first_page
                .map_or_else(|| "Auto".to_owned(), |n| n.to_string()),
            margins: [m.left, m.right, m.top, m.bottom, m.header, m.footer].map(shown),
            area: if setup.area.is_empty() {
                String::new()
            } else {
                applies_text(&setup.area).trim_start_matches('=').to_owned()
            },
            title_rows: rows_text(setup.title_rows),
            title_cols: cols_text(setup.title_cols),
            heads: [usual.clone(), other(&hf.even), other(&hf.first)],
            own_even: hf.even.is_some(),
            own_first: hf.first.is_some(),
            setup,
        }
    }

    /// The setup it stands for, or what is wrong with it.
    pub fn finish(&self) -> Result<PageSetup, String> {
        let mut page = self.setup.clone();
        let number = |text: &str| text.trim().trim_end_matches(['%', '"']).trim().to_owned();
        let count = |text: &str, what: &str| -> Result<u32, String> {
            let text = number(text);
            if text.is_empty() {
                return Ok(0);
            }
            let n: Option<u32> = text.parse().ok();
            n.filter(|n| *n <= MOST_PAGES)
                .ok_or_else(|| format!("\"Fit to pages {what}\" must be a whole number up to {MOST_PAGES}, or empty for as many as it takes."))
        };
        if page.fit {
            page.fit_wide = count(&self.wide, "wide")?;
            page.fit_tall = count(&self.tall, "tall")?;
        } else {
            let (least, most) = SCALE_RANGE;
            let scale: Option<u32> = number(&self.scale).parse().ok();
            page.scale = scale
                .filter(|s| (least..=most).contains(s))
                .ok_or_else(|| {
                    format!("The scaling must be a whole number between {least} and {most}.")
                })?;
        }
        let first = self.first_page.trim();
        page.first_page = if first.is_empty() || first.eq_ignore_ascii_case("auto") {
            None
        } else {
            let n: Option<i64> = first.parse().ok();
            Some(
                n.filter(|n| (-32_765..=32_767).contains(n))
                    .ok_or("The first page number must be Auto or a whole number.")?,
            )
        };
        let inches = |i: usize| -> Result<f64, String> {
            let text = number(&self.margins[i]).replace(',', ".");
            let v: Option<f64> = text.parse().ok();
            v.filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| "The margins must be numbers, in inches.".to_owned())
        };
        let old = &self.setup.margins;
        // What wasn't touched keeps its digits.
        let keep = |i: usize, was: f64| -> Result<f64, String> {
            if self.margins[i] == shown(was) {
                Ok(was)
            } else {
                inches(i)
            }
        };
        page.margins = Margins {
            left: keep(0, old.left)?,
            right: keep(1, old.right)?,
            top: keep(2, old.top)?,
            bottom: keep(3, old.bottom)?,
            header: keep(4, old.header)?,
            footer: keep(5, old.footer)?,
        };
        check_room(&page)?;
        page.area = if self.area.trim().is_empty() {
            Vec::new()
        } else {
            parse_applies(&self.area)
                .ok_or("The print area isn't valid: type cells such as A1:D20.")?
        };
        page.title_rows = titles(&self.title_rows, Axis::Rows)?;
        page.title_cols = titles(&self.title_cols, Axis::Cols)?;

        let pair = |k: usize, was: (&str, &str)| -> Result<(String, String), String> {
            let [h, f] = &self.heads[k];
            let code = |parts: &Parts, was: &str| {
                if heads::split(was) == *parts {
                    Ok(was.to_owned())
                } else {
                    heads::join(parts)
                }
            };
            Ok((code(h, was.0)?, code(f, was.1)?))
        };
        let hf = &self.setup.head_foot;
        let was = |own: &Option<(String, String)>| own.clone().unwrap_or_default();
        let (even, first) = (was(&hf.even), was(&hf.first));
        (page.head_foot.header, page.head_foot.footer) = pair(0, (&hf.header, &hf.footer))?;
        page.head_foot.even = if self.own_even {
            Some(pair(1, (&even.0, &even.1))?)
        } else {
            None
        };
        page.head_foot.first = if self.own_first {
            Some(pair(2, (&first.0, &first.1))?)
        } else {
            None
        };
        Ok(page)
    }
}

/// Excel's refusal of margins that leave no room on the paper.
fn check_room(page: &PageSetup) -> Result<(), String> {
    let (w, h) = page.paper_size();
    let m = &page.margins;
    let fits = (m.left + m.right) * 72.0 < w && (m.top + m.bottom) * 72.0 < h;
    if fits {
        Ok(())
    } else {
        Err("Margins do not fit page size.".to_owned())
    }
}

/// What Page Setup's Width, Height and Scale show in the ribbon.
#[derive(Debug, Clone, PartialEq)]
pub struct PageState {
    pub paper: u32,
    pub landscape: bool,
    pub margins: Margins,
    /// Pages wide and tall, when they are given; 0: automatic.
    pub fit: (u32, u32),
    pub scale: u32,
    pub gridlines: bool,
    pub headings: bool,
    pub has_area: bool,
    pub has_breaks: bool,
}

impl Default for PageState {
    fn default() -> Self {
        Self::of(&PageSetup::default())
    }
}

impl PageState {
    pub fn of(page: &PageSetup) -> PageState {
        PageState {
            paper: fs_calc::page::paper(page.paper).id,
            landscape: page.landscape,
            margins: page.margins,
            fit: if page.fit {
                (page.fit_wide, page.fit_tall)
            } else {
                (0, 0)
            },
            scale: page.scale,
            gridlines: page.gridlines,
            headings: page.headings,
            has_area: !page.area.is_empty(),
            has_breaks: !(page.row_breaks.is_empty() && page.col_breaks.is_empty()),
        }
    }
}

/// `setup` shrunk to so many pages wide and tall; both automatic: not.
fn fit(setup: &mut PageSetup, (wide, tall): (u32, u32)) {
    setup.fit = (wide, tall) != (0, 0);
    if setup.fit {
        (setup.fit_wide, setup.fit_tall) = (wide, tall);
    }
}

impl GridModel {
    pub(crate) fn page_action(&mut self, action: PageAction) {
        self.message = None;
        if self.editor.is_some() && !self.commit_for_save() {
            return;
        }
        let old = self.workbook.engine().page_setup(self.sheet);
        let mut page = old.clone();
        let state = PageState::of(&old);
        match action {
            PageAction::Open(part) => {
                let draft = PageDraft::new(self.sheet, part, old);
                self.dialog = Some(Dialog::Page(Box::new(draft)));
                return;
            }
            PageAction::Apply(draft) => match draft.finish() {
                Ok(page) => {
                    let before = self.workbook.engine().page_setup(draft.sheet);
                    if page != before {
                        self.run_or_refuse(Box::new(SetPageSetup::new(draft.sheet, LABEL, page)));
                    }
                    return;
                }
                Err(why) => return self.refuse(&why),
            },
            PageAction::Margins(margins) => page.margins = margins,
            PageAction::Landscape(on) => page.landscape = on,
            PageAction::Paper(id) => page.paper = id,
            PageAction::SetArea => page.area = self.selected_areas(),
            PageAction::AddArea => {
                for a in self.selected_areas() {
                    if !page.area.contains(&a) {
                        page.area.push(a);
                    }
                }
            }
            PageAction::ClearArea => page.area.clear(),
            PageAction::InsertBreak => self.put_breaks(&mut page, true),
            PageAction::RemoveBreak => self.put_breaks(&mut page, false),
            PageAction::ResetBreaks => {
                page.row_breaks.clear();
                page.col_breaks.clear();
            }
            PageAction::FitWide(n) => fit(&mut page, (n, state.fit.1)),
            PageAction::FitTall(n) => fit(&mut page, (state.fit.0, n)),
            PageAction::Fit(pages) => {
                fit(&mut page, pages.unwrap_or_default());
                if pages.is_none() {
                    page.scale = 100;
                }
            }
            PageAction::Scale(percent) => {
                page.fit = false;
                page.scale = percent.clamp(SCALE_RANGE.0, SCALE_RANGE.1);
            }
            PageAction::Gridlines => page.gridlines = !page.gridlines,
            PageAction::Headings => page.headings = !page.headings,
        }
        if let Err(why) = check_room(&page) {
            return self.refuse(&why);
        }
        if page != old {
            self.run_or_refuse(Box::new(SetPageSetup::new(self.sheet, LABEL, page)));
        }
    }

    /// Breaks before the active cell's row and column, put or taken away. A
    /// selected whole row or column means only that one.
    fn put_breaks(&self, page: &mut PageSetup, on: bool) {
        let active = self.selection.active();
        let whole = self.selection.last();
        let rows = !(whole.top == 1 && whole.bottom == MAX_ROWS);
        let cols = !(whole.left == 1 && whole.right == MAX_COLS);
        if rows {
            page.set_break(Axis::Rows, active.row, on);
        }
        if cols {
            page.set_break(Axis::Cols, active.col, on);
        }
    }

    /// The active sheet's setup as the ribbon shows it.
    pub(crate) fn page_state(&self) -> PageState {
        PageState::of(&self.workbook.engine().page_setup(self.sheet))
    }

    /// The rows and columns someone made pages start with, for the grid to
    /// mark; read again only after a change.
    pub(crate) fn page_marks(&mut self) -> [Arc<[u32]>; 2] {
        let key = (self.generation, self.sheet, self.changes());
        if let Some((of, marks)) = &self.page_marks
            && *of == key
        {
            return marks.clone();
        }
        let page = self.workbook.engine().page_setup(self.sheet);
        let marks = [page.row_breaks.into(), page.col_breaks.into()];
        self.page_marks = Some((key, marks.clone()));
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Input;
    use crate::printing::heads::PRESETS;
    use fs_core::{CellRange, CellRef, Workbook};

    fn model() -> GridModel {
        let wb = Workbook::new_empty().unwrap_or_else(|e| panic!("{e}"));
        GridModel::new(wb, 0, |_, text| 7.0 * text.len() as f64)
    }

    fn act(m: &mut GridModel, action: PageAction) -> PageSetup {
        m.input(Input::Page(action));
        m.workbook.engine().page_setup(0)
    }

    fn select(m: &mut GridModel, top: u32, left: u32, bottom: u32, right: u32) {
        let range = CellRange {
            top,
            left,
            bottom,
            right,
        };
        let corner = CellRef {
            row: top,
            col: left,
        };
        m.selection.select_range(range, corner);
    }

    #[test]
    fn areas_and_breaks_come_from_the_selection_and_undo() {
        let mut m = model();
        select(&mut m, 2, 1, 9, 4);
        let page = act(&mut m, PageAction::SetArea);
        assert_eq!(page.area.len(), 1);
        assert_eq!((page.area[0].top, page.area[0].right), (2, 4));
        select(&mut m, 12, 1, 14, 2);
        assert_eq!(act(&mut m, PageAction::AddArea).area.len(), 2);

        select(&mut m, 5, 3, 5, 3);
        let page = act(&mut m, PageAction::InsertBreak);
        assert_eq!((page.row_breaks, page.col_breaks), (vec![5], vec![3]));
        select(&mut m, 8, 1, 8, MAX_COLS);
        let page = act(&mut m, PageAction::InsertBreak);
        assert_eq!((page.row_breaks, page.col_breaks), (vec![5, 8], vec![3]));
        select(&mut m, 5, 1, 5, 1);
        let page = act(&mut m, PageAction::RemoveBreak);
        assert_eq!((page.row_breaks, page.col_breaks), (vec![8], vec![3]));
        let page = act(&mut m, PageAction::ResetBreaks);
        assert!(page.row_breaks.is_empty() && page.col_breaks.is_empty());
        m.undo();
        assert_eq!(m.workbook.engine().page_setup(0).row_breaks, [8]);
        assert!(act(&mut m, PageAction::ClearArea).area.is_empty());
    }

    #[test]
    fn fitting_and_scaling_turn_each_other_off() {
        let mut m = model();
        let page = act(&mut m, PageAction::FitWide(1));
        assert_eq!((page.fit, page.fit_wide, page.fit_tall), (true, 1, 0));
        let page = act(&mut m, PageAction::FitTall(2));
        assert_eq!((page.fit_wide, page.fit_tall), (1, 2));
        act(&mut m, PageAction::FitWide(0));
        assert!(!act(&mut m, PageAction::FitTall(0)).fit);
        act(&mut m, PageAction::Fit(Some((1, 1))));
        let page = act(&mut m, PageAction::Scale(900));
        assert_eq!((page.fit, page.scale), (false, 400));
        assert_eq!(act(&mut m, PageAction::Fit(None)).scale, 100);
    }

    #[test]
    fn the_window_keeps_what_isnt_touched_and_says_what_is_wrong() {
        let mut page = PageSetup::default();
        page.margins.left = 0.708_661_417;
        page.head_foot.header = "Plain &P".to_owned();
        let draft = PageDraft::new(0, Part::Page, page.clone());
        assert_eq!(draft.margins[0], "0.71");
        assert_eq!(draft.heads[0][0][1], "Plain &[Page]");
        assert_eq!(draft.finish().as_ref(), Ok(&page));

        let mut d = draft.clone();
        d.title_rows = "$1:$2".to_owned();
        d.title_cols = "a:b".to_owned();
        d.area = "A1:C9,E2".to_owned();
        d.first_page = "4".to_owned();
        d.scale = "85%".to_owned();
        d.heads[0][1][2] = "&[Pages]".to_owned();
        d.own_first = true;
        d.heads[2] = Default::default();
        let done = d.finish().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (done.title_rows, done.title_cols),
            (Some((1, 2)), Some((1, 2)))
        );
        assert_eq!(
            (done.area.len(), done.first_page, done.scale),
            (2, Some(4), 85)
        );
        assert_eq!(done.head_foot.footer, "&R&N");
        assert_eq!(done.head_foot.first, Some(Default::default()));
        assert_eq!(
            PageDraft::new(0, Part::Page, done.clone()).finish(),
            Ok(done)
        );

        let wrong = |change: fn(&mut PageDraft)| {
            let mut d = draft.clone();
            change(&mut d);
            assert!(d.finish().is_err());
        };
        wrong(|d| d.scale = "5".to_owned());
        wrong(|d| d.margins[0] = "x".to_owned());
        wrong(|d| d.margins[0] = "8".to_owned());
        wrong(|d| d.title_rows = "$A:$B".to_owned());
        wrong(|d| d.area = "hello world".to_owned());
        wrong(|d| d.first_page = "one".to_owned());
        wrong(|d| d.heads[0][0][0] = "x".repeat(300));
    }

    #[test]
    fn the_window_opens_on_its_sheet_and_applies() {
        let mut m = model();
        m.input(Input::Page(PageAction::Open(Part::HeadFoot)));
        let Some(Dialog::Page(mut draft)) = m.dialog.take() else {
            panic!("no window");
        };
        assert_eq!(draft.part, Part::HeadFoot);
        draft.heads[0][0] = heads::split(PRESETS[1].1);
        let page = act(&mut m, PageAction::Apply(draft.clone()));
        assert!(page.head_foot.header.contains("&P"));
        draft.margins[2] = "40".to_owned();
        act(&mut m, PageAction::Apply(draft));
        assert_eq!(m.alerts.len(), 1);
    }
}
