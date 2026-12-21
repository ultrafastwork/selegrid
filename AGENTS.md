# AGENTS.md

Selegrid is a fast, native spreadsheet editor for Windows 11, aiming at Excel-level features: formatting, formulas, images, multiple sheets, and faithful .xlsx round-tripping. It's written in Rust with an NSH (Native Shell) UI and the IronCalc formula engine.

This file holds the standing rules for every session. What to build, and in what order, lives in `.agents/`.

## Where things are

- `.agents/docs/` holds reference material: `architecture.md` (crate layout and design rules), `performance.md` (targets), plus notes you write as you learn (`nsh-notes.md`, `engine-gaps.md`).
- `.agents/plans/` holds `roadmap.md` (milestones and their done criteria) and `progress.md` (current state). Read `progress.md` at the start of each session to find where work stands.
- `.agents/prompts/` holds reusable prompts the owner pastes in. You don't need to read them unless asked.
- `.agents/skills/` holds procedures, and it's the only place to edit them. Use `milestone-checkpoint` whenever you finish a milestone. Some tools only discover skills in their own folders, such as `.claude/skills/`. Those folders hold short pointer files that send you back to `.agents/skills/`. When you add a skill, add a matching pointer.

If you change a design decision, update the matching file in `.agents/docs/` in the same commit and tell the owner.

## Environment

- Windows 11, x86_64, MSVC toolchain, stable Rust only. No nightly, no Forge.
- The shell is PowerShell. Use Windows paths and PowerShell syntax.
- NSH is installed via scoop and still young. The owner wants the latest NSH: the CLI and the `nsh-*` crate pins
  (`crates/sg-app/Cargo.toml`, exact `=x.y.z`) move together to the newest release; see "Version" in `nsh-notes.md`
  for the upgrade steps. Never write NSH APIs from memory. Check `.agents/docs/nsh-notes.md` first, then `nsh --help` and the crate sources in `~/.cargo/registry/src/*/nsh-core-<version>` (the scoop install has no local docs or examples). Record surprises in `nsh-notes.md`.
- Don't install system software. Suggest it to the owner instead.

## Commands

- Full check: `./scripts/check.ps1` (fmt, clippy with `-D warnings`, tests). Run it before every commit.
- Tests only: `cargo test --workspace`
- Fast optimized build for performance checks: `cargo build --profile dev-release`
- Run the app: `cargo run -p sg-app` (dev build shows logs in the console with `$env:RUST_LOG='info'`; `$env:SG_APPEARANCE='light'` or `'dark'` overrides Windows' mode). Details in `.agents/docs/nsh-notes.md`.
- Startup time: `sg-app.exe --startup-bench <file>` appends the ms from process start to the first frame to `<file>`, then quits.
- Scrolling: `sg-app.exe --scroll-bench <file>` (options `--bench-rows N`, default 1,000,000; `--bench-cols N`, default 10; `--bench-formatted`, a format on every cell; `--window-size WxH`, which also skips the window's kept place) fills a sheet, scrolls it in three phases and writes frame gaps and grid costs to `<file>` (NSH's fps log to `<file>.fps.log`), then quits. Use the `dev-release` build in `D:\cargo-target\dev-release`.
- Autofit cost on 1M rows: `cargo test -p sg-app --profile dev-release -- --ignored --nocapture autofit_cost`.
- A formatted frame's cost by part (display, style lookup, scene): `cargo test -p sg-app --profile dev-release -- --ignored --nocapture formatted_frame_cost`.
- Recalculation cost (M2 target, 10,000 dependents): engine `cargo test -p sg-calc --profile dev-release -- --ignored --nocapture recalc_cost`; typing through the grid model `cargo test -p sg-app --profile dev-release -- --ignored --nocapture edit_recalc_cost`.
- Files (M3): `./scripts/excel-check.ps1 a.xlsx [b.xlsx ...]` opens files in the installed Excel (hidden, COM) and
  fails on any it can't open or has to repair; run it on saved copies after changing `sg-io`.
  `./scripts/excel-compare.ps1 original.xlsx saved.xlsx` compares every cell's formula and value as Excel sees them (in row
  blocks: the 11.3M-cell file takes about 8 minutes).
  The owner's real workbooks: copy from `<owner's workbooks folder>` to `D:\cargo-target\real-files`
  (never edit the originals, never commit them); `open_file` (below) saves `<name>.saved.xlsx` next to each. Big test files:
  `$env:SG_BIG_DIR='D:\cargo-target\big-files'; cargo test -p sg-io --profile dev-release --test big_files -- --ignored --nocapture make_big_files`
  (1M cells and a 50 MB file), then `./scripts/measure-open.ps1 <file>` (open time, peak memory while opening vs once open, how long input waits while
  saving, save time). Our reader and writer vs IronCalc's: `cargo run -p sg-calc --profile dev-release --example
  compare_read -- <files or folders>` (cell by cell) and `--example compare_write`.
  `sg-app.exe <file>` opens a file; `$env:SG_AUTOSAVE_SECONDS='20'` makes AutoRecover check every 20 s.
- Clipboard and fill (M5): what copy, paste and fill of a 1,000,000-cell block cost, by part (UI thread vs worker):
  `cargo test -p sg-app --profile dev-release -- --ignored --nocapture clipboard_cost`.
  With the installed Excel: `cargo run -p sg-io --example clipboard_out -- <folder>` then
  `./scripts/excel-clipboard.ps1 paste <folder> [-Only xml|html|text]` (our formats pasted into Excel and checked
  cell by cell); through the app's own Windows clipboard code, `cargo run -p sg-app --example clipboard_live -- put
  <folder>` then `excel-clipboard.ps1 paste <folder> -AsIs`; and Excel's copy read by our reader,
  `./scripts/excel-clipboard.ps1 dump <folder> -Run "& '<target>\debug\examples\clipboard_live.exe' get <folder>"`
  (build the example first).
- Sheets and structure (M6): what inserting and deleting rows and columns, hiding, adding and deleting sheets, their
  undo, and a worst-case Find cost on a 1,000,000-row sheet, by part (UI thread vs worker):
  `cargo test -p sg-app --profile dev-release -- --ignored --nocapture structure_cost`.
  Against Excel: `./scripts/excel-structure.ps1 original.xlsx <out-folder> 'insert-rows|Sheet1|5|2' 'delete-cols|Data|3|1'
  'insert-cells|Sheet1|B2:C4|down' 'add-sheet|1' 'delete-sheet|Old' 'rename|A|B' 'move|Data|0' 'hide-rows|Sheet1|4|6' 'sort|Sheet1|A2:F90|B,D-' 'filter|Sheet1|A1:F90|2|>=5&<9'` makes the same edits in Excel
  (COM) and in ours (`cargo run -p sg-core --example structure_edits`), checks ours opens without repairs and compares
  every cell. Excel refuses edits through a PivotTable, and COM silently doesn't move a hidden sheet.
- Data tools (M8): what sorting 1,000,000 rows costs (order, move, undo):
  `cargo test -p sg-calc --profile dev-release --lib -- --ignored --nocapture a_million_rows_sort`.
  Filtering: the same with `a_million_rows_filter`; through the grid model, with copy, clear, format, paste and delete on
  50,000 separate rows, `cargo test -p sg-app --profile dev-release --lib -- --ignored --nocapture filter_cost` (sorting too).
  Conditional formats: `a_million_cells_of_rules` (sg-calc, as the sort's); scrolling over them, `--bench-rules` with
  `--scroll-bench`. Against Excel: `./scripts/excel-cond.ps1 a.xlsx [b.xlsx ...]` (rules after saving, and each cell's fill,
  text color and bold) and `./scripts/excel-valid.ps1 a.xlsx [b.xlsx ...]` (validation after saving, and whether each cell fits).
- The app's own window, driven by a test (keys held while dragging; off the screen): in `crates/sg-app`,
  `nsh test ui-tests/picture-drags.test.ts --target windows --headless`. The first run builds for about 14 minutes.
- Pictures (M9): `./scripts/excel-pictures.ps1 a.xlsx [b.xlsx ...] [-OursOnly]` compares every picture's place and size,
  as Excel sees them, with ours and with a saved copy's; `./scripts/excel-insert.ps1 <folder>` inserts 22 pictures of every
  kind (formats, resolutions, camera turns) in ours and in Excel and compares. Scrolling a real file: `sg-app.exe <file>
  --scroll-bench <out>`, with `--bench-no-pictures` for the same without drawing them.
- Charts (M10): `./scripts/excel-charts.ps1 a.xlsx [b.xlsx ...] [-Made]` compares every chart's type, place, size, titles, legend
  and series, as Excel sees them, with ours and with a copy saved twice; `-Made` also makes 56 charts with the app's own code
  and has Excel make the same. `sg-app.exe <file> --chart-images <folder>` writes a picture of every chart, to lay beside
  Excel's own (`Chart.Export`).
- Printing (M11): `./scripts/excel-print.ps1 a.xlsx [b.xlsx ...] [-Out folder]` compares page counts, breaks and page setup with
  the installed Excel, for ours and a copy saved twice, and leaves both PDFs in `D:\cargo-target\excel-print`. Our PDF alone:
  `cargo run -p sg-app --example print_pages -- <out-folder> <files>`. What the PDF printer's driver makes of our paper settings:
  `cargo test -p sg-app --lib -- --ignored the_driver_takes_our_settings`. Never print to a real printer.
  Scrolling at a zoom: `--bench-zoom N` with `--scroll-bench`.
- App icon: `./scripts/make-icon.ps1` redraws `installer/icon.svg` and `installer/icon.ico` from the logo's polygons.
- Installer (M11): `./scripts/build-installer.ps1` (needs Inno Setup: `scoop install extras/inno-setup`) writes
  `D:\cargo-target\installer\Selegrid-<version>-setup.exe`, and the app's folder as installed beside it
  (`scripts/app-folder.ps1`). The `release` build in it takes over 10 minutes.
- Releases and updates (M14): raise the version in `Cargo.toml` and `crates/sg-app/nsh.json` (a test checks they agree),
  commit and push, then `./scripts/release.ps1 [-Notes notes.md] [-Draft]`: builds, zips the app's folder, makes a patch
  from the release before, signs `latest.json` with the key in `%USERPROFILE%\.selegrid\keys` (never in the repo) and makes the GitHub release
  `v<version>`, which installed copies update to. Releasing is the owner's call: ask before running it. Try an update
  without installing: unzip a release's zip anywhere, lower `version` in its `nsh\assets\nsh-updater.json`, and start
  its `Selegrid.exe` from the Terminal panel; it checks 15 s after opening.
- Build output goes to the machine's global `CARGO_TARGET_DIR` (`D:\cargo-target`), not `target\`. Ask Cargo with `cargo metadata --format-version 1 --no-deps` (`target_directory`). Other projects share that folder: **never run `cargo clean`** without `--target-dir`. Clean-build timings: `./scripts/build-times.ps1`, which uses its own folder.

Update this list when commands change.

## Dependencies

- Add crates with `cargo add` so you get the current version.
- Prefer maintained crates (a release within about the last year). Use `default-features = false` when the defaults aren't needed. Avoid heavy proc-macro crates.
- Say why you picked a new dependency in the commit message.

## Code rules

- Spreadsheet logic never depends on UI code. Everything outside `sg-app` must be testable with `cargo test` and no window open.
- Only `sg-calc` imports IronCalc. Only `sg-app` imports NSH.
- Every user edit goes through an undoable `Command`.
- The UI thread never waits on file I/O or long recalculation.
- No `unwrap()` or `expect()` on user data or file contents. Return errors and show them to the user.
- No `todo!()`, stubs, or silently ignored errors in finished work. List anything unfinished under "Known gaps" in `progress.md`.
- Opening and saving a file must never lose content without warning the user first.

## Behavior

- Match Excel's behavior by default (shortcuts, fill series, paste rules, error values). The owner's habits come from Excel.
- When speed and a feature conflict, protect speed and tell the owner about the trade-off.

## Verifying work

- You can't see the app window. Test logic with unit tests, xlsx round-trips with golden tests, and the grid's layout math with plain tests. Use NSH's headless trace or test mode if it has one.
- For anything only a person can check, give the owner a short list of what to click and what should happen.
- Build test .xlsx files in code with `rust_xlsxwriter`. Don't commit large binaries. Ask the owner for real Excel files when a feature needs them.

## Working with the owner

- Work one milestone at a time. Stop at the end of each milestone and wait for the owner.
- Ask before choices that would be costly to undo: a new major dependency, an architecture change, or file-format behavior. For small choices, pick what's closest to Excel, note it in `progress.md`, and keep going.
- Commit after each working step with a clear message. No AI attribution: no `Co-Authored-By` line for an AI and no
  "Generated with" line, in commits or pull requests (the owner's rule, 2026-12-21). Never rewrite git history, force-push, or delete the owner's files without asking.
- The repository is private on GitHub (`ultrafastwork/selegrid`, remote `origin` over SSH). Push after every commit, without asking (the owner's standing rule, 2026-12-21);
  never force-push.
