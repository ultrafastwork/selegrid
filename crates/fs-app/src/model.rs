//! What the grid shows and what input does to it. Plain Rust: the NSH view
//! in [`crate::grid`] only forwards events here, so all of this is tested
//! without a window.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fs_calc::style::FormatChange;
use fs_calc::{CondLook, Engine, MAX_COLS, MAX_ROWS, ValueKind};
use fs_core::command::{SetAutoRowHeights, SetColumnWidths, SetFrozenPanes, SetRowHeights};
use fs_core::fill::FillDirection;
use fs_core::format::{FormatCells, Formatting};
use fs_core::navigation::{
    Direction, NavContext, NavKey, NavMods, Navigator, SheetData, page, select_all_or_region,
};
use fs_core::{
    Advance, CellEditor, CellRange, CellRef, Command, Edit, EditDone, EditKind, History, RecalcJob,
    RulesLeft, Selection, Workbook,
};
use fs_render::scene::{
    self, Align, Bar, Block, CELL_PADDING, CellSource, CellText, Decor, RefOutline, ResizeGuide,
    Scene, SelectionView, TextLook,
};

use crate::clipboard::{ClipTask, CopyMode};
use crate::filters::FilterChoice;
use crate::formatting::Painter;
use crate::looks::{CellStyle, Looks};
use crate::sheets::{SheetTab, tabs_of};
use crate::shortcuts::SelectMode;
use crate::view::LeftView;
use fs_core::find::FindOptions;

use crate::data::Dialog;
use crate::document::{Document, Exporting, FileTask, OpenedFile, SaveState};
use crate::editing::{Alert, Input};
use fs_render::units::{
    MAX_COLUMN_WIDTH_CHARS, MAX_ROW_HEIGHT_PT, column_chars_to_points, row_points_to_pt,
    row_pt_to_points,
};
use fs_render::{Hit, SheetLayout, Span, TextWidthCache, Viewport};

/// The font cells are drawn in (Excel's default, Calibri 11 pt).
pub const CELL_FONT: &str = "14.6667px Calibri";

/// Height of the column-letter band: one default row.
pub const HEADER_HEIGHT: f64 = 20.0;

/// The most rows or columns one resize or autofit changes together. Past
/// it (say, every column selected) only the one under the pointer changes:
/// each is a separate size in the engine and the file.
pub const MAX_LINES_PER_RESIZE: u64 = 1000;

/// The most rows a format change fits to their text; past it (formatting
/// whole columns of a big sheet) the rest keep their height, to stay quick.
pub const MAX_REFIT_ROWS: usize = 10_000;

/// Edits writing more cells than this (a paste, a fill, their undo) run on
/// the recalculation worker: 50,000 typed cells take about 50 ms.
pub const WORKER_CELLS: u64 = 50_000;

/// A sheet as the keys see it: lines of size 0 are hidden.
pub(crate) struct Shown<'a, S> {
    pub sheet: S,
    pub layout: &'a SheetLayout,
}

impl<S: SheetData> SheetData for Shown<'_, S> {
    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.sheet.is_blank(row, col)
    }

    fn used_extent(&self) -> Option<(u32, u32)> {
        self.sheet.used_extent()
    }

    fn merges(&self) -> Vec<CellRange> {
        self.sheet.merges()
    }

    fn shown(&self, cell: CellRef, dir: Direction) -> Option<CellRef> {
        let CellRef { row, col } = cell;
        match dir {
            Direction::Up => self.layout.rows.prev_shown(row),
            Direction::Down => self.layout.rows.next_shown(row),
            Direction::Left => self.layout.cols.prev_shown(col),
            Direction::Right => self.layout.cols.next_shown(col),
        }
        .map(|line| match dir {
            Direction::Up | Direction::Down => CellRef { row: line, col },
            Direction::Left | Direction::Right => CellRef { row, col: line },
        })
    }
}

/// Counts the workbooks opened ([`GridModel::generation`]).
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// How close (points) to the view's bottom or right edge a drag starts to
/// scroll, besides past it.
const AUTO_SCROLL_EDGE: f64 = 2.0;

/// Measures `text` in `font` (a CSS font shorthand), in points.
pub type Measure = fn(font: &str, text: &str) -> f64;

/// Whether `text` is a shown number (digits, separators, signs, currency,
/// percent, exponent), whose width is the sum of its characters'.
fn is_numeric_text(text: &str) -> bool {
    text.len() <= 64
        && text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || b" .,-+()$%E/:".contains(&b))
}

/// The cells of one sheet as the grid draws them.
pub(crate) struct SheetCells<'a> {
    pub(crate) engine: &'a dyn Engine,
    pub(crate) sheet: u32,
    pub(crate) widths: &'a mut TextWidthCache,
    pub(crate) measure: Measure,
    pub(crate) looks: &'a RefCell<Looks>,
    /// Draw the sheet's conditional formats (it has some).
    pub(crate) conds: bool,
    /// Cells that hold zero stay empty.
    pub(crate) hide_zeros: bool,
    /// Formulas show instead of values.
    pub(crate) formulas: bool,
}

impl SheetCells<'_> {
    fn style(&self, row: u32, col: u32) -> CellStyle {
        let index = self.engine.style_index(self.sheet, row, col);
        let mut looks = self.looks.borrow_mut();
        let style = looks.get(self.engine, index);
        match self.cond(row, col) {
            Some(cond) => looks.with_cond(style, &cond),
            None => style,
        }
    }

    /// What the cell holds, as Excel shows it while formulas do: numbers
    /// without their format, everything at the left.
    fn content(&self, row: u32, col: u32) -> Option<CellText> {
        let text = self.engine.content(self.sheet, row, col).ok()?;
        let style = self.style(row, col);
        Some(CellText {
            text: one_line(text),
            align: style.align.unwrap_or(Align::Left),
            look: style.text,
            number: false,
            fill: None,
        })
    }

    fn is_zero(&self, row: u32, col: u32) -> bool {
        let shown = self.engine.display_as(self.sheet, row, col, "General");
        shown.is_ok_and(|s| s.text == "0")
    }

    fn cond(&self, row: u32, col: u32) -> Option<Arc<CondLook>> {
        if !self.conds {
            return None;
        }
        self.engine.cond_look(self.sheet, row, col)
    }
}

impl CellSource for SheetCells<'_> {
    fn cell(&self, row: u32, col: u32) -> Option<CellText> {
        let kind = self.engine.value_kind(self.sheet, row, col).ok()?;
        if kind == ValueKind::Empty {
            return None;
        }
        if self.formulas {
            return self.content(row, col);
        }
        if self.hide_zeros && kind == ValueKind::Number && self.is_zero(row, col) {
            return None;
        }
        let cond = self.cond(row, col);
        if cond.as_ref().is_some_and(|c| c.hide_value) {
            return None;
        }
        let shown = match cond.as_ref().and_then(|c| c.format.as_deref()) {
            Some(code) => self.engine.display_as(self.sheet, row, col, code),
            None => self.engine.display(self.sheet, row, col),
        }
        .ok()?;
        let style = self.style(row, col);
        let mut look = style.text;
        if shown.color.is_some() {
            look.color = shown.color;
        }
        let text = if shown.hashes {
            // Can't be shown in its format: the cell fills with #.
            "#".repeat(64)
        } else if look.wrap {
            shown.text
        } else {
            one_line(shown.text)
        };
        Some(CellText {
            text,
            align: style.align.unwrap_or_else(|| default_align(kind)),
            look,
            number: kind == ValueKind::Number || shown.hashes,
            fill: shown.fill,
        })
    }

    fn is_blank(&self, row: u32, col: u32) -> bool {
        self.engine.is_blank(self.sheet, row, col).unwrap_or(true)
    }

    fn text_width(&mut self, text: &str, look: &TextLook) -> f64 {
        let measure = self.measure;
        let mut looks = self.looks.borrow_mut();
        let font = looks.css(look.font, look.size);
        if is_numeric_text(text) {
            // Numbers are summed from each character's cached width: their
            // digits are all as wide (tabular), and scrolling shows new
            // numbers every frame, too many to measure each. NSH rounds a
            // width up to a whole point, so a run of each is measured.
            const RUN: usize = 16;
            let one = |font: &str, c: &str| measure(font, &c.repeat(RUN)) / RUN as f64;
            return text
                .chars()
                .map(|c| {
                    let mut buf = [0u8; 4];
                    self.widths.width(font, c.encode_utf8(&mut buf), one)
                })
                .sum();
        }
        self.widths.width(font, text, measure)
    }

    fn decor(&self, row: u32, col: u32) -> Decor {
        self.style(row, col).decor
    }

    fn merges(&self) -> Vec<Block> {
        self.engine
            .merged_areas(self.sheet)
            .into_iter()
            .map(|a| Block {
                top: a.top,
                left: a.left,
                bottom: a.bottom,
                right: a.right,
            })
            .collect()
    }

    fn has_bars(&self) -> bool {
        self.conds
    }

    fn bar(&self, row: u32, col: u32) -> Option<Bar> {
        let b = self.cond(row, col)?.bar?;
        Some(Bar {
            from: b.from,
            to: b.to,
            color: b.color,
            gradient: b.gradient,
            leftward: b.leftward,
            border: b.border,
            axis: b.axis,
        })
    }

    fn fit_number(&mut self, row: u32, col: u32, chars: usize) -> Option<String> {
        self.engine.general_fit(self.sheet, row, col, chars)
    }
}

/// Excel's default alignment: numbers right, booleans and errors centered,
/// text left.
fn default_align(kind: ValueKind) -> Align {
    match kind {
        ValueKind::Number => Align::Right,
        ValueKind::Boolean | ValueKind::Error => Align::Center,
        ValueKind::Text | ValueKind::Empty => Align::Left,
    }
}

/// A cell's text as Excel draws it with Wrap Text off: on one line, line
/// breaks left out. (The canvas draws nothing for text with a break in it.)
fn one_line(text: String) -> String {
    if text.contains(['\n', '\r']) {
        text.chars().filter(|c| !matches!(c, '\n' | '\r')).collect()
    } else {
        text
    }
}

/// Per-frame costs of the grid's drawing, for the scroll benchmark.
#[derive(Debug, Default, Clone)]
pub struct DrawStats {
    /// Building the display list and recording it, per drawing.
    pub record: Vec<Duration>,
    /// Display-list items per drawing.
    pub items: Vec<usize>,
}

/// A press held down and moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// Extending the selection (from a cell or a header).
    Select,
    /// Pointing at a range for the formula being edited.
    Point,
    /// Resizing column `col`, which starts at `start` in the view; the
    /// pointer was `grab` points right of its edge when pressed.
    ResizeCol {
        col: u32,
        start: f64,
        grab: f64,
        size: f64,
        initial: f64,
    },
    /// Resizing row `row`, as columns.
    ResizeRow {
        row: u32,
        start: f64,
        grab: f64,
        size: f64,
        initial: f64,
    },
    /// Dragging the fill handle of `source`; `target`: where it fills.
    Fill {
        source: CellRange,
        target: Option<(fs_core::fill::FillDirection, CellRange)>,
    },
    /// Moving or resizing the selected pictures ([`crate::pictures`]).
    Picture,
}

/// The pointer's shape over the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PointerShape {
    #[default]
    Normal,
    ColResize,
    RowResize,
    /// Over the fill handle.
    Crosshair,
    /// Over a picture.
    Move,
    /// Over a picture's handle, by how it resizes: in eighths of a turn
    /// clockwise from left and right (0 to 3).
    Handle(u8),
}

/// Modifier keys held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// A key the grid acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridKey {
    Nav(NavKey),
    /// Ctrl+A.
    SelectAll,
    /// Shift+Space.
    WholeRows,
    /// Ctrl+Space.
    WholeCols,
    /// Ctrl+Z.
    Undo,
    /// Ctrl+Y.
    Redo,
    /// Delete: clears the selected cells' contents.
    Delete,
    /// Backspace: edits the active cell from empty.
    Backspace,
    /// F2: edits the active cell.
    StartEdit,
    /// Enter, Shift+Enter, Tab, Shift+Tab (not editing): moves inside the
    /// selection.
    Advance(Advance),
    /// Escape: ends copy mode and the format painter.
    Escape,
    /// Ctrl+D.
    FillDown,
    /// Ctrl+R.
    FillRight,
}

/// Everything the grid view shows. The view bumps its revision after
/// every change.
pub struct GridModel {
    pub workbook: Workbook,
    pub history: History,
    pub sheet: u32,
    pub layout: SheetLayout,
    pub viewport: Viewport,
    pub selection: Selection,
    pub navigator: Navigator,
    pub guide: Option<ResizeGuide>,
    pub drag: Option<Drag>,
    /// Where the pointer was last seen during a drag (view points; may be
    /// outside the view).
    pub(crate) pointer: (f64, f64),
    /// The last error or hint for the status bar.
    pub message: Option<String>,
    widths: TextWidthCache,
    pub(crate) measure: Measure,
    /// How each format index is drawn.
    pub(crate) looks: RefCell<Looks>,
    pub stats: Option<DrawStats>,
    /// The cell being edited, if any.
    pub editor: Option<CellEditor>,
    /// Bumped when the model changes the editor's text or selection itself
    /// (starting, pointing, F4): the view copies them into the text box.
    pub push: u64,
    /// The text the editor's text box last reported (empty while nothing
    /// is edited).
    pub(crate) box_seen: String,
    /// The editor was opened by typing that waited, and its text box may
    /// not have been given that text yet.
    pub(crate) box_behind: bool,
    /// The editor is hidden: its commit waits for a recalculation.
    pub hide_editor: bool,
    /// The column Tab started from, where Enter goes back to.
    pub(crate) tab_origin: Option<u32>,
    /// Typing whose wrap and row height wait for the recalculation it
    /// started: the cell, and whether the text had line breaks.
    pub(crate) pending_fit: Option<(CellRef, bool)>,
    /// The format painter, armed.
    pub(crate) painter: Option<Painter>,
    /// What F4 makes again.
    pub(crate) last_action: Option<Input>,
    /// What Shift+F4 looks for again.
    pub last_find: Option<FindOptions>,
    /// F8 or Shift+F8 is on.
    pub(crate) select_mode: SelectMode,
    /// The cells copied or cut (marching ants), if any.
    pub copied: Option<CopyMode>,
    /// How many copies were made (each copy's id).
    pub(crate) copies: u64,
    /// Clipboard work for the view.
    pub(crate) clip_task: Option<ClipTask>,
    /// The modifier keys during a drag (a fill takes Ctrl).
    pub(crate) drag_mods: Mods,
    /// What the worker is doing besides recalculating ("Pasting..."), for
    /// the status bar.
    pub(crate) busy_label: Option<&'static str>,
    /// Input held while the engine recalculates.
    pub(crate) queue: VecDeque<Input>,
    /// A recalculation for the view to run on a worker thread.
    pub(crate) job: Option<RecalcJob>,
    /// When the running recalculation started.
    pub(crate) calc_since: Option<Instant>,
    /// A recalculation has been timed (until then, they run on a worker).
    pub(crate) recalc_measured: bool,
    /// What the conditional formats in view still need, as last drawn.
    pub(crate) rules_left: RulesLeft,
    /// They can't be read: drawn without them.
    pub(crate) rules_off: bool,
    /// The page breaks the grid marks.
    pub(crate) page_marks: Option<crate::printing::setup::PageMarks>,
    /// What the grid showed when the engine went out to recalculate.
    pub(crate) frozen_scene: Option<Scene>,
    /// What the formula bar showed then.
    pub(crate) frozen_content: String,
    /// Messages for the view to show in a dialog.
    pub alerts: VecDeque<Alert>,
    /// A window of ours for the view to open.
    pub dialog: Option<Dialog>,
    /// The selection's totals, for the status bar.
    pub(crate) totals: Option<crate::totals::Totals>,
    /// A filter's list for the view to open.
    pub filter_menu: Option<FilterChoice>,
    /// A cell's list for the view to open.
    pub valid_list: Option<crate::valid::ListChoice>,
    /// How the entry being checked, or asked about, goes on.
    pub(crate) entry: Option<crate::editing::Commit>,
    /// The worker just went to check one.
    pub(crate) entry_out: bool,
    /// The validation the engine is looking at for the window.
    pub(crate) checked_rule: Option<Box<(crate::valid::ValidDraft, fs_calc::Validation)>>,
    /// The file behind the workbook.
    pub doc: Document,
    /// The export the engine is out doing, if any.
    pub(crate) exporting: Option<Exporting>,
    /// Exported bytes for the view to write.
    pub(crate) file_task: Option<FileTask>,
    /// How the last Save went.
    pub save_state: SaveState,
    /// The file being saved, for the status bar.
    pub(crate) saving: Option<String>,
    /// A file is being opened (its name): input waits, as Excel's does.
    pub opening: Option<String>,
    /// A file opened while the engine was out, put in when it is back.
    pub(crate) pending_open: Option<OpenedFile>,
    /// When input last came (AutoRecover waits for a pause).
    pub(crate) last_input: Instant,
    /// The sheet tabs, as of the last change.
    pub(crate) tabs: Vec<SheetTab>,
    /// The active sheet's id: it stays active when sheets move.
    pub(crate) active_id: u32,
    /// How the active sheet is shown (zoom, gridlines, ...), and the others
    /// when they were left, by their ids.
    pub(crate) view: fs_calc::SheetView,
    pub(crate) views: HashMap<u32, LeftView>,
    /// The changes of views Excel would ask to save.
    pub(crate) view_changes: u64,
    /// The grid's size on screen, and the device pixels to a point of it.
    pub(crate) screen: (f64, f64),
    pub(crate) ratio: f64,
    /// A search out on the worker, and the selection it stays in.
    pub(crate) searching: Option<Option<CellRange>>,
    /// The last export took long (AutoRecover waits for a longer pause).
    pub(crate) slow_export: bool,
    /// Tells this workbook from the ones opened before it.
    pub(crate) generation: u64,
    /// The pictures over the cells.
    pub(crate) pictures: crate::pictures::Pictures,
    /// The charts among them, as drawn.
    pub(crate) charts: crate::charts::Charts,
}

impl GridModel {
    /// The grid of `sheet`, scrolled to the top left, A1 selected.
    pub fn new(workbook: Workbook, sheet: u32, measure: Measure) -> Self {
        let layout = layout_of(workbook.engine(), sheet);
        let looks = RefCell::new(Looks::new(workbook.engine()));
        let tabs = tabs_of(workbook.engine());
        let active_id = tabs.get(sheet as usize).map(|t| t.id).unwrap_or_default();
        let mut model = Self {
            pictures: crate::pictures::Pictures::default(),
            charts: crate::charts::Charts::default(),
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            tabs,
            active_id,
            view: fs_calc::SheetView::default(),
            views: HashMap::new(),
            view_changes: 0,
            screen: (0.0, 0.0),
            ratio: 1.0,
            searching: None,
            looks,
            workbook,
            history: History::new(),
            sheet,
            layout,
            viewport: Viewport {
                header_height: HEADER_HEIGHT,
                header_width: scene::row_header_width(1),
                ..Viewport::default()
            },
            selection: Selection::default(),
            navigator: Navigator::default(),
            guide: None,
            drag: None,
            pointer: (0.0, 0.0),
            message: None,
            widths: TextWidthCache::new(),
            measure,
            stats: None,
            editor: None,
            push: 0,
            box_seen: String::new(),
            box_behind: false,
            hide_editor: false,
            tab_origin: None,
            pending_fit: None,
            painter: None,
            last_action: None,
            last_find: None,
            select_mode: SelectMode::Normal,
            copied: None,
            copies: 0,
            clip_task: None,
            drag_mods: Mods::default(),
            busy_label: None,
            queue: VecDeque::new(),
            job: None,
            calc_since: None,
            recalc_measured: false,
            rules_left: RulesLeft::Nothing,
            rules_off: false,
            page_marks: None,
            frozen_scene: None,
            frozen_content: String::new(),
            alerts: VecDeque::new(),
            dialog: None,
            totals: None,
            filter_menu: None,
            valid_list: None,
            entry: None,
            entry_out: false,
            checked_rule: None,
            doc: Document::new_book(),
            exporting: None,
            file_task: None,
            save_state: SaveState::Idle,
            saving: None,
            opening: None,
            pending_open: None,
            last_input: Instant::now(),
            slow_export: false,
        };
        model.enter_view();
        model.place_pictures();
        model
    }

    /// The view with its row-number band as wide as the rows shown need.
    pub fn fitted_viewport(&self) -> Viewport {
        let rows = self.layout.visible_rows(&self.viewport);
        let last = rows.lines().map(|l| l.index).max().unwrap_or(1);
        Viewport {
            header_width: if self.view.headings {
                scene::row_header_width(last)
            } else {
                0.0
            },
            ..self.viewport
        }
    }

    /// Scrolls by (`dx`, `dy`) points, within the sheet. Whether it moved.
    pub fn scroll_by(&mut self, dx: f64, dy: f64) -> bool {
        let vp = Viewport {
            scroll_x: self.viewport.scroll_x + dx,
            scroll_y: self.viewport.scroll_y + dy,
            ..self.fitted_viewport()
        };
        let before = self.viewport;
        self.viewport = self.layout.clamp_scroll(vp);
        self.viewport != before
    }

    /// Scrolls as little as possible to show cell `cell`.
    pub fn reveal(&mut self, cell: CellRef) {
        self.viewport = self
            .layout
            .reveal(self.fitted_viewport(), cell.row, cell.col);
    }

    /// The selection as the scene draws it.
    pub fn selection_view(&self) -> SelectionView {
        let active = self.selection.active();
        // As in Excel, no cell looks selected while a picture is.
        let pictures = self.has_picked_pictures();
        SelectionView {
            blocks: self
                .selection
                .ranges()
                .iter()
                .filter(|_| !pictures)
                .map(|r| Block {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right,
                })
                .collect(),
            active: (active.row, active.col),
            refs: self.reference_outlines(),
            copied: self
                .copied
                .as_ref()
                .filter(|c| c.sheet == self.sheet)
                .map(|c| Block {
                    top: c.range.top,
                    left: c.range.left,
                    bottom: c.range.bottom,
                    right: c.range.right,
                }),
            fill_handle: !pictures && self.editor.is_none() && self.selection.ranges().len() == 1,
            fill_preview: self.fill_preview().map(|r| Block {
                top: r.top,
                left: r.left,
                bottom: r.bottom,
                right: r.right,
            }),
            buttons: self.filter_buttons(),
            list_button: self.list_button(),
            filtered: self.filtered_span(),
            pictures: Vec::new(),
            hide_gridlines: !self.view.gridlines,
            breaks: Default::default(),
        }
    }

    /// The references of the formula being edited, as the grid outlines
    /// them.
    fn reference_outlines(&self) -> Vec<RefOutline> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        let pointed = editor.pointed().map(|p| p.range());
        editor
            .references()
            .into_iter()
            .map(|(r, color)| RefOutline {
                block: Block {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right,
                },
                color: u8::try_from(color).unwrap_or(u8::MAX),
                pointed: pointed == Some(r),
            })
            .collect()
    }

    /// What the view shows now. While the engine recalculates, what it
    /// showed when it went out (nothing changes meanwhile: input waits).
    pub fn scene(&mut self) -> Scene {
        if self.workbook.is_calculating() {
            // Nothing to go on with until the engine is back.
            self.rules_left = RulesLeft::Nothing;
            return self.frozen_scene.clone().unwrap_or_default();
        }
        let viewport = self.fitted_viewport();
        self.rules_left = self.ready_rules(&viewport);
        let mut selection = self.selection_view();
        selection.pictures = self.picture_views(&viewport);
        selection.breaks = self.page_marks();
        let mut cells = SheetCells {
            conds: self.workbook.engine().cond_formats(self.sheet).is_some(),
            engine: self.workbook.engine(),
            sheet: self.sheet,
            widths: &mut self.widths,
            measure: self.measure,
            looks: &self.looks,
            hide_zeros: !self.view.zeros,
            formulas: self.view.formulas,
        };
        let scene = scene::build(&self.layout, &viewport, &mut cells, &selection, self.guide);
        self.viewport.header_width = scene.header_width;
        scene
    }

    /// Gets the conditional formats of the cells in view ready; what is
    /// left for later frames or the worker.
    fn ready_rules(&mut self, viewport: &Viewport) -> RulesLeft {
        if self.rules_off {
            return RulesLeft::Nothing;
        }
        // Hidden lines (a filter's, perhaps a million) part the runs.
        let runs = |lines: Span| {
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for line in lines.lines() {
                match runs.last_mut() {
                    Some(run) if run.1 + 1 == line.index => run.1 = line.index,
                    _ => runs.push((line.index, line.index)),
                }
            }
            runs
        };
        let rows = runs(self.layout.visible_rows(viewport));
        let cols = runs(self.layout.visible_cols(viewport));
        self.workbook.ready_rules(self.sheet, &rows, &cols)
    }

    /// Whether the last drawing left something for another frame.
    pub fn is_drawn(&self) -> bool {
        self.rules_left == RulesLeft::Nothing && !self.charts.left()
    }

    /// Goes on with the conditional formats the last drawing left out: the
    /// next drawing does some more, or the worker reads their cells.
    pub fn go_on_drawing(&mut self) {
        if self.rules_left == RulesLeft::All && !self.workbook.is_calculating() {
            self.freeze_view();
            if let Some(job) = self.workbook.start_rules(self.sheet) {
                self.send_job(job);
            }
        }
    }

    /// What the name box shows: the active cell, or the size of the block
    /// being selected.
    pub fn name_box(&self) -> String {
        if let Some(name) = self.picked_name() {
            return name;
        }
        let last = self.selection.last();
        if self.drag == Some(Drag::Select) && !last.is_single_cell() {
            block_size(last)
        } else {
            self.selection.active().to_string()
        }
    }

    /// The status bar's text: the mode (Ready, Enter, Edit, Point), End
    /// mode, a recalculation that takes long, circular references and the
    /// last message.
    pub fn status(&self) -> String {
        let mode = self.editor.as_ref().map_or("Ready", |e| e.mode().label());
        let mut parts = vec![mode.to_owned()];
        if let Some(name) = &self.opening {
            parts.push(format!("Opening {name}..."));
        }
        parts.extend(self.file_status());
        if self.navigator.end_mode {
            parts.push("End Mode".to_owned());
        }
        match self.select_mode {
            SelectMode::Normal => {}
            SelectMode::Extend => parts.push("Extend Selection".to_owned()),
            SelectMode::Add(_) => parts.push("Add or Remove Selection".to_owned()),
        }
        if self.exporting.is_none()
            && self
                .calc_since
                .is_some_and(|t| t.elapsed() >= crate::editing::CALCULATING_HINT)
        {
            parts.push(self.busy_label.unwrap_or("Calculating...").to_owned());
        }
        if let Some(&(_, row, col)) = self.workbook.circular_references().first() {
            parts.push(format!("Circular References: {}", CellRef { row, col }));
        }
        if let Some(message) = &self.message {
            parts.push(message.clone());
        } else if self.copied.is_some() && self.editor.is_none() {
            parts.push("Select destination and press ENTER or choose Paste".to_owned());
        }
        parts.join("    ")
    }

    /// Reads the sheet's sizes and frozen panes again (after a command).
    pub(crate) fn reload_layout(&mut self) {
        self.recount();
        self.sync_sheets();
        self.layout = self.shown_layout();
        self.viewport = self.layout.clamp_scroll(self.viewport);
        self.place_pictures();
    }

    /// Runs `command` through the undo history; a failure goes to the
    /// status bar.
    pub fn run(&mut self, command: Box<dyn Command>) {
        // An edit ends copy mode, as in Excel (a paste puts it back).
        self.copied = None;
        let label = command.label();
        if command.cells() > WORKER_CELLS {
            self.on_worker(Edit {
                command,
                kind: EditKind::Run,
            });
            return;
        }
        match self.history.run(&mut self.workbook, command) {
            Ok(()) => self.message = None,
            Err(err) => self.message = Some(format!("{label} failed: {err}")),
        }
        self.after_change();
    }

    /// Runs `command`; a refusal goes to a dialog, in the engine's words.
    pub(crate) fn run_or_refuse(&mut self, command: Box<dyn Command>) {
        let label = command.label();
        self.message = None;
        self.run(command);
        if let Some(why) = self.message.take() {
            let why = why
                .strip_prefix(&format!("{label} failed: "))
                .map_or_else(|| why.clone(), str::to_owned);
            self.alerts.push_back(Alert::Refused(why));
        }
    }

    /// Makes a big edit on the recalculation worker, which recalculates
    /// after it; the grid shows what it showed until the engine is back
    /// ([`GridModel::edited`]). Input waits meanwhile, as for a long
    /// recalculation.
    fn on_worker(&mut self, edit: Edit) {
        self.busy_label = Some(match (edit.kind, edit.command.label()) {
            (EditKind::Undo, _) => "Undoing...",
            (EditKind::Redo, _) => "Redoing...",
            (_, "Fill") => "Filling...",
            (_, "Insert Rows" | "Insert Columns" | "Insert Cells") => "Inserting...",
            (_, "Delete Rows" | "Delete Columns" | "Delete Cells" | "Delete Sheet") => {
                "Deleting..."
            }
            (_, "Replace") => "Replacing...",
            (_, "Sort") => "Sorting...",
            (_, "Filter") => "Filtering...",
            _ => "Pasting...",
        });
        self.freeze_view();
        match self.workbook.start_edit(edit) {
            Ok(job) => self.send_job(job),
            Err(edit) => {
                // The engine is out already: make it here when it is back
                // (the input queue holds everything until then).
                self.busy_label = None;
                self.frozen_scene = None;
                let label = edit.command.label();
                self.message = Some(format!("{label} failed: the workbook is busy"));
            }
        }
    }

    /// The worker made an edit: keeps it for undo, or says why it failed.
    pub(crate) fn edited(&mut self, done: EditDone) {
        self.busy_label = None;
        let label = done.command.label();
        let kind = done.kind;
        match self.history.finish(done) {
            Ok(()) if kind == EditKind::Run && label == "Filter" => {
                self.message = self.records_found();
            }
            Ok(()) => self.message = None,
            Err(err) if kind == EditKind::Run && crate::sheets::is_structure(label) => {
                self.alerts.push_back(Alert::Refused(err.to_string()));
            }
            Err(err) => {
                self.message = Some(match kind {
                    EditKind::Run => format!("{label} failed: {err}"),
                    EditKind::Undo => format!("Undo {label} failed: {err}"),
                    EditKind::Redo => format!("Redo {label} failed: {err}"),
                });
            }
        }
        self.reload_layout();
    }

    /// After a command, undo or redo: the layout again, and a
    /// recalculation when cells changed.
    fn after_change(&mut self) {
        self.reload_layout();
        if self.workbook.needs_recalc() {
            self.recalc();
        }
    }

    pub fn undo(&mut self) {
        self.copied = None;
        if self.history.next_cells(false) > WORKER_CELLS
            && let Some(command) = self.history.take_undo()
        {
            self.on_worker(Edit {
                command,
                kind: EditKind::Undo,
            });
            return;
        }
        let label = self.history.undo_label();
        match self.history.undo(&mut self.workbook) {
            Ok(_) => self.message = None,
            Err(err) => {
                self.message = Some(format!("Undo {} failed: {err}", label.unwrap_or("")));
            }
        }
        self.after_change();
    }

    pub fn redo(&mut self) {
        self.copied = None;
        if self.history.next_cells(true) > WORKER_CELLS
            && let Some(command) = self.history.take_redo()
        {
            self.on_worker(Edit {
                command,
                kind: EditKind::Redo,
            });
            return;
        }
        let label = self.history.redo_label();
        match self.history.redo(&mut self.workbook) {
            Ok(_) => self.message = None,
            Err(err) => {
                self.message = Some(format!("Redo {} failed: {err}", label.unwrap_or("")));
            }
        }
        self.after_change();
    }

    // ----- Pointer -------------------------------------------------------

    /// What the pointer looks like at (`x`, `y`) with no button down (or
    /// during a resize).
    pub fn pointer_shape(&self, x: f64, y: f64) -> PointerShape {
        match self.drag {
            Some(Drag::ResizeCol { .. }) => return PointerShape::ColResize,
            Some(Drag::ResizeRow { .. }) => return PointerShape::RowResize,
            Some(Drag::Select | Drag::Point) => return PointerShape::Normal,
            Some(Drag::Fill { .. }) => return PointerShape::Crosshair,
            Some(Drag::Picture) => return self.picture_drag_pointer(),
            None => {}
        }
        if let Some(shape) = self.picture_pointer(x, y) {
            return shape;
        }
        if self.on_fill_handle(x, y) {
            return PointerShape::Crosshair;
        }
        match self.layout.hit(&self.fitted_viewport(), x, y) {
            Hit::ColumnEdge { .. } => PointerShape::ColResize,
            Hit::RowEdge { .. } => PointerShape::RowResize,
            _ => PointerShape::Normal,
        }
    }

    /// The first row and column on screen (frozen ones first).
    fn first_shown(&self, vp: &Viewport) -> (u32, u32) {
        let first = |span: fs_render::Span| span.lines().next().map_or(1, |l| l.index);
        (
            first(self.layout.visible_rows(vp)),
            first(self.layout.visible_cols(vp)),
        )
    }

    /// The primary button went down at (`x`, `y`); `clicks` counts a
    /// double click as 2.
    pub fn press(&mut self, x: f64, y: f64, mods: Mods, clicks: u32) {
        self.pointer = (x, y);
        self.tab_origin = None;
        self.navigator.end_mode = false;
        self.message = None;
        if self.list_button().is_some_and(|r| r.contains(x, y)) {
            self.open_list();
            return;
        }
        if self.press_picture(x, y, mods) {
            return;
        }
        if self.on_fill_handle(x, y) {
            self.press_fill_handle(clicks, mods);
            return;
        }
        if let Some(col) = self.filter_button_hit(x, y) {
            self.filter_action(crate::filters::FilterAction::Open(Some(col)));
            return;
        }
        let vp = self.fitted_viewport();
        let mods = self.press_mods(mods);
        match self.layout.hit(&vp, x, y) {
            Hit::Corner => self.selection.select_all(),
            Hit::ColumnEdge { col } if clicks >= 2 => self.autofit_cols(col),
            Hit::RowEdge { row } if clicks >= 2 => self.autofit_rows(row),
            Hit::ColumnEdge { col } => {
                let start = self.layout.col_pos(&vp, col);
                let size = self.layout.cols.size(col);
                self.drag = Some(Drag::ResizeCol {
                    col,
                    start,
                    grab: x - (start + size),
                    size,
                    initial: size,
                });
                self.guide = Some(ResizeGuide::Column { x: start + size });
            }
            Hit::RowEdge { row } => {
                let start = self.layout.row_pos(&vp, row);
                let size = self.layout.rows.size(row);
                self.drag = Some(Drag::ResizeRow {
                    row,
                    start,
                    grab: y - (start + size),
                    size,
                    initial: size,
                });
                self.guide = Some(ResizeGuide::Row { y: start + size });
            }
            Hit::ColumnHeader { col } => {
                if mods.shift {
                    self.selection.extend_cols_to(col);
                } else {
                    let (row, _) = self.first_shown(&vp);
                    self.selection.select_cols(col, row, mods.ctrl);
                }
                self.drag = Some(Drag::Select);
            }
            Hit::RowHeader { row } => {
                if mods.shift {
                    self.selection.extend_rows_to(row);
                } else {
                    let (_, col) = self.first_shown(&vp);
                    self.selection.select_rows(row, col, mods.ctrl);
                }
                self.drag = Some(Drag::Select);
            }
            Hit::Cell { row, col } => {
                let cell = CellRef { row, col };
                if mods.shift {
                    self.selection.extend_cells_to(cell);
                } else if mods.ctrl {
                    self.selection.add_cell(cell);
                } else {
                    self.selection.select_cell(cell);
                }
                let merges = self.workbook.merges(self.sheet);
                self.selection.fit_merges(&merges);
                self.drag = Some(Drag::Select);
            }
            Hit::Nothing => {}
        }
    }

    /// The pointer moved to (`x`, `y`) with the button down.
    pub fn drag_to(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
        match self.drag {
            Some(Drag::Select) => self.extend_to_pointer(),
            Some(Drag::Point) => self.point_to_pointer(),
            Some(Drag::Fill { .. }) => self.fill_to_pointer(),
            Some(Drag::Picture) => self.picture_to_pointer(),
            Some(Drag::ResizeCol {
                col,
                start,
                grab,
                initial,
                ..
            }) => {
                let max = self.layout.points_of(MAX_COLUMN_WIDTH_CHARS);
                let size = (x - grab - start).clamp(0.0, max);
                self.drag = Some(Drag::ResizeCol {
                    col,
                    start,
                    grab,
                    size,
                    initial,
                });
                self.guide = Some(ResizeGuide::Column { x: start + size });
            }
            Some(Drag::ResizeRow {
                row,
                start,
                grab,
                initial,
                ..
            }) => {
                let max = row_pt_to_points(MAX_ROW_HEIGHT_PT);
                let size = (y - grab - start).clamp(0.0, max);
                self.drag = Some(Drag::ResizeRow {
                    row,
                    start,
                    grab,
                    size,
                    initial,
                });
                self.guide = Some(ResizeGuide::Row { y: start + size });
            }
            None => {}
        }
    }

    /// The pointer left the view at (`x`, `y`) during a drag: it is taken
    /// to be just past the nearest edge, so the drag keeps scrolling that
    /// way until it comes back.
    pub fn pointer_left(&mut self, x: f64, y: f64) {
        if !matches!(
            self.drag,
            Some(Drag::Select | Drag::Point | Drag::Fill { .. } | Drag::Picture)
        ) {
            return;
        }
        let (w, h) = (self.viewport.width, self.viewport.height);
        let edges = [(y, 0), (h - y, 1), (x, 2), (w - x, 3)];
        let nearest = edges
            .iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(0, |e| e.1);
        let (x, y) = match nearest {
            0 => (x, y.min(-1.0)),
            1 => (x, y.max(h + 1.0)),
            2 => (x.min(-1.0), y),
            _ => (x.max(w + 1.0), y),
        };
        self.drag_to(x, y);
    }

    /// The cell a selection drag reaches at the pointer.
    fn extend_to_pointer(&mut self) {
        let (row, col) = self.cell_at_pointer();
        self.selection.extend_to(CellRef { row, col });
        let merges = self.workbook.merges(self.sheet);
        self.selection.fit_merges(&merges);
    }

    /// The cell a drag reaches at the pointer.
    pub(crate) fn cell_at_pointer(&self) -> (u32, u32) {
        let vp = self.fitted_viewport();
        let (x, y) = self.pointer;
        let (mut row, mut col) = self.layout.cell_near(&vp, x, y);
        // Past the top or left while scrolled: the first scrolled line, not
        // a frozen one, so the drag keeps going.
        let (top, left) = self.layout.top_left(&vp);
        if y < vp.header_height && vp.scroll_y > 0.0 {
            row = top;
        }
        if x < vp.header_width && vp.scroll_x > 0.0 {
            col = left;
        }
        (row, col)
    }

    /// How fast (points per second) a selection drag scrolls now: when the
    /// pointer is above or left of the cells, or at or past the bottom or
    /// right edge; faster the farther out.
    pub fn auto_scroll_speed(&self) -> (f64, f64) {
        if !matches!(
            self.drag,
            Some(Drag::Select | Drag::Point | Drag::Fill { .. } | Drag::Picture)
        ) {
            return (0.0, 0.0);
        }
        let vp = self.fitted_viewport();
        let (x, y) = self.pointer;
        let speed = |before: f64, after: f64| {
            let past = if before > 0.0 {
                -before
            } else if after > 0.0 {
                after
            } else {
                return 0.0;
            };
            past.signum() * (past.abs().min(300.0) + 20.0) * 8.0
        };
        (
            speed(vp.header_width - x, x - (vp.width - AUTO_SCROLL_EDGE)),
            speed(vp.header_height - y, y - (vp.height - AUTO_SCROLL_EDGE)),
        )
    }

    /// Scrolls a selection drag by `dt` seconds' worth and extends the
    /// selection to the pointer. Whether anything changed.
    pub fn auto_scroll(&mut self, dt: f64) -> bool {
        let (vx, vy) = self.auto_scroll_speed();
        if vx == 0.0 && vy == 0.0 {
            return false;
        }
        let before = self.selection.clone();
        let pushed = self.push;
        let moved = self.scroll_by(vx * dt, vy * dt);
        match self.drag {
            Some(Drag::Point) => self.point_to_pointer(),
            Some(Drag::Fill { .. }) => self.fill_to_pointer(),
            Some(Drag::Picture) => self.picture_to_pointer(),
            _ => self.extend_to_pointer(),
        }
        moved || self.selection != before || self.push != pushed
    }

    /// The button came up at (`x`, `y`): a resize is applied.
    pub fn release(&mut self, x: f64, y: f64) {
        self.drag_to(x, y);
        let drag = self.drag.take();
        self.guide = None;
        match drag {
            Some(Drag::ResizeCol {
                col, size, initial, ..
            }) if (size - initial).abs() >= 0.5 => {
                let chars = self.layout.chars_of(size);
                let widths = self.col_targets(col).into_iter().map(|c| (c, chars));
                self.run(Box::new(SetColumnWidths::new(
                    self.sheet,
                    widths.collect(),
                    self.default_width(),
                )));
            }
            Some(Drag::ResizeRow {
                row, size, initial, ..
            }) if (size - initial).abs() >= 0.5 => {
                let pt = row_points_to_pt(size);
                let heights = self.row_targets(row).into_iter().map(|r| (r, pt));
                self.run(Box::new(SetRowHeights::new(
                    self.sheet,
                    heights.collect(),
                    self.default_height(),
                )));
            }
            Some(Drag::Select) => {
                self.keep_added();
                self.paint_selection();
            }
            Some(Drag::Fill { source, target }) => self.finish_fill(source, target),
            Some(Drag::Picture) => self.finish_picture_drag(),
            _ => {}
        }
    }

    /// The height (pt) of the sheet's rows without one of their own.
    pub(crate) fn default_height(&self) -> f64 {
        self.workbook.engine().default_sizes(self.sheet).0
    }

    /// The width (characters) of its columns without one of their own.
    pub(crate) fn default_width(&self) -> f64 {
        self.workbook.engine().default_sizes(self.sheet).1
    }

    /// The columns a resize of `col` changes: every selected whole column
    /// when `col` is one of them (up to [`MAX_LINES_PER_RESIZE`]), else
    /// `col` alone.
    fn col_targets(&self, col: u32) -> Vec<u32> {
        let blocks: Vec<(u32, u32)> = self
            .selection
            .ranges()
            .iter()
            .filter(|r| r.is_whole_cols())
            .map(|r| (r.left, r.right))
            .collect();
        lines_with(col, &blocks)
    }

    /// The rows a resize of `row` changes, as [`Self::col_targets`].
    fn row_targets(&self, row: u32) -> Vec<u32> {
        let blocks: Vec<(u32, u32)> = self
            .selection
            .ranges()
            .iter()
            .filter(|r| r.is_whole_rows())
            .map(|r| (r.top, r.bottom))
            .collect();
        lines_with(row, &blocks)
    }

    /// Double-click on a column edge: each target column as wide as its
    /// widest text (empty columns keep their width).
    pub fn autofit_cols(&mut self, col: u32) {
        let widths: Vec<(u32, f64)> = self
            .col_targets(col)
            .into_iter()
            .filter_map(|c| {
                let points = self.fit_width(c)?;
                Some((c, self.layout.chars_of(points).min(MAX_COLUMN_WIDTH_CHARS)))
            })
            .collect();
        if widths.is_empty() {
            return;
        }
        self.run(Box::new(SetColumnWidths::new(
            self.sheet,
            widths,
            self.default_width(),
        )));
    }

    /// Double-click on a row edge: each target row as tall as its text
    /// (its tallest font, its wrapped lines).
    pub fn autofit_rows(&mut self, row: u32) {
        let heights = self
            .row_targets(row)
            .into_iter()
            .map(|r| (r, row_points_to_pt(self.fit_height(r))))
            .collect();
        self.run(Box::new(SetRowHeights::new(
            self.sheet,
            heights,
            self.default_height(),
        )));
    }

    /// The width (points) that fits every value of column `col`, or `None`
    /// when it has none. Only the texts that could be the widest are
    /// measured. Merged cells don't count, as in Excel.
    pub fn fit_width(&self, col: u32) -> Option<f64> {
        let (last_row, last_col) = self.workbook.used_extent(self.sheet)?;
        if col > last_col {
            return None;
        }
        let engine = self.workbook.engine();
        let merges = self.workbook.merges(self.sheet);
        // (upper bound, text, look) of each value.
        let mut texts: Vec<(f64, String, TextLook)> = Vec::new();
        let mut looks = self.looks.borrow_mut();
        for row in 1..=last_row {
            if engine.is_blank(self.sheet, row, col).unwrap_or(true)
                || merges.iter().any(|m| m.contains(CellRef { row, col }))
            {
                continue;
            }
            let look = looks
                .get(engine, engine.style_index(self.sheet, row, col))
                .text;
            match engine.display_value(self.sheet, row, col) {
                Ok(text) if !text.is_empty() => {
                    let bound = scene::width_bound(&text, &look);
                    texts.push((bound + look.indent, text, look));
                }
                _ => {}
            }
        }
        if texts.is_empty() {
            return None;
        }
        texts.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut widest = 0.0_f64;
        for (bound, text, look) in &texts {
            if *bound <= widest {
                break;
            }
            let font = looks.css(look.font, look.size).to_owned();
            widest = widest.max((self.measure)(&font, text) + look.indent);
        }
        // The text, its padding on both sides and the gridline.
        Some((widest + 2.0 * CELL_PADDING + 1.0).ceil())
    }

    /// The height (points) row `row`'s cells need: the tallest font, and
    /// wrapped text's lines; at least the default.
    pub fn fit_height(&self, row: u32) -> f64 {
        let engine = self.workbook.engine();
        let mut need = self.layout.rows.default_size();
        let area = fs_calc::CellArea {
            top: row,
            left: 1,
            bottom: row,
            right: MAX_COLS,
        };
        let Ok(cells) = engine.existing_cells(self.sheet, area) else {
            return need;
        };
        let merges = self.workbook.merges(self.sheet);
        let mut looks = self.looks.borrow_mut();
        for (r, c, s) in cells {
            if merges
                .iter()
                .any(|m| m.contains(CellRef { row: r, col: c }))
            {
                continue;
            }
            let look = looks.get(engine, s).text;
            let mut lines = 1;
            let blank = engine.is_blank(self.sheet, r, c).unwrap_or(true);
            if look.wrap && !blank {
                if let Ok(text) = engine.display_value(self.sheet, r, c) {
                    let room = self.layout.cols.size(c) - 2.0 * CELL_PADDING - look.indent;
                    let font = looks.css(look.font, look.size).to_owned();
                    let measure = self.measure;
                    lines =
                        scene::wrap_lines(&text, room.max(1.0), &mut |t| measure(&font, t)).len();
                }
            } else if blank && s == 0 {
                continue;
            }
            need = need.max(scene::line_height(look.size) * lines as f64);
        }
        need.min(row_pt_to_points(MAX_ROW_HEIGHT_PT))
    }

    /// Fits the rows among `rows` that have no height of their own to
    /// their text, as part of the last edit (undone with it).
    pub fn refit_rows(&mut self, rows: impl IntoIterator<Item = u32>) {
        let custom: Vec<u32> = self
            .workbook
            .engine()
            .custom_row_heights(self.sheet)
            .unwrap_or_default()
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        let auto = self.workbook.engine().auto_row_heights(self.sheet);
        let default = self.layout.rows.default_size();
        let mut changes = Vec::new();
        for row in rows {
            if custom.binary_search(&row).is_ok() {
                continue;
            }
            let now = auto
                .binary_search_by_key(&row, |&(r, _)| r)
                .ok()
                .map(|at| auto[at].1);
            let fit = self.fit_height(row);
            let want = ((fit - default).abs() > 0.01).then(|| row_points_to_pt(fit));
            let same = match (now, want) {
                (None, None) => true,
                (Some(a), Some(b)) => (a - b).abs() < 0.01,
                _ => false,
            };
            if !same {
                changes.push((row, want));
            }
        }
        if changes.is_empty() {
            return;
        }
        let command = Box::new(SetAutoRowHeights::new(self.sheet, changes));
        if let Err(err) = self.history.attach(&mut self.workbook, command) {
            self.message = Some(format!("Row Height failed: {err}"));
        }
        self.reload_layout();
    }

    /// The rows a format of the selection may change the height of (rows
    /// with cells, at most [`MAX_REFIT_ROWS`]).
    fn format_rows(&self) -> Vec<u32> {
        let mut rows = BTreeSet::new();
        for r in self.selection.ranges() {
            if u64::from(r.bottom - r.top) < MAX_REFIT_ROWS as u64 && !r.is_whole_cols() {
                rows.extend(r.top..=r.bottom);
            } else {
                let area = fs_calc::CellArea {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right,
                };
                if let Ok(cells) = self.workbook.engine().existing_cells(self.sheet, area) {
                    rows.extend(cells.into_iter().map(|(row, _, _)| row));
                }
            }
            if rows.len() >= MAX_REFIT_ROWS {
                break;
            }
        }
        rows.into_iter().take(MAX_REFIT_ROWS).collect()
    }

    /// Formats the selection (a toolbar button or shortcut); rows without
    /// a height of their own then fit their text when the change can
    /// alter it.
    pub fn format(&mut self, formatting: Formatting) {
        if self.workbook.is_calculating() {
            self.message = Some("The workbook is recalculating; try again in a moment.".to_owned());
            return;
        }
        let resizes = |change: &FormatChange| {
            matches!(
                change,
                FormatChange::FontName(_)
                    | FormatChange::FontSize(_)
                    | FormatChange::Wrap(_)
                    | FormatChange::Rotation(_)
                    | FormatChange::NamedStyle(_)
                    | FormatChange::Clear
            )
        };
        let refit = match &formatting {
            Formatting::Change(change) => resizes(change),
            Formatting::Cells { changes, .. } => changes.iter().any(resizes),
            Formatting::Paste { .. } => true,
            Formatting::Borders(_) => false,
        };
        // A number format change (Excel widens columns for those).
        let number = |change: &FormatChange| matches!(change, FormatChange::NumberFormat(_));
        let widen = match &formatting {
            Formatting::Change(change) => number(change),
            Formatting::Cells { changes, .. } => changes.iter().any(number),
            _ => false,
        };
        let before = self.history.changes();
        self.run(Box::new(FormatCells::new(
            self.sheet,
            self.selection.ranges().to_vec(),
            formatting,
        )));
        let changed = self.history.changes() != before && self.message.is_none();
        if refit && changed {
            let rows = self.format_rows();
            self.refit_rows(rows);
        }
        if changed && widen {
            self.widen_for_numbers();
        }
    }

    /// After a number format change, as Excel does: columns of the default
    /// width grow to show the selection's numbers that no longer fit (they
    /// would show ####), as part of the same edit. Columns sized by hand
    /// keep their width.
    fn widen_for_numbers(&mut self) {
        const MAX_COLS_WIDENED: u32 = 256;
        let custom: Vec<u32> = self
            .workbook
            .engine()
            .custom_column_widths(self.sheet)
            .unwrap_or_default()
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        let mut widths: BTreeMap<u32, f64> = BTreeMap::new();
        {
            // Measured as the grid measures (numbers by their characters),
            // so the text surely fits once widened.
            let mut cells = SheetCells {
                engine: self.workbook.engine(),
                sheet: self.sheet,
                widths: &mut self.widths,
                measure: self.measure,
                looks: &self.looks,
                conds: false,
                hide_zeros: false,
                formulas: false,
            };
            let engine = cells.engine;
            let mut cells_seen = 0usize;
            'ranges: for r in self.selection.ranges() {
                if r.is_whole_rows() {
                    continue;
                }
                let area = fs_calc::CellArea {
                    top: r.top,
                    left: r.left,
                    bottom: r.bottom,
                    right: r.right.min(r.left.saturating_add(MAX_COLS_WIDENED)),
                };
                let Ok(found) = engine.existing_cells(self.sheet, area) else {
                    continue;
                };
                for (row, col, _) in found {
                    cells_seen += 1;
                    if cells_seen > MAX_REFIT_ROWS {
                        break 'ranges;
                    }
                    if custom.binary_search(&col).is_ok()
                        || engine.value_kind(self.sheet, row, col) != Ok(ValueKind::Number)
                    {
                        continue;
                    }
                    let Ok(shown) = engine.display(self.sheet, row, col) else {
                        continue;
                    };
                    if shown.hashes {
                        // Not showable in any width (a negative date).
                        continue;
                    }
                    let look = cells.style(row, col).text;
                    let text = one_line(shown.text);
                    let need =
                        (cells.text_width(&text, &look) + look.indent + 2.0 * CELL_PADDING + 1.0)
                            .ceil();
                    if need <= self.layout.cols.size(col) {
                        continue;
                    }
                    let w = widths.entry(col).or_insert(0.0);
                    *w = w.max(need);
                }
            }
        }
        let widths: Vec<(u32, f64)> = widths
            .into_iter()
            .map(|(c, points)| (c, self.layout.chars_of(points).min(MAX_COLUMN_WIDTH_CHARS)))
            .collect();
        if widths.is_empty() {
            return;
        }
        let command = Box::new(SetColumnWidths::new(
            self.sheet,
            widths,
            self.default_width(),
        ));
        if let Err(err) = self.history.attach(&mut self.workbook, command) {
            self.message = Some(format!("Column Width failed: {err}"));
        }
        self.reload_layout();
    }

    /// The format of the active cell, for the toolbar's state.
    pub fn active_look(&self) -> fs_calc::style::CellLook {
        let a = self.selection.active();
        let engine = self.workbook.engine();
        engine.style_look(engine.style_index(self.sheet, a.row, a.col))
    }

    // ----- Keyboard ------------------------------------------------------

    /// What navigation needs from the view.
    fn nav_context(&self, vp: &Viewport) -> NavContext {
        let rows = self.layout.visible_rows(vp);
        let cols = self.layout.visible_cols(vp);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).max(1);
        let (top, left) = (self.layout.frozen_rows + 1, self.layout.frozen_cols + 1);
        NavContext {
            page_rows: count(rows.whole_scrolled().count()),
            page_cols: count(cols.whole_scrolled().count()),
            home: CellRef {
                row: self
                    .layout
                    .rows
                    .next_shown(top)
                    .unwrap_or(top)
                    .min(MAX_ROWS),
                col: self
                    .layout
                    .cols
                    .next_shown(left)
                    .unwrap_or(left)
                    .min(MAX_COLS),
            },
        }
    }

    /// A key went down. Whether the grid used it.
    pub fn key(&mut self, key: GridKey, mods: Mods) -> bool {
        self.message = None;
        if !matches!(key, GridKey::Advance(_)) {
            self.tab_origin = None;
        }
        if self.picture_key(key, mods) {
            return true;
        }
        let vp = self.fitted_viewport();
        match key {
            GridKey::Nav(NavKey::PageUp | NavKey::PageDown) if mods.ctrl && !mods.shift => {
                let step = if key == GridKey::Nav(NavKey::PageUp) {
                    -1
                } else {
                    1
                };
                self.sheet_action(crate::sheets::SheetAction::Step(step));
            }
            GridKey::Nav(nav) => {
                let mods = self.before_move(mods);
                let ctx = self.nav_context(&vp);
                let (top, left) = self.layout.top_left(&vp);
                let data = Shown {
                    sheet: self.workbook.sheet(self.sheet),
                    layout: &self.layout,
                };
                let nav_mods = NavMods {
                    ctrl: mods.ctrl,
                    shift: mods.shift,
                    alt: mods.alt,
                };
                self.navigator
                    .key(&mut self.selection, nav, nav_mods, &ctx, &data);
                // A page key scrolls the view by a page too.
                if let NavKey::PageUp | NavKey::PageDown = nav {
                    let (back, on, count) = if mods.alt {
                        (Direction::Left, Direction::Right, ctx.page_cols)
                    } else {
                        (Direction::Up, Direction::Down, ctx.page_rows)
                    };
                    let dir = if nav == NavKey::PageDown { on } else { back };
                    let to = page(
                        CellRef {
                            row: top,
                            col: left,
                        },
                        dir,
                        count,
                        &data,
                    );
                    self.viewport = if mods.alt {
                        self.layout.scroll_to_col(vp, to.col)
                    } else {
                        self.layout.scroll_to_row(vp, to.row)
                    };
                }
                let target = if mods.shift {
                    self.selection.focus()
                } else {
                    self.selection.active()
                };
                self.after_move(mods);
                self.reveal(target);
            }
            GridKey::SelectAll => {
                self.navigator.end_mode = false;
                let data = self.workbook.sheet(self.sheet);
                select_all_or_region(&mut self.selection, &data);
            }
            GridKey::WholeRows => {
                self.navigator.end_mode = false;
                self.selection.to_whole_rows();
            }
            GridKey::WholeCols => {
                self.navigator.end_mode = false;
                self.selection.to_whole_cols();
            }
            GridKey::Undo => self.undo(),
            GridKey::Redo => self.repeat_action(),
            GridKey::Delete => self.clear_contents(),
            GridKey::Backspace => self.type_text(""),
            GridKey::StartEdit => self.start_edit(false),
            GridKey::Advance(Advance::Down) if self.copied.is_some() => self.paste_with_enter(),
            GridKey::Advance(step) => {
                self.advance(step);
                self.reveal(self.selection.active());
            }
            GridKey::Escape => {
                self.painter = None;
                self.select_mode = SelectMode::Normal;
                self.cancel_copy();
            }
            GridKey::FillDown => self.fill_from(FillDirection::Down),
            GridKey::FillRight => self.fill_from(FillDirection::Right),
        }
        true
    }

    // ----- Freeze panes --------------------------------------------------

    pub fn is_frozen(&self) -> bool {
        self.layout.frozen_rows > 0 || self.layout.frozen_cols > 0
    }

    /// Freeze Panes (rows above and columns left of the active cell), or
    /// Unfreeze Panes when some are frozen.
    pub fn toggle_freeze(&mut self) {
        let (rows, cols) = if self.is_frozen() {
            (0, 0)
        } else {
            let active = self.selection.active();
            (active.row - 1, active.col - 1)
        };
        if !self.is_frozen() && rows == 0 && cols == 0 {
            self.message = Some(
                "To freeze panes, select the cell below the rows and right of the columns to keep in view."
                    .to_owned(),
            );
            return;
        }
        self.run(Box::new(SetFrozenPanes::new(self.sheet, rows, cols)));
    }
}

/// `line` and every line of the `blocks` (first..=last) when one holds it
/// and they are few enough; `line` alone otherwise.
fn lines_with(line: u32, blocks: &[(u32, u32)]) -> Vec<u32> {
    if !blocks.iter().any(|&(a, b)| a <= line && line <= b) {
        return vec![line];
    }
    let total: u64 = blocks.iter().map(|&(a, b)| u64::from(b - a) + 1).sum();
    if total > MAX_LINES_PER_RESIZE {
        return vec![line];
    }
    let set: BTreeSet<u32> = blocks.iter().flat_map(|&(a, b)| a..=b).collect();
    set.into_iter().collect()
}

/// "3R x 2C", as Excel's name box shows during a drag.
fn block_size(range: CellRange) -> String {
    let rows = range.bottom - range.top + 1;
    let cols = range.right - range.left + 1;
    format!("{rows}R x {cols}C")
}

/// The layout of `sheet`: its default sizes, its lines' own sizes and
/// frozen panes. What the engine can't read is logged and left default.
pub fn layout_of(engine: &dyn Engine, sheet: u32) -> SheetLayout {
    layout_shown(engine, sheet, false)
}

/// The same, with the columns twice as wide while `formulas` show.
pub fn layout_shown(engine: &dyn Engine, sheet: u32, formulas: bool) -> SheetLayout {
    let stretch = if formulas { 2.0 } else { 1.0 };
    let (height, width) = engine.default_sizes(sheet);
    let digit = engine.digit_width();
    let mut layout = SheetLayout::new(
        MAX_ROWS,
        MAX_COLS,
        row_pt_to_points(height),
        column_chars_to_points(width, digit) * stretch,
    );
    layout.digit = digit;
    layout.stretch = stretch;
    // Heights Excel fitted to the text first; the user's own win.
    let points = |rows: Vec<(u32, f64)>| -> Vec<(u32, f64)> {
        rows.into_iter()
            .map(|(row, pt)| (row, row_pt_to_points(pt)))
            .collect()
    };
    let mut fitted = points(engine.auto_row_heights(sheet));
    fitted.sort_by_key(|&(row, _)| row);
    layout.rows.set_sizes(&fitted);
    match engine.custom_row_heights(sheet) {
        Ok(rows) => layout.rows.set_sizes(&points(rows)),
        Err(err) => log::error!("could not read row heights: {err}"),
    }
    match engine.custom_column_widths(sheet) {
        Ok(cols) => {
            for (col, chars) in cols {
                layout.cols.set_size(col, layout.points_of(chars));
            }
        }
        Err(err) => log::error!("could not read column widths: {err}"),
    }
    match engine.frozen_panes(sheet) {
        Ok((rows, cols)) => {
            layout.frozen_rows = rows;
            layout.frozen_cols = cols;
        }
        Err(err) => log::error!("could not read frozen panes: {err}"),
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::IronCalcEngine;
    use fs_core::navigation::Direction;

    /// Every character 7 points wide.
    fn fake_measure(_font: &str, text: &str) -> f64 {
        7.0 * text.chars().count() as f64
    }

    fn model(inputs: &[(u32, u32, &str)]) -> GridModel {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        for &(row, col, text) in inputs {
            assert_eq!(engine.set_input(0, row, col, text), Ok(()));
        }
        let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, fake_measure);
        m.resize(1000.0, 600.0);
        m
    }

    fn c(row: u32, col: u32) -> CellRef {
        CellRef { row, col }
    }

    #[test]
    fn bigger_fonts_grow_the_row_and_undo_with_it() {
        let mut m = model(&[(2, 2, "big")]);
        let default = m.layout.rows.size(2);
        m.selection.select_cell(c(2, 2));
        m.format(Formatting::Change(FormatChange::FontSize(20.0)));
        assert!(m.message.is_none(), "{:?}", m.message);
        let grown = m.layout.rows.size(2);
        assert_eq!(grown, scene::line_height(20.0 * 4.0 / 3.0));
        assert!(grown > default);
        // The text is drawn in the bigger font.
        let scene = m.scene();
        let big = scene.items.iter().any(|i| {
            matches!(i, scene::Item::Text { text, font: Some((_, size)), .. }
                if text == "big" && (*size - 20.0 * 4.0 / 3.0).abs() < 1e-9)
        });
        assert!(big);
        // One undo takes back the format and the height.
        m.undo();
        assert_eq!(m.layout.rows.size(2), default);
        m.redo();
        assert_eq!(m.layout.rows.size(2), grown);
    }

    #[test]
    fn line_breaks_are_not_drawn() {
        assert_eq!(one_line("line one\ntwo".to_owned()), "line onetwo");
        assert_eq!(one_line("a\r\nb".to_owned()), "ab");
        assert_eq!(one_line("plain".to_owned()), "plain");
    }

    const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
        alt: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        ctrl: true,
        alt: false,
    };

    /// The view position of the middle of cell (`row`, `col`).
    fn at(m: &GridModel, row: u32, col: u32) -> (f64, f64) {
        let vp = m.fitted_viewport();
        (
            m.layout.col_pos(&vp, col) + m.layout.cols.size(col) / 2.0,
            m.layout.row_pos(&vp, row) + m.layout.rows.size(row) / 2.0,
        )
    }

    fn click(m: &mut GridModel, row: u32, col: u32, mods: Mods) {
        let (x, y) = at(m, row, col);
        m.press(x, y, mods, 1);
        m.release(x, y);
    }

    #[test]
    fn click_shift_click_and_ctrl_click() {
        let mut m = model(&[]);
        click(&mut m, 3, 2, NONE);
        assert_eq!(m.selection.active(), c(3, 2));
        click(&mut m, 5, 4, SHIFT);
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(3, 2), c(5, 4))
        );
        click(&mut m, 8, 8, CTRL);
        assert_eq!(m.selection.ranges().len(), 2);
        assert_eq!(m.selection.active(), c(8, 8));
    }

    #[test]
    fn drag_selects_and_scrolls_past_the_bottom() {
        let mut m = model(&[]);
        let (x, y) = at(&m, 2, 2);
        m.press(x, y, NONE, 1);
        let (x2, y2) = at(&m, 6, 3);
        m.drag_to(x2, y2);
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(2, 2), c(6, 3))
        );
        assert_eq!(m.name_box(), "5R x 2C");
        // Past the bottom: scrolls down and the block follows.
        m.drag_to(x2, 650.0);
        assert!(m.auto_scroll_speed().1 > 0.0);
        assert!(m.auto_scroll(0.5));
        assert!(m.viewport.scroll_y > 0.0);
        assert!(m.selection.last().bottom > 28);
        // Leaving the view at the top keeps scrolling up.
        m.pointer_left(x2, 30.0);
        assert!(m.auto_scroll_speed().1 < 0.0);
        m.release(x2, 30.0);
        assert_eq!(m.drag, None);
        assert_eq!(m.auto_scroll_speed(), (0.0, 0.0));
    }

    #[test]
    fn header_clicks_select_whole_lines() {
        let mut m = model(&[]);
        let vp = m.fitted_viewport();
        let x = m.layout.col_pos(&vp, 3) + 10.0;
        m.press(x, 10.0, NONE, 1);
        let x5 = m.layout.col_pos(&vp, 5) + 10.0;
        m.drag_to(x5, 300.0);
        m.release(x5, 300.0);
        assert_eq!(m.selection.last(), CellRange::cols(3, 5));
        assert_eq!(m.selection.active(), c(1, 3));
        // Shift+click a row header: rows from the active row.
        let y = m.layout.row_pos(&vp, 4) + 5.0;
        m.press(10.0, y, SHIFT, 1);
        m.release(10.0, y);
        assert_eq!(m.selection.last(), CellRange::rows(1, 4));
        // Ctrl+click a column header adds it as another block; Shift+click
        // on a column header extends the last block.
        let x8 = m.layout.col_pos(&vp, 8) + 10.0;
        m.press(x8, 10.0, CTRL, 1);
        m.release(x8, 10.0);
        assert_eq!(m.selection.ranges().len(), 2);
        assert_eq!(m.selection.last(), CellRange::cols(8, 8));
        let x9 = m.layout.col_pos(&vp, 9) + 10.0;
        m.press(x9, 10.0, SHIFT, 1);
        m.release(x9, 10.0);
        assert_eq!(m.selection.ranges().len(), 2);
        assert_eq!(m.selection.last(), CellRange::cols(8, 9));
        // Ctrl+drag over row headers adds several rows.
        let y6 = m.layout.row_pos(&vp, 6) + 5.0;
        let y7 = m.layout.row_pos(&vp, 7) + 5.0;
        m.press(10.0, y6, CTRL, 1);
        m.drag_to(10.0, y7);
        m.release(10.0, y7);
        assert_eq!(m.selection.ranges().len(), 3);
        assert_eq!(m.selection.last(), CellRange::rows(6, 7));
        // The corner selects all.
        m.press(5.0, 5.0, NONE, 1);
        m.release(5.0, 5.0);
        assert_eq!(m.selection.last(), CellRange::all());
    }

    #[test]
    fn resizing_a_column_is_undoable() {
        let mut m = model(&[]);
        let vp = m.fitted_viewport();
        let edge = m.layout.col_pos(&vp, 2) + m.layout.cols.size(2);
        assert_eq!(m.pointer_shape(edge, 10.0), PointerShape::ColResize);
        m.press(edge, 10.0, NONE, 1);
        m.drag_to(edge + 36.0, 10.0);
        assert_eq!(m.guide, Some(ResizeGuide::Column { x: edge + 36.0 }));
        m.release(edge + 36.0, 10.0);
        assert_eq!(m.guide, None);
        assert_eq!(m.layout.cols.size(2), 100.0);
        assert_eq!(m.history.undo_label(), Some("Column Width"));
        m.key(GridKey::Undo, CTRL);
        assert_eq!(m.layout.cols.size(2), 64.0);
        m.key(GridKey::Redo, CTRL);
        assert_eq!(m.layout.cols.size(2), 100.0);
    }

    #[test]
    fn resizing_a_selected_row_resizes_every_selected_row() {
        let mut m = model(&[]);
        let vp = m.fitted_viewport();
        let y = m.layout.row_pos(&vp, 2) + 5.0;
        m.press(10.0, y, NONE, 1);
        let y4 = m.layout.row_pos(&vp, 4) + 5.0;
        m.drag_to(10.0, y4);
        m.release(10.0, y4);
        assert_eq!(m.selection.last(), CellRange::rows(2, 4));
        let edge = m.layout.row_pos(&vp, 3) + m.layout.rows.size(3);
        assert_eq!(m.pointer_shape(10.0, edge), PointerShape::RowResize);
        m.press(10.0, edge, NONE, 1);
        m.release(10.0, edge + 20.0);
        for row in 2..=4 {
            assert_eq!(m.layout.rows.size(row), 40.0, "row {row}");
        }
        assert_eq!(m.layout.rows.size(5), 20.0);
        // A click on an edge without a move changes nothing.
        let edge = m.layout.row_pos(&vp, 7) + m.layout.rows.size(7);
        m.press(10.0, edge, NONE, 1);
        m.release(10.0, edge);
        assert_eq!(m.history.undo_label(), Some("Row Height"));
        m.undo();
        assert_eq!(m.layout.rows.size(3), 20.0);
        assert_eq!(m.history.undo_label(), None);
    }

    #[test]
    fn double_click_autofits_to_the_widest_text() {
        let mut m = model(&[(1, 2, "short"), (5, 2, "a much longer text"), (3, 2, "12")]);
        let vp = m.fitted_viewport();
        let edge = m.layout.col_pos(&vp, 2) + m.layout.cols.size(2);
        m.press(edge, 10.0, NONE, 1);
        m.release(edge, 10.0);
        m.press(edge, 10.0, NONE, 2);
        m.release(edge, 10.0);
        // 18 characters × 7 + padding 6 + gridline 1.
        assert_eq!(m.layout.cols.size(2), 133.0);
        // An empty column keeps its width.
        let edge = m.layout.col_pos(&vp, 5) + m.layout.cols.size(5);
        m.press(edge, 10.0, NONE, 2);
        m.release(edge, 10.0);
        assert_eq!(m.layout.cols.size(5), 64.0);
    }

    #[test]
    fn digits_are_measured_finer_than_whole_points() {
        let mut m = model(&[(1, 1, "1194")]);
        // As NSH does: rounded up to a whole point.
        m.measure = |_, t| (t.chars().count() as f64 * 7.41).ceil();
        // 4 digits of 7.4375 + padding 6 + gridline 1, not 4 of 8.
        assert_eq!(m.fit_width(1), Some(37.0));
    }

    #[test]
    fn keys_move_and_reveal_the_active_cell() {
        let mut m = model(&[(1, 1, "a"), (40, 1, "b")]);
        m.key(GridKey::Nav(NavKey::Arrow(Direction::Down)), CTRL);
        assert_eq!(m.selection.active(), c(40, 1));
        // Row 40 is past a 600 pt view of 20 pt rows: scrolled into view.
        assert!(m.viewport.scroll_y > 0.0);
        m.key(GridKey::Nav(NavKey::Home), CTRL);
        assert_eq!(m.selection.active(), c(1, 1));
        assert_eq!(m.viewport.scroll_y, 0.0);
        m.key(GridKey::Nav(NavKey::Arrow(Direction::Right)), SHIFT);
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(1, 1), c(1, 2))
        );
        m.key(GridKey::WholeCols, CTRL);
        assert_eq!(m.selection.last(), CellRange::cols(1, 2));
        m.key(GridKey::Nav(NavKey::End), NONE);
        assert!(m.status().contains("End Mode"));
        m.key(GridKey::Nav(NavKey::Arrow(Direction::Down)), NONE);
        assert_eq!(m.selection.active(), c(40, 1));
        assert!(!m.status().contains("End Mode"));
    }

    #[test]
    fn page_down_moves_a_page_and_scrolls_with_it() {
        let mut m = model(&[]);
        let page = m.nav_context(&m.fitted_viewport()).page_rows;
        assert!(page > 20);
        m.key(GridKey::Nav(NavKey::PageDown), NONE);
        assert_eq!(m.selection.active(), c(1 + page, 1));
        assert_eq!(m.layout.top_left(&m.fitted_viewport()).0, 1 + page);
        m.key(GridKey::Nav(NavKey::PageUp), NONE);
        assert_eq!(m.selection.active(), c(1, 1));
        assert_eq!(m.viewport.scroll_y, 0.0);
        // Ctrl+Page keys switch sheets (one sheet here: it stays).
        assert!(m.key(GridKey::Nav(NavKey::PageDown), CTRL));
        assert_eq!(m.sheet, 0);
        assert_eq!(m.selection.active(), c(1, 1));
    }

    #[test]
    fn select_all_takes_the_region_first() {
        let mut m = model(&[(2, 2, "a"), (3, 3, "b")]);
        click(&mut m, 2, 2, NONE);
        m.key(GridKey::SelectAll, CTRL);
        assert_eq!(
            m.selection.last(),
            CellRange::from_corners(c(2, 2), c(3, 3))
        );
        m.key(GridKey::SelectAll, CTRL);
        assert_eq!(m.selection.last(), CellRange::all());
    }

    #[test]
    fn freeze_and_unfreeze_panes() {
        let mut m = model(&[]);
        m.toggle_freeze();
        assert!(!m.is_frozen());
        assert!(m.message.is_some());
        click(&mut m, 3, 2, NONE);
        m.toggle_freeze();
        assert_eq!((m.layout.frozen_rows, m.layout.frozen_cols), (2, 1));
        // Ctrl+Home goes to the first unfrozen cell.
        click(&mut m, 30, 9, NONE);
        m.key(GridKey::Nav(NavKey::Home), CTRL);
        assert_eq!(m.selection.active(), c(3, 2));
        m.toggle_freeze();
        assert!(!m.is_frozen());
        m.undo();
        assert_eq!((m.layout.frozen_rows, m.layout.frozen_cols), (2, 1));
        // Undo the freeze itself, then redo it, with the keys.
        m.key(GridKey::Undo, CTRL);
        assert!(!m.is_frozen());
        m.key(GridKey::Redo, CTRL);
        assert_eq!((m.layout.frozen_rows, m.layout.frozen_cols), (2, 1));
    }

    #[test]
    fn whole_columns_past_the_limit_resize_only_the_dragged_one() {
        assert_eq!(lines_with(5, &[(1, 3)]), vec![5]);
        assert_eq!(lines_with(2, &[(1, 3), (7, 7)]), vec![1, 2, 3, 7]);
        assert_eq!(lines_with(2, &[(1, MAX_COLS)]), vec![2]);
    }

    /// Autofit cost on a large column: `cargo test -p fs-app --profile
    /// dev-release -- --ignored --nocapture autofit_cost`.
    #[test]
    #[ignore]
    fn autofit_cost() {
        let (engine, took) = match crate::bench::filled_engine(1_000_000, 4, false) {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        println!("filled in {took:?}");
        let m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, fake_measure);
        for col in 1..=4 {
            let started = std::time::Instant::now();
            let width = m.fit_width(col);
            println!("column {col}: {width:?} in {:?}", started.elapsed());
        }
    }

    /// What a frame of a formatted sheet costs, by part: `cargo test -p
    /// fs-app --profile dev-release -- --ignored --nocapture
    /// formatted_frame_cost`.
    #[test]
    #[ignore]
    fn formatted_frame_cost() {
        for formatted in [false, true] {
            let (engine, _) = match crate::bench::filled_engine(200_000, 10, formatted) {
                Ok(e) => e,
                Err(err) => panic!("{err}"),
            };
            let mut m = GridModel::new(Workbook::from_engine(Box::new(engine)), 0, fake_measure);
            m.resize(1200.0, 640.0);
            let e = m.workbook.engine();
            let started = std::time::Instant::now();
            let mut n = 0;
            for row in (1..150_000).step_by(37).take(1000) {
                for col in 1..=10 {
                    std::hint::black_box(e.display(0, row, col).ok());
                    n += 1;
                }
            }
            let display = started.elapsed() / n;
            let started = std::time::Instant::now();
            for row in (1..150_000).step_by(37).take(1000) {
                for col in 1..=10 {
                    std::hint::black_box(e.style_index(0, row, col));
                }
            }
            let style = started.elapsed() / n;
            let started = std::time::Instant::now();
            let frames = 200;
            for i in 0..frames {
                m.viewport.scroll_y = f64::from(i) * 800.0;
                std::hint::black_box(m.scene());
            }
            let frame = started.elapsed() / frames;
            // What one big-window frame draws, by kind (each clip is a Direct2D layer).
            m.resize(1918.0, 990.0);
            m.viewport.scroll_y = 500_000.0;
            let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
            for item in &m.scene().items {
                let name = format!("{item:?}");
                let kind = name.split([' ', '(', '{']).next().unwrap_or("").to_owned();
                *kinds.entry(kind).or_default() += 1;
            }
            println!("formatted {formatted}: items {kinds:?}");

            println!(
                "formatted {formatted}: display {display:?}/cell, style_index {style:?}/cell, \
                 scene {frame:?}/frame"
            );
        }
    }
}
