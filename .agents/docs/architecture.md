# Architecture

## Crates

```
crates/
  sg-core     # Workbook model wrapper, selection, commands, undo/redo. No UI dependencies.
  sg-calc     # Adapter over IronCalc: formulas, recalculation; our .xlsx reader/writer and style model.
  sg-io       # .xlsx/.csv open and save, plus the parts IronCalc doesn't keep (images, charts, unknown parts).
  sg-render   # Grid layout math: visible range, row/col offsets, hit-testing, text-measurement cache. No NSH types.
  sg-app      # NSH application: window, grid view, formula bar, ribbon, dialogs.
```

Small crates are there for compile speed as much as for structure: a UI change shouldn't recompile the engine.

Dependency direction (M0): `sg-calc` depends on no other crate of ours. `sg-core` depends on `sg-calc` (the model
wraps the engine). `sg-io` reads and writes .xlsx through `sg-calc` (our reader and writer build and read IronCalc's
`Workbook`), because only `sg-calc` may import IronCalc. `sg-render` depends on nothing of ours. `sg-app` depends on all of them.

Coordinates: rows and columns are 1-based (`A1` = row 1, column 1), as in Excel and IronCalc; sheets are 0-based
indexes in tab order. `sg_core::CellRef` parses and prints A1 addresses.

## Formula engine: IronCalc

- Use the `ironcalc` crate. Don't write a formula engine.
- Put it behind a trait in `sg-calc`, so swapping or extending it later only touches that crate. (M0: the
  `Engine` trait, implemented by `IronCalcEngine` over IronCalc's `Model`, not `UserModel`; see `engine-gaps.md`.)
- IronCalc recalculates the whole workbook on every `evaluate()`. Recalculation must therefore run on a worker
  thread from M2 on; see `engine-gaps.md`.
- At the start, read its supported functions and limits (array formulas, dynamic arrays, merged cells, images) and record them in `engine-gaps.md`. Fill gaps in our own code only when the owner agrees.

## Files

- Use IronCalc's xlsx import and export first.
- For parts it drops (images, charts, unknown parts), check whether `umya-spreadsheet` can keep or add them. Otherwise, keep the original zip parts and write them back unchanged.
- If something can't be kept, warn the user in the UI before saving.
- CSV: detect delimiter and encoding (UTF-8 with or without BOM, and UTF-16, which Excel uses for "Unicode text").

As built in M3:

- **Our own .xlsx reader and writer** (`sg-calc/src/xlsx`, M3 performance pass; approved by the owner): IronCalc's
  importer and exporter are single-threaded and build XML trees (a 50.6 MB file: 17–23 s each way).
  - Reading (`xlsx::read`, any `Read + Seek`): IronCalc's importer reads everything but the cells (styles, names,
    tables, merged cells, …) from a small copy of the package whose sheets have no rows; the rows are cut into 1 MB
    blocks and parsed on every core (`cells.rs`, a hand tokenizer), then put into IronCalc's `Workbook` in file
    order (`assemble.rs`). The result equals what IronCalc's importer builds (`examples/compare_read.rs` checks
    it cell by cell). If our reader fails, IronCalc's importer tries (logged).
  - Formula text: each formula's text as written in the file is kept (`SheetFormulas`: shared-formula groups and
    texts that differ from what IronCalc would write) and written back for cells not edited since opening
    (`IronCalcEngine` tracks edited cells; undo back to the opened content counts as unedited).
  - Writing (`xlsx::write`): `Engine::save_snapshot` copies the workbook (the only step that needs the engine:
    0.4–0.8 s for 11.3M cells), then, without it, IronCalc's exporter writes the workbook without cells, and the
    cells and shared strings are written in pieces on every core, each deflated (level 6) with a sync flush so the
    pieces join into one zip entry (CRCs combined). Our zip writer (`xlsx/zip.rs`, zip64) also copies parts raw
    from another zip. IronCalc-only error values are written as Excel's (`#CIRC!` → 0, `#ERROR!`/`#N/IMPL` →
    `#N/A`), formulas without a value without `<v>`, and both ask Excel to recalculate (`fullCalcOnLoad`).
- `sg-io::open(path, progress)` runs on a worker (NSH `blocking`). An .xlsx file is **held open** (`Source`,
  sharing read and delete: no one can write to it, it can still be replaced by a rename), as Excel holds what it
  has open, and read from that handle a part at a time (two positional readers: the cells and `Kept::read_from`,
  at the same time). If it can't be held (someone has it open for writing), or for AutoRecover copies
  (`KeepParts::InMemory`), the file is read into memory and the kept parts are held in memory.
- Saving is two steps: the recalculation job runs `sg_io::exporter` on the worker (recalculating first only if a
  cell changed), which takes the snapshot (input waits only for that), then `sg_io::write_file` writes the file
  on another worker: the parts are streamed into a temporary file next to the target, the kept parts copied raw
  from the held original, then the temporary file is held and renamed over the target, and that file is held
  from then on. In the app, writes take turns in the order they were asked for (`grid.rs`).
- The engine's change log counts from the opening, so it must be applied to the parts **as they were opened**. `Source`
  therefore keeps, in memory, the original bytes of the parts a save wrote changed or left out (`Held::originals`);
  the rest are the same in the new file.
- **Keeping what IronCalc drops** (`sg-io/src/keep.rs`, our own instead of `umya-spreadsheet`): IronCalc writes per
  sheet only `dimension`, `sheetViews`, `cols`, `sheetData`, `mergeCells`, `conditionalFormatting`, `hyperlinks` and
  its CF `extLst` entry. At open, every other top-level sheet element is copied as text (relationship ids renamed to
  `fsN`), with the `extLst` entries other than conditional formats, the sheet's relationships (except hyperlinks,
  which IronCalc writes) and every part they reach (drawings, media, charts, comments, VML, tables, printer
  settings, threaded comments and the workbook's `persons` part). At save, they are spliced into IronCalc's sheet XML
  in `CT_Worksheet` order, namespace declarations added to the root, relationships and content types merged. Sheets
  are matched by `sheetId`. What can't be kept this way is listed in `Kept::lost` for a warning before saving.
  Links to other workbooks are kept too (`externalLink` parts, `<externalReferences>` in their original order, which
  formulas' `[n]` depend on). Pictures are stored without deflating them again. Kept parts are not held in
  memory when the original is held open: `Kept::write` copies them from it.
- A sheet's rows are streamed past when reading its other parts (`sheet_without_rows`): only the XML around
  `<sheetData>` is kept in memory.
- `sg-app/src/document.rs`: the file behind the workbook and the model's side of New/Open/Save/AutoRecover
  (tested); `files.rs`: the async flows with dialogs; `grid.rs` writes exports on workers. Unsaved changes =
  `History::changes()` differs from the count at the last save.
- AutoRecover (`sg-io/recovery.rs`): one folder, a session id per running app holding `<id>.lock` without sharing;
  a copy whose lock can be deleted belongs to an app that crashed.
- The app's folders (`sg-io/folders.rs`): `%APPDATA%\Selegrid` (recent files, NSH's storage) and
  `%LOCALAPPDATA%\Selegrid\Recovery`. Those of the old name (FastSpreadsheet) are moved in once at start; a failed
  move keeps the old folder in use, so nothing in it is ever out of reach.

## Grid rendering

- The grid is one custom-drawn, virtualized surface, not a widget per cell. Draw only the visible cells.
  In NSH this is a `canvas(painter)` element (Canvas 2D-style ops replayed with Direct2D); see `nsh-notes.md`.
- Row heights and column widths live in a structure with O(log n) offset lookup (Fenwick tree or prefix sums with sparse overrides).
- Cache text measurements by (text, font, size).
- Address space: 1,048,576 rows × 16,384 columns, the same as Excel.

As built in M1:

- `sg-render` turns the layout (`Axis` of default size + sparse custom sizes with prefix sums, `SheetLayout` with
  frozen rows/columns, `Viewport` with scroll offsets) into a plain display list (`scene::build` → `Scene` of
  `Item`s with color `Role`s). It is unit-tested without NSH. `sg-app/src/paint.rs` maps it onto an NSH `Painter`
  and picks colors for light/dark.
- Offsets are `f64` points: 1,048,576 rows × 20 pt overflows `f32` precision.
- Clips are rare: each is a Direct2D layer, which costs. One per pane, one per text taller than its row, and one per column for texts cut off at its edges (M4); text whose blank neighbours hold it isn't clipped.
- `sg-core` owns what the grid edits: `Workbook` (engine + cached used extent; `Engine::used_extent` walks every
  cell), `Selection` (ranges, active cell, anchor/focus, whole rows/columns), `Navigator` (Excel's keys, End
  mode) and `History` of `Command`s (`SetColumnWidths`, `SetRowHeights`, `SetFrozenPanes`).
- `sg-app/src/model.rs` (`GridModel`) turns input into those calls and is tested without a window (text
  measurement is injected); `sg-app/src/grid.rs` is only the NSH canvas forwarding events to it.
- Sizes are kept in Excel's file units in the engine (column width in characters, row height in pt) and converted
  to screen points in `sg_render::units`, counting columns in the widest digit of the workbook's default font
  (`Engine::digit_width`, a table asked of Excel in `sg-calc/src/widths.rs`: Calibri 11 is 7 px, Aptos Narrow 11 is 8 px where
  Office hasn't installed the font for other programs, as Arial) and rounding rows as Excel does (down, unless within 1/20 pt).

## Editing and recalculation (M2)

- `sg_core::CellEditor` is the edit in progress, without UI: text, selection (characters), Excel's modes
  (Enter, Edit, Point), pointing at cells (a click, a drag or arrows write a reference at the caret), F4, and the
  colored references. `SetCells` is the undoable command for typing, Ctrl+Enter fills and Delete; it snapshots
  each cell (`Engine::snapshot`) and puts it back on undo.
- `sg-app/src/editing.rs` extends `GridModel`: **every input from the view goes through `GridModel::input`**.
  Edits mark the workbook dirty and recalculate: on the UI's thread when the last recalculation took under 8 ms
  (no frame with stale values), else on a worker thread. For that, `Workbook::start_recalc` lends the engine to a
  `RecalcJob` (a stand-in engine answers "recalculating" meanwhile), the view runs `job.run()` with NSH's
  `blocking`, and `finish_recalc` takes it back. While it is out, the grid shows the scene it showed, and input
  waits in a queue and is replayed in order afterwards (a resize doesn't wait). The first recalculation always
  goes to the worker (its cost is unknown).
- `sg-app/src/grid.rs` holds no logic: it translates events, moves the keyboard focus between the canvas and the
  two text boxes (in-cell editor over the canvas, formula bar), copies selections the model sets into them
  (`ElementRef::set_selection`, in UTF-16 units), runs recalculation jobs and shows the model's dialogs.
## Formatting (M4)

- **Our own style model in `sg-calc`** (`style/`: `StyleBook`, parsed from and written to `xl/styles.xml`), because
  IronCalc's drops what Excel files carry (half-point sizes, double/accounting underlines, super/subscript, pattern
  and gradient fills, indent, rotation, shrink to fit; `engine-gaps.md` #5). It keeps every font, fill, border,
  `cellXfs`/`cellStyleXfs` entry and named style, and the original theme part, as the file has them.
- IronCalc keeps a **mirror** of the formats with the same `cellXfs` indexes but only what it needs to calculate
  and type (number format, quote prefix): cells' style indexes mean the same in both. **The book only grows**: an
  index never changes meaning while a workbook is open, so the grid caches each index's look
  (`sg-app/src/looks.rs`) for the workbook's life.
- Typing (`set_input`): IronCalc may pick a number format from what was typed (`5%`, `1/2/2026`, `$1`);
  `sync_input_style` gives the cell our old format with IronCalc's number format (`#,##0%` read as Excel's `0%`).
- Number formats are formatted by `sg-calc/src/style/numfmt.rs` (Excel's sections, colors, conditions, fractions,
  `_x`, `*x` fill, `####` for values a date format can't show); General shortens numbers to fit a column as Excel
  does (`general_fit`).
- Saving: our writer replaces `xl/styles.xml` with `StyleBook::to_xml` (IronCalc's `<dxfs>` for conditional
  formats spliced in) and `xl/theme/theme1.xml` with the original theme. `keep.rs` reports only rich text inside
  cells as lost.
- `sg-core/src/format.rs`: `FormatCells` (one undoable command for a change, a border preset or the painter's
  copied block over cells, whole rows and whole columns: row and column formats are kept like Excel's, so
  formatting column A doesn't touch a million cells), `MergeCells`/`UnmergeCells`, Excel's number format codes and
  Increase/Decrease Decimal. Selection and arrows treat merged areas as one cell.
- `sg-render` draws a cell's look (`TextLook`, `Decor`): fonts and sizes, colors, underline and strikethrough, fills,
  Excel's 13 line styles (double as two lines), alignment, indent, wrap, shrink, rotation, merged areas. Borders are
  grouped by style and color and touching segments joined, one stroke per group. Numbers are measured from cached
  per-character widths (tabular digits), so scrolling new numbers doesn't call DirectWrite. A number shows as `###` only
  where Excel's would: its digits in whole pixels plus `2 * ceil(digit / 4) + 1` have to fit (`number_fits`, asked of
  Excel in 8 fonts and sizes).
- In dark mode a dark font color on a cell without a fill is lightened on screen until it reads (`paint.rs`,
  `readable_on_dark`); the file keeps its color.
- Rows without a height of their own fit their text after a font size, wrap, style or painter change and after typing
  (Excel's "auto" height; `Engine::set_auto_row_height`), undone with the edit that caused it (`History::attach`).
- The ribbon (`sg-app/src/ribbon/`) and shortcuts send `FormatAction`s through the input queue
  (`sg-app/src/formatting.rs`, tested without a window).

## Clipboard and fill (M5)

- **Inside the app** a copy is an engine `Block` (`sg-calc/src/clip.rs`: the cells as IronCalc stores them, formulas
  in relative R1C1), so pasting gives Excel's relative copy without parsing. `sg-core/src/clipboard.rs`:
  `PasteCells` (Paste and Paste Special: all / formulas / values, transpose, skip blanks, tiled over a bigger
  target), `MoveCells` (cut: formulas pointing into the cut cells follow them), `PasteForeign` (another program's
  cells, typed in as a person would, with their formats), Excel's size rules and refusals (`paste_area`,
  `PasteRefused`). `sg-core/src/fill.rs`: `FillCells` (fill handle, Ctrl+D/R; Excel's series for numbers, dates,
  "Item 1", months, weekdays). One undo step each.
- **Other programs** (`sg-io/src/clipboard`): a copy writes tab-separated text, `HTML Format` and Excel's `XML
  Spreadsheet` (formulas in R1C1, styles, merges) from a `BlockData` (plain values and looks made on the UI thread,
  so the formats are built on a worker, side by side); a paste reads XML Spreadsheet first, then an HTML table, then
  text, into a `ForeignBlock`. Above 1,000,000 cells only text is written.
- **The Windows clipboard** (`sg-app/src/system_clipboard.rs`, crate `clipboard-win`): NSH's clipboard writes only
  text and HTML and reads only text. Writes and reads run on worker threads. The clipboard's sequence number after
  our write tells a later paste whether it still holds our copy (paste the `Block`) or another program's (read it).
- `sg-app/src/clipboard.rs` (on `GridModel`, tested without a window): copy mode and the marching ants (Escape,
  typing or any other edit ends it; Enter pastes once), Paste Special, the fill handle (drag, Ctrl, double-click) and
  Ctrl+D/R. The ants are a dashed outline whose dash offset is an NSH animated value: they march without the scene
  being built again.
- **Big edits run on the worker** (a design change in M5): an edit whose `Command::cells()` is over 50,000
  (`WORKER_CELLS`) — paste, fill, move, and their undo and redo — goes to the recalculation worker inside the
  `RecalcJob` (`Workbook::start_edit`), which makes it and recalculates. `History::take_undo`/`take_redo` lend the
  command and `History::finish` puts it back where it belongs. Meanwhile the grid shows what it showed and input
  waits, as for a long recalculation; the status bar says "Pasting...". `Command` is `Send` for this.

## Sheets and structure (M6)

- **Our own line shifting** (`sg-calc/src/structure.rs`), not IronCalc's `insert_rows`/`delete_rows` (they miss
  ranges, names, merges and other sheets' formulas). Cells move in IronCalc's storage; every formula on every sheet
  that points at the sheet is rewritten from IronCalc's relative R1C1 form (`#REF!` for deleted cells, ranges grow and
  shrink as in Excel); merges, row and column records, conditional formats, hyperlinks, notes, defined names and
  tables move too. Formula texts kept from the file move by their text, so saving keeps Excel's own spelling. When
  names or tables changed, and for sheet changes (add, rename, move, delete), the model is parsed again
  (`rebuild`, through IronCalc's `from_workbook`).
- **The change log**: each structure change appends a `SheetChange` (lines of a sheet, a rename, a move, a removal, a sort)
  to the engine. Saving gives the log to `sg-io` (`shift.rs`), which applies it in order to what the file keeps
  outside the engine (drawings' anchors, chart ranges, data validation, AutoFilter, tables, notes, page breaks...).
  Undo removes its entry. Sheet ids are never reused, so kept parts can't land on a new sheet.
- **Commands** in `sg-core/src/structure.rs` (one undo step each; a deleted sheet comes back whole). Find and Replace,
  Go To in `sg-core/src/find.rs`, independent of the UI.
- **Speed**: structure edits whose sheet holds more than 50,000 cells (an estimate, `Engine::cell_count`) run on the
  worker like M5's big edits; Find over more than 100,000 cells runs there as a search job (`Workbook::start_search`,
  `Searched`), with the view frozen and "Searching..." in the status bar.
- **The app** keeps one `SheetView` (selection, scroll) per sheet name, the tabs in `tabs.rs`, the Find/Replace and
  Go To strips in `find_bar.rs`. Popup menus open through `Grid::show_menu` (NSH workaround, `nsh-notes.md`).
## Ribbon (M7)

- **What it holds is data** (`sg-app/src/ribbon/spec.rs`): tabs, groups, controls, menus, each with its label, icon, key
  tip and command (`Cmd`). `layout.rs` decides what fits a width (labels go, then groups fold, then ⋯) and `keys.rs`
  walks the key tips; both are plain code with unit tests. `view.rs` and `file_page.rs` draw, `icons.rs` names the SVGs.
  A new feature adds its control to `spec.rs` and its command to `actions.rs`.
- **It costs scrolling nothing**: the grid publishes a `RibbonState` signal (bold on, alignment, undo possible...) only
  when its key (active cell, format, undo state) changes. Apart from
  the workbook's name in the title bar, drawing the ribbon reads nothing else of the grid.
- **Commands** go through the grid's input queue like shortcuts (`actions.rs`, `Action`), so they wait for a long
  recalculation in order and are tested without a window.
- **Keys**: while key tips or the File page show, the canvas captures every key (`Grid::take_all_keys`) and the ribbon's
  hooks (`Hooks`) see them before the grid. Excel's folding of `Alt, H, B` works while a group is folded, too.
- **`alt_key.rs`** subclasses the window for what NSH doesn't report: a lone Alt, and the letters of popup menus. It and
  `menu_paint.rs` (below, "Look") are the only modules allowed unsafe code.

## Data tools (M8)

- **Sort** (`sg-calc/src/sort.rs`): the engine finds the order (`sort_order`) and moves the cells in IronCalc's storage
  (`reorder_rows`), so a formula's relative text moves with it, as in Excel; only references that name a sheet, ranges
  that would leave the sheet and formulas IronCalc can't read get a new text. `sg-core/src/sort.rs` decides what a sort
  takes (region, header, Excel's question) and holds the undoable `Sort` command, made on the worker for big ranges.
  On a sheet with drawings the log gets where each row went (`SheetChange::Sorted`), and saving moves what lies inside one
  row and the sorted columns (`shift::sorted_drawing`), whatever its "move with cells" says, as in Excel.
- **AutoFilter**: the engine owns each sheet's `AutoFilter` (read from and written to the file by `sg-calc/src/filter.rs`)
  and decides which rows are hidden; a hidden row inside a working filter counts as filtered, as in Excel. Edits ask
  `sg_core::filter::visible_parts` for the blocks that show. A filter can leave 50,000 of them, so anything done per block
  must cost only that block (`clip::rows_between`), and deleting them is one `LineShift` with many runs.
- **The filter's list** (`sg-app/src/filter_menu.rs`) is an `overlay()` over the grid; what it shows and asks is
  `filters.rs` (`FilterChoice`), tested without a window. **Status bar totals** (`totals.rs`) are added up in slices.
- **Windows of our own** (`sg-app/src/dialogs.rs`): NSH's system dialogs hold only text and buttons on Windows, so the
  Sort window and those after it are `modal()` roots drawn in the app's window. `GridModel::dialog` opens them, their
  OK sends a `DataAction` through the input queue (`sg-app/src/data.rs`).
- **Conditional formats**: the engine owns each sheet's rules (`rules.rs`, read from and written to the file, Excel's
  extended bars included) and works out looks for the cells on screen only (`cond_eval.rs`): what a rule needs over its whole
  range (top 10, duplicates, a scale's ends) is computed once and kept until the values change. Drawing has a time limit per
  frame; what doesn't fit comes in the next ones (`Grid::go_on_with_rules`), so rules can't cost the 60 fps.
- **Formulas in rules** (conditional formats and validation) are run by IronCalc as a temporary conditional format of its own
  (`formula_holds`), the only way to evaluate one without writing a cell. It answers yes or no; the cells a list formula
  comes to are asked for bit by bit (`valid_eval.rs`, `worked_out`).
- **Validation** (`valid.rs`, `valid_eval.rs`): the rules belong to the engine, the checks answer as Excel's
  `Validation.Value` does. `GridModel::takes_entry` (`sg-app/src/valid.rs`) asks before an entry is made: here when the answer
  is cheap, else on the worker while input waits. The list and the message are drawn by `valid_windows.rs`.
- **Typed times** (`filter.rs`, `typed_moment`) become numbers in our `set_input`, before IronCalc sees them.

## Pictures (M9)

- **The model** (`sg-calc/src/drawing.rs`): each sheet has a list of `Drawn` in drawing order: pictures, and the charts and
  shapes the file has (charts: below; shapes are kept and moved with their cells, not shown). Lengths are EMU, the file's unit. An
  `Anchor` is one of Excel's three placements: two cells (move and size), one cell (move only), or a place on the sheet. The
  list lives beside the sheet's filters and rules, goes to the worker and back with them, and follows inserted, deleted,
  hidden, sorted, copied and cut cells as the installed Excel does.
- **Edits** (`sg-core/src/pictures.rs`): one undoable command, `SetDrawings`, puts a whole list in place of another (the lists
  share their images, so this is small). The changes themselves are plain functions of a list.
- **Files**: drawings are read when the file opens, without their images: those stay in the held-open file and are read
  when they come into view. A new image is kept in memory until the workbook closes.
- **Image formats** (`sg-io/src/picture.rs`), as Excel stores them: PNG, JPEG and GIF byte for byte, WebP as a PNG, SVG as it
  is beside a PNG of it. The `image` crate decodes; NSH draws SVGs.
- **Showing them** (`sg-app/src/shelf.rs`): NSH's canvas draws images by address only and loads them off the UI thread, so the
  shelf gives each size of each image an address and answers the loader itself. Only pictures in view are asked for, at
  most 8 at once, the top ones first, shrunk to the size shown. Past 96 MB those longest out of view are forgotten (and
  NSH's own cache holds at most 128 MB).
- **On the sheet**: places, handles and hit tests are plain maths in `sg-render/src/pictures.rs`; selecting, dragging and keys
  are in `sg-app/src/pictures.rs`, on `GridModel`, tested without a window.

## Charts (M10)

- **The model** (`sg-calc/src/chart.rs`): a chart is one of the sheet's `Drawn`. It holds its own XML cut into elements, with the
  references to cells taken out; those follow inserted, deleted, moved and renamed cells as formulas do. `Spec` says what the XML
  describes, as far as we can draw it. Whatever we don't know stays in the XML.
- **Files** (`sg-io/src/chart.rs`) read and write that XML. An edit changes only the elements it is about. The values a file
  repeats from the cells are left out while the chart is open and written anew from the cells.
- **Inserting** (`sg-core/src/charts.rs`): which cells are names, categories and values, by Excel's rules.
- **Drawing** (`sg-app/src/charts/`) goes in steps: the cells are read in slices of at most 4 ms per frame; `data.rs`
  makes series and extents of them; `plan.rs` places title, legend, axes and plot (the only step that measures text, so it stays
  on the UI thread); `marks.rs` makes the shapes, never more than the pixels can show. Over 20,000 points, `data.rs` and
  `marks.rs` run on a worker while the old picture stays. The result is kept until the chart, its size or its values
  change; scrolling only moves it.
- **Editing** (`sg-app/src/chart_edit.rs`, drawn by `chart_windows.rs`) works on a draft; OK makes one undoable edit, by the same
  `SetDrawings` as pictures. Selecting, dragging, keys and the clipboard are the pictures' own code.

## Zoom, printing and PDF (M11)

- **Zoom** belongs to each sheet's view (`sg-calc/src/view.rs`) and is saved with it. The grid works in points of the sheet at
  100%; only the last step to the canvas multiplies.
- **Page setup** (`sg-calc/src/page.rs`): paper, margins, scaling, headers, breaks; the print area and titles are the defined
  names Excel uses. Changes are undoable commands like any other.
- **Pages** (`sg-render/src/print.rs`): where pages break, and each page as a display list, the same items the grid draws
  with. No NSH types and no window. Excel lays pages out in dots of 1/600 inch; its rules and line widths were measured
  from the installed Excel's PDFs and are constants at the top of the file.
- **One source**: the preview draws those lists on the canvas, `sg-render/src/pdf.rs` writes them as a PDF (with `krilla`,
  fonts embedded), and the printer gets that PDF (`sg-app/src/printing/printer.rs`, through `winprint`). So all three
  show the same.
- **Threads**: pages are cut on the engine's worker, the preview's one at a time when looked at; writing files and talking to a
  printer's driver have a worker of their own.

## Installer (M11)

`installer/Selegrid.iss` (Inno Setup) installs for one user, without an administrator, and lists the app under
"Open with" for .xlsx and .csv. It never writes a file type's default. `scripts/build-installer.ps1` builds it.
`crates/sg-app/build.rs` puts the icon (`installer/icon.ico`) and the name into the program. The icon is the logo's
green mark on a clear background, redrawn as polygons; `scripts/make-icon.ps1` writes `icon.svg` and `icon.ico` (16
to 256 px, PNG inside) from those polygons.
The program is installed as `Selegrid.exe`, its shortcuts carry the app id (`dev.selegrid.app`) so a pinned shortcut
and the open window share one taskbar button. Installing over an install from before the rename (FastSpreadsheet, the
same `AppId`) moves it from a `FastSpreadsheet` folder to a `Selegrid` one beside it and removes the old program,
uninstaller, shortcuts, ProgIds (`FastSpreadsheet.xlsx`, `.csv`) and Default apps entry.

## Updates (M14)

The installer and an update install the same folder (`scripts/app-folder.ps1`): `Selegrid.exe`, `licenses\`, and what
NSH's updater reads, `nsh\app.json` and `nsh\assets\nsh-updater.json` (the GitHub repository and the public key).
`scripts/release.ps1` zips it, signs `latest.json` with the owner's key (kept off the repository), adds a patch from the
release before, and makes the GitHub release. A patch fits only a folder that is exactly the previous zip, so the
installer keeps its uninstaller in `%LOCALAPPDATA%\Selegrid\Uninstall`, and the app writes nothing into its folder. `sg-app/src/updates.rs` drives NSH's updater: a background check 15 s after the window opens and then once a day
(`sg-io/updates.rs` keeps the settings and the last check), the download, and the swap of the folder's files when the app
quits or restarts. Our HTTP (ureq) and our title-bar button and message boxes replace NSH's, which have Windows' colors and
can't say why a check found nothing. A copy that wasn't installed has no `nsh\` folder and never checks. Settings > Apps
shows the version the installer wrote, so the app writes its own there (`reg`, as the workspace allows no `unsafe`).

## Commands and undo

Every edit is a `Command` that can apply and revert itself. Undo/redo, tests, and later macros all build on this.
A command that writes many cells reports it (`Command::cells`) and is made on the worker (above).

## Threads

File I/O and long recalculation run on worker threads, and their results are posted back to the UI. Find out how NSH expects background work to report to the UI, and write it down in `nsh-notes.md`.

NSH has three kinds of thread: the Win32 UI thread, the engine thread (where our components, signals and handlers
run), and a tokio runtime's worker threads. Long work goes to `blocking(...)`/`background(...)` from a task started
with `spawn(...)`, and the task writes the result into a signal. Details in `nsh-notes.md`.

## Build profiles

- `[profile.dev] debug = "line-tables-only"`
- `[profile.dev.package."*"] opt-level = 2` (fast dependencies, quick-compiling own code)
- `[profile.release] lto = "thin", codegen-units = 1, strip = true`
- `[profile.dev-release]` inherits release, without LTO, for quick performance checks (M0: also
  `codegen-units = 16` and `incremental = true`, so rebuilds after an edit stay short; `strip` is inherited)
- `.cargo/config.toml`: try `linker = "rust-lld.exe"` for `x86_64-pc-windows-msvc`, and keep it only if it links correctly and is measurably faster.
- Record clean and incremental build times in `progress.md` whenever the profiles change.

## Look (M12)
- **Colors** live in one place, `sg-app/src/colors.rs`: pairs for light and dark, worked out from Supabase's theme files. NSH's
  design tokens (`nsh_base::theme()`) are set from them before the first frame, the grid's `Role`s in `paint.rs` read them, and a
  test checks the contrast of every text on what it lies on (4.5:1). Add a color there, never in a view. Colors of a workbook and
  of paper don't come from there.
- **Icons**: `ribbon/icons.rs` maps each `Icon` to an SVG in `icons/fluent` (Microsoft's, 20 px regular, unchanged) or `icons/own`
  (ours, in the same style). `view::glyph(icon, size)` draws one anywhere. A test fails on a drawing nobody uses.
- **Message boxes** are ours (`message.rs`), drawn in the window: NSH's `alert_dialog` has fixed colors on Windows. A task awaits
  `message(..).action(..).show(grid)`; boxes wait for each other, and the app's shortcuts wait while one is open.
  The button with the keyboard has a bright edge: in a message box always, in our other windows once the keyboard is used.
- **Popup menus** stay Windows' own for place, keyboard, letters, submenus and screen readers, but `menu_paint.rs` draws their items
  and edge in the app's colors: `alt_key.rs` hands it the window's messages, and it makes every item owner-drawn as its menu opens.
