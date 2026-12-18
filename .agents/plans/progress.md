# Progress

Keep this current. A new session should be able to pick up from this file alone.

## Current milestone
M0 — Setup: built, checkpoint passed, waiting for the owner's on-screen check.

## Done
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
- `nsh run` (NSH's hot-restart dev host) not tried yet; `cargo run -p fs-app` works.
- No headless UI test file (`*.test.tsx`) yet; `nsh test` trace was run by hand. Add one in M1 when there's UI to test.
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

Build times are single runs on the owner's machine (one at a time, nothing else building); 315 crates in the lock file,
most from NSH. Clean builds are rare because dependencies are cached; incremental is what matters day to day.

## Decisions made without the owner
- NSH crates pinned to `=0.9.0` to match the installed CLI (crates.io has 0.10.1; upgrading is the owner's call).
- Pure-Rust NSH app (no TSX/QuickJS): fits "Rust with an NSH UI", no JS VM at startup.
- `fs-calc` wraps IronCalc's `Model`, not `UserModel`: our own `Command`s own undo (AGENTS.md rule), and `UserModel`
  recalculates after every edit. Revisit in M2.
- Rows/columns are 1-based everywhere, like Excel and IronCalc.
- `fs-core` depends on `fs-calc`; `fs-io` goes through `fs-calc` for xlsx (only `fs-calc` imports IronCalc).
- Default locale `en`, timezone `UTC` for new workbooks until there are settings (IronCalc requires both).
- Release builds use the Windows GUI subsystem; dev builds keep a console for logs.
- App id `dev.fastspreadsheet.app` (Windows taskbar grouping). Change before packaging if the owner wants another.

## Next step
Owner checks M0 on screen. Then M1 (grid) from `.agents/plans/roadmap.md`: draw the grid with NSH `canvas`, layout
math in `fs-render`, and measure frame times with `AppOptions { fps: true }`.
