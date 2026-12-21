# IronCalc: what it does and where the gaps are

Version read: `ironcalc` / `ironcalc_base` **0.9.1** (crates.io, December 2026). Read from the source in
`~/.cargo/registry/src/*/ironcalc_base-0.9.1` and `ironcalc-0.9.1`. Paths below are relative to those crate
roots (`base/` = engine, `xlsx/` = importer/exporter). Re-check when upgrading.

Fill gaps in our own code only when the owner agrees (see `architecture.md`).

## API we use

- `Model<'a>` (engine) and `UserModel<'a>` (wraps `Model`, adds undo history, a diff queue, auto-evaluate).
  Pass `&'static str` for name/locale/timezone/language so the type is `Model<'static>`.
- **Decision (M0): `sg-calc` wraps `Model`, not `UserModel`.** Our own `Command`s own undo/redo (AGENTS.md
  rule), and `UserModel` recalculates after every edit and keeps an unbounded diff queue unless flushed.
  M2 kept it: snapshots of raw cells give our commands exact undo, and recalculation is ours to schedule.
- Create: `Model::new_empty(name, locale, tz, lang)`. Timezone must be a valid IANA name (`Err` otherwise);
  it drives `NOW()`/`TODAY()`. Locales are embedded (`get_supported_locales()`); formula languages: en, es,
  fr, de, it.
- Edit: `set_user_input(sheet, row, col, String)` parses numbers, currency, dates, booleans, errors, a
  leading `'`, and auto-links URLs. Rows and columns are 1-based `i32`.
- Read: `get_formatted_cell_value` (display string; drops the format's color, e.g. `[Red]` — use
  `base::formatter::format::format_number` to get it), `get_localized_cell_content` (formula-bar text),
  `get_cell_value_by_index` (typed value).
- xlsx: `load_from_xlsx` (path) or `load_from_xlsx_bytes` + `Model::from_workbook`. Save with
  `save_xlsx_to_writer` to a temp file, then rename. Don't use `save_to_xlsx` (refuses to overwrite, has
  `File::create(..).unwrap()`). Loading does not evaluate; it keeps the cached values.
  **Since the M3 performance pass we read and write the cells ourselves** (`sg-calc/src/xlsx`, see
  `architecture.md` "Files"): IronCalc's importer reads a copy of the package without rows, its exporter writes a
  workbook without cells, and we fill in or write `Worksheet::sheet_data`, `rows`, `shared_formulas` and the
  shared strings. Depends on IronCalc's public `types` (`Workbook`, `SheetData`, `Cell`): re-check
  `compare_read` / `compare_write` (examples) when upgrading.
- Storage: cells are positional, 1024-row chunks allocated on demand, each row a column-sorted `Vec`. Rows of
  consecutive plain numbers are packed as `f64`. Limits match Excel (1,048,576 × 16,384).
- `Send`: no `Rc`/`RefCell` in the engine, so `Model` is `Send` (M2: `Engine: Send`, asserted by the
  `engine_is_send` test); recalculation moves the whole engine to a worker thread and back.
- Undo (M2): `Engine::snapshot`/`restore` copy IronCalc's raw `Cell` (formula, value, style) in and out of
  `sheet_data`; restoring over a spilling dynamic-array formula clears its spill cells first, as `UserModel` does.
- Formula checks (M2): `new_parser_english(...).parse(body, &context)` gives `Node::ParseErrorKind` for bad
  formulas. F4 uses `lexer::util::cycle_reference`. References in a formula come from the lexer's tokens.

## Gaps and risks, most important first

| # | Gap | Effect on us | Plan |
|---|---|---|---|
| 1 | **Recalculation is full-workbook.** `Model::evaluate()` "evaluates every formula in the workbook" (`base/src/evaluation.rs:~499`), then re-evaluates all conditional formatting. No dependency-tracked incremental recalc. | Threatens the M2 target (100 ms after editing a cell 10,000 formulas depend on) once a workbook has many unrelated formulas. | **Measured in M2 (dev-release), target met:** 10,000 dependents 4.0 ms; chain of 10,000: 2.7 ms; 10,000 dependents + 10,000 SUMs of 100 cells: 32.9 ms; 10,000 dependents beside 1,000,000 plain values: 75.6 ms (every cell is walked); 100,000 dependents: 93.6 ms. Recalc runs inline if the last one took < 8 ms, else on a worker thread while input waits. Big formula-heavy workbooks (M3 files) will need our own dirty tracking or an upstream patch: revisit when real files are measured. |
| 2 | **xlsx export rebuilds the file from scratch** with a fixed set of parts (`xlsx/src/export/mod.rs`): per sheet only `dimension`, `sheetViews`, `cols`, `sheetData`, `mergeCells`, `conditionalFormatting`, `hyperlinks` and its CF `extLst`. Never read, so silently lost: images/drawings, charts, data validation, autofilter, print setup, protection, VBA, pivot tables, outline grouping, 1904 flag, active sheet and selection, `sheetPr` (tab color), `sheetFormatPr`. Read but not written: comments, tables. | Conflicts with "never lose content without warning". | **M3 done** (`sg-io/keep.rs`): every other sheet element is kept from the original with the parts it points at and spliced back in schema order; what can't be kept this way is listed and the user is warned before saving (full list in `progress.md`). Verified in Excel (`scripts/excel-check.ps1`). |
| 3 | **Panics** on unusual files: `[0]` indexing when style sections are missing (`xlsx/src/import/styles.rs`), out-of-range `localSheetId`, empty comment `<t/>` unwrap, and the exporter `panic!`s if any formula is unevaluated (`xlsx/src/export/worksheets.rs`). The importer also `println!`s / `dbg!`s. | A bad file could crash the app. | **M3 done**: reading and writing run on a worker inside `catch_unwind` (`IronCalcEngine::read_xlsx_from`, `SaveSnapshot::write`). Our writer writes a formula without a value without `<v>` and asks Excel to recalculate. Not reported upstream yet. |
| 4 | Insert/delete rows and columns updates formulas, CF ranges, links and merges, but **not defined names, table ranges or comments**; it walks every cell in the workbook (`base/src/actions.rs`). | Wrong names after inserts; slow on big sheets. | M6: adjust defined names ourselves; measure speed. |
| 5 | **Formatting fidelity**: solid fills only (patterns/gradients lost), integer font sizes (10.5 → 11 on import), no double underline or super/subscript, alignment only horizontal/vertical/wrap (no indent, rotation, shrink-to-fit). Number formats: no fractions (`?/?`), `_x` spacing, `*x` fill, or engineering notation. Default font is Inter, not Calibri. | Visible differences from Excel files. | **M4 done: our own style model** (`sg-calc/src/style`, `architecture.md` "Formatting"): every style in the file is kept and written back; IronCalc holds only a mirror with number formats. Number formats are ours too (fractions, `_x`, `*x`, sections, colors). New workbooks use Calibri 11. Not drawn yet: super/subscript (kept, drawn as normal text), pattern fills drawn as a solid blend, gradients as a blend of their end colors. |
| 6 | **Circular references give `#CIRC!`** (non-Excel); no iterative calculation. Non-Excel errors `#ERROR!`, `#N/IMPL`, `#CIRC!` exist and are written to xlsx as error values. | Excel shows 0 plus a warning, and may not accept unknown error codes. | M2 done: `#CIRC!` cells show 0 (value kind Number) and a new cycle gets Excel's warning; the status bar names a cycle cell. Cycle cells are those whose `#CIRC!` origin is themselves. **M3: Excel refuses a file with `#CIRC!` in it** (checked): our writer (`sg-calc/src/xlsx/write.rs`) saves `#CIRC!` as 0 and `#ERROR!`/`#N/IMPL` as `#N/A`, and sets `fullCalcOnLoad` so Excel recalculates. |
| 7 | Functions: 497 implemented, including XLOOKUP, FILTER, SORT, UNIQUE, SEQUENCE, LET, LAMBDA, TEXTJOIN, IFS, SUMIFS, INDIRECT, OFFSET, financial and statistical sets. Missing: AGGREGATE, GROUPBY, PIVOTBY, IMAGE, GETPIVOTDATA, CUBE*, RTD, WEBSERVICE, FILTERXML, STOCKHISTORY. FORECAST.ETS* are not implemented; CELL/INFO partial. Unknown names give `#NAME?`. | Good coverage. | Note in UI later; no action now. |
| 8 | Arrays: CSE arrays and dynamic arrays with spill are supported, plus `@` and the `#` spill operator. No union (`,`) or intersection (space) range operators. | Minor. M2: `=A1 B1` is rejected with "There's a problem with this formula" (Excel would intersect). | None now. |
| 9 | Only the 1900 date system; no dates before 1899-12-31. `t="d"` (ISO date) cells import as `#N/IMPL`. | 1904 workbooks show shifted dates. | M3: detect `date1904` and warn. |
| 10 | No CSV file import/export (only tab-separated clipboard helpers, which drop malformed records). | Expected. | M3: our own CSV in `sg-io` (as planned). |
| 11 | Unbounded growth: shared-strings list, `UserModel` history and diff queue. | Memory on long sessions. | We use `Model`; check shared strings in M3 memory measurements. |
| 12 | Column widths and row heights: stored in Excel's units (characters, points), but the API takes and returns its own "pixels" (width × 9, height × 1.5625; `constants` module is private). | Conversions needed. | Done in M1: `sg-calc` converts, factors mirrored as consts (re-check on upgrade). |
| 13 | A column width of exactly 10.0 characters (90 IronCalc px) counts as "not custom" and is dropped on save. | A column set to 10 would revert. | M1: `sg-calc` stores 10 + 1/256 instead (same screen width). |
| 14 | Memory: about 118 bytes per filled number/text cell (1.18 GB for 1,000,000 × 10 cells in the scroll bench). | Large sheets use a lot of RAM. | M3 measures the 1M-cell target and looks for wins. |
| 15 | No cheap "cells of one column" or used-range query: `dimension()` walks every cell; we test cells one by one. | Autofit of a 1M-row column takes 0.5–1.0 s (formatting every value); the used extent is cached in `sg_core::Workbook`. | Later: a column iterator in `sg-calc` reading IronCalc's storage directly, and/or autofit off the UI thread. |
| 16 | After undoing a size change, the old default size is written back as a custom size (IronCalc has no "remove custom width/height"). | Files may carry redundant `customWidth` entries. | M3/M4: clear the flag in `sg-calc` if the file round-trip shows it. |
| 17 | **The parser ignores text after a complete expression**: `=1)`, `=1 2` and `=A1 B1` parse as `=1` / `=A1` and save the rest silently. | Typos would be accepted and lost. | M2: `formula_error` parses `body + "+"` as well; if that parses, there was trailing text, and the formula is refused. |
| 18 | `UserModel` grows a row's height for multi-line input (Alt+Enter); `Model` doesn't. | Multi-line cells keep the default height. | **M4 done**: typing a line break turns Wrap Text on and rows without their own height fit their text (`Engine::set_auto_row_height`). |
| 19 | **Import and export of big files are slow and single-threaded**: a 50.6 MB file (11.3M cells) loads in 15–27 s (it builds an XML tree per sheet) with a 1.8 GB peak, and exports in 15–22 s. No progress callback. | Long waits on big files; input waits while saving (the engine is out). | **M3 performance pass: our own parallel reader and writer** (`sg-calc/src/xlsx`). The same file opens in 2.1–2.3 s (peak 1.03× the memory once open) and saves in about 2 s, of which input waits 0.4–0.8 s (the snapshot); progress is a percentage. |
| 20 | Loading ignores `calcPr fullCalcOnLoad` (programs like rust_xlsxwriter and openpyxl write formulas with no or 0 values and set it). | Wrong values until a recalculation. | M3: `sg-io` reads the flag; the app recalculates after opening such a file. |
| 22 | **Shared strings are written as `<t>…</t>` without `xml:space="preserve"`**: Excel drops their leading/trailing spaces and line breaks. | Text changed on every save (found in the owner's files). | Fixed: our writer always writes `xml:space="preserve"`. Worth reporting upstream. |
| 23 | **Formulas are written back normalized** from the parsed tree: redundant parentheses and `++` go, so `=(7*14)+B12` saves as `=7*14+B12`. | Same values, changed formula text. | **Fixed (M3 performance pass)**: our reader keeps each formula's text as written (and shared-formula groups); the writer puts it back for cells not edited since opening. Renaming a sheet drops the kept texts (they'd name the old sheet), so formulas are then written normalized. |
| 24 | External links: formulas `[1]Sheet!A1` are kept as text but not evaluated (no access to the linked file or its cached values). | Our grid shows an error for them. | M3 keeps the link parts so Excel still works; reading the cached values from the `externalLink` part could come later. |
| 21 | No CSV reader (and its `set_user_input` typing follows the `en` locale). | — | M3: `sg-io/csv.rs` (encoding, delimiter, quoting); typing as en-US Excel until there are locale settings. |
| 25 | Formulas naming another workbook (`[1]Sheet!A1`) aren't parsed: copying, filling or sorting left their references as they were. | Wrong cells after a copy. | **Fixed (M8)**: `rewrite_references` shifts them in the text. |
| 26 | A typed time (`9:30`, `1/5/2024 14:00`) stays text; only dates are read. | Times couldn't be added up or checked. | **Fixed (M8)**: `typed_moment` in `sg-calc/src/filter.rs`, with the formats Excel gives. |
| 27 | Conditional formats are evaluated for every cell of every rule after each recalculation, and its model doesn't hold all a file's rule can say. | Too slow for rules over a million rows; lost details. | **M8: our own rules** (`cond.rs` keeps the file's XML beside a typed view) **and evaluation** (`cond_eval.rs`, only the cells drawn); IronCalc only runs their formulas. |
| 28 | `SHEET()` gives an error for `OFFSET`, `INDIRECT` and other functions that return a reference; whole-column references are walked cell by cell (about 7 ms for each `COUNTA(A:A)`). | A validation list from another sheet. | **Worked around (M8)**: `sheet_of` and `pinned_to_used` in `valid_eval.rs`. |
| 29 | `SUBTOTAL` doesn't know AutoFilters, and looks every row up in a list (quadratic). | Wrong totals under a filter; minutes over a filtered million rows. | **Fixed (M8)**: `subtotal.rs` works out each `SUBTOTAL` of plain ranges itself and puts its number in for the time of a recalculation. |
| 30 | Defined names are parsed as one reference: a list of areas (`Sheet1!$1:$2,Sheet1!$A:$A`) is cut at the first comma. | Print titles of rows and columns, and print areas with several parts, were lost. | **Worked around (M11)**: `sg-calc/src/xlsx/names.rs` keeps the file's text. |

Merged cells, frozen panes (not split panes), hidden rows/columns, sheet add/rename/delete/move/hide, tab color
(in memory), defined names and conditional formatting (including data bars) are supported in the model.
