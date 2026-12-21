# Selegrid

A fast, native spreadsheet editor for Windows 11, aiming at Excel-level features: formatting, formulas, images,
multiple sheets, and faithful `.xlsx` round-tripping. Written in Rust, with an [NSH (Native Shell)](https://nsh.dev)
UI and the [IronCalc](https://github.com/ironcalc/IronCalc) formula engine.

> **Status: early development.** The first roadmap (M0–M11) and the new look (M12) are built: a fast grid (a million rows at
> 60 fps), formulas, .xlsx and .csv files, formatting, sheets, sorting and filtering, pictures, charts, zoom, printing
> and PDF export, and an installer. See [the roadmap](.agents/plans/roadmap.md) and
> [current progress](.agents/plans/progress.md).

## The name

**Selegrid** is *Selene* (Greek for "moon", from *selas*, "light") + *grid*: a data grid with formulas that brings
light and clarity to your numbers.

## Goals

- **Speed first.** Under 500 ms to an editable sheet (currently about 190 ms to the first frame), smooth scrolling through
  a million rows, recalculation off the UI thread.
- **Excel habits.** Excel's shortcuts, fill series, paste rules and error values.
- **No silent data loss.** Opening and saving never drops content without warning first.

## Requirements

- Windows 11, x86_64
- Rust stable 1.100 or newer, MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`)
- NSH CLI 0.10.1 (`scoop install nsh`), only needed for `nsh test` and packaging. The app's NSH crates are pinned to
  the same version.

## Build and run

```powershell
cargo run -p sg-app                      # dev build; $env:RUST_LOG='info' for logs
cargo build --profile dev-release        # optimized build for performance checks
./scripts/build-installer.ps1            # installer (needs Inno Setup)
./scripts/check.ps1                      # fmt, clippy -D warnings, tests (run before every commit)
```

Linking uses `rust-lld` (see `.cargo/config.toml`). A clean build takes about 5–7 minutes because NSH brings in
about 270 crates. Rebuilds after an edit take 3–4 seconds.

## Layout

| Path | What |
|---|---|
| `crates/sg-core` | Workbook model, cell addresses, selection, undoable commands. No UI. |
| `crates/sg-calc` | Thin adapter over IronCalc. The only crate that imports it. |
| `crates/sg-io` | `.xlsx` and `.csv` open and save, keeping what the engine drops. |
| `crates/sg-render` | Grid layout math. No UI types. |
| `crates/sg-app` | The NSH application. The only crate that imports NSH. |
| `scripts/` | `check.ps1`, `build-times.ps1`, `excel-check.ps1` (opens files in Excel), `measure-open.ps1` |
| `.agents/` | Plans, design docs and procedures for the AI agents that build this project ([AGENTS.md](AGENTS.md)) |

Design notes: [architecture](.agents/docs/architecture.md), [performance targets](.agents/docs/performance.md),
[NSH notes](.agents/docs/nsh-notes.md), [IronCalc gaps](.agents/docs/engine-gaps.md).

## License

Not chosen yet. All rights reserved until a license is added.

The icons in `crates/sg-app/icons/fluent` are Microsoft's [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons),
under the MIT license ([LICENSE](crates/sg-app/icons/fluent/LICENSE)).
