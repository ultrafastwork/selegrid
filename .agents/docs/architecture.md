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

## Grid rendering

- The grid is one custom-drawn, virtualized surface, not a widget per cell. Draw only the visible cells.
  In NSH this is a `canvas(painter)` element (Canvas 2D-style ops replayed with Direct2D); see `nsh-notes.md`.
- Row heights and column widths live in a structure with O(log n) offset lookup (Fenwick tree or prefix sums with sparse overrides).
- Cache text measurements by (text, font, size).
- Address space: 1,048,576 rows × 16,384 columns, the same as Excel.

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
