# Selegrid

A fast, native spreadsheet editor for Windows 11, aiming at Excel-level features: formatting, formulas, images,
multiple sheets, and faithful `.xlsx` round-tripping. Written in Rust, with an [NSH (Native Shell)](https://nsh.dev)
UI and the [IronCalc](https://github.com/ironcalc/IronCalc) formula engine.

**Website and download:** https://selegrid.ultrafast.work

> **Status: early development, usable day to day.** Milestones M0–M12 are built. Next is M13, which is about making sure
> nothing is lost on saving. See [the roadmap](.agents/plans/roadmap.md) and [current progress](.agents/plans/progress.md).

## What it does today

- **A fast grid.** A million rows scroll at 60 fps, and the app opens in about 0.2 s.
- **Formulas.** They are recalculated off the UI thread. Editing works as in Excel: pointing at cells, F4 and colored
  references.
- **Files.** Opens and saves `.xlsx` and `.csv`. A 50 MB workbook is read in about 2 s. Parts it can't edit yet, such as
  shapes, sparklines and links to other workbooks, are kept as they were. It warns before a save would lose anything.
- **Formatting.** Fonts, fills, borders, alignment, merges, number formats, cell styles and the format painter.
- **Sheets and structure.** Insert and delete rows, columns and sheets, hide them, Find and Replace, and Go To.
- **Copy, paste and fill.** Works both ways with Excel, including Paste Special, the fill handle and Excel's fill series.
- **Data.** Sort, AutoFilter, conditional formatting and data validation.
- **Pictures and charts.** Column, bar, line, pie and scatter charts, inserted or read from a file.
- **Viewing and printing.** Zoom, printing, page setup and export to PDF.
- **The interface.** An Excel-style ribbon with key tips. Light and dark mode follow Windows.

It is checked against the installed Excel: saved files open there without repairs, and every cell's formula and value is
compared.

## The name

**Selegrid** is *Selene* (Greek for "moon", from *selas*, "light") + *grid*: a data grid with formulas that brings
light and clarity to your numbers.

## Goals

- **Speed first.** Under 500 ms to an editable sheet (currently about 190 ms to the first frame), smooth scrolling through
  a million rows, recalculation off the UI thread.
- **Excel habits.** Excel's shortcuts, fill series, paste rules and error values.
- **No silent data loss.** Opening and saving never drops content without warning first.

## Install

Download `Selegrid-<version>-setup.exe` from the [latest release](https://github.com/ultrafastwork/selegrid/releases/latest)
and run it (or build it, see below). It installs for the current user only, so it needs no administrator rights. It adds
Selegrid to "Open with" for `.xlsx` and `.csv` files, but doesn't make it the default app: Excel stays the default.
Uninstall it from Windows' Settings > Apps. The installer isn't code-signed yet, so Windows SmartScreen may warn the first
time: choose "More info", then "Run anyway".

An installed copy keeps itself up to date: once a day it looks for a newer release, downloads it in the background and
puts it in when you close the app. "Restart to update" in the title bar does it at once. File > Account has the version,
Check for Updates, and "Install updates automatically" (turn it off to be asked first). Every update is signed, and
the app refuses one that isn't.

## Requirements for building

- Windows 11, x86_64
- Rust stable 1.100 or newer, MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`)
- NSH CLI 0.10.1 (`scoop install nsh`), only needed for the UI tests (`nsh test`). The app's NSH crates are pinned to
  the same version.
- Inno Setup, only needed for the installer (`scoop install extras/inno-setup`)

## Build and run

```powershell
cargo run -p sg-app                      # dev build; $env:RUST_LOG='info' for logs
cargo build --profile dev-release        # optimized build for performance checks
./scripts/build-installer.ps1            # installer (release build, 10+ minutes)
./scripts/release.ps1                    # publish a release installed copies update to (needs the signing key)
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
| `installer/` | The Inno Setup script and the app icon |
| `scripts/` | `check.ps1` (run before every commit), `build-installer.ps1`, `release.ps1`, and the `excel-*.ps1` scripts that compare our results with the installed Excel's |
| `.agents/` | Plans, design docs and procedures for the AI agents that build this project ([AGENTS.md](AGENTS.md)) |

Design notes: [architecture](.agents/docs/architecture.md), [performance targets](.agents/docs/performance.md),
[NSH notes](.agents/docs/nsh-notes.md), [IronCalc gaps](.agents/docs/engine-gaps.md).

## License

Selegrid is source-available under the [PolyForm Strict License 1.0.0](LICENSE.md). You may read the code, and build and
run the app for personal or other noncommercial use. You may not change it, build new works from it, or share copies of
it. Commercial use needs a separate license from the author.

The icons in `crates/sg-app/icons/fluent` are Microsoft's [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons),
under the MIT license ([LICENSE](crates/sg-app/icons/fluent/LICENSE)).
