# Roadmap

Work one milestone at a time. A milestone is done when its items work, the `milestone-checkpoint` skill passes, and the owner has checked it on screen. If the owner asks for something out of order, do it and note the change in `progress.md`.

## M0 — Setup
- Git repo, Cargo workspace with the crates from `architecture.md`, build profiles, `scripts/check.ps1`.
- NSH: check the installed version and docs, then get an NSH window open from `sg-app`. Write `nsh-notes.md`.
- IronCalc: read its docs and limits, then write `engine-gaps.md`.
- Measure clean and incremental build times, with and without `rust-lld`.

## M1 — Grid
- First, a spike: draw a window full of cells with NSH `canvas` and scroll it, measuring frame times in `dev-release`. NSH re-records and ships the whole drawing on each change (see `nsh-notes.md`), so check this before building on it.
- Virtualized grid with row and column headers, smooth scrolling.
- Selection: click, drag, Shift, Ctrl, whole rows and columns, select all.
- Keyboard: arrows, Ctrl+arrows, Page Up/Down, Home/End, Ctrl+Home/End.
- Resize rows and columns (drag, double-click to autofit), freeze panes.

## M2 — Editing and formulas
- Editing in the cell and in the formula bar, plus a name box.
- IronCalc recalculation and error values (#DIV/0!, #REF!, #NAME?, …). IronCalc recalculates the whole workbook, so recalculation runs on a worker thread (see `engine-gaps.md`).
- Circular references: Excel's warning instead of IronCalc's `#CIRC!` value.
- A1 references, `$` absolute and relative references, F4 to cycle them.
- Undo/redo.

## M3 — Files
- Open and save .xlsx and .csv, with Save As. CSV is our own code (IronCalc has none).
- Keep or warn about the parts IronCalc drops on save (images, charts, comments, tables, data validation, autofilter, print setup; full list in `engine-gaps.md`).
- Importer and exporter panics become error messages, never a crash (run them on a worker inside `catch_unwind`).
- Recent files, unsaved-changes prompt, autosave and crash recovery.
- Round-trip tests on generated and real files.

## M4 — Formatting
- Number formats: General, number, currency, accounting, percent, date, time, custom codes.
- Font, size, bold/italic/underline/strikethrough, text and fill colors.
- Borders, alignment, wrap text, merge cells, format painter, cell styles.

## M5 — Clipboard and fill
- Copy, cut, and paste within the app and to and from Excel (TSV and HTML on the Windows clipboard).
- Paste special (values, formats, formulas, transpose).
- Fill handle with series (numbers, dates, weekdays, months), adjusting references when formulas are copied.

## M6 — Sheets and structure
- Multiple sheets: add, rename, reorder, delete, tab colors.
- Insert and delete rows and columns with reference updates, hide and unhide.
- Find and replace, Go To.

## M7 — Ribbon and menus (added 2026-12-19 at the owner's request; was part of M10)
The owner chose Excel-style tabs over a Google Sheets-style menu bar: the toolbar today is two rows of word buttons,
and sheets, Find, Insert and Data have no home but shortcuts and right-click. Done before data tools, images and
charts so their commands land in the right tab from the start.
- A tab row with Excel's names and order: File, Home, Insert, Formulas, Data, Review, View (a tab only when it
  holds something; Page Layout comes with printing). One row of icon buttons per tab, in Excel's groups and order
  (Home: Clipboard, Font, Alignment, Number, Styles, Cells, Editing), group names under or between them, separators,
  tooltips with the shortcut. Icons drawn by us (SVG), crisp in light and dark mode and at high DPI.
- Every command reachable today by shortcut or right-click gets its place: Insert/Delete/Format ▾ (rows, columns,
  sheets, hide/unhide, row height, column width), Find & Select ▾ (Find, Replace, Go To), AutoSum ▾ and the
  function library, Freeze Panes on View, Paste ▾ with Paste Special.
- A narrow window folds groups into ▾ buttons and then an overflow ⋯, as Excel's ribbon does; the grid never loses
  rows to a second toolbar line. Double-clicking a tab (or Ctrl+F1) collapses the ribbon to its tab row.
- File opens a Backstage-like page or menu (New, Open, Save, Save As, recent files, Exit) instead of a word button.
- A Quick Access Toolbar (Save, Undo, Redo) in or under the title bar, as in Excel.
- Alt shows key tips and Excel's sequences work (Alt+H, B, A for All Borders; Alt+W, F, F for Freeze Panes).
- The ribbon costs no frame time while scrolling (it isn't rebuilt by grid changes) and startup stays under 500 ms.
## M8 — Data tools
- Sort and AutoFilter.
- Conditional formatting: value rules, color scales, data bars.
- Data validation (lists).

## M9 — Images
- Insert PNG, JPEG, GIF, SVG, and WebP from a file or the clipboard.
- Move and resize with handles, anchored to cells.
- Keep images in .xlsx on save and load.

## M10 — Charts
- Column, bar, line, pie, and scatter charts from a selection.
- Editable title and series, saved to .xlsx where possible.

## M11 — Polish
- The rest of Excel's keyboard shortcuts and right-click menus.
- Zoom, print, and export to PDF.
- Dark mode following Windows, high-DPI and multi-monitor support.
- Installer.

# Next plan (agreed with the owner 2026-12-20, after M11)

## M12 — New look
First, so that the buttons and windows of the later milestones get the new look from the start.
- **Icons**: Microsoft's Fluent UI System Icons (MIT, `@fluentui/svg-icons`, 20 px regular) replace our own drawings everywhere:
  ribbon, menus, windows, Quick Access Toolbar. Only the SVGs we use go into the repository, with their license. What Fluent
  lacks is drawn by us in the same style. The color bar under Fill Color and Font Color, and the borders preview, stay.
- **Ribbon groups**: rounded frames (a thin line, no background of their own; the owner's choice after seeing soft panels) with a
  small gap under them, instead of separator lines. Group
  names, folding in narrow windows and key tips work as before; the ribbon gets no taller.
- **Colors**: Supabase's palette in dark and light mode, through NSH's theme and the grid's palette (`paint.rs`): near-black
  with a slight green tint and the green #3ECF8E in dark mode, a darker, readable green in light mode. Start from the values in
  supabase/supabase `packages/ui/build/css/themes`. Covers the ribbon, grid, headers, selection, menus, windows, File page
  and Print page. Excel's layout and density stay; no Supabase name, logo or fonts. Colors in files never change.
- **Done when**: seen on screen in both modes, at 100, 125, 150 and 200% and in a narrow window; text meets a contrast of 4.5:1;
  startup and scrolling are as fast as after M11.

## M13 — Nothing lost on saving
- Formatting of parts of a cell's text is kept, shown in the cell and printed.
- PivotTables stay in the file (kept as they are, not edited here).

## M14 — Automatic updates (built 2026-12-21, before M13, at the owner's request)
- NSH's updater: check, download, verify, install on quit. The downloads are this repository's GitHub releases (made
  public); the signing key stays on the owner's laptop (`%USERPROFILE%\.selegrid\keys`).
- **Done when**: an installed copy finds a newer release, downloads it, and runs the new version after quitting or
  "Restart to update"; a manifest with a wrong signature is refused.

## M15 — Shapes and text boxes
- Shapes and text boxes of a file show and print where Excel has them.

## M16 — Move or Copy Sheet
- Copy a sheet with everything on it, as Excel's Move or Copy does.
