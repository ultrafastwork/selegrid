# Progress

Keep this current. A new session should be able to pick up from this file alone.

## Current milestone
M2 — Editing and formulas: built, checkpoint passed. Claude did the M0/M1/M2 on-screen checks with the
computer-use tools on 2026-12-19 and fixed four bugs (below); what only the owner can judge is left unticked in
`onscreen-checks.md`. Next: M3.

## On-screen check by Claude (2026-12-19)
Most of M0, M1 and M2 works on screen (`onscreen-checks.md` has the ticks and what's left for the owner). Fixed:
- **Enter left the grid stuck "calculating"**: the recalculation task was started under the Enter key binding's
  owner and cancelled when editing ended. Tasks now start under the grid's owner.
- **Drag-select stopped at the first move** (broken since M1, only unit-tested): NSH cancels a press that moves
  10 pt and sends `on_press_up` early; the canvas took that as the release. Drags now end at `on_pan_end`.
  Releasing outside the canvas (status bar) also stops the auto-scroll.
- **A cell with Alt+Enter line breaks drew nothing**: it now shows on one line (Excel with Wrap Text off).
- **The formula bar grew with a multi-line cell** and moved the grid under the pointer: it stays one line high.
- **The window had no title** (title bar, taskbar, Alt+Tab): it's "FastSpreadsheet" now.

## Done
- **M2 (2026-12-19)**
  - Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest; no open questions or owner notes to apply.
  - Measured first: recalculation after editing a cell 10,000 formulas depend on takes 4 ms (target 100 ms).
  - `fs-calc`: `Engine` is `Send`; cell snapshots for undo (`snapshot`/`restore`, spill-aware), `filled_cells`,
    `circular_cells`, `formula_error` (parse check incl. trailing text), `shift_input` (Ctrl+Enter), and
    `formula_references` / `cycle_reference` (F4). `#CIRC!` shows as 0. 19 tests.
  - `fs-core`: `SetCells` (typing, fill, clear; undoable), `Workbook` dirty flag + `RecalcJob` (engine lent to a
    worker, panics caught), `CellEditor` (Enter/Edit/Point modes, pointing, F4, colored references, auto-closing
    parentheses), `Selection::advance` (Enter/Tab inside a selection), `CellRange::parse` (name box). 45 tests.
  - `fs-render`: colored reference outlines (`RefOutline`).
  - `fs-app`: `editing.rs` (all input through `GridModel::input`, input queue while recalculating, commits,
    pointing, name box, editor geometry; 16 tests + 2 measurements), formula bar row (name box, ✗ ✓, fx,
    formula text box), in-cell editor over the canvas, editing keys, recalculation on a worker thread via
    `blocking`, dialogs via `alert_dialog`. Status bar: Ready/Enter/Edit/Point, End Mode, "Calculating...",
    "Circular References: A1". The name box took over "3R x 2C" while dragging.
  - `onscreen-checks.md`: the M0, M1 and M2 checklists, kept from now on.
- **M1 (2026-12-19)**
  - Spike first: a canvas grid over 1,000,000 filled rows holds 60 fps in dev-release (Measurements), so M1 was
    built on NSH `canvas`.
  - `fs-calc`: `Engine` gained value kinds, blank test, used extent, row heights / column widths in Excel units
    (custom and hidden), setters, and frozen panes.
  - `fs-render`: `Axis` (sparse custom sizes with prefix sums, f64 offsets), Excel units, `SheetLayout` +
    `Viewport` (visible lines, frozen panes, scroll clamping, reveal, hit-testing incl. resize grips),
    `TextWidthCache`, and `scene::build` → a display list (cells with Excel alignment and text overflow into blank
    neighbours, gridlines, headers with selection highlight, selection tint/border, frozen-pane lines, resize
    guide). 31 tests.
  - `fs-core`: `Selection`, `Navigator` (Excel keys incl. End mode and Ctrl+arrow data edges), `Workbook` (cached
    used extent), `History` + `SetColumnWidths`, `SetRowHeights`, `SetFrozenPanes`. 27 tests.
  - `fs-app`: `GridModel` (`model.rs`, 15 tests) + NSH canvas view (`grid.rs`), toolbar with Freeze/Unfreeze
    Panes, status bar (active cell, "3R x 2C" while dragging, End Mode, messages).
    - Mouse: click, drag (auto-scrolls past the edges), Shift+click, Ctrl+click (several blocks), row/column header
      click and drag, Shift/Ctrl on headers, corner = select all, wheel (3 rows per notch, Shift = sideways).
    - Keys: arrows, Ctrl+arrows, Shift variants, Page Up/Down (moves and scrolls a page), Alt+Page Up/Down
      (columns), Home, End mode, Ctrl+Home/End, Ctrl+A (region, then all), Shift+Space, Ctrl+Space, Ctrl+Z/Ctrl+Y
      (for size and freeze changes).
    - Resize: drag a column/row header edge (guide line while dragging; every selected whole column/row when the
      dragged one is selected), double-click to autofit (columns: widest text; rows: default height).
    - `--scroll-bench` measurement mode.
- **M0 (2026-12-19)**
  - Git repo; Cargo workspace (`crates/*`: fs-core, fs-calc, fs-io, fs-render, fs-app), edition 2024,
    workspace lints (`unsafe_code` denied; `unwrap`/`expect`/`dbg!`/`todo!` warn, so `-D warnings` rejects them).
  - Build profiles from `architecture.md`, plus `dev-release` with `codegen-units = 16`, `incremental = true`.
  - `.cargo/config.toml`: `rust-lld.exe` linker (kept: faster, see Measurements).
  - `scripts/check.ps1` (fmt, clippy `-D warnings`, tests) and `scripts/build-times.ps1` (clean/incremental timings
    with both linkers, in its own target folder).
  - `fs-calc`: `Engine` trait + `IronCalcEngine` (IronCalc `Model`): set input, formula-bar content, formatted
    value, evaluate; coordinates checked against Excel's limits. 5 tests.
  - `fs-core`: `CellRef` with A1 parsing/printing (`$` and case ignored, like the name box), column letters. 5 tests.
  - `fs-app`: NSH 0.9.0 pure-Rust app; opens a 1200 × 800 window showing an engine check (`=SUM(2, 40) = 42`) and
    the time to first frame. `--startup-bench <file>` for measurements. Headless `nsh test nsh.json --trace` works.
  - `fs-io`, `fs-render`: crates exist with docs only; work starts in M3 and M1.
  - Docs: `nsh-notes.md`, `engine-gaps.md`; `architecture.md` and AGENTS.md (Commands) updated.

## In progress
(nothing)

## Known gaps
- (M2) Ctrl+Enter fills at most 100,000 cells (0.6 s on the UI thread: IronCalc re-parses the formula for each
  cell); a bigger selection fills only the active cell and says so. Fix: shift references ourselves from one parse,
  or do the shifting on the worker thread.
- (M2) Typing on the grid with an input method (Chinese, Japanese, Korean IME): `on_key_char` skips compositions,
  so the first composed character doesn't start editing. Press F2 first. Not verified on screen.
- (M2) Clicking a row or column header while pointing in a formula commits the formula instead of inserting
  `2:2` / `B:B`; Ctrl+arrows and Page Up/Down don't point (plain and Shift+arrows do). Other sheets' references
  aren't outlined (one sheet until M5).
- (M2) Multi-line text (Alt+Enter) doesn't grow the row height (`engine-gaps.md` #18; M4 wrapped text).
- (M2) `=A1 B1` (Excel's intersection) is refused as a bad formula: IronCalc has no intersection operator.
- (M2) A recalculation that turns out slow (> 8 ms) once sends the next ones to the worker; until it is measured
  fast again, each edit shows the previous values for that time (the grid is frozen, input waits).
- (M2) Pointing with the arrows while a recalculation is running, then typing straight into the text box, can
  place the typing before the reference (the box's own typing isn't queued; grid input is).
- (M2) If the recalculation worker itself is killed (only at shutdown; `run` catches panics), the engine is lost
  and the status bar says "Recalculation stopped".
- (M2) The caret position after a change in the text box is guessed from the text difference until the box
  reports its selection (ambiguous for repeated letters; the box's report corrects it).
- Autofit of a column with ~1M values takes 0.5–1.0 s on the engine thread (formats every value; `engine-gaps.md`
  #15). Fine for normal sheets; to fix with a column iterator in `fs-calc` or by moving it off-thread.
- Resizing more than 1,000 selected whole columns/rows at once (e.g. select all, then drag) resizes only the dragged
  one. Excel changes the sheet's default size there; we add that with formatting (M4).
- Row autofit resets to the default height: there is no wrapped text or other font size until M4.
- Freezing panes always freezes from row 1 / column A: if the view is scrolled when you freeze, Excel keeps the
  scrolled-off rows hidden; we show them in the frozen pane. With A1 active, Freeze Panes shows a hint instead of
  Excel's split-in-the-middle.
- Text overflow only comes from cells on screen: a long text in a column scrolled off to the left doesn't spill in.
- Numbers wider than their column don't show `####` yet (number formats, M4).
- Gridlines under overflowing text are hidden even inside a selection (Excel too, mostly; cosmetic).
- Drag auto-scroll when the pointer leaves the window: we treat a leave as "past the nearest edge"; letting go
  outside the window ends it through `on_pan_end` (verified on the status bar, not outside the window: the testing
  tool won't move the pointer over the desktop).
- Ctrl+Page Up/Down (switch sheets) does nothing until sheets arrive (M5).
- After undoing a size change, IronCalc keeps the old default size as a custom one (`engine-gaps.md` #16).
- Memory: 1.18 GB for the 1,000,000 × 10 benchmark sheet, all IronCalc storage (`engine-gaps.md` #14; M3 target).
- No headless UI test file (`*.test.tsx`) yet: the grid's and editor's behaviour is tested in `GridModel` without
  NSH; the NSH wiring (focus, key bindings, text boxes, pointer events) was checked on screen by Claude on
  2026-12-19. All four bugs found were in that wiring, so an NSH-level test of it is worth adding (M3 or later).
- `nsh run` (NSH's hot-restart dev host) not tried yet; `cargo run -p fs-app` works.
- Cold start was measured from `main` to the first frame callback, plus launch-to-exit with hyperfine. A true
  first-boot cold start (empty file cache) wasn't measured.
## Measurements
| Date | What | Result |
|---|---|---|
| 2026-12-18 | Clean build, dev, MSVC link.exe (shared target dir, first build) | 391 s |
| 2026-12-19 | Clean build, dev, link.exe / rust-lld | 435 s / 401 s |
| 2026-12-19 | Clean build, dev-release, link.exe / rust-lld | 307 s / 298 s |
| 2026-12-19 | Incremental dev after editing fs-app / fs-calc, link.exe | 4.7 s / 4.4 s |
| 2026-12-19 | Incremental dev after editing fs-app / fs-calc, rust-lld | 3.9 s / 3.7 s |
| 2026-12-19 | Incremental dev-release after editing fs-app / fs-calc, link.exe | 5.2 s / 4.5 s |
| 2026-12-19 | Incremental dev-release after editing fs-app / fs-calc, rust-lld | 3.7 s / 3.1 s |
| 2026-12-18 | First `nsh test` (builds crate + headless runner) | 7 min 47 s + 7 min 17 s |
| 2026-12-19 | Cold start to first frame, dev-release (target < 500 ms), 12 runs | median 177 ms (162–229) |
| 2026-12-19 | Launch to exit incl. first frame and quit, hyperfine, dev-release | 234 ms ± 3 |
| 2026-12-18 | Cold start to first frame, dev build, 1 run | 304 ms |
| 2026-12-19 | fs-app.exe size, dev-release (no LTO) | 23.9 MB |
| 2026-12-19 | Cold start to first frame, dev-release, M1 grid (target < 500 ms), 5 runs | median 194 ms (178–249) |
| 2026-12-19 | Scroll 1,000,000 × 10 filled cells, 1200 × 738 pt view, dev-release: frame gap mean (60 fps = 16.7 ms) | 16.7 ms in every phase (wheel 3 rows/frame, fast 40 rows/frame, jumps 25,000 rows/frame) |
| 2026-12-19 | Same: grid code per frame (build display list + record), mean / p95 (target < 16, ideally < 4 ms) | wheel 0.74 / 0.96, fast 3.00 / 3.56, jumps 1.87 / 5.12 ms |
| 2026-12-19 | Same at 1918 × 1120 (screen-limited) | wheel 60 fps (grid ~1.1 ms); fast gap p95 24.7 ms; jumps 50–59 fps (grid p95 8 ms, D2D paint 9–13 ms) |
| 2026-12-19 | Fill 1,000,000 × 10 cells through the engine / memory after | 10.3 s / 1.18 GB |
| 2026-12-19 | Autofit one column of 1,000,000 values, dev-release | 0.54–0.99 s |
| 2026-12-19 | M2 recalc after editing a cell 10,000 formulas depend on, engine only (target < 100 ms) | median 4.0 ms (2.8–6.2) |
| 2026-12-19 | Same, typed through the grid model (edit, commit, recalc), 11 runs | median 2.7 ms (2.3–4.7) |
| 2026-12-19 | Recalc: chain of 10,000 / 10,000 dependents + 10,000 SUMs of 100 / + 1,000,000 plain values / 100,000 dependents | 2.7 / 32.9 / 75.6 / 93.6 ms |
| 2026-12-19 | Ctrl+Enter `=A1*2` into 100,000 cells: fill / with recalc | 620 / 695 ms |
| 2026-12-19 | Cold start to first frame, dev-release, M2 (target < 500 ms), 6 runs | median 203 ms (180–219) |
| 2026-12-19 | Scroll 1,000,000 × 10, 1200 × 707 pt view, dev-release, M2: frame gap mean / grid code mean, p95 | wheel 16.9 / 0.76, 1.00; fast 16.7 / 2.99, 4.02; jumps 16.7 / 1.80, 4.94 ms |

Build times are single runs on the owner's machine (one at a time, nothing else building); 315 crates in the lock file,
most from NSH. Clean builds are rare because dependencies are cached; incremental is what matters day to day.

## Decisions made without the owner
- Pure-Rust NSH app (no TSX/QuickJS): fits "Rust with an NSH UI", no JS VM at startup.
- `fs-calc` wraps IronCalc's `Model`, not `UserModel`: our own `Command`s own undo (AGENTS.md rule), and `UserModel`
  recalculates after every edit. Revisit in M2.
- Rows/columns are 1-based everywhere, like Excel and IronCalc.
- `fs-core` depends on `fs-calc`; `fs-io` goes through `fs-calc` for xlsx (only `fs-calc` imports IronCalc).
- Default locale `en`, timezone `UTC` for new workbooks until there are settings (IronCalc requires both).
- Release builds use the Windows GUI subsystem; dev builds keep a console for logs.
- App id `dev.fastspreadsheet.app` (Windows taskbar grouping). Change before packaging if the owner wants another.
- (M1) Grid look follows Excel 365 defaults: Calibri 11, 64 × 20 px cells, green selection border, header
  highlight for selected rows/columns, frozen-pane lines.
- (M1) Home and Ctrl+Home go to the first unfrozen column / cell, as Excel does with frozen panes.
- (M1) Clicking a column header puts the active cell in the first row shown; a row header, the first column shown.
- (M1) Double-click autofit leaves empty columns as they are.
- (M1) Wheel: 3 rows per notch; Shift+wheel scrolls sideways; touchpads scroll by their points.
- (M1) Freeze Panes is a toolbar button (no ribbon yet); Alt+W,F,F isn't wired.
- (M1) Interaction logic lives in `fs-app/src/model.rs` (plain Rust, tested) rather than fs-core: it needs the
  view's geometry and text measurement; selection/navigation/commands themselves are in fs-core.

- (M2) Excel's editing model: typing replaces (Enter mode), F2/double-click/formula bar edit (Edit mode),
  arrows in Enter mode store and move, or point inside a formula; clicks point where a reference can go.
- (M2) A bad formula keeps the editor open with Excel's "There's a problem with this formula." (we don't offer
  Excel's automatic corrections beyond closing parentheses).
- (M2) Recalculation runs inline below 8 ms, else on a worker; the first one always on the worker.
- (M2) While a recalculation is out, all input waits (keys, clicks, wheel) and replays in order; the grid shows
  what it showed. Only a window resize applies at once.
- (M2) Delete clears contents only (formats stay), as Excel's Delete key. Backspace starts editing from empty.
- (M2) The formula bar's ✓ stores without moving; the name box accepts cells, ranges, `B:D`, `2:5`.
- (M2) The in-cell editor is a text box over the cell with Calibri 11 and a thin accent border; it grows right to
  the view's edge and down with its lines (Excel wraps at the edge; we stop growing).

## Open questions for the owner
(none)

The owner hasn't done the on-screen checks; Claude did them on 2026-12-19. The lines left unticked in
`onscreen-checks.md` (light/dark, smoothness, wheel notch, touchpad, IME and non-ASCII typing, a few untried
corners) are the owner's when convenient.

## Decisions made with the owner
- (M1) **Use the latest NSH.** Upgraded CLI and crates 0.9.0 → 0.10.1 on 2026-12-19 (`scoop update nsh`, pins
  `=0.10.1`). Each milestone starts by checking for a newer release; steps in `nsh-notes.md` ("Version").
- (Start of M1, recommended answers applied because the owner gave none.) Keep wrapping IronCalc's `Model`, not
  `UserModel`: our `Command`s own undo. Keep the app id `dev.fastspreadsheet.app`.
- Repository: private, `github.com/ultrafastwork/fast-spreadsheet`, remote `origin` over SSH. Push at the end of
  each milestone (part of the `milestone-checkpoint` skill).
- `crates/fs-app/target` (4 GB, made by `nsh test`) was deleted on request; `nsh test` rebuilds it (~15 min).

## Next step
1. Apply the owner's notes, if any, from the unticked lines of `onscreen-checks.md`, and any answers.
2. Check for a newer NSH ("Version" in `nsh-notes.md`).
3. M3 (files) from `.agents/plans/roadmap.md`: open/save .xlsx and .csv on a worker thread, keep or warn about
   what IronCalc drops, and measure the 50 MB file and 1M-cell memory targets. Re-measure recalculation on real
   files (IronCalc walks every cell on each recalculation).