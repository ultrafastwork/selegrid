# Progress

Keep this current. A new session should be able to pick up from this file alone.

## Current milestone
M12 — New look is done (2026-12-20), seen on screen in light and dark mode, at 100, 125, 150 and 200% and in a narrow window.
M13 (Nothing lost on saving) is next and hasn't started.

## License (2026-12-21, the owner's decision)
PolyForm Strict 1.0.0 (`LICENSE.md`, official text with a Required Notice line): read, build and run for noncommercial
use; no changes, new works or sharing copies. Chosen so the repository can go public for transparency and as a portfolio
without inviting forks. The installer ships it as `licenses\Selegrid.txt`. Every dependency is permissive (checked with
`cargo metadata`), so nothing forces another license. Before going public: search the history for private paths and the
owner's real file names (in `AGENTS.md` and these notes).

## Rebrand: FastSpreadsheet is now Selegrid (2026-12-21, the owner's decision; not part of a milestone)
- Display name **Selegrid**, slug `selegrid`, crates `sg-*`, installed as `Selegrid.exe`, app id `dev.selegrid.app`.
- Every name the user sees comes from one constant, `APP_NAME` in `sg-calc` (the app's `document::APP_NAME` and
  `APP_TITLE`, and `sg-io`'s, are it): titles, messages, the PDF creator, the clipboard HTML's `Generator`, the print
  folder. `nsh.json`, `build.rs` and the installer can't read it and name the app themselves.
- **Saved data moves, nothing lost**: `%APPDATA%\FastSpreadsheet` (recent files, NSH's storage with the window's place)
  and `%LOCALAPPDATA%\FastSpreadsheet` (AutoRecover) become `...\Selegrid` at the first start (`sg-io`'s `folders.rs`,
  logged). Old only: renamed; if that fails (a running older version holds its AutoRecover lock) the old folder stays in
  use. Both: what the new one lacks is moved in, a file both have stays in the old folder, which goes once empty. NSH keeps
  nothing else under the old id `dev.fastspreadsheet.app` (looked through its sources and this machine; `nsh-notes.md`).
- **Installer** (`installer/Selegrid.iss`): the same `AppId` GUID, so it replaces an install from before; ProgIds
  `Selegrid.xlsx` and `Selegrid.csv`. Over an old install it removes the `FastSpreadsheet.*` ProgIds, `Software\FastSpreadsheet`,
  its `RegisteredApplications` value, `Applications\FastSpreadsheet.exe`, the old Start menu and desktop shortcuts, and
  moves out of a `FastSpreadsheet` folder (program, uninstaller and license deleted, the folder too once empty). New: the
  shortcuts carry the app id, so a pinned one groups with the open window. The icon (a bolt over a grid) has no lettering.
- **Crates** `fs-*` are `sg-*` (`sg-app`, `sg-core`, `sg-calc`, `sg-io`, `sg-render`; `sg_core` in code), folders, examples,
  tests, `ui-tests`, scripts and every command. The program Cargo builds is `sg-app.exe` (the installer names it
  `Selegrid.exe`). Also renamed, as "FS" stood for the old name: the env vars `FS_*` are `SG_*` (`SG_APPEARANCE`,
  `SG_AUTOSAVE_SECONDS`, `SG_BIG_DIR`, `SG_*_OUT`, `SG_CHART_FILES`), test temp folders `sg-*`, two in-memory markers and the
  Alt key subclass id. The old `fs-*` build output stays in `D:\cargo-target` (shared: no `cargo clean`).
- Repository: `ultrafastwork/selegrid` (renamed on GitHub; it redirects the old address). Project folder: `D:\projects\selegrid`
  (a copy; the old `D:\projects\fast-spreadsheet` stays until the owner confirms).
- **Checked** (2026-12-21): `check.ps1` passes; a search for the old names finds only the migration code, the installer's
  cleanup and these notes. On this machine the first start moved both real folders (logged), and the window opened
  maximized from the moved `storage.json`, titled "Book1 - Selegrid". Startup (`dev-release`, `--startup-bench`): 243 ms
  to the first frame (325 ms on a second run). The installer builds (`Selegrid-0.1.0-setup.exe`, 11.8 MB) but was **not
  yet run over the FastSpreadsheet install here**: that is left for the owner (what to check is in the rename's summary).
  Programs started from the agent's sandboxed shell can't draw a window (the startup bench never finishes there): start
  them from the Terminal panel.
- **Cleaned up** (2026-12-21, owner agreed): the old `fs-*` build output in `D:\cargo-target` (23.9 GB; the shared folder's
  other projects untouched), the old installer, 358 `fs-*` test leftovers in `%TEMP%`, and the installed FastSpreadsheet
  (its own uninstaller; its program, shortcut, ProgIds and Default apps entries are gone). So the installer's upgrade
  path can no longer be tried here. Left for the owner to confirm: `D:\projects\fast-spreadsheet` and Claude Code's
  `D--projects-fast-spreadsheet` project folder. Known gap: integration tests leave a temp folder per run (`sg-io-*`).

## M12 — New look (2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade, our workarounds stay. No new crate.
- **Icons**: Microsoft's Fluent UI System Icons (20 px regular) in the ribbon, windows, File page, strips, formula bar and Quick
  Access Toolbar; only those in use are in the repository, with their license, which the installer ships too. Four are ours, in
  the same style (`icons/own`): Top, Middle and Bottom Align, and Headings.
- **Ribbon groups** are marked by a thin vertical line where two meet, as Excel's (2026-12-21, the owner's choice after
  comparing it in the app with frames and soft panels), 4 px free under the names; the ribbon is as tall as before.
- **Ribbon spacing** (2026-12-21, owner agreed): one scale on a 4 px grid, 2 px between buttons, 8 from a group's line, so
  16 between two groups' buttons: more between groups than inside them (it was 0, ~4 and 4). **Trade-off**: Home is wider.
  In the default 1200 px window Number folds too, besides Cells and Editing (it stays open from 1264 px). A maximized 1920 px
  window folds nothing, but Cells and Editing show icons without labels (before, only Editing). Measured: every label of Home
  needs 2212 px (2114 before); 6 px or 4 px beside the lines still needs 2184 or 2156, so tightening the scale wouldn't bring
  Cells' labels back. Kept 2 / 8; their tooltips name them.
- **The window opens where it was left** (2026-12-21, owner agreed), maximized or not, as Excel: NSH's `restore_bounds` keeps
  the place in `%APPDATA%\Selegrid\storage.json` whenever it changes and moves it onto a screen if that one is gone
  (checked: a place at 5000, 3000 came back centered). The first launch opens maximized, and 1200 x 800 in the middle when
  un-maximized. `--window-size` and the benchmarks ignore the kept place and leave it as it was.
- **Colors**: Supabase's palette in both modes, all in `colors.rs`. The owner saw the Home tab first ("Apply it everywhere").
- **Message boxes and menus** are drawn by us now, as NSH and Windows gave them colors of their own.
- **Files and paper are untouched**: 25 PDFs of the owner's copies and the chart files are byte for byte the same as before.
- **Tests**: contrast of every text on what it lies on (4.5:1), every icon in use, message boxes' Enter and Escape, menu texts.
- **Found by checking, and fixed**: after Escape from a ribbon menu the grid had no keyboard (since M7); after Find's message typing
  went into the cell; a click on the formula bar's cross or tick while nothing was edited kept the keyboard there; nothing
  showed which button of a box has the keyboard; red text was a little too dark in dark mode (4.47:1).

## M11 — Polish (2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade, our workarounds stay. The owner's workbooks folder has no
  workbook with charts yet (14 looked through).
- **Shortcuts and menus**: Ctrl+1 Format Cells (Number, Alignment, Font, Border, Fill), Insert and Delete for single cells,
  F4 and Ctrl+Y as repeat, F8, F9, dates and times (Ctrl+; and Ctrl+Shift+;), Alt+; and the rest listed in `shortcuts.rs`;
  right-click menus as Excel's.
- **Zoom**: Ctrl+wheel (15% a notch), the View tab, the status bar's slider and percent menu, Zoom to Selection; saved per sheet.
- **Printing**: Page Layout tab, Page Setup, Print page (Ctrl+P) with a preview, Export to PDF, Windows' printers. Print
  area, title rows and columns, breaks, margins, scaling, headers and footers; pictures and charts included. Off the UI thread.
- **Compared with Excel** (`excel-print.ps1`): pages, breaks and page setup, after saving twice, are the same on the owner's
  workbooks but two (below, "Known gaps": rich text; and a font that isn't installed). Lines, fills and pictures are
  within 0.1 pt of Excel's PDF, texts within about 1 pt.
- **Windows fit a narrow app window**; their buttons always stay in view.
- **Installer** (`build-installer.ps1`, Inno Setup, 11.7 MB, for one user): "Open with" for .xlsx and .csv, never the default.
  Tested here: Windows lists the app beside Excel, Excel stays the default, and uninstalling leaves the file types exactly
  as they were.
- **Found by testing, and fixed**: an installer or Windows shutting down closed the app without asking, and unsaved changes were
  gone (the AutoRecover copy too, as the exit counted as clean). Now Windows is held while the app asks; where nobody can
  be asked a copy is kept and offered at the next start; and our installer refuses to run while the app is open.
- **Seen on screen** (Claude): the open window follows Windows from dark to light and back, charts and the print page too;
  it stays sharp when the display scale changes while it is open (100, 125, 150, 200%). This computer has one screen, so
  moving between two screens with different scales was not tried.
- **Also fixed**: a wheel notch scrolled nine rows since M1 (Excel: three, or what Windows is set to), and Ctrl+wheel zoomed
  45% at first; the cell editor writes in the cell's own font and size.
- **Fixed on the way**: print titles of rows and columns (a name listing two areas) were cut at the first comma on
  opening and saving.

## M10 — Charts (2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade, our workarounds stay. No new crate.
- **Charts in files show** at Excel's place and size: column, bar, line, pie and scatter, also stacked, on two axes, with
  dates, log scales and data labels. Any other kind shows a placeholder that names it and stays in the file as it was.
- **Insert** from a selection: Insert tab (Alt, N, then C1 column or bar, N1 line, Q pie, D scatter) or Alt+F1. Headers,
  categories and series are picked by rules read off the installed Excel (`sg-core/src/charts.rs`).
- **Edit**: the Chart Design tab (Alt, J, C) with Add Chart Element and Select Data, a double-click, or the right-click menu. One
  window holds the titles (text, or a cell), legend, and the series: name, values, categories, order, add, remove.
- **Like pictures**: select, move, resize, arrows, Delete, copy, cut, paste, order and the three placements. Everything is undone
  with Ctrl+Z.
- **They follow their data**: typing, recalculation, sorting, filtering, hidden rows, inserted and deleted rows, columns and
  sheets, renamed sheets.
- **Compared with Excel** (`excel-charts.ps1`): type, place, size, title, series and ranges of 67 charts in 5 made files are the
  same after saving twice; 56 of 56 charts made by the app are as Excel makes them; no repairs. The 14 copies of the
  owner's workbooks hold no charts. Our pictures of 57 charts were laid beside Excel's.
- **Found by comparing with Excel, and fixed**:
  - New workbooks of ours had no default row height, so Excel showed their rows, and charts, a little shorter.
  - A blank cell beside the data made the chart one series too many; a chart without series is blank, as in Excel.
  - Fonts that aren't installed (Aptos Narrow here) show in Calibri, in cells too.
  - Opening and saving charts of 100,000 points was three times slower at first; their saved values are read directly now.
  - The window listed series by their cell; it lists the names now. Alt+F1 didn't go to the Chart Design tab.

## M9 — Images (2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade, our workarounds stay. New crate: `image` 0.25 (PNG,
  JPEG, GIF, WebP only), to decode and shrink pictures on worker threads.
- **Pictures in files show** at Excel's place and size (`sg-calc/src/drawing.rs`), cropped, turned and mirrored ones too.
- **Insert** PNG, JPEG, GIF, SVG and WebP: Insert > Pictures (Alt, N, P, O, D), Ctrl+V, or dropping files on the sheet.
  Select (Shift or Ctrl adds), move, resize by 8 handles (corners keep the proportions), arrows (1 px), Shift+arrows (a
  tenth), Ctrl+Shift+arrows (a hundredth), Delete, copy, cut and paste (with Excel both ways), order, and the three
  placements on the right-click menu. Everything is undone with Ctrl+Z.
- **They follow their cells** through inserting, deleting, hiding, sorting, filtering, copying and deleting sheets, and
  through saving, saving again and undo after saving.
- **Compared with Excel** (`excel-pictures.ps1`): every picture of 14 copies of the real workbooks (1,844 in the picture workbook)
  and of the made files is where Excel has it; `excel-insert.ps1`: 22 inserted pictures of every kind, the same; our
  saved files open without repairs.
- **What Excel stores**: PNG, JPEG and GIF as they are; WebP becomes a PNG; SVG is stored with a PNG beside it. Ours does the same.
- **Found by comparing with Excel, and fixed**:
  - Columns were counted in Calibri's digits whatever the workbook's font: new workbooks (Aptos Narrow) had columns, and
    so pictures, a little off. Excel's digit widths for 24 fonts are a table now (`sg-calc/src/widths.rs`).
  - Row heights are rounded to whole pixels as Excel does.
  - Numbers showed as `###` in columns where Excel still shows them: the 1,062 numbers of 1,000 and more in the picture workbook's
    first column. The limit is Excel's now, and digits are measured finer than whole points.
  - Dark font colors on cells without a fill were almost invisible in dark mode: they are lightened on screen only.
  - In a filtered list, rows first showed another row's picture: the top pictures load first now.
- Checked afterwards, at the owner's request: files copied and dragged as Explorer offers them, and drags with Ctrl, Shift and
  Alt held (`crates/sg-app/ui-tests`). All right; Save, Undo and Redo in the title bar got names for screen readers.
## M8 — Data tools (started 2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade, our workarounds stay.
- **Sort (done)**: A to Z, Z to A and a Sort window with levels (values, cell color, font color, case, headers), on the
  new Data tab (Alt, A, SA / SD / SS), Home > Sort & Filter and the right-click menu. Order for mixed types, header guess,
  "expand the selection" question, hidden rows, refusals and how formulas move were all read off the installed Excel
  (`sg-calc/src/sort.rs`, `sg-core/src/sort.rs`). Notes and links move with their cells, in saved files too.
- **Checked**: `excel-structure.ps1` takes `sort|Sheet|A2:F90|B,D-[|case]`; 15 sorts on copies of 7 real workbooks match
  Excel cell by cell. The only differences are the values of a circular reference the sort itself makes (we show 0,
  Excel its last values). Seen on screen.
- **Speed**: 1,000,000 rows: 0.2 s to find the order and 2.1 s to move, on the worker (undo 1.6 s):
  `cargo test -p sg-calc --profile dev-release --lib -- --ignored --nocapture a_million_rows_sort`.
- **Fixed on the way**: formulas linking to another workbook, which IronCalc can't read, kept their references when
  copied, filled or sorted; they shift now, as in Excel.
- **AutoFilter (done)**: header buttons with Excel's list (sort, sort and filter by color, text / number / date
  filters, search, values with years and months), Custom AutoFilter and Top 10 windows, Ctrl+Shift+L, Ctrl+Alt+L,
  Alt+Down, Clear and Reapply (Data tab, Home > Sort & Filter, right-click). Copy, Ctrl+Enter, fill, Delete, formatting,
  Clear and deleting rows act on the rows that show; `SUBTOTAL` follows them; the status bar shows Average, Count and Sum
  of them. Filters in files work and save again (criteria we can't apply stay as they were).
  `sg-calc/src/filter.rs`, `sg-core/src/filter.rs`, `sg-app/src/filters.rs`, `filter_menu.rs`, `totals.rs`.
- **Filter checked**: `excel-structure.ps1` takes `filter|Sheet|A1:F90|2|>=5`; 5 filters on copies of 3 real workbooks show
  the same rows and hold the same cells as Excel's.
- **Sort and filter on screen (Claude, 2026-12-20, dark mode)**: the list with search, years and months, colors, Number
  Filters, Custom AutoFilter, blue row numbers, record count, status bar totals, Sort window with two levels, Sort Warning,
  key tips, right-click, and the refusal on a table. **Fixed**: windows opened without the keyboard (typing went to the
  grid); Enter reopened a clicked dropdown instead of OK; Escape in a dropdown could close its window; Enter in the Sort
  Warning sorted one column apart from its rows (now it expands, as in Excel); one color alone was offered as a choice,
  and black text wasn't "Automatic".
- **Filter speed**: 1,000,000 rows filter in 0.2 to 1.5 s on the worker. Measuring found and fixed: 124 ms frames over
  long hidden runs (now 0.6 ms), 243 s to copy 50,000 separate rows (now 0.04 s), deleting the rows that show taking
  minutes (one pass now, 2.5 s on the worker), 16 s to list a million different texts (now 2.5 s).
- **Conditional formatting (done)**: Home > Conditional Formatting (Alt, H, L): Highlight Cells Rules, Top/Bottom Rules, Data
  Bars, Color Scales, New Rule, Clear Rules and Manage Rules (edit, reorder, delete, Stop If True). Rules follow inserts,
  deletes, sorts, copies and the format painter. `sg-calc/src/rules.rs`, `cond.rs`, `cond_eval.rs`, `sg-app/src/rules.rs`,
  `rule_windows.rs`. Icon sets and other rules we can't edit stay in the file.
- **Data validation (done)**: Data > Data Validation (Alt, A, V, V) with Settings, Input Message, Error Alert and Clear All;
  every kind Excel has; the list's button and Alt+Down; the message under the cell; Stop, Warning and Information alerts;
  Paste Special > Validation. `sg-calc/src/valid.rs`, `valid_eval.rs`, `sg-app/src/valid.rs`, `valid_windows.rs`.
- **Compared with Excel**: `scripts/excel-cond.ps1` (31 rules, 153 cells) and `scripts/excel-valid.ps1` (57 cells of every kind,
  and copies of 13 real workbooks, 8 validated cells among them): same rules after saving, every cell judged alike.
  No real workbook has conditional formats or tables, so those were compared on files made by Excel.
- **On screen (Claude, 2026-12-20)**: conditional formatting in both modes, validation in both modes, Top 10 filter.
  **Fixed**: a typed time (`9:30`) was stored as text, so time rules refused every time (IronCalc only reads dates); the
  formula bar shows dates and times in full; a list from `OFFSET` or `INDIRECT` was read from the wrong sheet, and slowly;
  a click outside a question answered Cancel and threw the typed entry away (also in the older questions: save, delete
  sheet); Enter in a message box pressed OK; a long list didn't scroll to its chosen item; Paste Special > Formats with
  Transpose didn't turn the formats.

## The four checks after M8 (Claude, 2026-12-20)
All four pass now (`onscreen-checks.md`). **Fixed**:
- **Saving twice moved things twice (since M6)**: after a save the kept parts were read from the new file, where the
  changes were already in them, and the next save applied them again: pictures, charts, notes and tables went too far
  after inserting or deleting rows, columns, and saving twice. A deleted sheet brought back after a save had lost
  its pictures. A file saved twice that way by an earlier build may have them off: compare with a backup.
- **Pictures stayed behind when rows were sorted**, so a saved list paired them with other products. They go with their
  row now, when they lie inside it and the sorted columns, as in Excel: all 1,844 of the picture workbook are where Excel
  puts them (`excel-structure.ps1` compares places after a sort).
- **Typing in a filtered list went into hidden rows** (Enter, Tab, arrows), Ctrl+arrow stopped at hidden cells and Page
  Up/Down counted them.
- **A click made while a long sort ran** never got its release: the selection followed the mouse and typing filled it.
- **Text order**: dashes (–, —) are ignored as the hyphen is, and signs (€, •, ½, ™...) sort in the installed Excel's order.

## M7 — Ribbon and menus (2026-12-20)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade.
- **The ribbon** (`sg-app/src/ribbon/`) replaces the toolbar: File, Home, Formulas and View, each one row of our own
  SVG icons in Excel's groups and order, with group names, separators and tooltips with the shortcut. Home: Clipboard,
  Font, Alignment, Number, Styles, Cells, Editing. Formulas: the function library by category (the functions the
  engine knows) and Use in Formula. View: Freeze Panes. Insert, Data and Review appear once they hold something.
- **Narrow windows**: labels go first, then groups fold into ▾ buttons, then into ⋯; nothing takes a second line.
  Ctrl+F1, the chevron or a double-click on a tab collapses the ribbon; a click on a tab then shows it over the grid.
- **File page** (New, Open, Save, Save As, Exit, recent files; letters, digits, arrows and Enter, Escape) and Save,
  Undo and Redo in the title bar, which we draw now; Windows still draws its own window buttons.
- **Key tips**: Alt (or F10) shows them, Excel's sequences work (Alt+H, B, A; Alt+W, F, F), typed slowly or fast, also into
  folded groups and submenus; menus underline their letters. Escape goes back one step.
- **New commands** the ribbon needed: AutoSum (Alt+=, with Average, Count, Max, Min), Grow and Shrink Font, Fill Up and
  Fill Left, Row Height, Column Width and AutoFit, Clear (All, Formats, Contents), Freeze Top Row and First Column.
- **Speed**: the ribbon reads one small signal (`RibbonState`) that changes only when a button would look different, so
  scrolling never rebuilds it. Startup and scrolling measure the same as M6 (Measurements).
- **Unsafe code**: `alt_key.rs` is the only place with it. NSH reports neither a lone Alt nor menu letters, so it
  listens to the window's messages. `unsafe_code` stays denied everywhere else.

## On-screen check of M7 by Claude (2026-12-20, dev-release, dark and light mode, 100% scale)
- Beside the installed Excel: same Home groups, names and order. Ours is one row of buttons, Excel's classic ribbon two.
- Seen working: every item above except what `onscreen-checks.md` leaves open.
- **Fixed**: menus showed `&` and ignored letters; the tabs' key tips were cut off by the buttons; icon buttons had no
  name for screen readers; prompts, Rename, Find and Go To kept their old text when opened from a menu, so typing was
  added to it; color menus had no swatches; at very narrow widths the title was cut on both sides and the ⋯ box and the
  prompt strip ran past the window's edge; the File page ignored the arrow keys.

## On-screen check of M6 by Claude (2026-12-19)
- Seen working: sheet tabs (click, Ctrl+PgUp/PgDn, ◀ ▶ scrolling, + adding after the active sheet, double-click
  rename, the tab menu with Tab Color's submenu, a color bar, Move Right greyed on the last tab), the header menu
  (Insert, Delete, Clear Contents, Hide, Unhide) inserting a row with `=SUM(A2:A6)` becoming `=SUM(A2:A7)` and Ctrl+Z
  taking it back, Ctrl+H Replace All with "All done. We made 6 replacements." and one-step undo, the delete-sheet
  warning then Ctrl+Z bringing the sheet back, F5 Go To `Table!C2` switching sheets, Ctrl+9 hiding a row.
- **Fixed**: Escape (or an arrow or Enter) in any popup menu froze the app with the menu open. NSH's key
  pre-translation hook also runs inside the menu's own message loop and rewrote the keys the grid canvas captures.
  Every menu now opens through `Grid::show_menu`, which drops the canvas's key capture until the menu closes
  (`nsh-notes.md`). This was there since M4's menus too.
- **Fixed**: the delete-sheet warning had an extra OK button; it asks Delete or Cancel.
- Second pass (after the M6 commit): dragging a tab, hiding and unhiding a sheet, a rename and a delete followed by
  formulas on another sheet (`=SUM(Sales!A2:A6)` → `=SUM(#REF!)` → back with Ctrl+Z), column insert and delete by
  header menu and Ctrl+Plus / Ctrl+Minus, Ctrl+Shift+9, Find in Values across the workbook and its "couldn't find"
  message, and a row insert and undo on big-50mb.xlsx (11.3M cells: 3 to 4 s each on the worker, the window drawing
  "Inserting..." throughout). **Fixed**: a match on another sheet kept the first sheet's selected block around it.
  Older lines also seen then: Shift/Ctrl on headers, resizing rows and several columns at once, undoing a freeze,
  Enter walking a block, clicking after `=A1*10`, fixing a circular reference, the close prompt's Save, the Cut and
  Copy buttons, dragging the fill handle right.
## M6 — Sheets and structure (2026-12-19)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade; NSH's alert dialog still has no text field
  on Windows, so the number format prompt stays our strip. No owner notes since the M5 check.
- **Engine** (`sg-calc/src/structure.rs`): inserting and deleting rows and columns is ours, not IronCalc's
  (`insert_rows` misses ranges, names, merges, other sheets' formulas): cells move in IronCalc's storage, formulas on
  every sheet are rewritten from their relative form (`#REF!` where they pointed at deleted cells, ranges grow and
  shrink as in Excel), and merges, row/column sizes and formats, conditional formats, hyperlinks, notes, defined
  names and tables move with them. Excel's refusals and messages (pushing cells off the sheet, part of an array or a
  merge). Sheets: add, rename (Excel's name rules and messages), move, delete (formulas pointing at it become
  `#REF!`), hide, tab colors (saved as `tabColor`). Each change is logged (`SheetChange`) for the save.
- **Files** (`sg-io/src/shift.rs`, `keep.rs`): what the file keeps outside the engine follows on save: pictures' anchors,
  every chart's ranges, data validation, protected ranges, ignored errors, AutoFilter, page breaks, notes, threaded
  comments and tables; a deleted sheet takes its parts with it. Formula texts kept from the file move with the lines (so a
  saved formula keeps Excel's own spelling, e.g. `(7*14)+B12`).
- **Commands** (`sg-core/src/structure.rs`): `ShiftLines`, `HideLines`, `AddSheet`, `DeleteSheet`, `RenameSheet`,
  `MoveSheet`, `SetTabColor`, `HideSheet`, each one undo step; a deleted sheet comes back with Ctrl+Z (Excel can't).
  Find and Replace (`find.rs`: match case, whole cell, formulas or values, sheet or workbook, by rows, `*` `?` `~`
  wildcards, Excel's messages) and Go To (`A1`, ranges, `Sheet!A1`, `'My sheet'!A1`, defined names). Cut and paste
  between sheets moves the cells and repoints formulas that pointed at them.
- **App**: sheet tabs (`tabs.rs`), the tab menu, header and cell menus with Insert/Delete/Hide/Unhide, Ctrl+Plus /
  Ctrl+Minus, Ctrl+9/0 and Ctrl+Shift+9/0, Shift+F11, Ctrl+PgUp/PgDn, arrows skipping hidden lines, each sheet keeping
  its own selection and scroll, Find/Replace and Go To strips (`find_bar.rs`; Ctrl+F, Ctrl+H, Ctrl+G, F5).
- **Speed** (the owner: "must not freeze"): structure edits and searches over big sheets run on the recalculation
  worker like M5's big pastes (over 50,000 cells, searches over 100,000); the UI thread spends ≤ 6.3 ms on them on a
  1,000,000-row sheet (`structure_cost`, Measurements). Trade-off: the input waits about 1 s on the worker for those.
- **Proof**: unit tests (sg-calc shifts, refusals, sheets, names, tables; sg-core commands, find, go to, cut between
  sheets; sg-io kept parts after inserts/deletes/sheet deletes, formula texts kept; sg-app tabs, views, menus' logic,
  find and replace, big edits on the worker). Excel: `scripts/excel-structure.ps1` makes the same edits in Excel and
  in ours and compares every cell: the same on copies of Workbook A.xlsx (1,362 cells, 8 edits), Workbook B.xlsx (309 cells,
  6 edits), Workbook C.xlsx (2,558 cells, 6 edits) and the synthetic file with a picture, chart, note,
  validation, AutoFilter, table and tab color; `excel-check.ps1` opens all of ours without repairs. Found and fixed
  that way: two cells sharing a formula that lost a reference to deleted rows got one formula; formulas moved by an
  insert lost Excel's parentheses on save; a column format reaching column XFD stopped one short after a delete.

## On-screen check of M5 by Claude (2026-12-19)
- Seen working: marching ants and the copy-mode status text, Ctrl+V keeping copy mode, Enter pasting once, Escape and
  typing ending it, cut with a formula following and one-step undo, the size message and tiling, Ctrl+Alt+V and the
  Paste ▾ menu (Values, Formatting, Transpose), Excel → app (formulas, bold, fill, number formats, a merge) and
  app → Excel (formula relative, bold) through the real clipboard, tab-separated text in Notepad, the fill handle
  (dashed preview, Item/Jan/Monday series, double-click), Ctrl+D / Ctrl+R with undo, and 400,000 cells (columns A:D
  of the 1M-cell file) pasted in under 0.3 s with the window responding.
- **Fixed**: Transpose kept a relative reference's distances (`=F9*10`); Excel swaps them (`=G8*10`) and leaves
  references with a `$` pointing where they did (checked against Excel: `transposing_swaps_relative_references_like_excel`).
  Pastes from Excel with Transpose swapped nothing either (`r1c1_to_a1_transposed`).
- Left for the owner: Cut/Copy buttons, a web table, the crosshair pointer, Ctrl-drag and number/date series by
  drag, dragging a formula's handle right.

## M5 — Clipboard and fill (2026-12-19)
- Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest (scoop, crates.io): no upgrade, so NSH's alert dialog
  still has no text field on Windows and the number format prompt stays our own strip. No new owner notes since the
  M4 check; the unticked M4 lines are still the owner's.
- **Engine** (`sg-calc/src/clip.rs`, `foreign.rs`): blocks of cells copied as IronCalc stores them (relative R1C1
  formulas, so a paste is Excel's relative copy), pasted with Paste Special's options, moved with formulas
  elsewhere following the cut cells; plain values and looks for other programs (`BlockData`); R1C1 from Excel
  turned into A1 (`r1c1_to_a1`).
- **Commands** (`sg-core`): `PasteCells`, `MoveCells`, `PasteForeign`, `FillCells` (Excel's series: numbers with a
  step, dates, "Item 1", months and weekdays in Excel's spellings and case; single numbers copy, Ctrl makes a
  series), Excel's paste size rules and messages, merged cells refused like Excel. One undo step each.
- **Clipboard formats** (`sg-io/src/clipboard`): tab-separated text, `HTML Format` (CSS classes like Excel's,
  `mso-number-format`, colspan/rowspan merges) and `XML Spreadsheet` (formulas, styles, merges), written and read;
  Excel's real copy is a fixture (`tests/clipboard/excel`).
- **App**: Ctrl+C / Ctrl+X / Ctrl+V with marching ants (Escape, typing or another edit ends them; Enter pastes once),
  Ctrl+Alt+V and a Paste ▾ menu (Paste, Formulas, Values, Formatting, Transpose, Values Transposed, Skip Blanks), Cut
  / Copy buttons, the fill handle (drag with a dashed preview, Ctrl, double-click) and Ctrl+D / Ctrl+R. The Windows
  clipboard through `clipboard-win` on worker threads (`system_clipboard.rs`): our copy goes on as text, HTML and
  XML Spreadsheet; a paste of another program's copy reads XML Spreadsheet, then HTML, then text.
- **Speed** (the owner's "must not freeze"): pasting 1,000,000 cells from another program took 2.9 s on the UI
  thread (IronCalc types each cell: 0.6–1.8 µs). Edits over 50,000 cells — pastes, fills, moves and their undo and
  redo — now run on the recalculation worker with the recalculation after them (`architecture.md` "Clipboard and
  fill"; a design change). Clipboard text is streamed and the three formats built side by side (3.8 → 1.4 s on
  the worker). Numbers under Measurements.
- **Proof**: unit tests (sg-calc copy/paste/move/R1C1, sg-core paste rules, fills and series, worker edits, sg-io
  formats both ways incl. Excel's own copy, sg-app copy mode, Enter, cut, refusals, foreign and big pastes, fill
  handle); Excel round trips with `scripts/excel-clipboard.ps1`: our XML Spreadsheet, HTML and text pasted into Excel
  (13 cells checked: formulas, values as shown, bold, number formats), the same through the app's own clipboard code
  (`clipboard_live put`, `-AsIs`), and Excel's live copy read by the app's reader (`dump -Run ... get`: 18 cells, the
  same as Excel's XML Spreadsheet).

## On-screen check of M4 by Claude (2026-12-19)
Dark mode, maximized window, dev-release build. Most of the M4 list works as written. Found and fixed:
- **Typed characters lost after Enter**: "Hello world" became "llo world" and "-42" became "42". Typing queued
  during the first (worker) recalculation was replayed into an editor whose text box reported its own late text.
  `editing.rs` (`box_behind`, `box_seen`) keeps the replayed characters; test
  `typing_that_waited_is_not_lost_to_a_late_text_box`.
- **Black text in dark mode**: bold cells carry the default font color explicitly (black) and drew it as is.
  The default color now counts as automatic (`looks.rs` `auto_color`): light on dark cells, dark on fills.
- **Borders vanished on fills**: automatic borders are light in dark mode, nearly invisible on yellow; on a fill
  they now stay black, as text does.
- **Accounting showed ####** in a default-width column. Excel widens such a column after a number format change;
  we do too (`GridModel::widen_for_numbers`, part of the same undo step, only columns not sized by hand, measured
  the way the grid measures numbers).
- **More Number Formats... had no text field**: NSH 0.10.1's alert dialog draws no input on Windows
  (`nsh-notes.md`). Replaced by a prompt strip of our own under the toolbar (Enter applies, Escape cancels).
Left for the owner: Theme Colors ▸, Bottom Double / dashed borders, Ctrl+Shift+& and _, Vertical Text, Alt+Enter,
the `[Red]` code and a nonsense code, the merged cell's selection by click, double-click painter, a formatted real
workbook opened and saved. Typing a long text with computer use goes through the clipboard (paste is M5), so these
checks used short values.

## M4 — Formatting (2026-12-19)
- Start: the owner had no answers to give ("use the recommended answer for each"); there were no open questions.
  NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade. The M3 on-screen check was done first (above).
- **Our own style model in `sg-calc`** (`style/`, `architecture.md` "Formatting"; told to the owner as a design
  change): styles.xml is read and written by us, so every format in a file survives (half-point sizes, double and
  accounting underlines, super/subscript, pattern and gradient fills, indents, rotation, shrink to fit, themes,
  named styles). IronCalc keeps a mirror with the same indexes for number formats. Number formats are formatted by
  us (`numfmt.rs`: sections, conditions, colors, fractions, `_x`, `*x`, scientific, dates and times, `####`), and
  General shortens numbers to fit the column like Excel.
- `sg-core/src/format.rs`: one undoable `FormatCells` for every format change (cells, whole rows, whole columns
  keep row/column formats like Excel's), Excel's 13 border presets, the painter's block (repeated over a bigger
  target), Merge & Center / Merge Across / Merge Cells / Unmerge with Excel's "keeps the upper-left value" warning,
  Excel's number format codes and Increase/Decrease Decimal. The selection, arrows, Enter/Tab and clicks treat
  merged areas as one cell.
- `sg-render` draws fonts, sizes, colors, underline/double underline, strikethrough, fills, all 13 line styles,
  horizontal/vertical alignment, indent, wrap, shrink to fit, Fill alignment, rotation (and vertical text), merged
  areas, spilling text both ways for centered text, and `####` / shortened General numbers.
- `sg-app`: a formatting strip (`toolbar.rs`: painter, font, size, B I U UU S, borders, fill, font color, alignment,
  orientation, indent, wrap, merge, number formats with a custom-code prompt, $ % , decimals, cell styles, Clear
  Formats) and Excel's shortcuts (Ctrl+B/I/U/2/3/4/5, Ctrl+Shift+~ ! @ # $ % ^ & _). Toggles follow the active cell.
  Rows without their own height fit bigger fonts and wrapped text, undone with the edit; Alt+Enter typing turns
  Wrap Text on (`engine-gaps.md` #18 fixed); double-clicking a row edge fits its text; column autofit measures
  each cell in its font.
- `keep.rs` no longer reports formatting as lost (only rich text inside a cell). The owner's files: Workbook A.xlsx
  still warns about its PivotTable, two files about rich text; the others open and save with nothing lost.
- Speed: the scroll bench has `--bench-formatted` (a font, color, border or number format on every cell, banded
  fills, 1,000 merged titles). Measuring it found two costs, both fixed: DirectWrite measuring every new
  `#,##0.00` number while scrolling (numbers are now summed from cached character widths) and non-default fonts
  always being measured (the cheap width bound now covers every font). Numbers in Measurements.
- Proof: `excel-check.ps1` passes on all 16 saved copies; `excel-compare.ps1` finds every real file the same in
  Excel (see Measurements for the big ones). New tests: sg-calc (formats kept through typing, Excel's number
  formats, row/column formats, a full formatting round trip, General fitting), sg-core (format commands, borders,
  painter, merges, decimals, merge-aware moves), sg-render (fills/borders order, merged text, `####`, wrapping,
  centered spill, joined borders), sg-app (looks, bigger fonts grow the row and undo with it, Alt+Enter wraps,
  toggles, number shortcuts, merge warning, painter), sg-io (every kept format round-trips, nothing reported lost).

## On-screen check of M3 by Claude (2026-12-19, before M4)
The computer-use tools reached the app this time (full-screen control). Every M3 line was tried except dragging
from Explorer, Alt+F4, Ctrl+F12/Shift+F12 and the Save button of the close prompt (`onscreen-checks.md`). Fixed:
- **Keys pressed while input waited went to the grid, not the edit**: typing `22` then Enter during a save of the
  50.6 MB file left the editor open with "22" and moved the selection. Replayed grid keys now act on the edit the
  replayed typing opened (Enter/Tab commit, arrows commit or point, F2, Backspace); test
  `keys_held_behind_typing_act_on_the_edit`.
- The "can't be saved" warning said "use Save As and choose another name" during a Save As to another name.
- A recent file that no longer exists asked "Want to save your changes?" before saying it was gone; it now checks
  first, as Excel does.
- Seen once, not reproduced: the active cell jumped to the cell under the resting pointer after a Save As.

## M3 performance and fidelity pass (2026-12-19)
Prompt: `.agents/prompts/m3-performance.md`. The owner approved our own .xlsx reader and writer inside `sg-calc` if a
spike met the targets; it did, so they replaced IronCalc's importer and exporter (`architecture.md` "Files").
- NSH 0.10.1 and IronCalc 0.9.1 are still the latest: no upgrade.
- Profile first (50.6 MB file): IronCalc's importer 18.7 s, exporter 19.5 s, both one thread building XML trees.
- **Reader** (`sg-calc/src/xlsx`): rows parsed on every core in 1 MB blocks, the rest by IronCalc's importer from a
  copy without rows. Identical to IronCalc's importer, cell by cell, on all 16 files (`examples/compare_read.rs`):
  50.6 MB file 2.08 s vs 16.7 s. Falls back to IronCalc's importer if it fails.
- **Writer**: a snapshot of the workbook (the only part that needs the engine), then cells and shared strings
  written and deflated on every core and joined into one zip entry. Same parts as IronCalc's exporter on all 16
  files (`examples/compare_write.rs`): 50.6 MB file 1.8 s vs 19.6 s.
- **Input waits only for the snapshot while saving** (0.4–0.8 s for the 50.6 MB file; target 1 s): `Engine::save_snapshot`
  on the worker, writing afterwards without the engine (`sg_core::Exported`, `sg_io::write_file`).
- **Formula text is kept as written** for cells not edited since opening (`=(7*14)+B12` stays; `engine-gaps.md`
  #23 fixed), including shared-formula groups.
- **Kept parts aren't held in memory**: the opened .xlsx is held open (read and delete shared, as Excel holds its
  files) and saving copies pictures, charts etc. raw from it; the file is read from that handle a part at a time.
  The 212 MB picture workbook takes 6 MB once open (215 MB before) and peaks at 17 MB, saving included.
  AutoRecover copies, and files someone else has open for writing, keep their parts in memory as before.
- `Kept::read` no longer inflates a sheet into one string (peak while opening was 2.4×); it streams past the rows,
  and runs alongside the cell reader.
- Writes in the app take turns in the order asked (a big save can still be writing when AutoRecover starts).
- Proof: `excel-check.ps1` passes on all 16 saved copies (no repairs; 1,844 shapes in the picture workbook) and
  `excel-compare.ps1` finds all 14 real files, the 1M-cell file and the 50.6 MB file identical in Excel, cell by cell
  (the two real files that used to differ in formula text now match). `excel-compare.ps1` now reads in row blocks:
  holding 11.3M cells in hashtables took over 4 GB.
- New tests: sg-calc (bad files, unevaluated formulas, circular values, formula texts kept until edited, zip pieces,
  column letters), sg-core (a loaded workbook saves without recalculating), sg-io round trips (parts from the held
  file, parts in memory), keep.rs (sheets read without their rows), source.rs (held file, positional readers).

## Short check before M3 (2026-12-19)
The owner asked Claude to try the unticked parts of `onscreen-checks.md` its tools can do (Shift/Ctrl on headers,
row-edge resize, undo of freezing, Enter inside a selected block, clicking another cell after `=A1`, fixing a
circular reference). The tools couldn't reach the app (Remote Control), so Claude covered each in `GridModel` tests
instead (`header_clicks_select_whole_lines`, `freeze_and_unfreeze_panes`, `enter_walks_inside_a_selected_block`,
`after_a_typed_reference_a_click_commits_and_selects`, `fixing_a_circular_reference_clears_the_status_bar`; row
edges already had `resizing_a_selected_row_resizes_every_selected_row`). All pass, so no logic bug; the NSH wiring
of these is still the owner's to see. NSH 0.10.1 is still the latest (scoop and crates.io).

## On-screen check by Claude (2026-12-19)
Most of M0, M1 and M2 works on screen (`onscreen-checks.md` has the ticks and what's left for the owner). Fixed:
- **Enter left the grid stuck "calculating"**: the recalculation task was started under the Enter key binding's
  owner and cancelled when editing ended. Tasks now start under the grid's owner.
- **Drag-select stopped at the first move** (broken since M1, only unit-tested): NSH cancels a press that moves
  10 pt and sends `on_press_up` early; the canvas took that as the release. Drags now end at `on_pan_end`.
  Releasing outside the canvas (status bar) also stops the auto-scroll.
- **A cell with Alt+Enter line breaks drew nothing**: it now shows on one line (Excel with Wrap Text off).
- **The formula bar grew with a multi-line cell** and moved the grid under the pointer: it stays one line high.
- **The window had no title** (title bar, taskbar, Alt+Tab): it's "Selegrid" now.

## Done
- **M3 (2026-12-19)**
  - Start: NSH 0.10.1 and IronCalc 0.9.1 still the latest; the unticked M1/M2 items got model tests (above).
  - `sg-calc`: `IronCalcEngine::from_xlsx`, `Engine::to_xlsx`, `sheet_names`, `rename_sheet`; IronCalc's importer and
    exporter run inside `catch_unwind` (its exporter panics on a formula without a value: we recalculate first).
  - `sg-core`: the recalculation job can also export (`Workbook::start_export` with an `Exporter` closure, on the
    worker, recalculating first only if needed); `Workbook::loaded` (formulas keep the file's values);
    `History::changes` (unsaved changes).
  - `sg-io` (new): `open` (progress callback; .xlsx, .csv/.txt/.tsv, other files by content), `exporter` +
    `write_file` (temp file then rename: a failed save leaves the old file), `keep.rs` (what IronCalc drops, kept
    and spliced back; see `architecture.md` "Files"), `csv.rs` (encodings, delimiter detection, Excel-like typing,
    quoting), `recent.rs`, `recovery.rs` (AutoRecover store with per-app locks). 21 unit tests, 6 round-trip tests
    on rust_xlsxwriter files (image, chart, note, data validation, AutoFilter, table, print setup, tab color,
    outline, rich text, CSV in Windows-1252 with semicolons).
  - Checked in the installed Excel through COM (`scripts/excel-check.ps1`, which refuses repaired files; a
    deliberately broken file fails it): our saved copies of the test workbook, and of a workbook Excel itself wrote
    with sparklines, a data bar, a hyperlink, a shape, print titles and a threaded comment, open without repairs
    and with every one of those still there.
  - Found by that check and fixed: **a workbook with a circular reference saved into a file Excel refused** (IronCalc
    writes `#CIRC!`). Saves now write 0 there (`#ERROR!`/`#N/IMPL` become `#N/A`) and ask Excel to recalculate.
  - **The owner's real files** (14 .xlsx from `<owner's workbooks folder>`, copied to
    `D:\cargo-target\real-files`, never committed): each opened, recalculated and saved with the `open_file` example,
    then `scripts/excel-check.ps1` (opens without repair) and the new `scripts/excel-compare.ps1` (every cell's formula
    and value, as Excel sees them, original vs saved). Fixed on the way:
    - **Files with links to other workbooks saved into files Excel refused** (formulas kept `[1]Sheet!A1`, the link
      was dropped). Links are now kept: the `externalLink` parts and `<externalReferences>` in their order.
    - **Leading/trailing spaces and line breaks in texts were lost** ("Grade " → "Grade"; cells of spaces vanished):
      IronCalc writes shared strings without `xml:space="preserve"`. Added on save.
    - Saving the 212 MB workbook (1,563 pictures) took 6.7 s re-deflating PNGs: pictures are now stored as they
      are (0.64 s).
    - Result: 12 of 14 files identical in Excel, cell by cell; the other two differ only in formula text that
      IronCalc normalizes (`=(7*14)+B12` → `=7*14+B12`, `++` → `+`), with the same values (Known gaps).
  - `sg-app`: `document.rs` (file state and the model's side of New/Open/Save/AutoRecover, 10 tests), `files.rs`
    (File menu as a native popup: New, Open, Save, Save As, 10 recent files, Exit; Ctrl+N, Ctrl+O, Ctrl+F12, Ctrl+S,
    Shift+F12, F12; "Want to save your changes to 'Book1'?" before New, Open and closing, including the window's
    close button and Alt+F4; warnings before a save loses something; opening on a worker with progress in the status
    bar; dropped files; `sg-app.exe <file>`; AutoRecover every 10 minutes at a pause in typing, offered back after a
    crash). Title bar "Budget - Selegrid"; status bar "Opening x (45%)", "Saving x...", and "Sheet Data (1 of
    2)" for workbooks with several sheets (tabs are M6).
- **M2 (2026-12-19)**
  - Start: NSH 0.10.1 and IronCalc 0.9.1 are still the latest; no open questions or owner notes to apply.
  - Measured first: recalculation after editing a cell 10,000 formulas depend on takes 4 ms (target 100 ms).
  - `sg-calc`: `Engine` is `Send`; cell snapshots for undo (`snapshot`/`restore`, spill-aware), `filled_cells`,
    `circular_cells`, `formula_error` (parse check incl. trailing text), `shift_input` (Ctrl+Enter), and
    `formula_references` / `cycle_reference` (F4). `#CIRC!` shows as 0. 19 tests.
  - `sg-core`: `SetCells` (typing, fill, clear; undoable), `Workbook` dirty flag + `RecalcJob` (engine lent to a
    worker, panics caught), `CellEditor` (Enter/Edit/Point modes, pointing, F4, colored references, auto-closing
    parentheses), `Selection::advance` (Enter/Tab inside a selection), `CellRange::parse` (name box). 45 tests.
  - `sg-render`: colored reference outlines (`RefOutline`).
  - `sg-app`: `editing.rs` (all input through `GridModel::input`, input queue while recalculating, commits,
    pointing, name box, editor geometry; 16 tests + 2 measurements), formula bar row (name box, ✗ ✓, fx,
    formula text box), in-cell editor over the canvas, editing keys, recalculation on a worker thread via
    `blocking`, dialogs via `alert_dialog`. Status bar: Ready/Enter/Edit/Point, End Mode, "Calculating...",
    "Circular References: A1". The name box took over "3R x 2C" while dragging.
  - `onscreen-checks.md`: the M0, M1 and M2 checklists, kept from now on.
- **M1 (2026-12-19)**
  - Spike first: a canvas grid over 1,000,000 filled rows holds 60 fps in dev-release (Measurements), so M1 was
    built on NSH `canvas`.
  - `sg-calc`: `Engine` gained value kinds, blank test, used extent, row heights / column widths in Excel units
    (custom and hidden), setters, and frozen panes.
  - `sg-render`: `Axis` (sparse custom sizes with prefix sums, f64 offsets), Excel units, `SheetLayout` +
    `Viewport` (visible lines, frozen panes, scroll clamping, reveal, hit-testing incl. resize grips),
    `TextWidthCache`, and `scene::build` → a display list (cells with Excel alignment and text overflow into blank
    neighbours, gridlines, headers with selection highlight, selection tint/border, frozen-pane lines, resize
    guide). 31 tests.
  - `sg-core`: `Selection`, `Navigator` (Excel keys incl. End mode and Ctrl+arrow data edges), `Workbook` (cached
    used extent), `History` + `SetColumnWidths`, `SetRowHeights`, `SetFrozenPanes`. 27 tests.
  - `sg-app`: `GridModel` (`model.rs`, 15 tests) + NSH canvas view (`grid.rs`), toolbar with Freeze/Unfreeze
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
  - Git repo; Cargo workspace (`crates/*`: sg-core, sg-calc, sg-io, sg-render, sg-app), edition 2024,
    workspace lints (`unsafe_code` denied; `unwrap`/`expect`/`dbg!`/`todo!` warn, so `-D warnings` rejects them).
  - Build profiles from `architecture.md`, plus `dev-release` with `codegen-units = 16`, `incremental = true`.
  - `.cargo/config.toml`: `rust-lld.exe` linker (kept: faster, see Measurements).
  - `scripts/check.ps1` (fmt, clippy `-D warnings`, tests) and `scripts/build-times.ps1` (clean/incremental timings
    with both linkers, in its own target folder).
  - `sg-calc`: `Engine` trait + `IronCalcEngine` (IronCalc `Model`): set input, formula-bar content, formatted
    value, evaluate; coordinates checked against Excel's limits. 5 tests.
  - `sg-core`: `CellRef` with A1 parsing/printing (`$` and case ignored, like the name box), column letters. 5 tests.
  - `sg-app`: NSH 0.9.0 pure-Rust app; opens a 1200 × 800 window showing an engine check (`=SUM(2, 40) = 42`) and
    the time to first frame. `--startup-bench <file>` for measurements. Headless `nsh test nsh.json --trace` works.
  - `sg-io`, `sg-render`: crates exist with docs only; work starts in M3 and M1.
  - Docs: `nsh-notes.md`, `engine-gaps.md`; `architecture.md` and AGENTS.md (Commands) updated.

## In progress
(nothing)

## M14 — Automatic updates (built 2026-12-21, out of order at the owner's request)
- v0.2.0 is the first release that updates itself (github.com/ultrafastwork/selegrid/releases, the repository is public now).
- Checked live: a copy of the release's zip marked 0.1.9 found v0.2.0 on GitHub 15 s after opening, downloaded it by
  itself, showed "Restart to update" and "Version 0.2.0 is ready" in File > Account; Restart Now put the new files in
  and started it again. The 0.2.0 installer over 0.1.0 installs `nsh\` too, and Settings > Apps shows 0.2.0.
- Patches (owner's choice, 2026-12-21): the installer keeps its uninstaller in `%LOCALAPPDATA%\Selegrid\Uninstall`, so
  the app's folder is exactly a release's zip and `release.ps1` adds a patch from the release before. The owner's copy
  was reinstalled from the published 0.2.0 files; its folder hashes to the base a test patch expects, and the 1.5 MB patch
  applies to it (checked with NSH's own `delta::base`/`apply`). Not yet seen: a patch downloaded by the app from a real
  release (the next one).
- Not yet seen: an update put in on quitting (rather than by Restart Now), and a check failing for want of a network.
- (2026-12-21, owner's ask) **Help tab** (key tip Y2, as Excel's) with What's New and Check for Updates (whose outcome
  shows in a box; a copy that wasn't installed says it doesn't update and offers the releases page). **What's new after
  an update**: the update's notes are kept when it downloads (`update-notes.md` in the app's data folder), and the first
  run of a newer version (`last_run` in `updates.txt`) shows "Selegrid is updated to X" with them, or points to the
  release page when none were kept. What's New shows them again, else opens the release page. A copy updated from 0.2.0
  (which kept no notes) gets the release page.

## Known gaps
- (M12) A menu opened while our window isn't in front shows in Windows' own colors, with small signs before its letters; only a
  program driving the app from behind can do that (M11 did the same).
- (M12) The ribbon's tabs and Format Painter have no press action for screen readers (since M7); key tips reach them.
- (M11) Formatting of parts of a text inside a cell is lost on saving (with a warning first). Excel then makes some rows
  taller, so one workbook's page breaks differ after saving.
- (M11) Shapes and text boxes aren't drawn or printed, so a page only a shape reaches is missing.
- (M11) No Page Break Preview or Page Layout view, no zoom in the print preview, no printing of notes.
- (M11) When a printer lacks the chosen paper size, the printer's own is used.
- (M11) Dotted borders print with 2:2 dots (Excel 1:1), and double borders a little closer together.
- (M11) Format Cells has no Protection page, and no Merge box on Alignment (it is on the Home tab).
- (M11) No Move or Copy Sheet, no Select All Sheets. Left out as rare: Ctrl+[ and ], Ctrl+\, Ctrl+6, Ctrl+Shift+U, Ctrl+F3, F11,
  F9 on a part of a formula. Their features don't exist yet: Ctrl+E, Ctrl+T, Ctrl+K, Shift+F2, F7, Ctrl+Q.
- (M11) The installer isn't signed, so Windows SmartScreen warns on other computers (a code-signing certificate costs money:
  the owner's call). Updates aren't affected: the app checks their own signature.
- (M14) Patches only go from the release just before: a copy two releases behind downloads the whole zip (17 MB). Copies
  installed with the 0.2.0 installer from the release page still have the uninstaller in their folder, so they get the
  zip until they're reinstalled (only the owner's copy, which was reinstalled on 2026-12-21).
- (M14) A release build has no log, so a failed background check shows nowhere; File > Account > Check for Updates says why.
- (M11) The cell editor doesn't show bold, italic or the cell's vertical alignment while typing.
- (M11) Moving the window between screens with different scales: untried (one screen here).
- (M11) A half-typed entry (still in the editor) isn't in the copy kept when Windows ends the app.
- (M9) No rotating with the mouse (turned pictures show and keep their angle), no crop tool, no Picture Format tab, no Alt
  text window, no renaming in the name box, no Tab key to the next picture, and no "Place in Cell".
- (M10) Charts of other kinds (doughnut, area, radar, 3-D, stock, bubble, the newer Excel ones) show a placeholder only.
- (M10) Shapes, text boxes and charts inside groups stay in the file but aren't drawn.
- (M10) Trendlines, error bars and rounded corners are kept but not drawn; only the first 2,000 data labels are drawn.
- (M10) Names that calculate (OFFSET) and references to other workbooks show the values saved in the file.
- (M10) No Change Chart Type, Switch Row/Column, Quick Layout, chart styles, colors or formatting windows, no chart sheets (F11).
- (M10) The chart window's cells are typed, not picked with the mouse; typed-in values ({1,2,3}) are kept but can't be entered.
- (M10) A chart goes to and comes from other programs, Excel too, as a picture.
- (M9) Formatting buttons still act on the cells while a picture is selected.
- (M9) An inserted image stays in memory until the workbook is closed, also after it is deleted (Undo may need it).
- (M9) The default digit width of a font outside the table (24 fonts, 11 sizes) is taken as Arial's.
- (M9) In a filtered list, pictures of hidden rows with "Move but don't size" pile up on the next visible row. Excel does the
  same; "Move and size with cells" avoids it in both.
- (M9) Picture files copied in Explorer paste as pictures; Excel pastes nothing (tried with a bare list of files and with
  Windows' own file object).
- (M8) After deleting a sheet with pictures and saving, its pictures stay in memory until the file is closed, so that Undo
  can bring them back.
- (M8) Icon sets are kept in the file but not drawn or made here. A rule whose limit is a formula for a scale or bar isn't
  drawn either.
- (M8) Filter by Color and Sort by Color look at the cells' own colors, not those a conditional format gives.
- (M8) Conditional looks aren't copied to other programs (they get the cells' own formats).
- (M8) A rule's format has fixed choices (fill, text, border, bold, italic, underline, strikethrough), not Excel's whole
  Format Cells window; Excel's rule with a text from a cell becomes a formula rule when edited.
- (M8) In a file just opened, rules with formulas show after a short calculation on the worker.
- (M8) Validation: no Circle Invalid Data; no typing to search in the list; Ctrl+Enter over several cells checks only the
  active one, as it is typed; Excel's "disable all prompts" flag is kept but not obeyed.
- (M8) Times typed with tenths (`1:30.5`) stay text.
- (M8) A list read by a formula over whole columns ignores cells below the last used one.
- (M8) A table's own filter can't be changed or added here: it stays in the file, and Filter on a table says so.
- (M8) The filter list is used with the mouse: only its search box, Enter and Escape answer the keyboard.
- (M8) Formatting a whole column of a filtered sheet also formats the blank cells of hidden rows (Excel leaves them).
- (M8) Turning a filter on pauses the window about 0.1 s on a 1,000,000-row sheet, 0.3 s right after an edit (finding
  where the data ends); filtering itself runs on the worker.
- (M7) Font and Font Size are menus with a "More..." prompt, not boxes to type in as Excel's are.
- (M7) Prompts (row height, column width, font size, number format code) are a strip under the ribbon, not dialogs:
  NSH's dialogs still draw no text field on Windows.
- (M7) Colors are menus with swatches, not Excel's grid with tints, and there's no More Colors.
- (M7) Grow and Shrink Font give every selected cell the active cell's next size; Excel steps each cell from its own.
- (M7) Freeze Top Row and Freeze First Column freeze row 1 and column A, not the first ones in view.
- (M7) Row Height, Column Width and AutoFit work on at most 1,000 lines at once; AutoFit Column Width fits whole
  columns, not only the selected cells.
- (M7) AutoSum writes one formula at the active cell and doesn't write over filled cells.
- (M7) The ribbon is not customizable (no added tabs, quick buttons or right-click menu).
- (M6) **PivotTables block nothing**: Excel refuses to insert or delete rows through a PivotTable; we allow it, and
  PivotTables are dropped on save anyway (M3 warning), so the report's cells stay as values where they were.
- (M6) A deleted sheet's references become `#REF!` without the cell part (`=#REF!*2`; Excel writes `=#REF!B2*2`).
  Same value.
- (M6) 3D references (`Sheet1:Sheet3!A1`) aren't shifted or renamed; IronCalc doesn't support them anyway.
- (M6) Insert and Delete work on entire rows and columns only: no "Shift cells right/down" or "Shift cells
  left/up" (Excel's Insert dialog for a part of a row asks Entire row / Entire column here).
- (M6) No Find All list (Find Next / Find Previous / Replace / Replace All only), no "Search: By Columns" option on
  screen (the code has it), no format search. The name box and Go To don't define names; Go To Special is missing.
- (M6) Pointing at another sheet while typing a formula doesn't insert `Sheet2!A1` (switching sheets commits the
  formula).
- (M6) A column inserted inside a table gets a `ColumnN` name that may differ from the one Excel picks.
- (M6) Dragging a tab moves it on release; there's no drop marker while dragging. Ctrl+End doesn't skip
  hidden lines (the other keys do).
- (M6) A structure edit on a sheet of over 50,000 cells, a new sheet in a big workbook and searches over 100,000 cells
  run on the worker: the window keeps drawing but input waits for them (about 1 s for a row in a 1,000,000-row sheet,
  3 to 4 s on an 11.3M-cell sheet with a formula in every row, 3.7 s for the worst Find). The size check uses an estimate of the cells.
- (M6) Excel's own sheet-delete prompt appears only for sheets with something on them, and can't be undone; ours can.
- (M5) A few M5 lines weren't seen on screen (`onscreen-checks.md`, unticked): the crosshair pointer, Ctrl-drag, web
  tables, the Cut/Copy buttons.
- (M5) Transposing another program's copy can't pin a mixed reference (`$B3`) where it pointed, as Excel does with its
  own copy: the clipboard doesn't say where the cells came from. It keeps its distance instead.
- (M5) Paste Special is a menu of Excel's common choices, not its dialog: no operations (add, multiply...), comments,
  validation, column widths, Paste Link or Paste as Picture. No Paste Options / Auto Fill Options buttons after a paste
  or fill, no right-drag fill menu, no Fill Series dialog, no Flash Fill, no custom lists of one's own.
- (M5) A cut doesn't move what is kept positionally from the file (data validation, notes) and doesn't update defined names; formulas on every sheet that point into the cut cells do follow (also
  between sheets since M6). Inserting and deleting lines does move all of those (M6).
- (M5) From other programs: "(5)" stays text (Excel reads -5, IronCalc's typing doesn't); a web table's own font
  isn't applied (only bold/italic/underline/colors on cells); Excel's richer formats (Biff12: comments, conditional
  formats, validation) aren't read, only XML Spreadsheet, HTML and text.
- (M5) Copying more than 1,000,000 cells puts only text on the clipboard (HTML and XML Spreadsheet would be about
  130 MB and take seconds more); pasting it in Excel then types the values (no formulas or formats).
- (M5) Ctrl+C itself takes about 0.12 s on the UI thread for 1,000,000 cells (the engine's copy of the cells and
  their values; the clipboard formats are built on a worker).
- (M5) After an edit that ran on the worker (over 50,000 cells), rows aren't fitted to their text (Excel's auto row
  height); edits that size rows are small ones.
- (M5) A fill from a block mixing numbers and texts copies it as it is (Excel runs a series per kind of cell).
- (M4) **Nothing of M4 was seen on screen** (toolbar, menus, dialogs, drawing of formats): the logic is tested in
  code; M4 list in `onscreen-checks.md`.
- (M4) No Format Cells dialog (Ctrl+1): custom number codes go through "More Number Formats..." (a text prompt);
  there's no border color/style picker (Draw Borders), no "More Colors" or theme tints in the color menus, no
  pattern fill picker, no protection settings, no New/Modify Cell Style. Fonts come from a fixed list of 14; sizes
  from Excel's list (no typed size, no Increase/Decrease Font Size).
- (M4) Not drawn as Excel does, but kept in the file: super/subscript (drawn as normal text), pattern fills (a
  solid blend of their colors), gradients (a blend of their end colors), Center Across Selection (centered in its
  own cell), Justify/Distributed (left aligned and wrapped). Rotated text is placed approximately.
- (M4) Rich text (mixed formatting inside a cell) still keeps one format and is warned about; format shortcuts
  and buttons do nothing while a cell is being edited (Excel formats the selected characters).
- (M4) A format change fits at most 10,000 rows to their text (whole columns of a big sheet keep their heights).
- (M4) The toolbar buttons are words, not icons; the pointer doesn't change while the format painter is armed.
- (M3) **Nothing of M3 was seen on screen** (File menu, dialogs, close prompt, drop, recovery offer, progress in the
  status bar): the logic is tested in `GridModel` and `sg-io`, the NSH wiring isn't. M3 list in `onscreen-checks.md`.
- (M3 pass) **Saving needs a copy of the workbook** while it writes (that is what lets input go on): the 50.6 MB
  file is 700 MB open and peaks at 1.5 GB while saving. A copy-on-write store would avoid it; not worth it yet.
- (M3 pass) Small files save in 50–110 ms, of which our work is 10–15 ms; the rest is creating, flushing
  (`sync_all`) and renaming the file, and varies with the disk. Saving runs on a worker, so no one waits for it.
  Small files open in
  10–50 ms (our reader starts threads and runs IronCalc's importer twice: 3–11 ms vs IronCalc's 1–8 ms).
- (M3 pass) An AutoRecover copy is built in memory (the 212 MB picture workbook: 212 MB for a moment every 10
  minutes while it has unsaved changes). Could stream into the recovery folder instead.
- (M3 pass) Saving as CSV still writes the text while the engine is out (input waits): fine for normal sheets, long
  for millions of cells.
- (M3 pass) Our reader and writer use IronCalc's public `Workbook` types: on an IronCalc upgrade, run
  `compare_read` and `compare_write` (sg-calc examples) on the real and generated files.
- (M3 pass) The 1M-cell file peaks at 1.35× its memory once open while opening (103 vs 76 MB; the 50.6 MB file 1.03×):
  row blocks in flight weigh more next to a small workbook.
- (M3) A table whose header cell is edited may be repaired by Excel (the table part keeps the old column name).
  (Kept parts move with inserted and deleted rows and columns since M6.)

- (M3) Links to other workbooks are kept in the file, but our engine can't read the linked files: such formulas
  show IronCalc's error until M-later; Excel still has the link and its cached values.

- (M3) Lost on save, with a warning before saving: PivotTables, slicers/timelines, data
  connections, macros, chart sheets, macro/dialog sheets, pictures in cells/data types, mixed formatting inside a
  cell, outlines (grouped rows/columns), the 1904 date system, workbook structure
  protection, custom document properties, custom XML.
- (M3) Lost without a warning (view settings, not content): zoom, page-layout view, the selected cells, which sheet
  tab was active (IronCalc marks the first visible one), window size, document title/subject in File > Info, the
  thumbnail.
- (M3) Only .xlsx and CSV/TXT/TSV: no .xls, .xlsm, .xlsb, .ods. The open dialog offers .xlsx and .csv.
- (M3) Opening replaces the workbook in this window (after the save prompt); Excel opens another window.
- (M3) Saving as CSV writes the sheet showing.
- (M3) CSV: values are typed as Excel en-US would (IronCalc's `en` locale); a CSV is written from A1 (Excel starts at
  the used range's corner, dropping blank leading rows and columns); the delimiter comes from the first 20 lines.
- (M3) Ctrl+S while editing a cell commits the edit, then saves (Excel ignores Ctrl+S in Edit mode). Picked as the
  friendlier one; easy to switch.
- (M3) Dropping several workbooks opens the first only (pictures are all inserted, M9).
- (M2) Ctrl+Enter fills at most 100,000 cells (0.6 s on the UI thread: IronCalc re-parses the formula for each
  cell); a bigger selection fills only the active cell and says so. Fix: shift references ourselves from one parse,
  or do the shifting on the worker thread.
- (M2) Typing on the grid with an input method (Chinese, Japanese, Korean IME): `on_key_char` skips compositions,
  so the first composed character doesn't start editing. Press F2 first. Not verified on screen.
- (M2) Clicking a row or column header while pointing in a formula commits the formula instead of inserting
  `2:2` / `B:B`; Ctrl+arrows and Page Up/Down don't point (plain and Shift+arrows do). Other sheets' references
  aren't outlined (one sheet until M5).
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
  #15). Fine for normal sheets; to fix with a column iterator in `sg-calc` or by moving it off-thread.
- Resizing more than 1,000 selected whole columns/rows at once (e.g. select all, then drag) resizes only the dragged
  one. Excel changes the sheet's default size there; not done in M4 (formatting all columns uses the sheet's column
  formats, sizes don't).
- Freezing panes always freezes from row 1 / column A: if the view is scrolled when you freeze, Excel keeps the
  scrolled-off rows hidden; we show them in the frozen pane. With A1 active, Freeze Panes shows a hint instead of
  Excel's split-in-the-middle.
- Text overflow only comes from cells on screen: a long text in a column scrolled off to the left doesn't spill in.
- Gridlines under overflowing text are hidden even inside a selection (Excel too, mostly; cosmetic).
- Drag auto-scroll when the pointer leaves the window: we treat a leave as "past the nearest edge"; letting go
  outside the window ends it through `on_pan_end` (verified on the status bar, not outside the window: the testing
  tool won't move the pointer over the desktop).
- After undoing a size change, IronCalc keeps the old default size as a custom one (`engine-gaps.md` #16).
- Memory: 1.18 GB for the 1,000,000 × 10 benchmark sheet filled cell by cell, all IronCalc storage (`engine-gaps.md` #14). A 1,000,000-cell file opened takes 63 MB; 11.3M cells, 675 MB (M3 Measurements).
- No headless UI test file (`*.test.tsx`) yet: the grid's and editor's behaviour is tested in `GridModel` without
  NSH; the NSH wiring (focus, key bindings, text boxes, pointer events) was checked on screen by Claude on
  2026-12-19. All four bugs found were in that wiring, so an NSH-level test of it is worth adding (M3 or later).
- `nsh run` (NSH's hot-restart dev host) not tried yet; `cargo run -p sg-app` works.
- Cold start was measured from `main` to the first frame callback, plus launch-to-exit with hyperfine. A true
  first-boot cold start (empty file cache) wasn't measured.
## Measurements
| Date | What | Result |
|---|---|---|
| 2026-12-18 | Clean build, dev, MSVC link.exe (shared target dir, first build) | 391 s |
| 2026-12-19 | Clean build, dev, link.exe / rust-lld | 435 s / 401 s |
| 2026-12-19 | Clean build, dev-release, link.exe / rust-lld | 307 s / 298 s |
| 2026-12-19 | Incremental dev after editing sg-app / sg-calc, link.exe | 4.7 s / 4.4 s |
| 2026-12-19 | Incremental dev after editing sg-app / sg-calc, rust-lld | 3.9 s / 3.7 s |
| 2026-12-19 | Incremental dev-release after editing sg-app / sg-calc, link.exe | 5.2 s / 4.5 s |
| 2026-12-19 | Incremental dev-release after editing sg-app / sg-calc, rust-lld | 3.7 s / 3.1 s |
| 2026-12-18 | First `nsh test` (builds crate + headless runner) | 7 min 47 s + 7 min 17 s |
| 2026-12-19 | Cold start to first frame, dev-release (target < 500 ms), 12 runs | median 177 ms (162–229) |
| 2026-12-19 | Launch to exit incl. first frame and quit, hyperfine, dev-release | 234 ms ± 3 |
| 2026-12-18 | Cold start to first frame, dev build, 1 run | 304 ms |
| 2026-12-19 | sg-app.exe size, dev-release (no LTO) | 23.9 MB |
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
| 2026-12-19 | M3 open a 1,000,000-cell .xlsx (100,000 × 10, 4.8 MB; numbers, texts, 250,000 formulas), dev-release (target: report memory) | open 1.35–2.4 s; memory once open 63 MB private (peak 142–242 MB while loading) |
| 2026-12-19 | Same file: recalculate / export (IronCalc) / merge kept parts and write | 0.25 / 1.3–2.0 / 0.27 s |
| 2026-12-19 | M3 open a 50.6 MB .xlsx (940,000 × 12 = 11.3M cells), dev-release (target: UI responsive, shows progress) | 16.2–28 s on a worker (UI responsive by design: input waits only for the open itself, status bar shows progress); of which reading what to keep 0.9 s (4.2 s before skipping cells by text search); memory once open 675 MB, peak 1.8 GB |
| 2026-12-19 | Same file: recalculate / export (IronCalc) / merge and write | 2.9–3.7 / 14.9–22 / 2.6–3.3 s (14.3 s at deflate level 6, 5.2 s at level 1 but 95 MB) |
| 2026-12-19 | Cold start to first frame, dev-release, M3 (target < 500 ms), 7 runs | median 240 ms (232–267) |
| 2026-12-19 | Scroll 1,000,000 × 10, 1200 × 707 pt view, dev-release, M3: frame gap mean / grid code mean, p95 | wheel 16.7 / 1.06, 1.48; fast 16.8 / 2.86, 3.60; jumps 16.7 / 1.96, 5.00 ms |
| 2026-12-19 | M3 recalc: 10,000 dependents (engine / through the grid model) | median 3.3 / 2.4 ms (target 100 ms) |
| 2026-12-19 | Owner's 212 MB workbook (26,542 cells, 1,563 pictures): open / save / memory once open | 0.38 s / 0.64 s (6.7 s before storing pictures undeflated) / 215 MB |
| 2026-12-19 | Owner's 13 small workbooks (9–389 KB): open / save each | ≤ 0.05 s / ≤ 0.05 s |
| 2026-12-19 | M3 pass, 50.6 MB file (11.3M cells), dev-release, `measure-open.ps1`: open (target < 5 s) | 2.14–3.09 s (IronCalc's importer 16.7–18.7 s) |
| 2026-12-19 | Same: peak memory while opening / memory once open (target < 1.5×) | 718–738 MB / 693–700 MB = 1.03–1.07× (was 1.8 GB peak) |
| 2026-12-19 | Same: save — input waits (snapshot, target < 1 s) / writing after / total (target < 5 s) | 0.42–0.82 s / 1.34–1.93 s / 1.8–2.6 s (IronCalc's exporter 15–22 s); 48.8 MB file; peak 1.5 GB while saving |
| 2026-12-19 | M3 pass, 1M-cell file (4.8 MB): open / peak while opening / input waits / write | 0.19–0.31 s / 1.35–1.38× (103–107 vs 76 MB) / 0.04–0.07 s / 0.13–0.26 s |
| 2026-12-19 | M3 pass, owner's 212 MB picture workbook: open / memory once open / peak incl. save / save | 0.21–0.26 s / 6 MB private (215 MB before) / 17 MB / 0.3–1.8 s |
| 2026-12-19 | M3 pass, owner's 13 small workbooks: open / save (our work in the save) | 10–50 ms / 50–110 ms (10–15 ms; the rest is the file flush and rename) |
| 2026-12-19 | M3 pass: Excel cell-by-cell compare of the 50.6 MB file (`excel-compare.ps1`, row blocks) | 11,280,000 cells, same; 457 s |
| 2026-12-19 | Cold start to first frame, dev-release, after the M3 pass vs before it, alternating, 7 runs each | median 272 ms vs 266 ms (target < 500 ms) |
| 2026-12-19 | M2 recalc, 10,000 dependents, after the M3 pass | median 4.4 ms (target 100 ms) |
| 2026-12-19 | M3 pass, `sg-app.exe big-50mb.xlsx`: launch to the title showing the file, 5 runs (target < 5 s) | 2.99–3.31 s, peak 776–787 MB |
| 2026-12-19 | M3 pass, while `sg-app` has the file open: write-open / read-open / Excel | refused / allowed / opens read-only |
| 2026-12-19 | M4 scroll 1,000,000 × 10, every cell formatted (`--bench-formatted`), 1200 × 638 pt view, dev-release: frame gap mean / grid code mean, p95 (target 60 fps, grid < 16, ideally < 4 ms) | wheel 16.8 / 1.34, 1.88; fast 16.7 / 3.10, 3.83; jumps 16.7 / 2.07, 3.83 ms (before the measuring fix: fast 20.1 / 7.90 ms) |
| 2026-12-19 | Same, plain cells (M4 build) | wheel 16.8 / 1.11; fast 16.7 / 2.79; jumps 16.7 / 2.25 ms |
| 2026-12-19 | Same formatted, 1918 × 990 pt view, first build | wheel 16.8 / 1.72; fast 20.4 / 4.16; jumps 20.0 / 3.34 ms (about 50 fps: missed) |
| 2026-12-19 | Same after sharing clips (one per column, not one per cut-off text: 150 → 7 Direct2D layers a frame), 1918 × 990 / 1200 × 638, 2 runs each | every phase 16.7 ms (60 fps) in both sizes; grid mean wheel 1.1–1.6, fast 3.0–4.5, jumps 1.9–3.1 ms |
| 2026-12-19 | M4 frame parts, 200,000 × 10 (`formatted_frame_cost`, measuring injected): display / style index per cell, scene per frame | plain 771 ns / 30 ns / 0.37 ms; formatted 1.01 µs / 20 ns / 0.53 ms |
| 2026-12-19 | M4, 50.6 MB file (11.3M cells), `measure-open.ps1`, 2 runs: open (target < 5 s) / peak while opening | 1.89–2.10 s / 1.03× (721–736 vs 699–712 MB) |
| 2026-12-19 | Same: save — input waits (target < 1 s) / writing after | 0.64–0.67 s / 1.51–1.61 s; 48.8 MB file |
| 2026-12-19 | M4, 1M-cell file: open / peak while opening / input waits / write | 0.21–0.23 s / 1.39–1.42× / 0.05 s / 0.22 s |
| 2026-12-19 | M4, owner's 212 MB picture workbook / 13 small workbooks: open | 0.38 s / 0.02–0.09 s (each, `open_file`) |
| 2026-12-19 | Cold start to first frame, dev-release, M4 (target < 500 ms), 7 runs | median 260 ms (251–368) |
| 2026-12-19 | M4 recalc, 10,000 dependents: engine / through the grid model (target 100 ms) | median 5.1 / 2.2 ms |
| 2026-12-19 | M4 Excel cell-by-cell compare (`excel-compare.ps1`) of copies saved by the M4 build | all 14 real files (incl. the 212 MB picture workbook), the 1M-cell file and the 50.6 MB file (11,280,000 cells): same; `excel-check.ps1`: all 16 open without repair |
| 2026-12-19 | M5 copy of 1,000,000 formatted cells (250,000 × 4, `clipboard_cost`), dev-release: UI thread (target < 200 ms) / clipboard formats on a worker | 118–208 ms / 1.4 s (text 9 MB, HTML 56 MB, XML Spreadsheet 77 MB; 3.8 s before streaming the text and building the three side by side) |
| 2026-12-19 | M5 paste of those 1,000,000 cells inside the app: UI thread / paste and recalculation on the worker / undo on the worker | 0.9 ms / 134 ms / 90 ms (156 ms on the UI thread before edits moved to the worker) |
| 2026-12-19 | M5 paste of 1,000,000 cells from another program (text): read on a worker / UI thread / paste and recalculation on the worker | 153 ms / 0.35 ms / 1.6 s (2.9 s on the UI thread before); reading them as XML Spreadsheet 2.2 s on a worker |
| 2026-12-19 | M5 whole column of 250,000 cells: Ctrl+C / Ctrl+V on the UI thread; Ctrl+R over 250,000 × 2 | 50 ms / 0.6 ms / 0.7 ms on the UI thread (the rest on the worker) |
| 2026-12-19 | M5 IronCalc typing per 100,000 cells: `1250` / `Item 5` / `25%` / `1,250.00` / `$3.75` / `1/31/2026` | 60 / 87 / 143 / 177 / 169 / 175 ms |
| 2026-12-19 | Cold start to first frame, dev-release, M5 (target < 500 ms), 7 runs | median 219 ms (185–269) |
| 2026-12-19 | M5 scroll 1,000,000 × 10 formatted, 1200 × 538 pt view: frame gap mean / grid code mean, p95 | wheel 16.8 / 1.11, 1.49; fast 16.7 / 2.65, 3.25; jumps 17.1 / 2.09, 3.31 ms |
| 2026-12-19 | M5 recalc, 10,000 dependents: engine / through the grid model (target 100 ms) | median 2.4 / 2.3 ms |
| 2026-12-19 | M5, 50.6 MB file, `measure-open.ps1`: open (target < 5 s) / peak while opening / input waits while saving (target < 1 s) / writing after | 1.99 s / 1.03× / 0.72 s / 1.39 s |
| 2026-12-20 | M12, before / after in turn: cold start to first frame, dev-release, 10 runs each (target < 500 ms) | median 188 (179–198) / 184 ms (180–193) |
| 2026-12-20 | M12, before / after: scroll 1,000,000 × 10 formatted, 1200 × 600 pt view, 2 runs each: frame gap mean | 16.65–16.68 / 16.65–16.74 ms; one late frame (29 ms) in one run after, its grid code under 1.4 ms |
| 2026-12-20 | Same: grid code per frame, mean (target < 16, ideally < 4 ms) | wheel 0.94–0.95 / 0.94–0.96, fast 2.42 / 2.34–2.41, jumps 1.57–1.61 / 1.51–1.60 ms |
| 2026-12-20 | M12, before / after: picture workbook, 3 opens each: private memory / peak working set | 58–61 / 60–61 MB; 87–88 / 87–88 MB |

Build times are single runs on the owner's machine (one at a time, nothing else building); 315 crates in the lock file,
most from NSH. Clean builds are rare because dependencies are cached; incremental is what matters day to day.

M6 (dev-release; `structure_cost` in AGENTS.md):

| Date | What | Result |
|---|---|---|
| 2026-12-19 | Cold start to first frame, dev-release, after M6 (target < 500 ms), 10 runs | median 240 ms (187–273) |
| 2026-12-19 | M6 `structure_cost`, 1,000,000 rows × 4 formatted + 100,000 formulas: insert a row, UI thread / worker | 5.1 ms / 1.02 s |
| 2026-12-19 | M6 same sheet: undo the insert; delete a row; undo the delete (UI / worker) | 0.4 ms / 0.73 s; 5.0 ms / 0.87 s; 0.45 ms / 0.76 s |
| 2026-12-19 | M6 same sheet: insert a column (UI / worker); hide a row (UI) | 6.3 ms / 1.34 s; 85 µs |
| 2026-12-19 | M6 Find, worst case (match near the end, in formulas), UI / worker (was 3.7 s on the UI thread) | 4.3 ms / 3.70 s |
| 2026-12-19 | M6 add a sheet to that workbook; delete the big sheet; undo the delete (UI / worker) | 4.8 ms / 0.98 s; 5.7 ms / 0.70 s; 83 µs / 0.99 s |
| 2026-12-19 | M6 insert a row before the cell-count estimate (UI thread scanned the used range) | 56 ms → 5.1 ms |

M7 (dev-release; other programs were open, so compare with the M6 build measured in the same minutes, alternating):

| Date | What | Result |
|---|---|---|
| 2026-12-20 | Cold start to first frame (target < 500 ms), 10 runs each: M7 / M6 | median 314 ms (293–345) / 314 ms (279–343) |
| 2026-12-20 | Scroll 1,000,000 × 10 plain, 1200 × 600 pt view: frame gap mean, all runs and phases (target 60 fps) | 16.7–17.1 ms |
| 2026-12-20 | Same: grid code mean, median of 6 runs each (target < 16, ideally < 4 ms): M7 / M6 | wheel 1.18 / 1.24; fast 2.72 / 2.78; jumps 1.67 / 1.65 ms |
| 2026-12-20 | Same, every cell formatted, 1 run each: M7 / M6 | wheel 1.72 / 1.55; fast 4.81 / 4.33; jumps 2.94 / 3.30 ms; 60 fps |
| 2026-12-20 | Recalc, 10,000 dependents: engine / through the grid model (target 100 ms) | median 1.9 / 1.7 ms |
| 2026-12-20 | Ctrl+C of 1,000,000 cells / of a whole column, UI thread (target < 200 ms) | 93 / 39 ms |
| 2026-12-20 | Insert a row in 1,000,000 rows: UI thread / worker | 4.0 ms / 0.85 s |
| 2026-12-20 | 50 MB file: open (target < 5 s) / peak memory / input waits while saving (target < 1 s) / writing after | 1.57 s / 1.03× / 0.34 s / 1.21 s |
| 2026-12-20 | 1,000,000 rows x 10: list of a column's values / of a million different texts (worker) | 2.2 s / 2.5 s |
| 2026-12-20 | 100,000 rows, every other one filtered out (sheet of 1,000,000): filter, worker / longest on the UI thread / frame | 1.4 s / 22 ms / 0.6 ms |
| 2026-12-20 | Same: copy / clear / bold 50,000 separate rows, longest on the UI thread | 42 / 63 / 53 ms |
| 2026-12-20 | Same: delete 1,000 separate rows / undo (worker) | 2.5 s / 1.8 s |
| 2026-12-20 | M8 cold start to first frame, dev-release (target < 500 ms), 8 runs, on battery | median 222 ms (215–273) |
| 2026-12-20 | M8 scroll 1,000,000 × 10, dev-release, on battery: frame gap mean / grid code mean, p95 (target < 16 ms) | wheel 16.8 / 1.07, 1.47; fast 16.7 / 2.70, 3.98; jumps 16.7 / 1.58, 3.11 ms |
| 2026-12-20 | Same with conditional formats on every column (`--bench-rules`) | wheel 16.8 / 1.14, 2.06; fast 16.7 / 3.62, 4.84; jumps 16.7 / 2.10, 4.02 ms |
| 2026-12-20 | Same with formats on every cell as well, 3 runs | wheel 16.8 / 1.24, 2.25; fast 16.7 / 3.71, 4.91; jumps 16.8 / 2.45, 4.68 ms |
| 2026-12-20 | Sort 1,000,000 rows × 10 in the grid: longest on the UI thread / worker; its undo | 0.10 s (0.33 s right after an edit) / 1.2–2.6 s; 1 ms / 0.7–1.6 s |
| 2026-12-20 | Filter 1,000,000 rows / the list of a column of 1,000,000 different values | 0.2–1.5 s / 2.1–2.4 s on the worker, UI thread ≤ 24 ms |
| 2026-12-20 | Conditional formats over 1,000,000 × 10: top 10 / duplicates / scale / bar, first time | 41 / 71 / 42 / 42 ms |
| 2026-12-20 | M8 typing with 10,000 dependents (target < 100 ms) | median 2.3 ms (2.1–3.5) |
| 2026-12-20 | M8, after the four checks: scroll 1,000,000 × 10 at 1200 × 800, plain (3 runs) / with rules (4 runs): frame gap mean | 16.7 / 16.7–17.1 ms in every phase; jumping 25,000 rows per frame with rules paused once for 65 ms in 2 of the 4 runs |
| 2026-12-20 | Ctrl+Up over 50,000 hidden rows / Down one row in a filtered 1,000,000-row sheet | 9 ms / 22 µs |
| 2026-12-20 | M9 cold start to first frame, dev-release (target < 500 ms), 7 runs each, M8's build and M9's in turn | median 217 / 215 ms |
| 2026-12-20 | M9 the picture workbook (217.6 MB, 1,844 pictures), launch to its title, 3 runs, M8 / M9 | 704, 397, 392 / 427, 403, 400 ms |
| 2026-12-20 | Same, once open: private memory / highest working set, M8, then M9 | 53–56 / 79–80, then 57–59 / 85–86 MB |
| 2026-12-20 | Same, opened / written by `open_file`, M8, then M9 | 0.07–0.09 / 0.38–0.53, then 0.07–0.08 / 0.43–0.57 s |
| 2026-12-20 | M9 scrolling the picture workbook, 1200 × 600 pt view, 2 runs: frame gap mean / grid code mean | wheel 16.7–16.8 / 1.21–1.24, fast 16.7–17.0 / 2.26–2.28, jumps 16.6–16.7 / 0.42–0.43 ms; 3 late frames in all (27–61 ms) |
| 2026-12-20 | Same, highest private memory with pictures / without drawing them (`--bench-no-pictures`) | 145 / 60 MB |
| 2026-12-20 | M9 scroll 1,000,000 × 10 plain cells, 2 runs, M8 / M9: grid code mean (frame gap 16.7 ms in all) | wheel 1.15–1.19 / 1.10–1.24, fast 2.73–3.82 / 2.69–3.76, jumps 1.73–2.19 / 1.58–1.99 ms |
| 2026-12-20 | Same with a format on every cell, M8 / M9 | wheel 1.29–1.30 / 1.27–1.28, fast 2.91–3.03 / 2.91–2.95, jumps 1.94–2.40 / 1.89–1.99 ms |
| 2026-12-20 | M10 cold start to first frame, dev-release (target < 500 ms), 7 runs each, M9's build and M10's in turn | median 188 / 189 ms |
| 2026-12-20 | M10 launch to title, 3 runs, M9 / M10: the picture workbook | 338, 292, 272 / 289, 291, 293 ms |
| 2026-12-20 | Same: two charts over 100,000 points each (M10: 4 runs, the first start of a new exe took 796) | 304, 252, 255, 238 / 262, 286, 271 ms |
| 2026-12-20 | Same: 34 charts | 250, 230, 227 / 243, 231, 229 ms |
| 2026-12-20 | M10 once open, private memory / highest working set, M9, then M10: the picture workbook | 59–61 / 86, then 57–58 / 86–90 MB |
| 2026-12-20 | Same: two charts over 100,000 points each | 56–61 / 94–97, then 61–69 / 112–114 MB |
| 2026-12-20 | Same: 34 charts | 43–50 / 74, then 46–53 / 75 MB |
| 2026-12-20 | M10 scroll 1,000,000 × 10 plain cells, 1200 × 600 pt, 2 runs, M9 / M10: grid code mean (frame gap 16.7 ms in all) | wheel 0.74 / 0.74, fast 2.06–2.12 / 2.05–2.14, jumps 1.19–1.26 / 1.17–1.21 ms |
| 2026-12-20 | Same with a format on every cell | wheel 0.91–0.94 / 0.92–0.96, fast 2.39–2.43 / 2.37–2.39, jumps 1.52–1.54 / 1.55–1.56 ms |
| 2026-12-20 | Same, the picture workbook | wheel 0.89–0.92 / 0.93–1.01, fast 1.91–2.00 / 2.04–2.05, jumps 0.24–0.26 / 0.24–0.25 ms |
| 2026-12-20 | Same, wheel over two charts of 100,000 points / over 34 charts | 0.25 / 0.27–0.28 and 0.09–0.10 / 0.12–0.13 ms; no late frames |
| 2026-12-20 | M10 opened / input waits / written by `open_file`, M9, then M10: the picture workbook | 0.05–0.06 / 0.00 / 0.28–0.36, then 0.06–0.07 / 0.00 / 0.27–0.28 s |
| 2026-12-20 | Same, the 50.6 MB file | 1.48–1.54 / 0.32–0.34 / 1.09–1.10, then 1.48–1.54 / 0.30–0.33 / 1.08–1.14 s |
| 2026-12-20 | Same, two charts over 100,000 points each | 0.04–0.05 / 0.01 / 0.05, then 0.05 / 0.01 / 0.07 s |
| 2026-12-20 | M11 cold start to first frame, dev-release (target < 500 ms), 7 runs each, M10's build and M11's in turn | median 185 / 184 ms |
| 2026-12-20 | M11 scroll 1,000,000 × 10 formatted cells, 1200 × 600 pt, 2 runs, M10 / M11 at 100%: grid code mean (frame gap 16.7 ms in all) | wheel 0.81–1.32 / 0.81–1.29, fast 2.30–3.43 / 2.26–3.27, jumps 1.46–2.06 / 1.48–1.98 ms |
| 2026-12-20 | Same, M11 at 50% (four times the cells): frame gap mean / grid code mean | 16.7–16.9 / wheel 1.55–2.05, fast 3.34–4.79, jumps 2.90–3.90 ms; 3 late frames (25–26 ms) in one of the 2 runs |
| 2026-12-20 | Same, M11 at 200% | 16.6–16.7 / wheel 0.78–0.85, fast 1.69–1.72, jumps 1.02–1.03 ms |
| 2026-12-20 | M11 opened / input waits / written by `open_file`, 2 runs, M10, then M11: 1M cells | 0.15–0.16 / 0.04 / 0.23–0.48, then 0.16 / 0.03–0.05 / 0.19–0.20 s |
| 2026-12-20 | Same: 50.6 MB, 11.3M cells | 1.69–2.58 / 0.40–0.50 / 1.58–2.27, then 2.26–2.69 / 0.41–0.51 / 1.58–2.51 s |
| 2026-12-20 | Same: the picture workbook (212 MB) | 0.09–0.30 / 0.00 / 0.30–0.49, then 0.09–0.10 / 0.00 / 0.31–0.35 s |
| 2026-12-20 | M11 picture workbook once open, private memory / highest working set, 1 run, M10, then M11 | 62 / 90, then 70 / 92 MB |
| 2026-12-20 | M11 PDF: the picture workbook, 172 pages with its pictures (23 MB) / Workbook A, 13 pages (0.5 MB) | 8.0 / 0.09 s, on workers |

## Decisions made without the owner

- (M12) Message boxes lie in the app's window, not in a window of their own; keys work as in Windows' boxes.
- (M12) The destructive red in dark mode is a little lighter than Supabase's, to read under the pointer too.

- (M10) Titles, legend and data are edited in one window with two pages; Excel edits titles on the chart itself.
- (M10) In dark mode a chart's white, black and grey parts turn with the app; colors chosen for series stay.
- (M10) Alt+F1 and the Insert tab make Excel's default chart: 360 × 216 pt, in the middle of the window, moving and sizing
  with its cells. New charts get no style and color parts; Excel opens and edits them without.
- (M9) Several pictures inserted at once lie 16 px apart, as pasted ones do (Excel: 15.75).
- (M9) In dark mode, a dark font color on a cell without a fill is lightened on screen until it reads (contrast 4.5); the
  file keeps its color. Excel keeps its cells white instead.
- (M9) Decoded pictures out of view take at most 96 MB here and 128 MB in NSH's cache.
- (M8) A check that has to calculate runs on the worker when calculating takes 30 ms or more; input waits, and if the entry is
  refused, what was typed after it is dropped.
- (M8) "No" to "extend Data Validation to these cells?" opens an empty window.
- (M8) A click outside a question leaves it open, as in Excel; Escape is Cancel.
- (M8) A typed time gets Excel's format only in a General cell, or in one that shows only a date.
- (M7) We draw the title bar (Save, Undo, Redo and the name), as Excel does; Windows draws the window buttons.
- (M7) A small piece of unsafe code (`alt_key.rs`) for Alt and menu letters, the only one in the workspace.
- (M7) One row of buttons per tab, close to Excel's Simplified Ribbon, with the classic ribbon's group names.
- (M7) Excel's key tips where Excel has the command; folded groups use Z and a letter (ZF for Font, ZG for Editing).
- (M7) `SG_APPEARANCE=light` or `dark` shows either look without changing Windows' setting (for checks).
- (M6) Deleting a sheet can be undone (Ctrl+Z), unlike Excel; the warning says so. Empty sheets go without a warning,
  as in Excel.
- (M6) Sheet ids are never reused after a delete (Excel does the same in practice), so kept parts can't be confused.
- (M6) The + button adds the new sheet after the active one, like Excel's; Shift+F11 and the menu's Insert Sheet add
  it before, like Excel's.
- (M6) Each sheet remembers its own selection and scroll by name for this session (Excel also saves them in the
  file; we don't yet).
- (M6) Replace forces "Look in: Formulas", as Excel's Replace tab only offers formulas.
- (M6) Ctrl+Plus / Ctrl+Minus on a part of a row or column shows a small menu (Entire row / Entire column) instead of
  Excel's Insert/Delete dialog; whole rows or columns selected insert or delete at once.
- (M6) Big structure edits and searches go to the worker (as M5's big pastes); see Known gaps for what that costs.
- (M4 on-screen check) Automatic text and border colors follow the appearance on plain cells (light in dark mode)
  but stay dark on a fill, so they read on yellow. A font color equal to the workbook's default counts as automatic.
- (M4 on-screen check) A number format change widens columns of default width to show the selection's numbers, as
  Excel does, in the same undo step (at most 256 columns and 10,000 cells looked at, so a whole-column
  format stays fast). Columns sized by hand keep their width and show ####.
- Pure-Rust NSH app (no TSX/QuickJS): fits "Rust with an NSH UI", no JS VM at startup.
- `sg-calc` wraps IronCalc's `Model`, not `UserModel`: our own `Command`s own undo (AGENTS.md rule), and `UserModel`
  recalculates after every edit. Revisit in M2.
- Rows/columns are 1-based everywhere, like Excel and IronCalc.
- `sg-core` depends on `sg-calc`; `sg-io` goes through `sg-calc` for xlsx (only `sg-calc` imports IronCalc).
- Default locale `en`, timezone `UTC` for new workbooks until there are settings (IronCalc requires both).
- Release builds use the Windows GUI subsystem; dev builds keep a console for logs.
- App id `dev.selegrid.app` (Windows taskbar grouping).
- (M1) Grid look follows Excel 365 defaults: Calibri 11, 64 × 20 px cells, green selection border, header
  highlight for selected rows/columns, frozen-pane lines.
- (M1) Home and Ctrl+Home go to the first unfrozen column / cell, as Excel does with frozen panes.
- (M1) Clicking a column header puts the active cell in the first row shown; a row header, the first column shown.
- (M1) Double-click autofit leaves empty columns as they are.
- (M1) Wheel: 3 rows per notch; Shift+wheel scrolls sideways; touchpads scroll by their points.
- (M1) Freeze Panes is a toolbar button (no ribbon yet); Alt+W,F,F isn't wired.
- (M1) Interaction logic lives in `sg-app/src/model.rs` (plain Rust, tested) rather than sg-core: it needs the
  view's geometry and text measurement; selection/navigation/commands themselves are in sg-core.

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

- (M3) **Keeping what IronCalc drops**: our own splicing of the original file's XML and parts (`sg-io/keep.rs`),
  not `umya-spreadsheet` (a second full xlsx model, heavy, and it rewrites what it keeps). This was
  `architecture.md`'s fallback; it needs no new crate (zip and quick-xml come with IronCalc).
- (M3) Before a save that loses something, one warning per file listing it (Save Anyway / Cancel), like Excel's
  compatibility checker; CSV gets Excel's "possible data loss" warning once per workbook.
- (M3) CSV keeps the file's encoding and delimiter; a new CSV is UTF-8 with a byte-order mark and commas (Excel's
  "CSV UTF-8"). Excel names a CSV's sheet after the file; so do we.
- (M3) Formulas read from a file keep their saved values; recalculated on open only when the file asks
  (`fullCalcOnLoad`, written by programs that save formulas without values), else at the first edit.
- (M3) AutoRecover: every 10 minutes (Excel's default) while there are unsaved changes, at a pause in typing; in
  `%LOCALAPPDATA%\Selegrid\Recovery`. A recovered workbook opens unsaved under its name; Save asks where.
  Recent files: 10, in `%APPDATA%\Selegrid\recent.txt`.
- (M12) The window's place: NSH's storage in `%APPDATA%\Selegrid\storage.json` (`AppOptions::data_dir`).
- (M3) Opening replaces the workbook in the window (one window for now). The File menu is a native popup menu
  (no Backstage until the ribbon, M7).
- (M3 pass) Saved files are deflated at level 6 (Excel's size; the 50.6 MB file saves as 48.8 MB), on every core.
- (M3 pass) **An opened .xlsx stays open, read-shared, while its workbook is open**, as Excel does: other programs
  can read it and replace it, not write to it (Excel opens it read-only). Saving copies the kept parts from it. A
  file someone has open for writing is opened anyway, with its parts in memory.
- (M3 pass) The status bar's "Opening x (n%)" counts the whole open now (reading the file is the first 5%).
- (M3 pass, owner asked Claude to decide) **Saves keep flushing the file to disk** (`sync_all`) before it replaces the
  old one. It costs 5–60 ms on small files, on a worker thread (input never waits for it); without it a power cut
  or crash right after saving can leave an empty or broken file in place of the old one, which breaks the rule that
  saving never loses content. Excel flushes too.

- (M4) **Our own style model** instead of IronCalc's styles (`architecture.md` "Formatting"): IronCalc's model
  can't hold half the formats in the owner's files. It lives in `sg-calc` (the only crate touching IronCalc) and
  needed no new crate.
- (M4) Toggle buttons (B, I, U, S, Wrap, alignment) follow the active cell, as Excel's. Center/Left/Right on a cell
  that already has it goes back to General. Merge & Center on a merged cell unmerges.
- (M4) Typing a line break (Alt+Enter) turns Wrap Text on, and rows without a height of their own fit their text
  after typing and after font, wrap, style and painter changes, as Excel's auto height; this is part of the same undo
  step. The format painter fills a single-cell target with the copied block's size, as Excel does.
- (M4) "$" applies Accounting (Excel's button), Ctrl+Shift+$ Currency with two decimals; Ctrl+Shift+! is
  `#,##0.00`. Ctrl+Shift+& / _ add and remove the outline border.
- (M4) Format buttons and shortcuts go through the input queue (they wait for a running recalculation, like typing)
  and do nothing while a cell is edited.
- (M4) The toolbar is a strip of word buttons and native drop-down menus until the ribbon (M7).
- (M5) **New dependency `clipboard-win`** (sg-app, Windows only): NSH can't write Excel's `XML Spreadsheet` (how
  formulas travel) or read HTML; the crate is small, maintained and keeps the unsafe Win32 calls out of our code.
- (M5) **Edits over 50,000 cells run on the recalculation worker** (with their undo and redo), input waiting meanwhile
  as for a long recalculation: the alternative was freezing the UI for up to 3 s per 1,000,000 cells.
- (M5) Excel's copy mode: Ctrl+V keeps the ants for another paste, Enter pastes once and ends it, Escape, typing or
  another edit ends it; a cut pastes once. Paste Special on a cut is refused with a message (Excel greys it out).
- (M5) A paste prefers our own copy while the clipboard still holds it (sequence number), else reads the clipboard:
  XML Spreadsheet (formulas), then HTML, then text. Text in our HTML that would read as a number gets Excel's `@`
  format, so "007" stays "007" in Excel.
- (M5) Ctrl+Alt+V opens a menu at the pointer with the common Paste Special choices (no dialog until M7's ribbon).
- (M5) The fill handle answers within 4 pt of the selection's corner; Ctrl while dragging turns one number into a
  series and anything else into copies, as in Excel.
## Open questions for the owner
(none)

Earlier answers (2026-12-19):
1. Real files: the owner gave `<owner's workbooks folder>` (copy, never edit in place). Done above.
2. Big files: **"Performance is important."** So the slow big-file open/save is not accepted as is: a performance
   pass on files comes next (prompt in `.agents/prompts/m3-performance.md`), before M4.
3. Opening while a file is open: no answer, so the recommendation stands (replace it in the same window).

The owner hasn't done the on-screen checks; Claude did them on 2026-12-19. The lines left unticked in
`onscreen-checks.md` (smoothness, touchpad, IME and non-ASCII typing, a few untried
corners) are the owner's when convenient.

## Decisions made with the owner
- (M14, 2026-12-21) **Automatic updates, before M13.** The repository goes public and its GitHub releases serve the
  updates; the signing key stays on the owner's laptop (`%USERPROFILE%\.selegrid\keys`, to back up in a password
  manager). Updates download by themselves and go in on quitting; a "Restart to update" button in the title bar (as VS
  Code's), and File > Account (as Excel's) with Check for Updates and "Install updates automatically". No button that is
  always there.
- (M12, 2026-12-21) **The window reopens where it was left**, maximized the first time, as Excel does.
- (M12, 2026-12-21) **Ribbon groups get a vertical line between them**, as Excel's, instead of frames or panels, with one
  spacing scale: 2 px between buttons, 8 from a group's line. Costs width: Number folds in the default 1200 px window.
- (M12, 2026-12-21) **Ribbon groups get a border instead of a background**, and a gap under them. Replaces the soft panels below.
- (After M11, 2026-12-20) **New look**: Fluent icons instead of our own drawings, soft panels for the ribbon's groups instead of
  lines or outlined boxes, and Supabase's colors (not its layout, name, logo or fonts) in dark and light mode.
- (M1) **Use the latest NSH.** Upgraded CLI and crates 0.9.0 → 0.10.1 on 2026-12-19 (`scoop update nsh`, pins
  `=0.10.1`). Each milestone starts by checking for a newer release; steps in `nsh-notes.md` ("Version").
- (Start of M1, recommended answers applied because the owner gave none.) Keep wrapping IronCalc's `Model`, not
  `UserModel`: our `Command`s own undo. Keep the app id `dev.selegrid.app`.
- Repository: private, `github.com/ultrafastwork/selegrid`, remote `origin` over SSH. Push at the end of
  each milestone (part of the `milestone-checkpoint` skill).
- `crates/sg-app/target` (4 GB, made by `nsh test`) was deleted on request; `nsh test` rebuilds it (~15 min).

## Next step
1. M13 (Nothing lost on saving) from `roadmap.md`, when the owner says to start. M14 (automatic updates) is built (above).
2. Apply the owner's notes, if any, from the on-screen checks.
3. Check for a newer NSH and IronCalc ("Version" in `nsh-notes.md`); with a newer NSH, recheck the workarounds
   (`Grid::show_menu`, `alt_key.rs`, the missing text field in dialogs, `message.rs`, `menu_paint.rs`); with a newer IronCalc, typed times and `SHEET`.
