//! What is printed (M11): which cells of which sheets, cut into pages, and
//! each page with its pictures, charts, header and footer. All of it runs
//! on a worker, which holds the engine for as long as one call takes; the
//! preview and the PDF are made of the same pages.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fs_calc::drawing::{Drawings, Media, Piece};
use fs_calc::page::{PageSetup, PrintErrors};
use fs_calc::style::{Color, LineStyle};
use fs_calc::{CellArea, Engine, SheetView, ValueKind, Views};
use fs_io::picture::{self, OnPaper};
use fs_io::{Kept, Source};
use fs_render::axis::Axis;
use fs_render::pdf::{FontName, Fonts, Pdf, Picture};
use fs_render::pictures::{ChartView, PictureView, PieceView, Turn, turned_bounds};
use fs_render::print::{
    Fields, HeadPlace, Headings, PageCells, PageLook, Paging, Run, Scaling, UNITS, draw_cells,
    draw_head, on_paper, room_on_paper, sections,
};
use fs_render::scene::{
    Align, Bar, Block, CellRoom, CellSource, CellText, Decor, Item, Rect, TextLook,
};
use fs_render::{SheetLayout, TextWidthCache};

use crate::charts::{Around, Widths, at_once};
use crate::looks::{Face, Looks};
use crate::model::{SheetCells, layout_shown};
use crate::pictures::{LayoutGrid, rect_of, turn_of};
use crate::shelf::draw_svg;

/// Rows looked at in one go for what is used.
const ROWS_AT_ONCE: u32 = 20_000;
/// Points to an inch of paper.
const INCH: f64 = 72.0;
/// A header's place from the paper's sides when it doesn't follow the
/// margins, in inches.
const HEAD_SIDES: f64 = 0.7;

/// What to print.
#[derive(Debug, Clone)]
pub struct Order {
    /// The sheets, in the order of their tabs.
    pub sheets: Vec<u32>,
    /// Only these cells of the (one) sheet.
    pub selection: Option<Vec<CellArea>>,
    pub ignore_area: bool,
    /// The file's name and folder, for headers.
    pub file: String,
    pub folder: String,
    /// How the sheets are shown: formulas and zeros print as they show.
    pub views: Views,
    pub kept: Arc<Kept>,
    pub source: Option<Arc<Source>>,
}

/// An object over the cells.
struct Placed {
    index: usize,
    rect: Rect,
    turn: Turn,
}

struct Sheet {
    index: u32,
    name: String,
    setup: PageSetup,
    layout: SheetLayout,
    scale: u32,
    areas: Vec<Block>,
    pages: Vec<PageCells>,
    drawn: Drawings,
    placed: Vec<Placed>,
    conds: bool,
    zeros: bool,
    formulas: bool,
    /// The number of its first page.
    first: i64,
}

/// One page, in points of the paper. Its images are named by number
/// ([`Printout::piece`]).
#[derive(Debug, Clone)]
pub struct PrintedPage {
    pub size: (f64, f64),
    pub items: Arc<[Item]>,
}

/// Sheets cut into pages.
pub struct Printout {
    order: Order,
    sheets: Vec<Sheet>,
    /// Every page: which sheet's, and which of its.
    pages: Vec<(usize, usize)>,
    looks: RefCell<Looks>,
    cell_widths: TextWidthCache,
    chart_widths: Widths,
    charts: HashMap<(usize, usize), ChartView>,
    /// The images met, and the longest side each is shown at, in inches.
    images: Vec<(Piece, f64)>,
    image_numbers: HashMap<(usize, usize, usize), usize>,
    date: String,
    time: String,
    theme: Vec<u32>,
    default_size: f64,
    headings: Headings,
}

/// A text's width as the PDF writes it, from a CSS font as [`Face::css`]
/// makes them.
pub fn paper_measure(css: &str, text: &str) -> f64 {
    let mut rest = css;
    let mut name = FontName::default();
    if let Some(r) = rest.strip_prefix("italic ") {
        (rest, name.italic) = (r, true);
    }
    if let Some(r) = rest.strip_prefix("bold ") {
        (rest, name.bold) = (r, true);
    }
    let (size, family) = rest.split_once("px ").unwrap_or(("14.6667", rest));
    let family = family.strip_suffix(", Calibri").unwrap_or(family);
    family.clone_into(&mut name.family);
    Fonts::system().width(&name, size.parse().unwrap_or(14.6667), text)
}

fn font_name(face: &Face) -> FontName {
    FontName {
        family: face.name.clone(),
        bold: face.bold,
        italic: face.italic,
    }
}

fn block(a: &CellArea) -> Block {
    Block {
        top: a.top,
        left: a.left,
        bottom: a.bottom,
        right: a.right,
    }
}

/// The sheet's cells, with what Page Setup says errors print as.
struct PaperCells<'a> {
    cells: SheetCells<'a>,
    errors: PrintErrors,
    line: f64,
    merges: &'a [Block],
}

impl CellSource for PaperCells<'_> {
    fn cell(&self, row: u32, col: u32) -> Option<CellText> {
        let mut cell = self.cells.cell(row, col)?;
        if self.errors != PrintErrors::Displayed {
            let SheetCells { engine, sheet, .. } = self.cells;
            if engine.value_kind(sheet, row, col) == Ok(ValueKind::Error) {
                cell.text = match self.errors {
                    PrintErrors::Blank => return None,
                    PrintErrors::Dash => "--",
                    _ => "#N/A",
                }
                .to_owned();
            }
        }
        Some(cell)
    }

    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.cells.is_blank(row, col)
    }

    fn text_width(&mut self, text: &str, look: &TextLook) -> f64 {
        self.cells.text_width(text, look)
    }

    fn room(&self) -> CellRoom {
        room_on_paper(self.line)
    }

    fn decor(&self, row: u32, col: u32) -> Decor {
        self.cells.decor(row, col)
    }

    fn merges(&self) -> Vec<Block> {
        self.merges.to_vec()
    }

    fn has_bars(&self) -> bool {
        self.cells.has_bars()
    }

    fn bar(&self, row: u32, col: u32) -> Option<Bar> {
        self.cells.bar(row, col)
    }

    fn fit_number(&mut self, row: u32, col: u32, chars: usize) -> Option<String> {
        self.cells.fit_number(row, col, chars)
    }
}

/// Finds the last row and column that print: cells that hold something,
/// fills and borders count, other formats don't (as in Excel).
struct Extent<'a> {
    engine: &'a dyn Engine,
    sheet: u32,
    layout: &'a SheetLayout,
    /// What is known of each format: it shows on an empty cell.
    shows: HashMap<u32, bool>,
    last: (u32, u32),
}

impl Extent<'_> {
    fn shows(&mut self, format: u32) -> bool {
        let engine = self.engine;
        *self.shows.entry(format).or_insert_with(|| {
            let look = engine.style_look(format);
            look.fill.is_some() || look.edges.iter().any(|(line, _)| *line != LineStyle::None)
        })
    }

    fn reach(&mut self, row: u32, col: u32) {
        self.last = (self.last.0.max(row), self.last.1.max(col));
    }

    /// Goes through the cells; the last one of each row that holds
    /// something, for texts that run on.
    fn cells(&mut self) -> Vec<(u32, u32)> {
        let mut ends: Vec<(u32, u32)> = Vec::new();
        let Ok(Some((bottom, right))) = self.engine.used_extent(self.sheet) else {
            return ends;
        };
        let mut top = 1;
        while top <= bottom {
            let area = CellArea {
                top,
                left: 1,
                bottom: (top + ROWS_AT_ONCE - 1).min(bottom),
                right,
            };
            let cells = self.engine.existing_cells(self.sheet, area);
            for (row, col, format) in cells.unwrap_or_default() {
                let blank = self.engine.is_blank(self.sheet, row, col).unwrap_or(true);
                if !blank {
                    match ends.last_mut() {
                        Some(end) if end.0 == row => end.1 = end.1.max(col),
                        _ => ends.push((row, col)),
                    }
                }
                if !blank || ((row > self.last.0 || col > self.last.1) && self.shows(format)) {
                    self.reach(row, col);
                }
            }
            top += ROWS_AT_ONCE;
        }
        ends
    }

    /// Filled columns widen it, unless they go on to the sheet's end.
    fn columns(&mut self) {
        let most = self.layout.cols.count();
        for (_, last, format) in self.engine.column_formats(self.sheet) {
            if last < most && last > self.last.1 && self.shows(format) {
                self.reach(1, last);
            }
        }
    }

    /// The last column the text of a cell runs on to.
    fn run_on(&mut self, row: u32, col: u32, cells: &mut PaperCells<'_>) {
        let Some(cell) = cells.cell(row, col) else {
            return;
        };
        let look = cell.look;
        if cell.number || look.wrap || look.shrink || look.rotation != 0 {
            return;
        }
        let cols = &self.layout.cols;
        let (start, end) = (cols.start(col), cols.end(col));
        // Wider than any letter is: most texts need no measuring.
        let most = cell.text.len() as f64 * look.size * 1.2 + look.indent;
        if start + most <= end.max(cols.end(self.last.1.max(1))) {
            return;
        }
        let width = cells.text_width(&cell.text, &look) + look.indent;
        let reach = match cell.align {
            Align::Left => start + 3.0 + width,
            Align::Center => f64::midpoint(start, end) + width / 2.0,
            _ => return,
        };
        if reach > end
            && let Some(last) = cols.index_at(reach)
        {
            self.reach(row, last);
        }
    }
}

impl Printout {
    /// Cuts the sheets of `order` into pages.
    pub fn new(engine: &mut dyn Engine, order: Order) -> Printout {
        let theme = (0..10).map(|i| {
            let color = Color::Theme {
                index: i,
                tint: 0.0,
            };
            engine.color_rgb(color).unwrap_or(0)
        });
        let sizes = engine.paper_sizes();
        let mut out = Printout {
            headings: Headings {
                digit: sizes.digit / UNITS,
                line: sizes.line / UNITS,
            },
            theme: theme.collect(),
            default_size: engine.default_font().size,
            date: fs_calc::now_text(false),
            time: fs_calc::now_text(true),
            looks: RefCell::new(Looks::new(engine)),
            cell_widths: TextWidthCache::new(),
            chart_widths: Widths::default(),
            charts: HashMap::new(),
            images: Vec::new(),
            image_numbers: HashMap::new(),
            sheets: Vec::new(),
            pages: Vec::new(),
            order,
        };
        let names = engine.sheet_names();
        let mut next = 1;
        for index in out.order.sheets.clone() {
            let name = names.get(index as usize).cloned().unwrap_or_default();
            if engine.cond_formats(index).is_some() {
                engine.ready_conds(index);
            }
            let mut sheet = out.read_sheet(engine, index, name);
            sheet.first = sheet.setup.first_page.unwrap_or(next);
            out.cut(engine, &mut sheet);
            next = sheet.first + sheet.pages.len() as i64;
            let at = out.sheets.len();
            out.pages.extend((0..sheet.pages.len()).map(|p| (at, p)));
            out.sheets.push(sheet);
        }
        out
    }

    fn read_sheet(&self, engine: &dyn Engine, index: u32, name: String) -> Sheet {
        let id = engine.sheet_id(index);
        let shown = self.order.views.sheets.iter().find(|v| Some(v.0) == id);
        let view: SheetView = shown.map_or_else(|| engine.file_view(index), |v| v.1.clone());
        let paper = engine.paper_sizes();
        let shown = layout_shown(engine, index, view.formulas);
        let layout = on_paper(&shown, paper.row, paper.col);
        let drawn = engine.drawings(index).unwrap_or_default();
        let grid = LayoutGrid(&shown);
        let placed = drawn.iter().enumerate().filter(|(_, d)| d.is_shown());
        let placed = placed
            .map(|(index, d)| Placed {
                index,
                rect: {
                    let r = with_cells(&rect_of(&d.anchor.frame(&grid)), &shown, &layout);
                    if d.turn.sideways() { lying(&r) } else { r }
                },
                turn: turn_of(&d.turn),
            })
            .filter(|p| p.rect.w > 0.0 && p.rect.h > 0.0)
            .collect();
        Sheet {
            index,
            name,
            setup: engine.page_setup(index),
            layout,
            scale: 100,
            areas: Vec::new(),
            pages: Vec::new(),
            drawn,
            placed,
            conds: engine.cond_formats(index).is_some(),
            zeros: view.zeros,
            formulas: view.formulas,
            first: 1,
        }
    }

    /// All of the sheet that shows something, from its first cell.
    fn used(&mut self, engine: &dyn Engine, sheet: &Sheet, merges: &[Block]) -> Option<Block> {
        let mut extent = Extent {
            engine,
            sheet: sheet.index,
            layout: &sheet.layout,
            shows: HashMap::new(),
            last: (0, 0),
        };
        let ends = extent.cells();
        extent.columns();
        for m in merges {
            extent.reach(m.bottom, m.right);
        }
        let mut cells = paper_cells(engine, sheet, &self.looks, &mut self.cell_widths, merges);
        for (row, col) in ends {
            if !merges.iter().any(|m| m.contains(row, col)) {
                extent.run_on(row, col, &mut cells);
            }
        }
        for p in &sheet.placed {
            let b = turned_bounds(&p.rect, p.turn.degrees);
            let at = |axis: &fs_render::axis::Axis, end: f64| {
                axis.index_at((end - 0.5).max(0.0)).unwrap_or(1)
            };
            extent.reach(
                at(&sheet.layout.rows, b.bottom()),
                at(&sheet.layout.cols, b.right()),
            );
        }
        let (bottom, right) = extent.last;
        (bottom > 0 && right > 0).then_some(Block {
            top: 1,
            left: 1,
            bottom,
            right,
        })
    }

    /// Finds `sheet`'s pages.
    fn cut(&mut self, engine: &mut dyn Engine, sheet: &mut Sheet) {
        let merges: Vec<Block> = engine.merged_areas(sheet.index).iter().map(block).collect();
        let given = match &self.order.selection {
            Some(areas) => areas.clone(),
            None if self.order.ignore_area => Vec::new(),
            None => sheet.setup.area.clone(),
        };
        let by_itself = given.is_empty();
        sheet.areas = if by_itself {
            self.used(engine, sheet, &merges).into_iter().collect()
        } else {
            let mut areas: Vec<Block> = given.iter().map(block).collect();
            if self.order.selection.is_some()
                && let Some(used) = self.used(engine, sheet, &merges)
            {
                // Whole rows or columns selected: as far as they are used.
                for a in &mut areas {
                    if a.bottom >= sheet.layout.rows.count() {
                        a.bottom = used.bottom.max(a.top);
                    }
                    if a.right >= sheet.layout.cols.count() {
                        a.right = used.right.max(a.left);
                    }
                }
            }
            areas
        };
        let setup = &sheet.setup;
        let (w, h) = setup.paper_size();
        let m = &setup.margins;
        let pages = Paging {
            layout: &sheet.layout,
            areas: sheet.areas.clone(),
            title_rows: setup.title_rows,
            title_cols: setup.title_cols,
            row_breaks: &setup.row_breaks,
            col_breaks: &setup.col_breaks,
            room: (
                (w - (m.left + m.right) * INCH).max(1.0),
                (h - (m.top + m.bottom) * INCH).max(1.0),
            ),
            scaling: if setup.fit {
                Scaling::Fit {
                    wide: setup.fit_wide,
                    tall: setup.fit_tall,
                }
            } else {
                Scaling::Percent(setup.scale)
            },
            headings: setup.headings.then_some(self.headings),
            across_first: setup.across_first,
        }
        .pages();
        sheet.scale = pages.scale;
        sheet.pages = pages.pages;
        if by_itself {
            while let Some(last) = sheet.pages.last().copied() {
                if !self.is_empty_page(engine, sheet, &last, &merges) {
                    break;
                }
                sheet.pages.pop();
            }
        }
    }

    /// Nothing shows on the page, gridlines and headings aside.
    fn is_empty_page(
        &mut self,
        engine: &mut dyn Engine,
        sheet: &Sheet,
        page: &PageCells,
        merges: &[Block],
    ) -> bool {
        let look = PageLook {
            title_rows: sheet.setup.title_rows,
            title_cols: sheet.setup.title_cols,
            ..PageLook::default()
        };
        if visible(sheet, page).next().is_some() {
            return false;
        }
        let mut cells = paper_cells(engine, sheet, &self.looks, &mut self.cell_widths, merges);
        let area = &sheet.areas[page.area];
        let (items, _) = draw_cells(&sheet.layout, page, area, &look, &mut cells, &[]);
        items
            .iter()
            .all(|i| matches!(i, Item::PushClip(_) | Item::PopClip))
    }

    pub fn count(&self) -> usize {
        self.pages.len()
    }

    /// The sheet page `i` is of, as an index of the workbook.
    pub fn sheet_of(&self, i: usize) -> Option<u32> {
        let (at, _) = self.pages.get(i)?;
        self.sheets.get(*at).map(|s| s.index)
    }

    /// The scaling of the page's sheet, percent: what "Fit to" came to.
    pub fn scale_of(&self, i: usize) -> Option<u32> {
        let (at, _) = self.pages.get(i)?;
        self.sheets.get(*at).map(|s| s.scale)
    }

    /// The page's paper, as it is turned, in points.
    pub fn size_of(&self, i: usize) -> (f64, f64) {
        let at = self.pages.get(i).and_then(|(at, _)| self.sheets.get(*at));
        at.map_or((612.0, 792.0), |s| s.setup.paper_size())
    }

    /// The fonts, by the numbers the pages' texts have.
    pub fn faces(&self) -> Vec<Face> {
        self.looks.borrow().faces().to_vec()
    }

    /// The fonts' names, by the numbers the pages' texts have.
    pub fn fonts(&self) -> Vec<FontName> {
        self.looks.borrow().faces().iter().map(font_name).collect()
    }

    /// The CSS font of font number `key` at `size`.
    pub fn css(&self, key: u32, size: f64) -> String {
        self.looks.borrow_mut().css(key, size).to_owned()
    }

    /// The image an [`Item::Image`] of a page names.
    pub fn piece(&self, uri: &str) -> Option<&Piece> {
        let number: usize = uri.parse().ok()?;
        self.images.get(number).map(|(piece, _)| piece)
    }

    /// Where every page starts, for comparing with Excel: the sheet's name,
    /// its scaling and its pages' cells.
    pub fn outline(&self) -> Vec<(&str, u32, &[PageCells])> {
        let sheets = self.sheets.iter();
        sheets
            .map(|s| (s.name.as_str(), s.scale, &s.pages[..]))
            .collect()
    }

    fn image_number(&mut self, key: (usize, usize, usize), piece: &Piece, inches: f64) -> usize {
        let images = &mut self.images;
        let number = *self.image_numbers.entry(key).or_insert_with(|| {
            let same =
                |p: &Piece| p.image == piece.image && p.svg == piece.svg && p.crop == piece.crop;
            images.iter().position(|(p, _)| same(p)).unwrap_or_else(|| {
                images.push((piece.clone(), inches));
                images.len() - 1
            })
        });
        if let Some((_, longest)) = images.get_mut(number) {
            *longest = longest.max(inches);
        }
        number
    }

    /// The pictures and charts on a page.
    fn pictures(&mut self, engine: &dyn Engine, at: usize, page: &PageCells) -> Vec<PictureView> {
        let sheet = &self.sheets[at];
        let to_inches = f64::from(sheet.scale) / 100.0 / 96.0;
        let here: Vec<(usize, Rect, Turn)> = visible(sheet, page)
            .map(|p| (p.index, p.rect, p.turn))
            .collect();
        let (drawn, index) = (sheet.drawn.clone(), sheet.index);
        let mut out = Vec::with_capacity(here.len());
        for (n, r, turn) in here {
            let Some(object) = drawn.get(n) else { continue };
            let pieces = object.pieces.iter().enumerate().map(|(k, piece)| {
                let [left, top, w, h] = piece.frame;
                let rect = Rect::new(r.x + left * r.w, r.y + top * r.h, w * r.w, h * r.h);
                let inches = rect.w.max(rect.h) * to_inches;
                let number = self.image_number((at, n, k), piece, inches);
                PieceView {
                    rect,
                    turn: turn_of(&piece.turn),
                    images: vec![number.to_string().into()],
                    missing: false,
                }
            });
            let pieces = pieces.collect();
            let chart = object.chart.as_ref().map(|chart| {
                let size = (r.w.max(1.0), r.h.max(1.0));
                let known = self.charts.get(&(at, n)).cloned();
                known.unwrap_or_else(|| {
                    let mut around = Around {
                        engine,
                        looks: self.looks.get_mut(),
                        measure: paper_measure,
                        sheet: index,
                    };
                    let items = at_once(chart, size, &mut around, &mut self.chart_widths);
                    let view = ChartView { items, size };
                    self.charts.insert((at, n), view.clone());
                    view
                })
            });
            out.push(PictureView {
                rect: r,
                turn,
                pieces,
                chart,
                selected: false,
            });
        }
        out
    }

    /// Page `i` (from 0).
    pub fn page(&mut self, engine: &mut dyn Engine, i: usize) -> Option<PrintedPage> {
        let (at, number) = *self.pages.get(i)?;
        let page = *self.sheets.get(at)?.pages.get(number)?;
        let index = self.sheets[at].index;
        if self.sheets[at].conds {
            let s = &self.sheets[at].setup;
            let (mut rows, mut cols) = (vec![page.rows], vec![page.cols]);
            rows.extend(s.title_rows);
            cols.extend(s.title_cols);
            let long = Instant::now() + Duration::from_secs(60);
            engine.run_conds(index, &rows, &cols, long);
        }
        let merges: Vec<Block> = engine.merged_areas(index).iter().map(block).collect();
        let pictures = self.pictures(engine, at, &page);
        let sheet = &self.sheets[at];
        let setup = &sheet.setup;
        let look = PageLook {
            gridlines: setup.gridlines,
            headings: setup.headings.then_some(self.headings),
            black_and_white: setup.black_and_white,
            title_rows: setup.title_rows,
            title_cols: setup.title_cols,
            scale: sheet.scale,
        };
        let area = &sheet.areas[page.area];
        let mut cells = paper_cells(engine, sheet, &self.looks, &mut self.cell_widths, &merges);
        let (items, (w, h)) = draw_cells(&sheet.layout, &page, area, &look, &mut cells, &pictures);

        let paper = setup.paper_size();
        let m = &setup.margins;
        let unit = fs_render::print::PAPER_POINT * f64::from(sheet.scale) / 100.0;
        let spare = |whole: f64, before: f64, after: f64, size: f64, on: bool| {
            let free = whole - (before + after) * INCH - size * unit;
            before * INCH + if on { free.max(0.0) / 2.0 } else { 0.0 }
        };
        let mut out = vec![Item::Group {
            x: spare(paper.0, m.left, m.right, w, setup.center_across),
            y: spare(paper.1, m.top, m.bottom, h, setup.center_down),
            sx: unit,
            sy: unit,
            items: items.into(),
        }];
        self.head_and_foot(&mut out, at, number, paper);
        Some(PrintedPage {
            size: paper,
            items: out.into(),
        })
    }

    fn head_and_foot(&self, out: &mut Vec<Item>, at: usize, number: usize, paper: (f64, f64)) {
        let sheet = &self.sheets[at];
        let (setup, hf) = (&sheet.setup, &sheet.setup.head_foot);
        if hf.is_empty() {
            return;
        }
        let page = sheet.first + number as i64;
        let fields = Fields {
            page,
            pages: self.pages.len(),
            date: self.date.clone(),
            time: self.time.clone(),
            file: self.order.file.clone(),
            folder: self.order.folder.clone(),
            sheet: sheet.name.clone(),
            size: self.default_size,
            theme: self.theme.clone(),
        };
        let m = &setup.margins;
        let sides = if hf.own_sides {
            (HEAD_SIDES, HEAD_SIDES)
        } else {
            (m.left, m.right)
        };
        let (header, footer) = hf.of_page(number, page);
        let default = self
            .looks
            .borrow()
            .faces()
            .first()
            .map(|f| f.name.clone())
            .unwrap_or_default();
        for (code, is_footer) in [(header, false), (footer, true)] {
            let place = HeadPlace {
                left: sides.0 * INCH,
                right: paper.0 - sides.1 * INCH,
                at: if is_footer {
                    paper.1 - m.footer * INCH
                } else {
                    m.header * INCH
                },
                footer: is_footer,
                scale: if hf.fixed_size {
                    1.0
                } else {
                    f64::from(sheet.scale) / 100.0
                },
            };
            let mut font = |r: &Run| {
                let name = r.font.as_deref().unwrap_or(&default);
                self.looks.borrow_mut().face(name, r.bold, r.italic)
            };
            let mut width = |key: u32, size: f64, text: &str| {
                let css = self.looks.borrow_mut().css(key, size).to_owned();
                paper_measure(&css, text)
            };
            draw_head(out, &sections(code, &fields), &place, &mut font, &mut width);
        }
    }

    /// The pages `from..=to` as a PDF. `progress` hears how many are done
    /// and stops it by returning `false` (then it is `Ok(None)`).
    pub fn pdf(
        &mut self,
        engine: &mut dyn Engine,
        (from, to): (usize, usize),
        progress: &mut dyn FnMut(usize) -> bool,
    ) -> Result<Option<Vec<u8>>, String> {
        let title = self.order.file.clone();
        let (kept, source) = (self.order.kept.clone(), self.order.source.clone());
        // The pages first: what an image needs is known once they are laid
        // out, and one is asked for while its page is written.
        let wanted = std::cell::RefCell::new(Vec::<(Piece, f64)>::new());
        let mut image = |uri: &str| -> Option<Picture> {
            let (piece, inches) = wanted.borrow().get(uri.parse::<usize>().ok()?).cloned()?;
            image_for_paper(&piece, inches, &kept, source.as_deref())
        };
        let mut pdf = Pdf::new(&title, crate::document::APP_NAME, &mut image);
        for (done, i) in (from..=to.min(self.count().saturating_sub(1))).enumerate() {
            if !progress(done) {
                return Ok(None);
            }
            let Some(page) = self.page(engine, i) else {
                continue;
            };
            let known = wanted.borrow().len();
            wanted
                .borrow_mut()
                .extend(self.images[known..].iter().cloned());
            pdf.page(page.size, &page.items, &self.fonts())?;
        }
        pdf.finish().map(Some)
    }
}

/// Where what is at `r` on the screen is on paper: Excel stretches every
/// object with its cells there.
fn with_cells(r: &Rect, screen: &SheetLayout, paper: &SheetLayout) -> Rect {
    let moved = |from: &Axis, to: &Axis, at: f64| {
        let Some(line) = from.index_at(at.max(0.0)) else {
            return to.total() + at - from.total();
        };
        let size = from.size(line);
        let share = if size > 0.0 {
            (at - from.start(line)) / size
        } else {
            0.0
        };
        to.start(line) + share * to.size(line)
    };
    let (x, right) = (
        moved(&screen.cols, &paper.cols, r.x),
        moved(&screen.cols, &paper.cols, r.right()),
    );
    let (y, bottom) = (
        moved(&screen.rows, &paper.rows, r.y),
        moved(&screen.rows, &paper.rows, r.bottom()),
    );
    Rect::new(x, y, right - x, bottom - y)
}

/// A box on its side, around the same middle.
fn lying(r: &Rect) -> Rect {
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    Rect::new(x - r.h / 2.0, y - r.w / 2.0, r.h, r.w)
}

/// The objects that show on a page.
fn visible<'a>(sheet: &'a Sheet, page: &PageCells) -> impl Iterator<Item = &'a Placed> {
    let (rows, cols) = (&sheet.layout.rows, &sheet.layout.cols);
    let (x, y) = (cols.start(page.cols.0), rows.start(page.rows.0));
    let here = Rect::new(x, y, cols.end(page.cols.1) - x, rows.end(page.rows.1) - y);
    sheet.placed.iter().filter(move |p| {
        turned_bounds(&p.rect, p.turn.degrees)
            .intersect(&here)
            .is_some()
    })
}

fn paper_cells<'a>(
    engine: &'a dyn Engine,
    sheet: &Sheet,
    looks: &'a RefCell<Looks>,
    widths: &'a mut TextWidthCache,
    merges: &'a [Block],
) -> PaperCells<'a> {
    PaperCells {
        cells: SheetCells {
            engine,
            sheet: sheet.index,
            widths,
            measure: paper_measure,
            looks,
            conds: sheet.conds,
            hide_zeros: !sheet.zeros,
            formulas: sheet.formulas,
        },
        errors: sheet.setup.errors,
        line: engine.paper_sizes().row / UNITS,
        merges,
    }
}

/// An image as the PDF holds it: as it is in the workbook when a PDF can,
/// else its pixels.
fn image_for_paper(
    piece: &Piece,
    inches: f64,
    kept: &Kept,
    source: Option<&Source>,
) -> Option<Picture> {
    /// Dots per inch of pictures on paper.
    const DPI: f64 = 300.0;
    let longest = (inches * DPI).clamp(64.0, 4096.0) as u32;
    let images: Vec<&Media> = piece.svg.iter().chain([&piece.image]).collect();
    for media in images {
        let bytes = match kept.image(media, source) {
            Ok(bytes) => bytes,
            Err(why) => {
                log::warn!("a picture can't be printed: {why}");
                continue;
            }
        };
        match picture::on_paper(&bytes, piece.crop, longest, &draw_svg) {
            Ok(OnPaper::Whole) if bytes.starts_with(&[0xff]) => {
                return Some(Picture::Jpeg(bytes));
            }
            Ok(OnPaper::Whole) => return Some(Picture::Png(bytes)),
            Ok(OnPaper::Jpeg(made)) => return Some(Picture::Jpeg(made)),
            Ok(OnPaper::Pixels(pixels)) => {
                return Some(Picture::Pixels {
                    width: pixels.width,
                    height: pixels.height,
                    rgba: pixels.rgba,
                });
            }
            Err(why) => log::warn!("a picture can't be printed: {why}"),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::IronCalcEngine;

    fn engine(inputs: &[(u32, u32, &str)]) -> IronCalcEngine {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        engine.evaluate();
        engine
    }

    fn order() -> Order {
        Order {
            sheets: vec![0],
            selection: None,
            ignore_area: false,
            file: "Book.xlsx".into(),
            folder: String::new(),
            views: Views::default(),
            kept: Arc::default(),
            source: None,
        }
    }

    fn set(engine: &mut IronCalcEngine, change: impl FnOnce(&mut PageSetup)) {
        let mut page = engine.page_setup(0);
        change(&mut page);
        assert!(engine.set_page_setup(0, &page).is_ok());
    }

    fn texts(items: &[Item]) -> Vec<String> {
        let mut out = Vec::new();
        for item in items {
            match item {
                Item::Text { text, .. } => out.push(text.clone()),
                Item::Group { items, .. } => out.extend(texts(items)),
                _ => {}
            }
        }
        out
    }

    #[test]
    fn objects_stretch_with_their_cells() {
        let screen = SheetLayout::new(100, 20, 20.0, 64.0);
        let paper = SheetLayout::new(100, 20, 22.0, 60.0);
        // From the middle of B2 to the middle of D4.
        let r = with_cells(&Rect::new(96.0, 30.0, 128.0, 40.0), &screen, &paper);
        assert_eq!(r, Rect::new(90.0, 33.0, 120.0, 44.0));
        let lies = lying(&r);
        assert_eq!((lies.w, lies.h), (44.0, 120.0));
        assert_eq!(lying(&lies), r);
    }

    #[test]
    fn empty_pages_print_between_others_only() {
        let mut e = engine(&[(1, 1, "a"), (200, 1, "b")]);
        assert_eq!(Printout::new(&mut e, order()).count(), 5);
        // An empty sheet has none; a print area prints though empty.
        let mut e = engine(&[]);
        assert_eq!(Printout::new(&mut e, order()).count(), 0);
        set(&mut e, |p| {
            p.area = vec![CellArea {
                top: 1,
                left: 1,
                bottom: 200,
                right: 1,
            }];
        });
        assert_eq!(Printout::new(&mut e, order()).count(), 5);
        let all = Order {
            ignore_area: true,
            ..order()
        };
        assert_eq!(Printout::new(&mut e, all).count(), 0);
    }

    #[test]
    fn a_selection_prints_by_itself() {
        let mut e = engine(&[(1, 1, "a"), (3, 2, "b"), (90, 5, "c")]);
        let area = CellArea {
            top: 3,
            left: 1,
            bottom: 4,
            right: 2,
        };
        let chosen = Order {
            selection: Some(vec![area]),
            ..order()
        };
        let mut out = Printout::new(&mut e, chosen);
        assert_eq!(out.count(), 1);
        let page = out.page(&mut e, 0).map(|p| texts(&p.items));
        assert_eq!(page, Some(vec!["b".to_owned()]));
    }

    #[test]
    fn errors_print_as_page_setup_says() {
        let mut e = engine(&[(1, 1, "=1/0"), (2, 1, "x")]);
        for (errors, want) in [
            (PrintErrors::Displayed, vec!["#DIV/0!", "x"]),
            (PrintErrors::Blank, vec!["x"]),
            (PrintErrors::Dash, vec!["--", "x"]),
            (PrintErrors::NotAvailable, vec!["#N/A", "x"]),
        ] {
            set(&mut e, |p| p.errors = errors);
            let page = Printout::new(&mut e, order()).page(&mut e, 0);
            assert_eq!(page.map(|p| texts(&p.items)), Some(to_owned(&want)));
        }
    }

    fn to_owned(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn headers_count_the_pages_and_the_pdf_stops_when_told() {
        let mut e = engine(&[(1, 1, "a"), (80, 1, "b")]);
        set(&mut e, |p| {
            p.head_foot.header = "&L&F&CPage &P of &N".into();
            p.first_page = Some(7);
        });
        let mut out = Printout::new(&mut e, order());
        let page = out.page(&mut e, 1).map(|p| texts(&p.items));
        let page = page.unwrap_or_default();
        assert!(page.contains(&"Book.xlsx".to_owned()), "{page:?}");
        assert!(page.concat().contains("Page 8 of 2"), "{page:?}");
        let stopped = out.pdf(&mut e, (0, 1), &mut |done| done < 1);
        assert_eq!(stopped, Ok(None));
        let whole = out.pdf(&mut e, (0, 1), &mut |_| true);
        assert!(matches!(whole, Ok(Some(pdf)) if pdf.starts_with(b"%PDF")));
    }
}
