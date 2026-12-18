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

## Open questions for the owner
Asked at the end of M0. Apply the owner's answers at the start of M1, then move them to "Decisions" below.
**Any question the owner doesn't answer gets its recommended answer**: apply it, and say so in the report.
1. **Upgrade NSH to 0.10 before M1?** Installed CLI was 0.9.0; crates.io has 0.10.1.
   - Recommended: upgrade if `nsh --version` now shows a newer version than the `nsh-*` pins in
     `crates/fs-app/Cargo.toml` (the owner runs `scoop update nsh`; agents don't install software). If it still shows
     0.9.0, stay on 0.9.0 and ask again in the M1 report.
   - To upgrade: set every `nsh-*` pin to the exact version `nsh --version` prints (`=x.y.z`), rebuild, re-check the
     APIs listed in `nsh-notes.md` against the new sources, and note changes there.
2. **Wrap IronCalc's `Model` (our `Command`s own undo) rather than `UserModel` (its own undo)?**
   - Recommended: keep `Model` (current code). If the owner prefers `UserModel`, change `fs-calc` and update
     `engine-gaps.md` and `architecture.md`.
3. **App id `dev.fastspreadsheet.app`** (`crates/fs-app/src/main.rs` and `nsh.json`)?
   - Recommended: keep it.

On-screen check of M0: if the owner reports problems, fix them first. If the owner hasn't checked yet, carry on and
repeat the M0 checklist (from the M0 report: window shows four lines including `=SUM(2, 40) = 42`; resizing is
smooth; closing exits; the `dev-release` exe opens without a console; colors follow light/dark mode) in the M1 report.

## Decisions made with the owner
- Repository: private, `github.com/ultrafastwork/fast-spreadsheet`, remote `origin` over SSH. Push at the end of
  each milestone (part of the `milestone-checkpoint` skill).
- `crates/fs-app/target` (4 GB, made by `nsh test`) was deleted on request; `nsh test` rebuilds it (~15 min).

## Next step
1. Apply the owner's M0 notes and answers (above).
2. M1 (grid) from `.agents/plans/roadmap.md`. Start with the canvas spike the roadmap lists: draw a full window of
   cells with NSH `canvas`, scroll it, and read frame times with `AppOptions { fps: true }` in `dev-release`. Report
   to the owner before building the rest of M1 on it if it misses 16 ms per frame. Layout math goes in `fs-render`.
