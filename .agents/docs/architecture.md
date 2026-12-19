# Architecture

## Crates

```
crates/
  fs-core     # Workbook model wrapper, selection, commands, undo/redo. No UI dependencies.
  fs-calc     # Thin adapter over IronCalc: formulas, recalculation, number formats.
  fs-io       # .xlsx/.csv open and save, plus the parts IronCalc doesn't keep (images, charts, unknown parts).
  fs-render   # Grid layout math: visible range, row/col offsets, hit-testing, text-measurement cache. No NSH types.
  fs-app      # NSH application: window, grid view, formula bar, toolbar, dialogs.
```

Small crates are there for compile speed as much as for structure: a UI change shouldn't recompile the engine.

Dependency direction (M0): `fs-calc` depends on no other crate of ours. `fs-core` depends on `fs-calc` (the model
wraps the engine). `fs-io` reaches IronCalc's xlsx importer and exporter through `fs-calc`, because only `fs-calc`
may import IronCalc. `fs-render` depends on nothing of ours. `fs-app` depends on all of them.

Coordinates: rows and columns are 1-based (`A1` = row 1, column 1), as in Excel and IronCalc; sheets are 0-based
indexes in tab order. `fs_core::CellRef` parses and prints A1 addresses.

## Formula engine: IronCalc

- Use the `ironcalc` crate. Don't write a formula engine.
- Put it behind a trait in `fs-calc`, so swapping or extending it later only touches that crate. (M0: the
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

- `fs-io::open(path, progress)` runs on a worker (NSH `blocking`): IronCalc's importer through
  `fs_calc::IronCalcEngine::from_xlsx` (in `catch_unwind`), plus `keep::Kept::read` on the same bytes. Saving is
  two steps: the engine exports on the worker as part of its recalculation job (`Workbook::start_export` with
  `fs_io::exporter`; the engine is out meanwhile, so input waits), then `fs_io::write_file` finishes the file without
  the engine and replaces the target through a temporary file.
- **Keeping what IronCalc drops** (`fs-io/src/keep.rs`, our own instead of `umya-spreadsheet`): IronCalc writes per
  sheet only `dimension`, `sheetViews`, `cols`, `sheetData`, `mergeCells`, `conditionalFormatting`, `hyperlinks` and
  its CF `extLst` entry. At open, every other top-level sheet element is copied as text (relationship ids renamed to
  `fsN`), with the `extLst` entries other than conditional formats, the sheet's relationships (except hyperlinks,
  which IronCalc writes) and every part they reach (drawings, media, charts, comments, VML, tables, printer
  settings, threaded comments and the workbook's `persons` part). At save, they are spliced into IronCalc's sheet XML
  in `CT_Worksheet` order, namespace declarations added to the root, relationships and content types merged. Sheets
  are matched by `sheetId`. What can't be kept this way is listed in `Kept::lost` for a warning before saving.
  Links to other workbooks are kept too (`externalLink` parts, `<externalReferences>` in their original order, which
  formulas' `[n]` depend on). Pictures are stored without deflating them again. Shared strings get
  `xml:space="preserve"` (IronCalc omits it and Excel would trim them).
  The same pass replaces IronCalc-only error values (`#CIRC!` → 0, `#ERROR!`/`#N/IMPL` → `#N/A`), which Excel
  refuses, and sets `fullCalcOnLoad`.
- A sheet's cells are skipped by text search when reading its other parts (`xml::top`): parsing them cost seconds.
- `fs-app/src/document.rs`: the file behind the workbook and the model's side of New/Open/Save/AutoRecover
  (tested); `files.rs`: the async flows with dialogs; `grid.rs` writes exports on workers. Unsaved changes =
  `History::changes()` differs from the count at the last save.
- AutoRecover (`fs-io/recovery.rs`): one folder, a session id per running app holding `<id>.lock` without sharing;
  a copy whose lock can be deleted belongs to an app that crashed.

## Grid rendering

- The grid is one custom-drawn, virtualized surface, not a widget per cell. Draw only the visible cells.
  In NSH this is a `canvas(painter)` element (Canvas 2D-style ops replayed with Direct2D); see `nsh-notes.md`.
- Row heights and column widths live in a structure with O(log n) offset lookup (Fenwick tree or prefix sums with sparse overrides).
- Cache text measurements by (text, font, size).
- Address space: 1,048,576 rows × 16,384 columns, the same as Excel.

As built in M1:

- `fs-render` turns the layout (`Axis` of default size + sparse custom sizes with prefix sums, `SheetLayout` with
  frozen rows/columns, `Viewport` with scroll offsets) into a plain display list (`scene::build` → `Scene` of
  `Item`s with color `Role`s). It is unit-tested without NSH. `fs-app/src/paint.rs` maps it onto an NSH `Painter`
  and picks colors for light/dark.
- Offsets are `f64` points: 1,048,576 rows × 20 pt overflows `f32` precision.
- Clips are rare (one per pane, one per overflowing text): each clip is a Direct2D layer, which costs.
- `fs-core` owns what the grid edits: `Workbook` (engine + cached used extent; `Engine::used_extent` walks every
  cell), `Selection` (ranges, active cell, anchor/focus, whole rows/columns), `Navigator` (Excel's keys, End
  mode) and `History` of `Command`s (`SetColumnWidths`, `SetRowHeights`, `SetFrozenPanes`).
- `fs-app/src/model.rs` (`GridModel`) turns input into those calls and is tested without a window (text
  measurement is injected); `fs-app/src/grid.rs` is only the NSH canvas forwarding events to it.
- Sizes are kept in Excel's file units in the engine (column width in characters, row height in pt) and converted
  to screen points with Excel's default font metrics (max digit width 7 px) in `fs_render::units`.

## Editing and recalculation (M2)

- `fs_core::CellEditor` is the edit in progress, without UI: text, selection (characters), Excel's modes
  (Enter, Edit, Point), pointing at cells (a click, a drag or arrows write a reference at the caret), F4, and the
  colored references. `SetCells` is the undoable command for typing, Ctrl+Enter fills and Delete; it snapshots
  each cell (`Engine::snapshot`) and puts it back on undo.
- `fs-app/src/editing.rs` extends `GridModel`: **every input from the view goes through `GridModel::input`**.
  Edits mark the workbook dirty and recalculate: on the UI's thread when the last recalculation took under 8 ms
  (no frame with stale values), else on a worker thread. For that, `Workbook::start_recalc` lends the engine to a
  `RecalcJob` (a stand-in engine answers "recalculating" meanwhile), the view runs `job.run()` with NSH's
  `blocking`, and `finish_recalc` takes it back. While it is out, the grid shows the scene it showed, and input
  waits in a queue and is replayed in order afterwards (a resize doesn't wait). The first recalculation always
  goes to the worker (its cost is unknown).
- `fs-app/src/grid.rs` holds no logic: it translates events, moves the keyboard focus between the canvas and the
  two text boxes (in-cell editor over the canvas, formula bar), copies selections the model sets into them
  (`ElementRef::set_selection`, in UTF-16 units), runs recalculation jobs and shows the model's dialogs.
## Commands and undo

Every edit is a `Command` that can apply and revert itself. Undo/redo, tests, and later macros all build on this.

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
