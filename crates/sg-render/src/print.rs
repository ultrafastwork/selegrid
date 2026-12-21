//! A sheet on paper: where its pages break, and what is on each, in the
//! display items the grid draws with ([`crate::scene`]). The preview draws
//! them on the canvas and [`crate::pdf`] writes them to a file, so both show
//! the same.
//!
//! Two units: *points of the sheet*, the grid's (96 to an inch), and
//! *points of the paper* (72 to an inch).

use crate::pictures::PictureView;
use crate::scene::{
    Align, Block, CellRoom, CellSource, DEFAULT_FONT_SIZE, Item, LineKind, Pane, Rect, Role,
    SelectionView, draw_pane,
};
use crate::viewport::{Line, SheetLayout};

/// Points of the paper to a point of the sheet, at 100%.
pub const PAPER_POINT: f64 = 0.75;

/// Columns before and after a page that are looked at for texts running
/// into the page: most start at the left.
const SPILL: (usize, usize) = (40, 10);

/// How large the sheet is on paper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scaling {
    Percent(u32),
    /// As large as fits on so many pages (0: as many as it takes), but not
    /// over 100%.
    Fit {
        wide: u32,
        tall: u32,
    },
}

/// What decides where pages break.
#[derive(Debug, Clone)]
pub struct Paging<'a> {
    pub layout: &'a SheetLayout,
    /// Each starts on a page of its own.
    pub areas: Vec<Block>,
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
    /// The lines someone made start a page: sorted.
    pub row_breaks: &'a [u32],
    pub col_breaks: &'a [u32],
    /// Between the margins, in points of the paper.
    pub room: (f64, f64),
    pub scaling: Scaling,
    /// Row numbers and column letters print.
    pub headings: Option<Headings>,
    pub across_first: bool,
}

/// The cells of one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageCells {
    /// Which of the areas.
    pub area: usize,
    /// First and last.
    pub rows: (u32, u32),
    pub cols: (u32, u32),
    /// Which page of its area it is, down and across.
    pub at: (usize, usize),
}

/// The first and last line of each page along one axis.
type Runs = Vec<(u32, u32)>;

/// A sheet cut into pages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pages {
    /// Percent.
    pub scale: u32,
    pub pages: Vec<PageCells>,
}

/// The default font on paper, which the headings are as large as, in points
/// of the sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Headings {
    pub digit: f64,
    pub line: f64,
}

impl Headings {
    /// The row numbers' width and the letters' height: Excel leaves room
    /// for three digits.
    fn sizes(self, last_row: u32) -> (f64, f64) {
        let digits = f64::from(last_row.max(1).ilog10() + 1).max(3.0);
        (digits * self.digit + 33.0 / UNITS, self.line)
    }
}

/// Excel lays a page out in 600ths of an inch: so many to a point of the
/// sheet.
pub const UNITS: f64 = 6.25;

/// Excel leaves 8 of them empty at the end of a page, both ways.
const KEPT_FREE: f64 = 8.0 / 600.0 * 72.0;

/// The room around texts on paper, as Excel has it in its PDFs. `line`: a
/// line of the default font on paper, of one on screen.
pub fn room_on_paper(line: f64) -> CellRoom {
    CellRoom {
        left: 20.0 / UNITS,
        right: 10.0 / UNITS,
        free: 30.0 / UNITS,
        line,
    }
}

/// `layout` as it comes out on paper, `row` and `col` 600ths of an inch to
/// a point of each.
pub fn on_paper(layout: &SheetLayout, row: f64, col: f64) -> SheetLayout {
    SheetLayout {
        rows: layout.rows.resized(|h| (h * row + 1e-6).floor() / UNITS),
        cols: layout.cols.resized(|w| (w * col).round() / UNITS),
        ..layout.clone()
    }
}

/// The lines of `axis` from `first` to `last` cut into pages of `room`:
/// first and last of each. `titles`: lines that repeat on the pages after
/// them.
fn cut(
    axis: &crate::axis::Axis,
    (first, last): (u32, u32),
    breaks: &[u32],
    titles: Option<(u32, u32)>,
    room: f64,
) -> Vec<(u32, u32)> {
    let shown = |from: u32| axis.next_shown(from).filter(|n| *n <= last);
    let mut pages = Vec::new();
    let mut next = shown(first);
    while let Some(start) = next {
        let repeated = titles.map_or(0.0, |t| titles_size(axis, t, start));
        let free = room - repeated + 1e-6;
        let stop = breaks
            .get(breaks.partition_point(|b| *b <= start))
            .map_or(last, |b| (b - 1).min(last));
        // The last line that ends within the page; one at least.
        let reach = axis.start(start) + free;
        let mut end =
            axis.index_at(reach).map_or(
                axis.count(),
                |i| if axis.end(i) <= reach { i } else { i - 1 },
            );
        end = end.clamp(start, stop);
        pages.push((start, end));
        next = (end < last).then(|| shown(end + 1)).flatten();
    }
    pages
}

/// How much of a page starting at line `start` the titles take.
fn titles_size(axis: &crate::axis::Axis, titles: (u32, u32), start: u32) -> f64 {
    let last = titles.1.min(start.saturating_sub(1));
    if last < titles.0 {
        return 0.0;
    }
    axis.end(last) - axis.start(titles.0)
}

impl Paging<'_> {
    /// Each area's pages down and across, at `scale` percent. `forced`:
    /// the breaks someone made in rows and in columns count.
    fn at(&self, scale: u32, forced: (bool, bool)) -> Vec<(Runs, Runs)> {
        let unit = PAPER_POINT * f64::from(scale) / 100.0;
        let none: &[u32] = &[];
        let row_breaks = if forced.0 { self.row_breaks } else { none };
        let col_breaks = if forced.1 { self.col_breaks } else { none };
        self.areas
            .iter()
            .map(|a| {
                let (side, top) = self.headings.map_or((0.0, 0.0), |h| h.sizes(a.bottom));
                let down = cut(
                    &self.layout.rows,
                    (a.top, a.bottom),
                    row_breaks,
                    self.title_rows,
                    self.free().1 / unit - top,
                );
                let across = cut(
                    &self.layout.cols,
                    (a.left, a.right),
                    col_breaks,
                    self.title_cols,
                    self.free().0 / unit - side,
                );
                (down, across)
            })
            .collect()
    }

    /// Between the margins less what Excel keeps free.
    fn free(&self) -> (f64, f64) {
        (self.room.0 - KEPT_FREE, self.room.1 - KEPT_FREE)
    }

    /// The pages, in the order they print.
    pub fn pages(&self) -> Pages {
        let (scale, areas) = match self.scaling {
            Scaling::Percent(p) => (p, self.at(p, (true, true))),
            Scaling::Fit { wide, tall } => {
                // Breaks count where the number of pages is left open.
                let forced = (tall == 0, wide == 0);
                let fits = |p: u32| {
                    self.at(p, forced).iter().all(|(down, across)| {
                        (wide == 0 || across.len() <= wide as usize)
                            && (tall == 0 || down.len() <= tall as usize)
                    })
                };
                // The largest that fits: fewer pages at smaller sizes.
                let (mut low, mut high) = (10, 100);
                while low < high {
                    let middle = u32::midpoint(low, high + 1);
                    if fits(middle) {
                        low = middle;
                    } else {
                        high = middle - 1;
                    }
                }
                (low, self.at(low, forced))
            }
        };
        let mut pages = Vec::new();
        for (area, (down, across)) in areas.iter().enumerate() {
            let mut page = |r: usize, c: usize| {
                pages.push(PageCells {
                    area,
                    rows: down[r],
                    cols: across[c],
                    at: (r, c),
                });
            };
            if self.across_first {
                for r in 0..down.len() {
                    (0..across.len()).for_each(|c| page(r, c));
                }
            } else {
                for c in 0..across.len() {
                    (0..down.len()).for_each(|r| page(r, c));
                }
            }
        }
        Pages { scale, pages }
    }
}

/// How wide Excel prints a thin border, in points of the sheet: the others
/// are as much wider than on the screen.
const BORDER: f64 = 1.28;
/// How wide it prints the thinnest lines (gridlines, "hair" borders), in
/// points of the sheet at 100%: one dot, at any scale.
const HAIR: f64 = 0.16;
/// Lines and fills are this far right of and below the cells' edges, in
/// points of the sheet at 100%: 4 dots, at any scale.
const ASIDE: f64 = 0.64;

/// How a page's cells are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PageLook {
    pub gridlines: bool,
    pub headings: Option<Headings>,
    pub black_and_white: bool,
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
    /// Percent; 0 is 100.
    pub scale: u32,
}

impl PageLook {
    /// A line that stays as wide at any scale.
    fn fixed(&self, width: f64) -> f64 {
        match self.scale {
            0 => width,
            scale => width * 100.0 / f64::from(scale),
        }
    }
}

/// A line or fill of the cells as it is on paper.
fn line_on_paper(item: &mut Item, look: &PageLook) {
    let aside = look.fixed(ASIDE);
    let segments = match item {
        Item::Fill {
            rect,
            role: Role::Rgb(_),
        }
        | Item::Fade { rect, .. } => {
            rect.x += aside;
            rect.y += aside;
            return;
        }
        Item::Lines {
            role: Role::Gridline,
            width,
            segments,
        } => {
            *width = look.fixed(HAIR);
            segments
        }
        Item::Strokes {
            width,
            dash,
            segments,
            ..
        } => {
            if *dash == LineKind::Hair.dash() {
                (*width, *dash) = (look.fixed(HAIR), &[]);
            } else {
                *width *= BORDER;
            }
            segments
        }
        _ => return,
    };
    for at in segments.iter_mut().flatten() {
        // The screen's lines are half a point before the edge.
        *at += 0.5 + aside;
    }
}

/// The shown lines `first..=last`, the first at `pos`.
fn lines(axis: &crate::axis::Axis, (first, last): (u32, u32), mut pos: f64) -> Vec<Line> {
    let mut out = Vec::new();
    let mut next = axis.next_shown(first);
    while let Some(index) = next.filter(|i| *i <= last) {
        let size = axis.size(index);
        out.push(Line { index, pos, size });
        pos += size;
        next = axis.next_shown(index + 1);
    }
    out
}

fn length(lines: &[Line]) -> f64 {
    lines.iter().map(|l| l.size).sum()
}

/// `cols` with a few of the columns around them, for what runs over.
fn with_neighbours(axis: &crate::axis::Axis, cols: &[Line], within: (u32, u32)) -> Vec<Line> {
    let mut out = Vec::with_capacity(cols.len() + SPILL.0 + SPILL.1);
    let Some((first, last)) = cols.first().zip(cols.last()) else {
        return out;
    };
    let mut at = *first;
    for _ in 0..SPILL.0 {
        let Some(index) = axis.prev_shown(at.index - 1).filter(|i| *i >= within.0) else {
            break;
        };
        let size = axis.size(index);
        at = Line {
            index,
            pos: at.pos - size,
            size,
        };
        out.push(at);
    }
    out.reverse();
    out.extend_from_slice(cols);
    let mut at = *last;
    for _ in 0..SPILL.1 {
        let Some(index) = axis.next_shown(at.index + 1).filter(|i| *i <= within.1) else {
            break;
        };
        at = Line {
            index,
            pos: at.end(),
            size: axis.size(index),
        };
        out.push(at);
    }
    out
}

/// The cells of a page in points of the sheet, from its top left corner,
/// and how wide and high they are. `within`: the area the page is of.
pub fn draw_cells(
    layout: &SheetLayout,
    page: &PageCells,
    within: &Block,
    look: &PageLook,
    cells: &mut dyn CellSource,
    pictures: &[PictureView],
) -> (Vec<Item>, (f64, f64)) {
    let repeated = |titles: Option<(u32, u32)>, start: u32| {
        let (first, last) = titles?;
        let last = last.min(start.checked_sub(1)?);
        (first <= last).then_some((first, last))
    };
    let sizes = look.headings.map(|h| h.sizes(within.bottom));
    let (side, top) = sizes.unwrap_or((0.0, 0.0));
    let titles = |axis: &crate::axis::Axis, t: Option<(u32, u32)>, pos: f64| {
        t.map_or_else(Vec::new, |t| lines(axis, t, pos))
    };
    let title_rows = titles(&layout.rows, repeated(look.title_rows, page.rows.0), top);
    let title_cols = titles(&layout.cols, repeated(look.title_cols, page.cols.0), side);
    let (x, y) = (side + length(&title_cols), top + length(&title_rows));
    let rows = lines(&layout.rows, page.rows, y);
    let cols = lines(&layout.cols, page.cols, x);
    let (w, h) = (x + length(&cols), y + length(&rows));
    let around = with_neighbours(&layout.cols, &cols, (within.left, within.right));

    let mut items = Vec::new();
    let merges = cells.merges();
    let selection = SelectionView {
        pictures: pictures.to_vec(),
        hide_gridlines: !look.gridlines,
        ..SelectionView::default()
    };
    // A point of room for the borders at the top and the left.
    let aside = look.fixed(ASIDE);
    let edge = 1.0 + aside;
    let panes = [
        (&rows, &around, &cols, y, h),
        (&title_rows, &around, &cols, top, y),
        (&rows, &title_cols, &title_cols, y, h),
        (&title_rows, &title_cols, &title_cols, top, y),
    ];
    for (rows, cols, inside, y0, y1) in panes {
        let Some((first, last)) = inside.first().zip(inside.last()) else {
            continue;
        };
        if rows.is_empty() {
            continue;
        }
        let area = Rect::new(
            first.pos - edge,
            y0 - edge,
            last.end() - first.pos + 2.0 * edge,
            y1 - y0 + 2.0 * edge,
        );
        let pane = Pane {
            rows,
            cols,
            area,
            clip: true,
            hair: 1.0,
            unit: 1.0,
            edge,
        };
        let from = items.len();
        draw_pane(&mut items, &pane, cells, &selection, layout, &merges);
        // Paper is white, and a pane's own white would cover the lines of
        // the one beside it.
        if let Some(Item::Fill {
            rect,
            role: Role::Background,
        }) = items[from..]
            .iter_mut()
            .find(|i| matches!(i, Item::Fill { rect, role: Role::Background } if *rect == area))
        {
            rect.w = 0.0;
        }
        // The neighbours are there for their texts: their fills would show
        // in the room for the borders.
        for item in &mut items[from..] {
            if let Item::Fill {
                rect,
                role: Role::Rgb(_),
            } = item
            {
                let right = rect.right().min(last.end());
                rect.x = rect.x.max(first.pos);
                rect.w = right - rect.x;
            }
            line_on_paper(item, look);
        }
    }
    items.retain(|i| !matches!(i, Item::Fill { rect, .. } if rect.w <= 0.0));
    if look.gridlines {
        // The screen's lines end each cell: the first ones start them.
        items.push(Item::Lines {
            role: Role::Gridline,
            width: look.fixed(HAIR),
            segments: vec![
                [side + aside, top + aside, w + aside, top + aside],
                [side + aside, top + aside, side + aside, h + aside],
            ],
        });
        // And a box goes around the page.
        let width = look.fixed(BORDER);
        let at = aside - width / 2.0;
        items.push(Item::Outline {
            rect: Rect::new(at, at, w + width, h + width),
            role: Role::Gridline,
            width,
        });
    }
    if look.headings.is_some() {
        let all_rows: Vec<Line> = title_rows.iter().chain(&rows).copied().collect();
        let all_cols: Vec<Line> = title_cols.iter().chain(&cols).copied().collect();
        draw_headings(&mut items, &all_rows, &all_cols, (side, top), (w, h), aside);
    }
    items.retain(
        |i| !matches!(i, Item::Fill { role: Role::Background, rect } if rect.w > w && rect.h > h),
    );
    // Fills reach a little under the next cell's: where two only touch, a
    // PDF viewer shows a seam.
    for item in &mut items {
        if let Item::Fill {
            rect,
            role: Role::Rgb(_),
        } = item
        {
            rect.w += 0.3;
            rect.h += 0.3;
        }
    }
    if look.black_and_white {
        items.iter_mut().for_each(without_color);
    }
    (items, (w, h))
}

/// Cells in black on white; pictures and charts keep their colors.
fn without_color(item: &mut Item) {
    match item {
        Item::Fill { role, .. } | Item::Fade { role, .. } => *role = Role::Background,
        Item::Text { role, .. } | Item::Strokes { role, .. } | Item::Lines { role, .. }
            if *role != Role::Gridline =>
        {
            *role = Role::CellText;
        }
        _ => {}
    }
}

fn column_name(mut n: u32) -> String {
    let mut name = String::new();
    while n > 0 {
        // 0..26 fits.
        name.insert(0, char::from(b'A' + ((n - 1) % 26) as u8));
        n = (n - 1) / 26;
    }
    name
}

/// Row numbers and column letters around the cells.
fn draw_headings(
    items: &mut Vec<Item>,
    rows: &[Line],
    cols: &[Line],
    (side, top): (f64, f64),
    (w, h): (f64, f64),
    aside: f64,
) {
    let mut segments = vec![[0.0, 0.0, w, 0.0], [0.0, 0.0, 0.0, h]];
    segments.push([0.0, top, w, top]);
    segments.push([side, 0.0, side, h]);
    let mut text = |text: String, x: f64, y: f64| {
        items.push(Item::Text {
            text,
            x,
            y,
            align: Align::Center,
            role: Role::CellText,
            font: None,
        });
    };
    for c in cols {
        text(
            column_name(c.index),
            c.pos + c.size / 2.0,
            top / 2.0 + DEFAULT_FONT_SIZE * 0.62,
        );
        segments.push([c.end(), 0.0, c.end(), top]);
    }
    for r in rows {
        text(r.index.to_string(), side / 2.0, r.end() - 1.0);
        segments.push([0.0, r.end(), side, r.end()]);
    }
    segments.iter_mut().flatten().for_each(|at| *at += aside);
    items.push(Item::Lines {
        role: Role::Gridline,
        width: BORDER,
        segments,
    });
}

/// A stretch of a header or footer in one look.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    /// `None`: the workbook's default font.
    pub font: Option<String>,
    pub bold: bool,
    pub italic: bool,
    /// Points of the paper.
    pub size: f64,
    /// 0 none, 1 single, 2 double.
    pub underline: u8,
    pub strike: bool,
    /// 1 raised, -1 lowered.
    pub script: i8,
    /// 0xRRGGBB.
    pub color: Option<u32>,
}

/// What the codes of a header stand for on one page.
#[derive(Debug, Clone, Default)]
pub struct Fields {
    pub page: i64,
    pub pages: usize,
    pub date: String,
    pub time: String,
    pub file: String,
    /// The file's folder, with its last backslash.
    pub folder: String,
    pub sheet: String,
    /// The default font's size.
    pub size: f64,
    /// The theme's colors (0xRRGGBB) by index.
    pub theme: Vec<u32>,
}

/// The left, middle and right parts of a header or footer, line by line.
pub type Sections = [Vec<Vec<Run>>; 3];

/// A theme color's tint as `&K04+039` writes it, applied.
fn tinted(rgb: u32, tint: f64) -> u32 {
    let part = |shift: u32| {
        let c = f64::from((rgb >> shift) & 0xff);
        let c = if tint < 0.0 {
            c * (1.0 + tint)
        } else {
            c + (255.0 - c) * tint
        };
        (c.round().clamp(0.0, 255.0) as u32) << shift
    };
    part(16) | part(8) | part(0)
}

/// Reads Excel's header codes (`&L&"Arial,Bold"&14Page &P of &N`).
pub fn sections(code: &str, fields: &Fields) -> Sections {
    let plain = Run {
        text: String::new(),
        font: None,
        bold: false,
        italic: false,
        size: fields.size,
        underline: 0,
        strike: false,
        script: 0,
        color: None,
    };
    let mut out: Sections = std::array::from_fn(|_| vec![Vec::new()]);
    // Text before any code is in the middle.
    let mut place = 1;
    let mut run = plain.clone();
    fn end(out: &mut Sections, place: usize, run: &mut Run) {
        if !run.text.is_empty() {
            let text = std::mem::take(&mut run.text);
            if let Some(line) = out[place].last_mut() {
                line.push(Run {
                    text,
                    ..run.clone()
                });
            }
        }
    }
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '\n' {
            end(&mut out, place, &mut run);
            out[place].push(Vec::new());
            continue;
        }
        if c == '\r' {
            continue;
        }
        if c != '&' {
            run.text.push(c);
            continue;
        }
        let Some(&code) = chars.get(i) else { break };
        i += 1;
        match code {
            '&' => run.text.push('&'),
            'L' | 'C' | 'R' | 'l' | 'c' | 'r' => {
                end(&mut out, place, &mut run);
                place = match code.to_ascii_uppercase() {
                    'L' => 0,
                    'C' => 1,
                    _ => 2,
                };
                run = plain.clone();
            }
            'P' | 'p' => {
                // `&P+3`: from another number.
                let sign = match chars.get(i) {
                    Some('+') => 1,
                    Some('-') => -1,
                    _ => 0,
                };
                let digits: String = chars[(i + 1).min(chars.len())..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let mut page = fields.page;
                if sign != 0
                    && let Ok(by) = digits.parse::<i64>()
                {
                    page += sign * by;
                    i += 1 + digits.len();
                }
                run.text.push_str(&page.to_string());
            }
            'N' | 'n' => run.text.push_str(&fields.pages.to_string()),
            'D' | 'd' => run.text.push_str(&fields.date),
            'T' | 't' => run.text.push_str(&fields.time),
            'F' | 'f' => run.text.push_str(&fields.file),
            'Z' | 'z' => run.text.push_str(&fields.folder),
            'A' | 'a' => run.text.push_str(&fields.sheet),
            // A picture: kept in the file, not drawn.
            'G' | 'g' => {}
            '"' => {
                end(&mut out, place, &mut run);
                let name: String = chars[i..].iter().take_while(|c| **c != '"').collect();
                i += name.chars().count() + 1;
                let (font, style) = name.split_once(',').unwrap_or((&name, ""));
                run.font = (font != "-").then(|| font.to_owned());
                let style = style.to_ascii_lowercase();
                run.bold = style.contains("bold");
                run.italic = style.contains("italic") || style.contains("oblique");
            }
            '0'..='9' => {
                end(&mut out, place, &mut run);
                let mut size = code.to_digit(10).unwrap_or(0);
                while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    size = size.saturating_mul(10).saturating_add(d);
                    i += 1;
                }
                if (1..=409).contains(&size) {
                    run.size = f64::from(size);
                }
            }
            'K' | 'k' => {
                end(&mut out, place, &mut run);
                let rest: String = chars[i..].iter().take(6).collect();
                let theme = (rest.len() == 6 && matches!(rest.as_bytes()[2], b'+' | b'-'))
                    .then(|| {
                        let index: usize = rest.get(..2)?.parse().ok()?;
                        let tint: f64 = rest.get(2..)?.parse().ok()?;
                        Some(tinted(*fields.theme.get(index)?, tint / 100.0))
                    })
                    .flatten();
                let color = theme.or_else(|| u32::from_str_radix(&rest, 16).ok());
                if rest.chars().count() == 6 {
                    i += 6;
                }
                run.color = color;
            }
            'B' | 'b' | 'I' | 'i' | 'U' | 'u' | 'E' | 'e' | 'S' | 's' | 'X' | 'x' | 'Y' | 'y' => {
                end(&mut out, place, &mut run);
                let other = |now: u8, to: u8| if now == to { 0 } else { to };
                match code.to_ascii_uppercase() {
                    'B' => run.bold = !run.bold,
                    'I' => run.italic = !run.italic,
                    'U' => run.underline = other(run.underline, 1),
                    'E' => run.underline = other(run.underline, 2),
                    'S' => run.strike = !run.strike,
                    'X' => run.script = i8::from(run.script != 1),
                    _ => run.script = if run.script == -1 { 0 } else { -1 },
                }
            }
            _ => {}
        }
    }
    end(&mut out, place, &mut run);
    for part in &mut out {
        if part.iter().all(Vec::is_empty) {
            part.clear();
        }
    }
    out
}

/// Where a header or footer goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadPlace {
    /// Its left and right ends, in points of the paper.
    pub left: f64,
    pub right: f64,
    /// Where it starts (a header's top, a footer's bottom).
    pub at: f64,
    pub footer: bool,
    /// Its size changes with the sheet's.
    pub scale: f64,
}

/// A header or footer's texts, in points of the paper. `font` gives a
/// run's key, `width` a text's width at a size.
pub fn draw_head(
    items: &mut Vec<Item>,
    parts: &Sections,
    place: &HeadPlace,
    font: &mut dyn FnMut(&Run) -> u32,
    width: &mut dyn FnMut(u32, f64, &str) -> f64,
) {
    for (i, lines) in parts.iter().enumerate() {
        let tall = |line: &[Run]| {
            let most = line.iter().map(|r| r.size).fold(0.0, f64::max);
            let size = if most > 0.0 { most } else { 11.0 };
            (size * place.scale, size * place.scale * 1.22)
        };
        let total: f64 = lines.iter().map(|l| tall(l).1).sum();
        let mut y = if place.footer {
            place.at - total
        } else {
            place.at
        };
        for line in lines {
            let (size, height) = tall(line);
            y += height;
            let runs: Vec<(u32, f64, f64, &Run)> = line
                .iter()
                .map(|r| {
                    let key = font(r);
                    let small = if r.script == 0 { 1.0 } else { 0.65 };
                    let size = r.size * place.scale * small;
                    (key, size, width(key, size, &r.text), r)
                })
                .collect();
            let wide: f64 = runs.iter().map(|r| r.2).sum();
            let mut x = match i {
                0 => place.left,
                1 => (place.left + place.right - wide) / 2.0,
                _ => place.right - wide,
            };
            for (key, own, w, r) in runs {
                let role = r.color.map_or(Role::CellText, Role::Rgb);
                // Different sizes stand on one baseline.
                let base = y - 0.22 * size;
                let lift = match r.script {
                    1 => 0.33 * size,
                    -1 => -0.14 * size,
                    _ => 0.0,
                };
                let bottom = base - lift + 0.22 * own;
                let mut lines = Vec::new();
                if r.underline > 0 {
                    let u = bottom - 0.22 * own + 0.1 * own;
                    lines.push([x, u, x + w, u]);
                    if r.underline > 1 {
                        lines.push([x, u + 0.1 * own, x + w, u + 0.1 * own]);
                    }
                }
                if r.strike {
                    let s = bottom - 0.5 * own;
                    lines.push([x, s, x + w, s]);
                }
                if !lines.is_empty() {
                    items.push(Item::Lines {
                        role,
                        width: 0.06 * own,
                        segments: lines,
                    });
                }
                items.push(Item::Text {
                    text: r.text.clone(),
                    x,
                    y: bottom,
                    align: Align::Left,
                    role,
                    font: Some((key, own)),
                });
                x += w;
            }
        }
    }
}

/// The color a role has on paper (0xRRGGBB) and its opacity.
pub fn paper_color(role: Role) -> (u32, f32) {
    match role {
        Role::Background => (0xff_ff_ff, 1.0),
        Role::Rgb(rgb) | Role::FontRgb(rgb) => (rgb, 1.0),
        Role::Ink { rgb, alpha, .. } => (rgb, f32::from(alpha) / 255.0),
        Role::Header => (0xf5_f5_f5, 1.0),
        Role::ButtonFrame | Role::PictureFrame => (0xab_ab_ab, 1.0),
        _ => (0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::CellText;

    fn area(top: u32, left: u32, bottom: u32, right: u32) -> Block {
        Block {
            top,
            left,
            bottom,
            right,
        }
    }

    /// 100 rows of 20, 20 columns of 64.
    fn layout() -> SheetLayout {
        SheetLayout::new(100, 20, 20.0, 64.0)
    }

    fn paging(layout: &SheetLayout, a: Block) -> Paging<'_> {
        Paging {
            layout,
            areas: vec![a],
            title_rows: None,
            title_cols: None,
            row_breaks: &[],
            col_breaks: &[],
            // 10 columns and 20 rows, and what Excel keeps free.
            room: (480.0 + KEPT_FREE, 300.0 + KEPT_FREE),
            scaling: Scaling::Percent(100),
            headings: None,
            across_first: false,
        }
    }

    fn rows(p: &Pages) -> Vec<(u32, u32)> {
        p.pages
            .iter()
            .filter(|p| p.at.1 == 0)
            .map(|p| p.rows)
            .collect()
    }

    #[test]
    fn pages_hold_whole_lines_and_go_down_first() {
        let l = layout();
        let mut p = paging(&l, area(1, 1, 45, 12));
        let pages = p.pages();
        assert_eq!(rows(&pages), [(1, 20), (21, 40), (41, 45)]);
        assert_eq!(pages.pages.len(), 6);
        assert_eq!((pages.pages[1].at, pages.pages[3].at), ((1, 0), (0, 1)));
        p.across_first = true;
        assert_eq!(p.pages().pages[1].cols, (11, 12));
    }

    #[test]
    fn breaks_titles_and_hidden_lines_count() {
        let mut l = layout();
        let a = area(1, 1, 45, 5);
        let mut p = paging(&l, a);
        p.row_breaks = &[5, 30];
        assert_eq!(rows(&p.pages()), [(1, 4), (5, 24), (25, 29), (30, 45)]);
        p.row_breaks = &[];
        p.title_rows = Some((2, 3));
        // Not repeated on the page they are on.
        assert_eq!(rows(&p.pages()), [(1, 20), (21, 38), (39, 45)]);
        for r in 5..=24 {
            l.rows.set_size(r, 0.0);
        }
        let p = paging(&l, a);
        assert_eq!(rows(&p.pages()), [(1, 40), (41, 45)]);
        // A line higher than a page has one of its own.
        l.rows.set_size(2, 900.0);
        let p = paging(&l, area(1, 1, 3, 1));
        assert_eq!(rows(&p.pages()), [(1, 1), (2, 2), (3, 3)]);
    }

    #[test]
    fn fitting_shrinks_and_ignores_breaks_where_the_pages_are_counted() {
        let l = layout();
        let mut p = paging(&l, area(1, 1, 45, 12));
        p.row_breaks = &[5];
        p.scaling = Scaling::Fit { wide: 1, tall: 0 };
        let pages = p.pages();
        // 12 columns of 48 points in 480.
        assert_eq!(pages.scale, 83);
        // As many pages down as it takes: the breaks there count.
        assert_eq!(rows(&pages), [(1, 4), (5, 28), (29, 45)]);
        p.scaling = Scaling::Fit { wide: 1, tall: 1 };
        assert_eq!(p.pages().pages.len(), 1);
        p.areas = vec![area(1, 1, 2, 2)];
        assert_eq!(p.pages().scale, 100);
    }

    fn fields() -> Fields {
        Fields {
            page: 3,
            pages: 9,
            file: "Book1.xlsx".to_owned(),
            sheet: "Data".to_owned(),
            size: 11.0,
            theme: vec![0xff_ff_ff, 0, 0xe7_e6_e6],
            ..Fields::default()
        }
    }

    #[test]
    fn header_codes_are_read() {
        let text = |part: &[Vec<Run>]| -> Vec<String> {
            part.iter()
                .map(|l| l.iter().map(|r| r.text.as_str()).collect())
                .collect()
        };
        let s = sections(
            "&L&\"Arial,Bold Italic\"&14&A\nsecond&CPage &P of &N&R&K00FF00R&&D &P+2",
            &fields(),
        );
        assert_eq!(text(&s[0]), ["Data", "second"]);
        assert_eq!(text(&s[1]), ["Page 3 of 9"]);
        assert_eq!(text(&s[2]), ["R&D 5"]);
        let first = &s[0][0][0];
        assert_eq!(first.font.as_deref(), Some("Arial"));
        assert!(first.bold && first.italic && first.size == 14.0);
        assert_eq!(s[2][0][0].color, Some(0x00_ff_00));
        // Plain text is in the middle; formats end with their part.
        let s = sections("&BTotal&B &Uall&L", &fields());
        assert_eq!(text(&s[1]), ["Total all"]);
        assert!(s[1][0][0].bold && !s[1][0][1].bold && s[1][0][2].underline == 1);
        assert!(s[0].is_empty());
        let dark = sections("&K01+000x&K02-050y", &fields());
        assert_eq!(dark[1][0][0].color, Some(0));
        assert_eq!(dark[1][0][1].color, Some(0x74_73_73));
    }

    struct Words;

    impl CellSource for Words {
        fn cell(&self, row: u32, col: u32) -> Option<CellText> {
            (col == 1).then(|| {
                let text = if row == 21 {
                    "x".repeat(150)
                } else {
                    row.to_string()
                };
                CellText::plain(text, Align::Left)
            })
        }

        fn text_width(&mut self, text: &str, _: &crate::scene::TextLook) -> f64 {
            7.0 * text.len() as f64
        }

        fn decor(&self, row: u32, _: u32) -> crate::scene::Decor {
            crate::scene::Decor {
                fill: (row == 21).then_some(0x92_d0_50),
                ..Default::default()
            }
        }
    }

    #[test]
    fn a_page_holds_its_cells_titles_and_what_runs_into_it() {
        let l = layout();
        let a = area(1, 1, 45, 12);
        let look = PageLook {
            title_rows: Some((1, 1)),
            ..PageLook::default()
        };
        let page = |rows, cols| PageCells {
            area: 0,
            rows,
            cols,
            at: (0, 0),
        };
        let texts = |items: &[Item]| -> Vec<String> {
            items
                .iter()
                .filter_map(|i| match i {
                    Item::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let (items, size) = draw_cells(&l, &page((22, 24), (1, 3)), &a, &look, &mut Words, &[]);
        assert_eq!(size, (192.0, 80.0));
        assert_eq!(texts(&items), ["22", "23", "24", "1"]);
        // The long text of A21 goes on on the page to the right.
        let (items, _) = draw_cells(&l, &page((21, 21), (5, 8)), &a, &look, &mut Words, &[]);
        assert!(texts(&items).iter().any(|t| t.len() == 150));
        // The columns beside the page leave no color at its edges.
        let fills: Vec<(f64, f64)> = items
            .iter()
            .filter_map(|i| match i {
                Item::Fill {
                    rect,
                    role: Role::Rgb(_),
                } => Some((rect.x, rect.right())),
                _ => None,
            })
            .collect();
        assert!(!fills.is_empty());
        assert!(
            fills.iter().all(|f| f.0 >= 0.0 && f.1 <= 257.0),
            "{fills:?}"
        );
        let heads = PageLook {
            headings: Some(Headings {
                digit: 7.0,
                line: 20.0,
            }),
            ..look
        };
        let (items, size) = draw_cells(&l, &page((1, 2), (1, 2)), &a, &heads, &mut Words, &[]);
        assert!(size.0 > 128.0 && size.1 > 40.0);
        assert!(texts(&items).contains(&"B".to_owned()));
        // No pane's white covers the lines of the one beside it.
        let white =
            |i: &Item| matches!(i, Item::Fill { rect, role: Role::Background } if rect.w > 0.0);
        assert!(!items.iter().any(white));
    }

    #[test]
    fn borders_shrink_with_the_scale_and_hair_lines_do_not() {
        let widths = |scale, kind: LineKind| -> Vec<f64> {
            let look = PageLook {
                scale,
                ..PageLook::default()
            };
            let mut item = Item::Strokes {
                role: Role::Rgb(0),
                width: 1.0,
                dash: kind.dash(),
                segments: vec![[0.0, 19.5, 64.0, 19.5]],
            };
            line_on_paper(&mut item, &look);
            match item {
                // On paper: points of the sheet, scaled, 72 to 96.
                Item::Strokes {
                    width, segments, ..
                } => [width, segments[0][1] - 20.0]
                    .map(|w| (w * 0.75 * f64::from(scale)).round() / 100.0)
                    .to_vec(),
                _ => Vec::new(),
            }
        };
        assert_eq!(widths(100, LineKind::Thin), [0.96, 0.48]);
        assert_eq!(widths(50, LineKind::Thin), [0.48, 0.48]);
        assert_eq!(widths(100, LineKind::Hair), [0.12, 0.48]);
        assert_eq!(widths(50, LineKind::Hair), [0.12, 0.48]);
    }
}
