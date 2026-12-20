//! How a sheet is printed (Page Setup): paper, margins, scaling, headers and
//! footers, page breaks, and the print area and titles, which Excel keeps as
//! the defined names `Print_Area` and `Print_Titles`. Where pages break is
//! worked out elsewhere (`fs_render::print`).

use std::sync::Arc;

use ironcalc::base::types::{DefinedName, Workbook};

use crate::structure::{Axis, LineShift, quote_sheet};
use crate::xlsx::tree::Elem;
use crate::xlsx::xml::decode_xlsx_escapes;
use crate::{CellArea, MAX_COLS, MAX_ROWS, column_letters, formula_references};

/// The names Excel gives a sheet's print area and titles.
pub(crate) const AREA_NAME: &str = "_xlnm.Print_Area";
pub(crate) const TITLES_NAME: &str = "_xlnm.Print_Titles";

/// The sheet elements a page setup is made of (besides `<sheetPr>`).
pub(crate) const PAGE_ELEMENTS: [&str; 6] = [
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
];

/// The smallest and largest scaling, percent.
pub const SCALE_RANGE: (u32, u32) = (10, 400);

/// The space around the cells of a page, in inches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Margins {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    /// From the paper's edge to the header, and to the footer.
    pub header: f64,
    pub footer: f64,
}

impl Margins {
    pub const NORMAL: Margins = Margins::of(0.7, 0.75, 0.3);
    pub const WIDE: Margins = Margins::of(1.0, 1.0, 0.5);
    pub const NARROW: Margins = Margins::of(0.25, 0.75, 0.3);

    const fn of(sides: f64, ends: f64, header: f64) -> Margins {
        Margins {
            left: sides,
            right: sides,
            top: ends,
            bottom: ends,
            header,
            footer: header,
        }
    }
}

/// What a cell with an error prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrintErrors {
    #[default]
    Displayed,
    Blank,
    Dash,
    NotAvailable,
}

impl PrintErrors {
    pub const ALL: [PrintErrors; 4] = [
        PrintErrors::Displayed,
        PrintErrors::Blank,
        PrintErrors::Dash,
        PrintErrors::NotAvailable,
    ];

    fn name(self) -> &'static str {
        match self {
            PrintErrors::Displayed => "displayed",
            PrintErrors::Blank => "blank",
            PrintErrors::Dash => "dash",
            PrintErrors::NotAvailable => "NA",
        }
    }

    /// As Excel's window lists it.
    pub fn label(self) -> &'static str {
        match self {
            PrintErrors::Displayed => "displayed",
            PrintErrors::Blank => "<blank>",
            PrintErrors::Dash => "--",
            PrintErrors::NotAvailable => "#N/A",
        }
    }
}

/// The headers and footers, in Excel's codes (`&L&"Arial,Bold"&P`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeaderFooter {
    /// On every page, or on odd ones.
    pub header: String,
    pub footer: String,
    /// On even pages, when those differ.
    pub even: Option<(String, String)>,
    /// On the first page, when it differs.
    pub first: Option<(String, String)>,
    /// They don't grow and shrink with the sheet.
    pub fixed_size: bool,
    /// They start at the paper's usual sides, not at the margins.
    pub own_sides: bool,
    /// Texts of even and first pages that are switched off (kept).
    unused: [String; 4],
}

impl HeaderFooter {
    /// The header and footer of the page numbered `n`, the `i`th printed
    /// (from 0).
    pub fn of_page(&self, i: usize, n: i64) -> (&str, &str) {
        if i == 0
            && let Some((h, f)) = &self.first
        {
            return (h, f);
        }
        if n % 2 == 0
            && let Some((h, f)) = &self.even
        {
            return (h, f);
        }
        (&self.header, &self.footer)
    }

    pub fn is_empty(&self) -> bool {
        let blank = |pair: &Option<(String, String)>| {
            pair.as_ref()
                .is_none_or(|(h, f)| h.is_empty() && f.is_empty())
        };
        self.header.is_empty() && self.footer.is_empty() && blank(&self.even) && blank(&self.first)
    }

    fn from_xml(e: &Elem) -> HeaderFooter {
        let text = |name: &str| {
            e.child(name)
                .map(|c| decode_xlsx_escapes(&c.text))
                .unwrap_or_default()
        };
        let even = (text("evenHeader"), text("evenFooter"));
        let first = (text("firstHeader"), text("firstFooter"));
        let flag = |key: &str, default: bool| e.flag(key).unwrap_or(default);
        let mut unused: [String; 4] = Default::default();
        let even = if flag("differentOddEven", false) {
            Some(even)
        } else {
            (unused[0], unused[1]) = even;
            None
        };
        let first = if flag("differentFirst", false) {
            Some(first)
        } else {
            (unused[2], unused[3]) = first;
            None
        };
        HeaderFooter {
            header: text("oddHeader"),
            footer: text("oddFooter"),
            even,
            first,
            fixed_size: !flag("scaleWithDoc", true),
            own_sides: !flag("alignWithMargins", true),
            unused,
        }
    }

    fn to_xml(&self) -> Option<Elem> {
        let mut e = Elem::new("headerFooter");
        for (on, key, value) in [
            (self.even.is_some(), "differentOddEven", "1"),
            (self.first.is_some(), "differentFirst", "1"),
            (self.fixed_size, "scaleWithDoc", "0"),
            (self.own_sides, "alignWithMargins", "0"),
        ] {
            if on {
                e.set(key, value);
            }
        }
        let [even_h, even_f, first_h, first_f] = &self.unused;
        let pair = |on: &Option<(String, String)>, off: (&String, &String)| {
            on.clone().unwrap_or_else(|| (off.0.clone(), off.1.clone()))
        };
        let even = pair(&self.even, (even_h, even_f));
        let first = pair(&self.first, (first_h, first_f));
        for (name, text) in [
            ("oddHeader", self.header.clone()),
            ("oddFooter", self.footer.clone()),
            ("evenHeader", even.0),
            ("evenFooter", even.1),
            ("firstHeader", first.0),
            ("firstFooter", first.1),
        ] {
            if !text.is_empty() {
                e.children.push(Elem::of_text(name, text));
            }
        }
        (!e.attrs.is_empty() || !e.children.is_empty()).then_some(e)
    }
}

/// A sheet's page setup.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSetup {
    /// Windows' number for the paper (1 Letter, 9 A4).
    pub paper: u32,
    pub landscape: bool,
    /// Percent; not used while `fit`.
    pub scale: u32,
    /// Shrink to a number of pages instead.
    pub fit: bool,
    /// How many pages wide and tall; 0: as many as it takes.
    pub fit_wide: u32,
    pub fit_tall: u32,
    pub margins: Margins,
    pub center_across: bool,
    pub center_down: bool,
    pub gridlines: bool,
    pub headings: bool,
    pub black_and_white: bool,
    /// Pages go across, then down.
    pub across_first: bool,
    /// The first page's number, when it isn't 1.
    pub first_page: Option<i64>,
    pub errors: PrintErrors,
    pub head_foot: HeaderFooter,
    /// The lines a page starts with, as someone put the breaks: sorted.
    pub row_breaks: Vec<u32>,
    pub col_breaks: Vec<u32>,
    /// What is printed (empty: all that is used), each area on pages of its
    /// own.
    pub area: Vec<CellArea>,
    /// The rows and columns every page repeats.
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
    /// The sheet's print area or titles are formulas we can't read: kept.
    pub(crate) unread_names: bool,
    /// Attributes not understood here, by element, and the file's elements.
    kept: Kept,
}

/// A file's elements as they were, for what isn't understood of them. Two
/// setups are the same when they print the same, whatever this holds.
#[derive(Debug, Clone, Default)]
struct Kept(Arc<Vec<Elem>>);

impl PartialEq for Kept {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Default for PageSetup {
    fn default() -> Self {
        PageSetup {
            paper: 1,
            landscape: false,
            scale: 100,
            fit: false,
            fit_wide: 1,
            fit_tall: 1,
            margins: Margins::NORMAL,
            center_across: false,
            center_down: false,
            gridlines: false,
            headings: false,
            black_and_white: false,
            across_first: false,
            first_page: None,
            errors: PrintErrors::Displayed,
            head_foot: HeaderFooter::default(),
            row_breaks: Vec::new(),
            col_breaks: Vec::new(),
            area: Vec::new(),
            title_rows: None,
            title_cols: None,
            unread_names: false,
            kept: Kept::default(),
        }
    }
}

/// The lines the breaks someone put in `<rowBreaks>` start pages with.
fn breaks(e: &Elem, most: u32) -> Vec<u32> {
    let mut at: Vec<u32> = e
        .children
        .iter()
        .filter(|b| b.local() == "brk" && b.flag("man").unwrap_or(false))
        .filter_map(|b| b.num::<u32>("id"))
        // `id` is the last line before the break.
        .filter(|id| (1..most).contains(id))
        .map(|id| id + 1)
        .collect();
    at.sort_unstable();
    at.dedup();
    at
}

/// A number as Excel writes it.
fn number(v: f64) -> String {
    format!("{v}")
}

impl PageSetup {
    /// From the sheet's elements ([`PAGE_ELEMENTS`]) and its
    /// `<pageSetUpPr>`.
    pub(crate) fn from_xml(found: Vec<Elem>, properties: Option<&Elem>) -> Option<PageSetup> {
        let fit = properties.and_then(|p| p.flag("fitToPage")) == Some(true);
        if found.is_empty() && properties.is_none() {
            return None;
        }
        let mut page = PageSetup {
            fit,
            ..PageSetup::default()
        };
        for e in &found {
            let flag = |key: &str| e.flag(key).unwrap_or(false);
            match e.local() {
                "printOptions" => {
                    page.center_across = flag("horizontalCentered");
                    page.center_down = flag("verticalCentered");
                    page.gridlines = flag("gridLines") && e.flag("gridLinesSet") != Some(false);
                    page.headings = flag("headings");
                }
                "pageMargins" => {
                    let m = |key: &str, or: f64| {
                        e.num::<f64>(key)
                            .filter(|v| v.is_finite() && (0.0..100.0).contains(v))
                            .unwrap_or(or)
                    };
                    let n = Margins::NORMAL;
                    page.margins = Margins {
                        left: m("left", n.left),
                        right: m("right", n.right),
                        top: m("top", n.top),
                        bottom: m("bottom", n.bottom),
                        header: m("header", n.header),
                        footer: m("footer", n.footer),
                    };
                }
                "pageSetup" => {
                    // 0: the printer's own.
                    page.paper = e.num("paperSize").filter(|p| *p > 0).unwrap_or(1);
                    page.landscape = e.attr("orientation") == Some("landscape");
                    page.scale = e
                        .num::<u32>("scale")
                        .unwrap_or(100)
                        .clamp(SCALE_RANGE.0, SCALE_RANGE.1);
                    page.fit_wide = e.num("fitToWidth").unwrap_or(1);
                    page.fit_tall = e.num("fitToHeight").unwrap_or(1);
                    page.across_first = e.attr("pageOrder") == Some("overThenDown");
                    page.black_and_white = flag("blackAndWhite");
                    page.first_page = e
                        .num("firstPageNumber")
                        .filter(|_| flag("useFirstPageNumber"));
                    page.errors = PrintErrors::ALL
                        .into_iter()
                        .find(|p| Some(p.name()) == e.attr("errors"))
                        .unwrap_or_default();
                }
                "headerFooter" => page.head_foot = HeaderFooter::from_xml(e),
                "rowBreaks" => page.row_breaks = breaks(e, MAX_ROWS),
                "colBreaks" => page.col_breaks = breaks(e, MAX_COLS),
                _ => {}
            }
        }
        let mut kept = found;
        kept.extend(properties.cloned());
        for e in &mut kept {
            // Relationships (the printer's own settings) are `fs-io`'s.
            e.attrs.retain(|(k, _)| !k.contains(':'));
            if matches!(e.local(), "headerFooter" | "rowBreaks" | "colBreaks") {
                e.children.clear();
            }
        }
        page.kept = Kept(Arc::new(kept));
        Some(page)
    }

    /// The file's element `name` to write over, or a new one.
    fn base(&self, name: &str) -> Elem {
        self.kept
            .0
            .iter()
            .find(|e| e.local() == name)
            .cloned()
            .unwrap_or_else(|| Elem::new(name))
    }

    /// The elements after the cells, in the schema's order.
    pub(crate) fn to_xml(&self) -> String {
        let mut out = String::new();
        let standard = PageSetup::default();
        let put = |e: &mut Elem, key: &str, value: Option<String>| match value {
            Some(v) => e.set(key, v),
            None => e.attrs.retain(|(k, _)| k != key),
        };
        let yes = |on: bool| on.then(|| "1".to_owned());

        let mut e = self.base("printOptions");
        put(&mut e, "horizontalCentered", yes(self.center_across));
        put(&mut e, "verticalCentered", yes(self.center_down));
        put(&mut e, "headings", yes(self.headings));
        put(&mut e, "gridLines", yes(self.gridlines));
        put(&mut e, "gridLinesSet", None);
        if !e.attrs.is_empty() {
            e.write(&mut out);
        }

        let mut e = self.base("pageMargins");
        let m = &self.margins;
        for (key, v) in [
            ("left", m.left),
            ("right", m.right),
            ("top", m.top),
            ("bottom", m.bottom),
            ("header", m.header),
            ("footer", m.footer),
        ] {
            e.set(key, number(v));
        }
        e.write(&mut out);

        let had = self.kept.0.iter().any(|e| e.local() == "pageSetup");
        let mut e = self.base("pageSetup");
        let other = |v: u32, usual: u32| (v != usual).then(|| v.to_string());
        put(&mut e, "paperSize", other(self.paper, standard.paper));
        put(&mut e, "scale", other(self.scale, 100));
        put(&mut e, "fitToWidth", other(self.fit_wide, 1));
        put(&mut e, "fitToHeight", other(self.fit_tall, 1));
        put(
            &mut e,
            "pageOrder",
            self.across_first.then(|| "overThenDown".to_owned()),
        );
        let turned = if self.landscape {
            Some("landscape")
        } else {
            // Said even when it is the usual one, as Excel does.
            (had || !e.attrs.is_empty()).then_some("portrait")
        };
        put(&mut e, "orientation", turned.map(str::to_owned));
        put(&mut e, "blackAndWhite", yes(self.black_and_white));
        put(
            &mut e,
            "firstPageNumber",
            self.first_page.map(|n| n.to_string()),
        );
        put(&mut e, "useFirstPageNumber", yes(self.first_page.is_some()));
        put(
            &mut e,
            "errors",
            (self.errors != PrintErrors::Displayed).then(|| self.errors.name().to_owned()),
        );
        if had || self.paper != 1 || e.attrs.len() > 1 || self.landscape {
            e.write(&mut out);
        }

        if let Some(e) = self.head_foot.to_xml() {
            e.write(&mut out);
        }
        for (name, at, across) in [
            ("rowBreaks", &self.row_breaks, MAX_COLS),
            ("colBreaks", &self.col_breaks, MAX_ROWS),
        ] {
            if at.is_empty() {
                continue;
            }
            let count = at.len().to_string();
            let mut e = Elem::new(name)
                .with("count", count.clone())
                .with("manualBreakCount", count);
            e.children = at
                .iter()
                .map(|line| {
                    Elem::new("brk")
                        .with("id", (line - 1).to_string())
                        .with("max", (across - 1).to_string())
                        .with("man", "1")
                })
                .collect();
            e.write(&mut out);
        }
        out
    }

    /// The `<pageSetUpPr>` of `<sheetPr>`, if it says anything.
    pub(crate) fn properties_xml(&self) -> Option<String> {
        let mut e = self.base("pageSetUpPr");
        e.attrs.retain(|(k, _)| k != "fitToPage");
        if self.fit {
            e.set("fitToPage", "1");
        }
        (!e.attrs.is_empty()).then(|| e.to_xml())
    }

    /// After lines came or went. Print area and titles are names, which
    /// follow on their own.
    pub(crate) fn shifted(&self, shift: &LineShift) -> Option<PageSetup> {
        let at = match shift.axis {
            Axis::Rows => &self.row_breaks,
            Axis::Cols => &self.col_breaks,
        };
        if shift.is_cells() || at.is_empty() {
            return None;
        }
        // A break goes with the line it is above; a deleted line's stays
        // where the lines after it close up.
        let mut moved: Vec<u32> = at
            .iter()
            .map(|&line| shift.line(line).unwrap_or_else(|| shift.closed_at(line)))
            .filter(|line| *line > 1)
            .collect();
        moved.sort_unstable();
        moved.dedup();
        if moved == *at {
            return None;
        }
        let mut page = self.clone();
        match shift.axis {
            Axis::Rows => page.row_breaks = moved,
            Axis::Cols => page.col_breaks = moved,
        }
        Some(page)
    }

    /// Puts a break before `line` of `axis`, or takes the one there away.
    pub fn set_break(&mut self, axis: Axis, line: u32, on: bool) {
        let at = match axis {
            Axis::Rows => &mut self.row_breaks,
            Axis::Cols => &mut self.col_breaks,
        };
        match at.binary_search(&line) {
            Ok(i) if !on => {
                at.remove(i);
            }
            Err(i) if on && line > 1 => at.insert(i, line),
            _ => {}
        }
    }

    /// The whole setup without its names, as a sheet with none has it.
    fn without_names(&self) -> PageSetup {
        PageSetup {
            area: Vec::new(),
            title_rows: None,
            title_cols: None,
            unread_names: false,
            ..self.clone()
        }
    }
}

/// `area` as Excel writes it in a name: whole rows and columns short.
fn area_text(sheet: &str, a: &CellArea) -> String {
    let (left, right) = (column_letters(a.left), column_letters(a.right));
    let sheet = quote_sheet(sheet);
    if a.top == 1 && a.bottom == MAX_ROWS {
        format!("{sheet}!${left}:${right}")
    } else if a.left == 1 && a.right == MAX_COLS {
        format!("{sheet}!${}:${}", a.top, a.bottom)
    } else if (a.top, a.left) == (a.bottom, a.right) {
        format!("{sheet}!${left}${}", a.top)
    } else {
        format!("{sheet}!${left}${}:${right}${}", a.top, a.bottom)
    }
}

/// The areas a name's formula lists; `None` when it is more than a list of
/// areas of the sheet itself.
fn areas_of(formula: &str, sheet: &str) -> Option<Vec<CellArea>> {
    let body = formula.trim().trim_start_matches('=');
    let body = body
        .strip_prefix('(')
        .and_then(|b| b.strip_suffix(')'))
        .unwrap_or(body);
    if body.is_empty() || body.contains("#REF!") {
        return None;
    }
    let refs = formula_references(&format!("={body}"));
    let areas: Vec<CellArea> = refs
        .iter()
        .map(|r| {
            let here = r
                .sheet
                .as_deref()
                .is_none_or(|s| s.eq_ignore_ascii_case(sheet));
            here.then_some(r.area)
        })
        .collect::<Option<_>>()?;
    // Nothing but references and commas between them.
    let commas = {
        let mut quoted = false;
        body.chars()
            .filter(|c| {
                if *c == '\'' {
                    quoted = !quoted;
                }
                !quoted && *c == ','
            })
            .count()
    };
    let calls = {
        let mut quoted = false;
        body.chars().any(|c| {
            if c == '\'' {
                quoted = !quoted;
            }
            !quoted && matches!(c, '(' | '+' | '*' | '&' | '"')
        })
    };
    (!areas.is_empty() && areas.len() == commas + 1 && !calls).then_some(areas)
}

fn named<'a>(workbook: &'a Workbook, sheet_id: u32, name: &str) -> Option<&'a DefinedName> {
    workbook
        .defined_names
        .iter()
        .find(|n| n.sheet_id == Some(sheet_id) && n.name.eq_ignore_ascii_case(name))
}

impl crate::IronCalcEngine {
    pub(crate) fn page_setup_of(&self, sheet: u32) -> PageSetup {
        let Ok(ws) = self.model.workbook.worksheet(sheet) else {
            return PageSetup::default();
        };
        let mut page = self
            .pages
            .get(&ws.sheet_id)
            .map(|p| (**p).clone())
            .unwrap_or_default();
        let book = &self.model.workbook;
        if let Some(n) = named(book, ws.sheet_id, AREA_NAME) {
            match areas_of(&n.formula, &ws.name) {
                Some(areas) => page.area = areas,
                None => page.unread_names = true,
            }
        }
        if let Some(n) = named(book, ws.sheet_id, TITLES_NAME) {
            match areas_of(&n.formula, &ws.name) {
                Some(areas) => {
                    for a in areas {
                        if a.left == 1 && a.right == MAX_COLS {
                            page.title_rows = Some((a.top, a.bottom));
                        } else if a.top == 1 && a.bottom == MAX_ROWS {
                            page.title_cols = Some((a.left, a.right));
                        }
                    }
                }
                None => page.unread_names = true,
            }
        }
        page
    }

    /// Gives the sheet another page setup; its names change only when its
    /// print area or titles do.
    pub(crate) fn put_page_setup(
        &mut self,
        sheet: u32,
        page: &PageSetup,
    ) -> Result<(), crate::CalcError> {
        let ws = self.model.workbook.worksheet(sheet)?;
        let (id, name) = (ws.sheet_id, ws.name.clone());
        let before = self.page_setup_of(sheet);
        let mut put = |key: &str, formula: Option<String>| {
            let names = &mut self.model.workbook.defined_names;
            names.retain(|n| !(n.sheet_id == Some(id) && n.name.eq_ignore_ascii_case(key)));
            if let Some(formula) = formula {
                names.push(DefinedName {
                    name: key.to_owned(),
                    formula,
                    sheet_id: Some(id),
                });
            }
        };
        if before.area != page.area {
            let list: Vec<String> = page.area.iter().map(|a| area_text(&name, a)).collect();
            put(AREA_NAME, (!list.is_empty()).then(|| list.join(",")));
        }
        if (before.title_rows, before.title_cols) != (page.title_rows, page.title_cols) {
            let cols = page.title_cols.map(|(left, right)| CellArea {
                top: 1,
                left,
                bottom: MAX_ROWS,
                right,
            });
            let rows = page.title_rows.map(|(top, bottom)| CellArea {
                top,
                left: 1,
                bottom,
                right: MAX_COLS,
            });
            // Columns first, as Excel writes them.
            let list: Vec<String> = [cols, rows]
                .iter()
                .flatten()
                .map(|a| area_text(&name, a))
                .collect();
            put(TITLES_NAME, (!list.is_empty()).then(|| list.join(",")));
        }
        self.pages.insert(id, Arc::new(page.without_names()));
        Ok(())
    }

    /// The setup as it is, to put back.
    pub(crate) fn page_undo(&self, sheet: u32) -> Result<PageUndo, crate::CalcError> {
        let id = self.model.workbook.worksheet(sheet)?.sheet_id;
        let book = &self.model.workbook;
        Ok(PageUndo {
            id,
            page: self.pages.get(&id).cloned(),
            names: [AREA_NAME, TITLES_NAME].map(|n| named(book, id, n).cloned()),
        })
    }

    pub(crate) fn take_back_page(&mut self, undo: PageUndo) {
        let PageUndo { id, page, names } = undo;
        match page {
            Some(p) => self.pages.insert(id, p),
            None => self.pages.remove(&id),
        };
        let all = &mut self.model.workbook.defined_names;
        all.retain(|n| {
            !(n.sheet_id == Some(id)
                && [AREA_NAME, TITLES_NAME]
                    .iter()
                    .any(|k| n.name.eq_ignore_ascii_case(k)))
        });
        all.extend(names.into_iter().flatten());
    }
}

/// A sheet's page setup as it was, to put back. Opaque.
#[derive(Debug, Clone, PartialEq)]
pub struct PageUndo {
    id: u32,
    page: Option<Arc<PageSetup>>,
    names: [Option<DefinedName>; 2],
}

/// A paper size: Windows' number, its name in Excel, and its width and
/// height in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub id: u32,
    pub name: &'static str,
    pub width: f64,
    pub height: f64,
}

const fn inches(id: u32, name: &'static str, w: f64, h: f64) -> Paper {
    Paper {
        id,
        name,
        width: w * 72.0,
        height: h * 72.0,
    }
}

const fn mm(id: u32, name: &'static str, w: f64, h: f64) -> Paper {
    Paper {
        id,
        name,
        width: w / 25.4 * 72.0,
        height: h / 25.4 * 72.0,
    }
}

/// The papers offered, and those a file may ask for.
pub const PAPERS: [Paper; 17] = [
    inches(1, "Letter", 8.5, 11.0),
    inches(5, "Legal", 8.5, 14.0),
    inches(7, "Executive", 7.25, 10.5),
    inches(6, "Statement", 5.5, 8.5),
    inches(3, "Tabloid", 11.0, 17.0),
    inches(4, "Ledger", 17.0, 11.0),
    mm(8, "A3", 297.0, 420.0),
    mm(9, "A4", 210.0, 297.0),
    mm(11, "A5", 148.0, 210.0),
    mm(70, "A6", 105.0, 148.0),
    mm(12, "B4 (JIS)", 257.0, 364.0),
    mm(13, "B5 (JIS)", 182.0, 257.0),
    mm(14, "Folio", 215.9, 330.2),
    inches(20, "Envelope #10", 4.125, 9.5),
    mm(27, "Envelope DL", 110.0, 220.0),
    mm(28, "Envelope C5", 162.0, 229.0),
    mm(34, "Envelope B5", 176.0, 250.0),
];

/// The paper numbered `id`; Letter for one not known.
pub fn paper(id: u32) -> Paper {
    // The small and rotated kinds of Letter and A4 are those papers.
    let id = match id {
        2 => 1,
        10 => 9,
        other => other,
    };
    PAPERS.into_iter().find(|p| p.id == id).unwrap_or(PAPERS[0])
}

impl PageSetup {
    /// The paper's width and height in points, turned when landscape.
    pub fn paper_size(&self) -> (f64, f64) {
        let p = paper(self.paper);
        if self.landscape {
            (p.height, p.width)
        } else {
            (p.width, p.height)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx::tree::{root_of, take};

    fn read(xml: &str, properties: Option<&Elem>) -> PageSetup {
        let mut part = format!("<worksheet xmlns=\"m\"><sheetData/>{xml}</worksheet>").into_bytes();
        let root = root_of(&part).unwrap_or_default();
        let found = take(&mut part, &root, &PAGE_ELEMENTS).unwrap_or_default();
        PageSetup::from_xml(found, properties).unwrap_or_default()
    }

    #[test]
    fn a_page_setup_is_read_and_written_the_same_twice() {
        let xml = "<printOptions horizontalCentered=\"1\" gridLines=\"1\"/><pageMargins left=\"0.25\" right=\"0.25\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/><pageSetup paperSize=\"9\" scale=\"75\" fitToHeight=\"0\" orientation=\"landscape\" cellComments=\"atEnd\"/><headerFooter differentFirst=\"1\"><oddHeader>&amp;L&amp;A&amp;RPage &amp;P</oddHeader><firstFooter>&amp;Cfirst</firstFooter></headerFooter><rowBreaks count=\"2\" manualBreakCount=\"1\"><brk id=\"10\" max=\"16383\" man=\"1\"/><brk id=\"20\" max=\"16383\"/></rowBreaks>";
        let fit = Elem::new("pageSetUpPr").with("fitToPage", "1");
        let page = read(xml, Some(&fit));
        assert_eq!((page.paper, page.scale, page.landscape), (9, 75, true));
        assert!(page.fit && page.center_across && page.gridlines);
        assert_eq!((page.fit_wide, page.fit_tall), (1, 0));
        assert_eq!(page.head_foot.header, "&L&A&RPage &P");
        assert_eq!(page.head_foot.of_page(0, 1), ("", "&Cfirst"));
        assert_eq!(page.head_foot.of_page(1, 2), ("&L&A&RPage &P", ""));
        assert_eq!(page.row_breaks, [11]);
        let again = page.to_xml();
        // What isn't understood stays.
        assert!(again.contains("cellComments=\"atEnd\""), "{again}");
        let second = read(&again, Some(&fit));
        assert_eq!(second.to_xml(), again);
        assert_eq!(second.properties_xml(), page.properties_xml());
        assert_eq!(second.row_breaks, page.row_breaks);
    }

    #[test]
    fn a_plain_sheet_writes_only_its_margins() {
        let xml = PageSetup::default().to_xml();
        assert!(xml.starts_with("<pageMargins ") && !xml.contains("pageSetup"));
        assert_eq!(PageSetup::default().properties_xml(), None);
    }

    #[test]
    fn names_hold_lists_of_areas() {
        let a = |top, left, bottom, right| CellArea {
            top,
            left,
            bottom,
            right,
        };
        let sheet = "With Overtime M3 (2)";
        let list = [a(1, 1, 176, 12), a(5, 3, 5, 3), a(10, 1, 10, MAX_COLS)];
        let text: Vec<String> = list.iter().map(|x| area_text(sheet, x)).collect();
        let text = text.join(",");
        assert_eq!(
            text,
            "'With Overtime M3 (2)'!$A$1:$L$176,'With Overtime M3 (2)'!$C$5,'With Overtime M3 (2)'!$10:$10"
        );
        assert_eq!(areas_of(&text, sheet), Some(list.to_vec()));
        assert_eq!(areas_of("OFFSET(Sheet1!$A$1,0,0,5,2)", "Sheet1"), None);
        assert_eq!(areas_of("Other!$A$1:$B$2", "Sheet1"), None);
        assert_eq!(areas_of("Sheet1!#REF!", "Sheet1"), None);
    }

    #[test]
    fn breaks_follow_their_lines() {
        let page = PageSetup {
            row_breaks: vec![5, 20, 30],
            ..PageSetup::default()
        };
        let moved = |s: LineShift| page.shifted(&s).map(|p| p.row_breaks);
        assert_eq!(
            moved(LineShift::insert(Axis::Rows, 10, 2)),
            Some(vec![5, 22, 32])
        );
        assert_eq!(
            moved(LineShift::delete(Axis::Rows, 18, 4)),
            Some(vec![5, 18, 26])
        );
        assert_eq!(moved(LineShift::insert(Axis::Cols, 1, 1)), None);
        let mut page = page.clone();
        page.set_break(Axis::Rows, 12, true);
        page.set_break(Axis::Rows, 30, false);
        page.set_break(Axis::Rows, 1, true);
        assert_eq!(page.row_breaks, [5, 12, 20]);
    }
}
