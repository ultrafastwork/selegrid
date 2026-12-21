# On-screen checks

What only a person can check, per milestone. Run the app with `cargo run -p fs-app` (or the `dev-release` build in
`D:\cargo-target\dev-release\fs-app.exe`). Tick a line when it behaves as described; write down anything that
doesn't, with what you saw. The owner's results go into `progress.md`.

Status (2026-12-19): Claude went through M0, M1 and M2 with the computer-use tools on the `dev-release` build and
fixed what broke (listed in `progress.md`, "On-screen check by Claude"). `[x]` = Claude saw it work; `[ ]` = still
for the owner, with a note on what is left. The owner hasn't checked anything yet.

What the tools can't judge, so the owner still checks: smoothness, touchpads, IME and non-ASCII typing (the tool types those through the clipboard, and paste comes later).

## M0 — Skeleton

- [x] The app opens a window of about 1200 × 800 within half a second, with no console errors (dev build shows logs).
      (First frame 196 ms in the debug build.)
- [x] The window can be moved, resized, minimized, maximized, and closed with the X and with Alt+F4.
- [x] Switching Windows between light and dark mode recolors the window. (Seen in M11.)
- [x] The taskbar shows one FastSpreadsheet button (app id `dev.fastspreadsheet.app`). (One process, one window;
      the title was empty until the 2026-12-19 fix.)

(M0's engine-check text `=SUM(2, 40) = 42` was replaced by the grid in M1; M2's check of formulas covers it.)

## M1 — Grid

- [x] The grid looks like Excel's: Calibri 11, column letters and row numbers, light gridlines, A1 with a green
      border, the toolbar's Freeze Panes button and the status bar. (Checked in dark mode.)
- [ ] Wheel scrolls three rows per notch; Shift+wheel scrolls sideways; a touchpad scrolls smoothly both ways.
      (Claude, M11: a notch scrolled nine rows, now three. Touchpads are for the owner.)
- [x] Click selects a cell; drag selects a block (status/name box shows "3R x 2C" while dragging); dragging past
      any edge, or out of the window, keeps scrolling that way until you come back or let go. (Was broken; fixed.
      Owner: try letting go outside the window while it scrolls, which the tool can't do.)
- [x] Shift+click extends; Ctrl+click adds more blocks; clicking a column or row header selects it, dragging over
      headers selects several, Shift/Ctrl work on headers too; the corner box selects everything.
      (Shift/Ctrl on headers seen 2026-12-19 after M6.)
- [x] Keys: arrows, Shift+arrows, Ctrl+arrows (jumps to the data edge), Page Up/Down, Alt+Page Up/Down, Home,
      Ctrl+Home, Ctrl+End, End then an arrow ("End Mode" in the status bar), Ctrl+A (region, then all),
      Shift+Space (rows), Ctrl+Space (columns).
- [x] Dragging a column header's right edge shows a guide line and resizes on release; same for row edges;
      with several whole columns selected, resizing one resizes all of them. (All seen 2026-12-19 after M6.)
- [x] Double-clicking a column edge fits the column to its widest text (type a long text in M2 to try it).
- [x] Ctrl+Z / Ctrl+Y undo and redo size changes and freezing. (Freezing seen 2026-12-19 after M6.)
- [x] Freeze Panes freezes rows above and columns left of the active cell (thin lines); scrolling keeps them in
      place; the button turns into Unfreeze Panes.
- [ ] Scrolling looks smooth (the scroll benchmark measures 60 fps; your eyes are the real check).
- [x] Alt still opens nothing odd, and Alt+F4 still closes the window (the grid doesn't swallow it).
      (A lone Alt, then a letter: Windows takes that one letter for its menu mode, as Excel's Alt starts key tips;
      typing works normally after.)

## M2 — Editing and formulas

Basic typing
- [x] Click a cell and type `hello`: the text appears in the cell (in a box over it) and in the formula bar; the
      status bar says "Enter". Enter stores it and moves down; Tab moves right; Shift+Enter up; Shift+Tab left.
      (Enter left the grid stuck at first; fixed.)
- [x] Type a few cells with Tab, then Enter: the next row starts back in the column where you started.
- [x] Select a block (say B2:C4) and keep pressing Enter: the active cell walks down each column inside the
      block, then wraps to the next column; Tab walks across rows. (Enter seen 2026-12-19; Tab model-tested.)
- [x] Escape while typing throws the text away and the cell keeps what it had.
- [x] Typing a long text makes the box grow to the right; Alt+Enter starts a second line (the box grows down).
      (Stored, such a cell shows on one line, as Excel's with Wrap Text off; it was blank before the fix.)
- [x] Space on a selected cell starts typing with a space.

Editing what's there
- [x] F2 on a filled cell edits it with the caret at the end ("Edit" in the status bar); arrows move the caret;
      F2 again switches to "Enter", where arrows store and move.
- [x] Double-clicking a cell edits it.
- [x] Clicking in the formula bar edits the active cell there, caret where you clicked; Enter stores it.
      The ✓ button stores without moving, ✗ cancels. (The bar now stays one line high, as Excel's.)
- [x] Backspace on a cell starts editing it from empty; Delete clears every filled cell of the selection
      (Ctrl+Z brings them back).

Formulas
- [x] `=1+2` shows 3; the formula bar shows `=1+2` while the cell is selected.
- [x] Error values: `=1/0` → #DIV/0!, `=NOSUCH(1)` → #NAME?, `=SQRT(-1)` → #NUM!, `=1+"a"` → #VALUE!,
      `=INDEX(B1:B2,5)` → #REF!.
- [x] Put 10 in A1 and `=A1*2` in B1; change A1 to 20: B1 shows 40 straight away.
- [x] `=1+` then Enter: a dialog "There's a problem with this formula." appears; after OK you are still editing.
- [x] `=SUM(1,2` then Enter stores `=SUM(1,2)` (parenthesis closed) and shows 3.

Pointing and references
- [x] Type `=` then click B3: `=B3` appears, B3 gets a colored outline, the status bar says "Point". Drag from B3
      to C5: it becomes `=B3:C5`. The selection itself doesn't move.
- [x] Type `=` then press Up and Shift+Right: the reference follows the arrows.
- [x] After `=A1+B2`, A1 and B2 have outlines of two different colors (blue, red), matching their order.
- [x] With the caret on or after a reference, F4 cycles `A1` → `$A$1` → `A$1` → `$A1` → `A1`.
- [x] After typing `=A1+`, clicking a cell adds a reference; after `=A1`, clicking another cell stores the formula
      and selects the clicked cell. (Both seen, the second on 2026-12-19.)
- [x] Select B1:B3, type `=A1*10` and press Ctrl+Enter: B2 holds `=A2*10`, B3 `=A3*10`. One Ctrl+Z undoes all three.

Circular references
- [x] In A1 type `=B1`, in B1 type `=A1`: Excel's circular-reference warning appears once, both cells show 0, and
      the status bar says "Circular References: A1" (or B1). Fixing a formula makes it go away. (All seen.)

Undo, name box, recalculation
- [x] Ctrl+Z / Ctrl+Y undo and redo typing, Delete, and Ctrl+Enter fills, and the dependent formulas follow.
- [x] The name box shows the active cell. Type `C5:D9` there and press Enter: that block is selected. Type
      `nonsense` and Enter: "Reference isn't valid." appears.
- [x] Fill a big sheet with formulas (e.g. type `B1:B100000` in the name box, then `=A1*2` and Ctrl+Enter; Ctrl+Enter
      fills at most 100,000 cells) and type into A1: the grid never freezes; if a recalculation takes long, the status bar says
      "Calculating..." and what you typed meanwhile appears afterwards, in order.

Keyboard focus (NSH wiring we couldn't test without a window)
- [x] While a cell is edited, Enter, Tab, Escape, F2, F4, Ctrl+Enter and Alt+Enter act as above (the text box
      doesn't eat them), and Tab never moves the focus to the toolbar.
- [ ] Typing quickly right after starting (e.g. `hello` fast) loses no letter and keeps the order. (Claude's
      typing came through whole; a person typing fast is the real check.)
- [ ] Emoji and accented letters (`é`, `😀`) type correctly, and the caret stays in the right place. (Owner.)
- [x] After a dialog closes, typing goes back to the cell being edited (or to the grid).

## M3 — Files

Claude went through this list on screen on 2026-12-19 (dev-release, computer-use with full-screen control) and fixed
what broke (`progress.md`, "On-screen check of M3 by Claude"). Test files: make any workbook in Excel, or use
`C:\Users\<you>\AppData\Local\Temp\fs-io-tests-*\rich.xlsx` (left by `cargo test -p fs-io`: a picture, a chart, a
note, a drop-down list, AutoFilter, a table, landscape page setup, a red tab, grouped rows, a mixed-format text).

Title, New, Open
- [x] The title bar says "Book1 - FastSpreadsheet"; after opening `Budget.xlsx`, "Budget - FastSpreadsheet".
- [x] (Since M7 the File page.) The toolbar's File button opens a menu: New, Open..., Save, Save As..., recent files (or "No recent files"),
      Exit. Shortcuts: Ctrl+N new, Ctrl+O (and Ctrl+F12) open, Ctrl+S (and Shift+F12) save, F12 Save As.
      (Claude: Ctrl+N, Ctrl+O, Ctrl+S, F12; Ctrl+F12 and Shift+F12 are for the owner.)
- [x] Ctrl+O shows Windows' open dialog with "All Excel Files" (.xlsx, .csv); picking a workbook shows its active
      sheet with values, column widths, frozen panes. While a big file opens, the status bar says
      "Opening name (45%)", counting up to 100%, and the window stays responsive (it can be moved; typing waits).
      D:\cargo-target\big-files\big-50mb.xlsx (11.3M cells) opens in about 3 s. (Claude: about 2 s.)
- [ ] Dragging an .xlsx or .csv from Explorer onto the window opens it. `fs-app.exe C:\path\file.xlsx` opens it too.
      (Owner: dragging from Explorer; the command line works, it's how the measurements open files.)
- [x] A workbook with several sheets says "Sheet Data (1 of 2)" in the status bar (tabs come in M6).
- [x] Opening a broken file (rename a .txt to .xlsx) shows "FastSpreadsheet couldn't open the file" with a reason,
      and the current workbook stays.

Save, Save As, unsaved changes
- [x] Type something, then Ctrl+S: Windows' save dialog suggests "Book1.xlsx" with "Excel Workbook" and "CSV UTF-8";
      after saving, the title shows the new name and the file opens in Excel unchanged.
      (Claude didn't open the type list to see "CSV UTF-8"; typing a .csv name saves CSV.)
- [x] Edit a cell and Ctrl+S again: no dialog, the file is saved in place (the status bar flashes "Saving ...").
- [x] Ctrl+S while typing in a cell stores the cell first, then saves.
- [x] Open `rich.xlsx`, change a value, Save: a warning lists what can't be kept ("Grouped rows or columns",
      "Text with mixed formatting..."), with Save Anyway / Cancel. Save Anyway: Excel opens the result without a
      repair message, with the picture, chart, note, drop-down, AutoFilter, table, page setup and red tab intact.
      Saving again doesn't warn again. (Its last line said "use Save As" even during a Save As; fixed.)
- [x] F12, pick CSV: Excel's "possible data loss" warning; the .csv opens in Notepad as values with commas.
- [x] A .csv with semicolons (European Excel) opens in columns, and saving it keeps semicolons and its encoding.
- [ ] With unsaved changes, Ctrl+N, Ctrl+O, the window's X and Alt+F4 all ask "Want to save your changes to
      'Book1'?" — Save (saves, then goes on), Don't Save (goes on), Cancel (nothing happens).
      (Claude: Ctrl+N, Ctrl+O, X with Don't Save, Cancel and Save (Save As, saves, closes); Alt+F4 is for the owner:
      the tool needs an extra grant for it.)
- [x] Saving to a file open in Excel (or read-only) says why it failed; the workbook stays unsaved.
- [x] (Performance pass) With big-50mb.xlsx open, type in a cell, Ctrl+S, then keep typing at once: the typing
      shows within about a second while "Saving big-50mb..." stays in the status bar for a second or two more.
      (**Was broken**: Enter typed while the save waited left the editor open and moved the selection; fixed.)
- [x] (Performance pass) While a workbook is open here, open the same file in Excel: Excel offers it read-only
      (checked by script against the running app in the pass: writing refused, reading allowed, Excel read-only).
      Close it in Excel; Save here still works, and the picture workbook's pictures are all there after saving.
- [x] (Performance pass) A formula typed in Excel as `=(7*14)+B12` keeps that text after opening and saving here,
      unless its cell was edited. (Checked cell by cell by `excel-compare.ps1` on the owner's files.)

Recent files and AutoRecover
- [x] Files opened or saved appear at the top of File's recent list (10 at most), and choosing one opens it; a
      file that no longer exists shows an error and leaves the list. (It asked to save first; now it checks first.)
- [x] AutoRecover: start with `$env:FS_AUTOSAVE_SECONDS='20'; cargo run -p fs-app`, type a few cells, wait 30 s
      without typing, then end the app in Task Manager. The next start offers "FastSpreadsheet didn't close
      properly" with Open / Delete It / Not Now; Open shows the typed cells, unsaved under the old name.
- [x] A clean exit (or Don't Save) leaves nothing to recover on the next start.
- [ ] Seen once, not reproduced: after a Save As (typed path, Enter) the active cell jumped to the cell under the
      resting pointer (G21). Owner: if a click or dialog ever moves the selection by itself, note what you did.

## M4 — Formatting

Nothing of M4 has been seen on screen yet: the formatting logic is tested (fs-calc, fs-core, `GridModel`), the
toolbar's NSH wiring and the drawing are not. Start with `cargo run -p fs-app`; type a few numbers and words first.

Toolbar (since M7 the ribbon's Home tab) and shortcuts
- [x] A second strip under File / Freeze Panes shows Format Painter, the font (Calibri ▾), the size (11 ▾), B, I, U,
      UU, S, Borders ▾, Fill ▾, Font Color ▾, alignment buttons, Orientation ▾, Indent − / +, Wrap Text, Merge ▾,
      the number format (General ▾), $, %, ",", .0 +, .00 −, Cell Styles ▾, Clear Formats. On a narrow window it wraps
      onto a second line.
- [x] Ctrl+B, Ctrl+I, Ctrl+U, Ctrl+5 make the selection bold, italic, underlined, struck through; pressing again
      takes it off. B / I / U / S look pressed when the active cell has them.
- [x] Font ▾ and size ▾: Arial 16 makes the text bigger and the row taller; Ctrl+Z puts back both the size and
      the row height in one step. A row you sized yourself keeps its height.
- [x] Fill ▾ Yellow and Font Color ▾ Red color the cells; Theme Colors ▸ Accent 1 is blue in a new workbook. Left: Theme Colors ▸.
- [x] Borders ▾: All Borders, Thick Outside Borders, Bottom Double Border draw like Excel's; No Border removes them;
      Ctrl+Shift+& draws an outline, Ctrl+Shift+_ removes it. Dashed and dotted borders look dashed. Automatic
      borders on a fill stay black in dark mode. Left: Bottom Double, No Border, Ctrl+Shift+& and _, dashed.
- [x] Center, Right, Middle, Top move the text; Center on a centered cell goes back to General.
- [x] Wrap Text on a long text: it breaks into lines and the row grows. Typing Alt+Enter in a cell turns Wrap Text
      on by itself and the row shows both lines. Left: Alt+Enter.
- [x] Orientation ▾ Angle Counterclockwise / Vertical Text / Rotate Text Up turns the text. (Placement of rotated
      text is approximate.) Left: Vertical Text, Rotate Text Up.
- [x] Indent + moves the text right (and aligns it left); Indent − back.

Numbers
- [x] Type 1234.5: $ shows "$ 1,234.50" (accounting), % shows "123450%", "," shows "1,234.50"; .0 + and .00 − add
      and remove decimals. Ctrl+Shift+! / $ / % / # / @ / ^ / ~ give number, currency, percent, date, time,
      scientific and General, as in Excel. A default-width column widens to show the number (Excel does too).
      Left: Ctrl+Shift+! @ # ^ ~.
- [x] General ▾ lists Excel's formats with the current one ticked; More Number Formats... asks for a code in a strip
      under the toolbar (Enter applies, Escape cancels):
      `0.0" kg"` shows "1234.5 kg"; `[Red]0;[Blue]-0` colors negatives blue; a nonsense code says it failed in the
      status bar.
- [x] A long number in a narrow column shows fewer decimals (General) or #### (other formats), as in Excel.

Merge, painter, styles
- [x] Select A1:C1 with text in A1 and B1, Merge ▾ Merge & Center: Excel's warning "Merging cells only keeps the
      upper-left value..." with OK / Cancel. OK merges and centers A1's text over the three columns; clicking any
      of them selects the whole merged cell, and the arrows step over it. Merge & Center again unmerges. Left: clicking
      inside the merged cell, unmerging.
- [x] Format Painter: click it, then click a cell: that cell takes the format, and the painter stops. Double-click
      it: it keeps painting until Escape. Left: the double-click.
- [x] Cell Styles ▾ lists the workbook's styles (Normal, Good, Bad, Heading 1, ... in a file from Excel); choosing
      one applies it. Clear Formats puts the selection back to plain.

Files and speed
- [ ] Open one of the owner's formatted workbooks: fonts, fills, borders, merged cells, number formats, wrapped and
      rotated text look like Excel's. Save, open the copy in Excel: the formatting is all still there.
- [ ] `fs-app.exe --scroll-bench out.txt --bench-formatted` on the dev-release build scrolls a formatted sheet
      smoothly (numbers in progress.md), also with the window maximized. Long texts cut off by a neighbour still stop at the cell edge.

## M5 — Clipboard and fill

Checked on screen by Claude (computer use, 2026-12-19, dev-release build, dark mode) except where a line says
"Left:". Excel was a hidden instance driven by a script (its copy held on the clipboard while pasting here). Found and
fixed: Transpose kept relative references' distances instead of swapping them (`=F9*10` where Excel gives `=G8*10`);
pastes from Excel had the same fault. Start with `cargo run -p fs-app`, type 1, 2 in A1:A2, `=A1*10` in B1, and a
word in C1.

Inside the app
- [x] Select A1:B2, Ctrl+C: a dashed border marches around it; the status bar says "Select destination and press
      ENTER or choose Paste". Click D5, Ctrl+V: the cells appear, E5 holds `=D5*10`, the ants keep marching. Ctrl+V
      again pastes again. Escape stops the ants.
- [x] Ctrl+C, click a cell, press Enter: it pastes once and the ants stop. Typing in a cell also stops them.
- [x] Ctrl+X on A1, click F1, Ctrl+V: A1 is empty, F1 has the 1, and B1 now reads `=F1*10`. Ctrl+Z puts everything
      back in one step.
- [x] Copy A1:B2 and paste onto a 3-row selection: Excel's "aren't the same size and shape" message. Paste onto
      a 4 × 2 selection: the block repeats twice.
- [x] Ctrl+Alt+V (and Paste ▾ on the strip): Paste, Formulas, Values, Formatting, Transpose, Values Transposed, Skip
      Blanks. Values pastes 10 where B1 had `=A1*10`; Transpose turns the rows into columns (B1's `=A1*10` lands
      below as `=G8*10` at G9, as in Excel); Formatting copies only the bold.
- [x] Cut and Copy buttons on the strip do what Ctrl+X / Ctrl+C do. (Seen 2026-12-19.)

With Excel (and other programs)
- [x] In Excel copy a few cells with formulas, a bold header, a fill and `#,##0.00` numbers; paste here: formulas
      (relative to where they land, `$` kept), bold, fill and number formats come along; a merged cell stays merged.
      Our ants disappear once another program's copy is pasted.
- [x] Copy cells here, paste into Excel: values, formulas (`=D4*10`) and bold arrive as Excel's own copy would. Paste
      into Notepad: tab-separated text as the cells show it.
- [ ] Copy a table from a web page (or Word) and paste: one cell per table cell, bold/italic kept. Left (the tool
      can't copy from a browser it doesn't control; the HTML reader is tested with Excel's and our own HTML).
- [x] After copying here, copy something in another program, then Ctrl+V here: its copy is pasted, not our cells.

Fill
- [x] A small green square sits at the selection's bottom-right corner. Left: the pointer turning into a cross over
      it (screenshots don't show the pointer).
- [x] Drag it from "Item 1" down 4 rows: a dashed outline follows the pointer; letting go fills Item 2 … Item 5.
      From "Jan": Feb, Mar …; from "Monday": Tuesday …; from a single 7: 7, 7, 7. Left: 1 and 2 selected together
      (3, 4, 5), a date, Ctrl while dragging (8, 9, 10).
- [x] Drag the handle of `=A1*10` to the right: `=B1*10`, `=C1*10`; a `$A$1` stays. (Dragging seen 2026-12-19;
      `$` staying seen with Ctrl+R.)
- [x] Double-click the handle of a formula next to a filled column: it fills down to that column's last row.
- [x] Ctrl+D copies the top cell down; Ctrl+R copies the left cell right. Ctrl+Z undoes each in one step.

Speed
- [x] Open the 1M-cell test file (100,000 rows × 10), select columns A:D, Ctrl+C, click column L, Ctrl+V: all 100,000
      rows arrive in under 0.3 s and the window keeps responding ("Pasting..." is gone before a screenshot can show it).

## M6 — Sheets and structure

Checked on screen by Claude (computer use, 2026-12-19, dev-release build, dark mode) except where a line says
"Left:". Found and fixed: Escape, arrows or Enter in any popup menu froze the app with the menu open (all menus, also
M4's and M5's); the delete-sheet warning had an extra OK button. Start with `fs-app.exe` on a copy of a workbook with
two sheets (or add one with +), with numbers in A2:A6 and `=SUM(A2:A6)` in A7.

Sheets
- [x] Tabs at the bottom; click one or press Ctrl+PgDn / Ctrl+PgUp to switch. Each sheet keeps its own selection.
- [x] + adds "Sheet1" after the active sheet and shows it. Double-click a tab, type a name, Enter: renamed. Left:
      Escape while renaming keeps the old name. (A double-click on an inactive window's tab only brings the window
      forward.)
- [x] Right-click a tab: Insert Sheet, Delete, Rename, Move Left, Move Right (greyed at the end), Tab Color ▸ (No
      Color, Theme Colors ▸, Excel's standard colors), Hide, Unhide... Pick a color: a colored bar under the tab.
- [x] Delete a sheet with something on it: "Delete sheet" asks Delete or Cancel; Delete removes it, Ctrl+Z brings it
      back. Escape closes the menu without doing anything.
- [x] Drag a tab left or right: it moves where you let go. (Seen 2026-12-19.)
- [x] Hide a sheet, then Unhide... ▸ lists it; formulas on other sheets pointing at it keep working. (Seen.)
- [x] Rename a sheet that another sheet's formula uses: the formula shows the new name. Delete it: the formula shows
      `#REF!` (Ctrl+Z restores). (Seen: `=SUM(Sales!A2:A6)`, then `=SUM(#REF!)`, then back.)

Rows and columns
- [x] Right-click row header 3: Cut, Copy, Paste Options ▸, Insert, Delete, Clear Contents, Hide, Unhide. Insert: a
      blank row 3, `=SUM(A2:A6)` became `=SUM(A2:A7)`; Ctrl+Z takes it back.
- [x] Select a cell, Ctrl+9: its row hides (row numbers skip it). Left: Ctrl+Shift+9 to unhide, Ctrl+0 / Ctrl+Shift+0
      for columns, arrows stepping over hidden rows. (Ctrl+Shift+9 seen 2026-12-19.)
- [x] Right-click a column header: Insert / Delete a column; formulas to its right follow. (Seen.)
- [x] Select B3 (part of a row), Ctrl+Plus: a menu Entire row / Entire column; Ctrl+Minus the same for delete. With
      whole rows selected (click a row number), Ctrl+Plus inserts at once. (The menus seen; Escape closes them.)
- [ ] Delete rows under a picture or chart, save, open in Excel: the picture moved up with its cells. Left (checked in
      code and by script with Excel).

Find, Replace, Go To
- [x] Ctrl+H: Find what / Replace with, Match case, Match entire cell contents, Within: Sheet, Find Previous, Find
      Next, Replace, Replace All, Close. Replace All "item" → "thing": "All done. We made 6 replacements."; Ctrl+Z
      undoes all of them.
- [x] Ctrl+F: Look in Formulas / Values, Within Workbook finds matches on other sheets (and switches to them); a
      search with no match says "We couldn't find what you were looking for...". (Seen. **Fixed**: a match on
      another sheet kept the first sheet's selected block around it.)
- [x] F5 (or Ctrl+G), type `Table!C2`, Enter: switches to that sheet with C2 selected. Left: Names ▾ (a file with
      defined names), typing a reference in the name box.

Speed
- [x] Open the 1M-row test file, right-click row 2, Insert: the window keeps drawing ("Inserting..." in the status
      bar) and the row appears in about a second; Ctrl+Z the same. (Seen on big-50mb.xlsx, 940,000 rows × 12 with
      formulas in every row, 11.3M cells: the insert and its undo took about 3 to 4 s each, the window drawing
      "Inserting..." / "Undoing..." throughout. The 1-second figure is for `structure_cost`'s smaller sheet.)

## M7 — Ribbon and menus

Checked on screen by Claude (computer use, 2026-12-20, dev-release build, dark and light mode) except the unticked lines.

- [x] Tabs File, Home, Formulas, View; buttons in Excel's groups; tooltips with shortcuts; icons clear in both modes.
- [x] Alt shows key tips; Alt, H, B, A draws All Borders; Alt, W, F, R freezes the top row; Escape goes back a step;
      Alt again closes them and typing goes to the cell.
- [x] Narrowing the window folds groups into ▾ buttons, then into ⋯; their menus and key tips still work.
- [x] Double-clicking a tab or Ctrl+F1 collapses the ribbon; clicking a tab then shows it until you use it.
- [x] File page: New, Open, Save, Save As, Exit, recent files; letters, digits, arrows with Enter, Escape.
- [x] Format ▾: Row Height, Column Width, Rename Sheet, the Hide & Unhide submenu. Font and fill colors with swatches.
- [x] Alt+= writes the sum; Formulas inserts a function while you type one; the format painter stays on after a
      double-click.
- [x] The title bar moves and maximizes the window; its Undo and Redo work.
- [ ] On a screen at 150% or 200% (Settings > Display > Scale): icons and text are sharp, key tips sit on their buttons.
- [ ] Switch Windows between light and dark with the app open: the ribbon, its menus and the File page follow.
- [ ] Press Alt and the letters on a real keyboard, also with a non-US layout: the same buttons answer.

## M8 — Data tools

Checked on screen by Claude (computer use, 2026-12-20, dev-release build): sort and filter in dark mode, conditional
formatting and validation in both modes (listed in `progress.md`). The four lines first left for a person were checked
by Claude afterwards, at the owner's request; what they found is in `progress.md` ("The four checks after M8").

- [x] Filter a sheet of yours you know well and compare the list, the rows and the status bar's count with Excel.
  (Copies of Workbook A.xlsx, `Detail`, and Workbook C, `Summary`: same lists, rows, counts and sums.)
- [x] Light mode: the filter buttons, the list and the Sort window are easy to read.
- [x] Sort or filter your biggest sheet: the window goes on drawing, and what you type meanwhile comes in afterwards.
  (A made file of 11.3 million cells. The picture workbook was opened on screen and its sort compared with Excel by script.)
- [x] Scroll a sheet with color scales or data bars: it looks as smooth as one without. (Measured: 60 fps both ways.)

## M9 — Images

Checked on screen by Claude beside Excel (computer use, 2026-12-20, dev-release build, light and dark mode), all of
it.

- [x] The picture workbook shows the same pictures on the same rows as Excel: scrolled, sorted by category, filtered to one
      category (121 rows), with a row hidden and a row inserted, and after saving twice.
- [x] Insert > Pictures (Alt, N, P, O, D) with an SVG, a WebP and a turned JPEG together.
- [x] Files dropped on the sheet are inserted (from a small test window that offers Windows' own file object, the one Explorer
      gives; the tool may not drag out of Explorer itself); a dropped workbook opens, after asking about unsaved changes.
- [x] Ctrl+V of copied files, of a bitmap, of a picture copied in Excel; a picture copied here pastes in Excel.
- [x] Select, drag, corner and side handles, arrows, Shift+arrows, Delete, cut and paste, several at once, the right-click menu
      with the three placements; Ctrl+Z for each, also after saving.
- [x] The numbers of 1,000 and more in the picture workbook's first column show, not `###`.
- [x] A picture file copied as Explorer copies it (Windows' own file object) pastes with Ctrl+V. Excel pastes nothing.
- [x] Dragging a picture with Ctrl held copies it, with Shift it moves straight, with Alt it goes to the cells' edges. (By
      `nsh test` in the app's own window, `crates/fs-app/ui-tests`: the computer-use tool can't hold a key while it drags.)

## M10 — Charts

Checked on screen by Claude beside Excel (computer use, 2026-12-20, dev-release build), on copies and made files. Light mode,
unless it says both.

- [x] Both modes: the charts of a file look like Excel's; placeholders name the kinds we can't draw (dark).
- [x] Alt, N, then C1 C, C1 B, N1, Q (dark) and D insert the five kinds; Alt+F1 too; the Chart Design tab opens, and goes when the
      chart is let go.
- [x] Both modes: the Edit Chart window opens on a double-click. Light: titles, a title from a cell, legend, series renamed and
      moved; a wrong reference is explained and nothing typed is lost; Escape.
- [x] Drag, corner handle, arrows, Delete, the right-click menu, copy, cut and paste, also to another sheet; Ctrl+Z.
- [x] A chart copied here pastes in Excel as a picture, and Excel's here.
- [x] Typing, a hidden row, sorting and filtering change the chart at once, with 100,000 points too (typing).
- [x] The file saved from the window opens in Excel without repairs, with the same 36 charts.

## M11 — Polish

Checked on screen by Claude (computer use, 2026-12-20, dev-release build), on copies.

- [x] Ctrl+wheel (15% a notch), slider, buttons, percent menu, View tab; typing, selecting, filter buttons and frozen rows at 150%.
- [x] Both modes, switched while open: cells, charts, right-click menu, Format Cells, Page Layout tab, Print page.
- [x] 125, 150 and 200%, changed while open: text and lines sharp; at 200% Format Cells and the Print page fit.
- [x] A narrow window: the ribbon folds; Edit Chart, Sort, Manage Rules, Page Setup, Format Cells and Print page fit.
- [x] Installed: "Open with" for .xlsx and .csv, icon in the taskbar; installing and uninstalling wait while the app is open.
- [x] Saved at 90% with the cursor in the frozen rows: Excel opens it without repairs.
- [ ] Moving the window between two screens with different scales stays sharp. (Owner: needs a second screen.)
- [ ] One page on a real printer looks like its preview. (Owner: only PDFs were made.)

## M12 — New look

Checked on screen by Claude (2026-12-20, dev-release build), on made files and copies: pictures of our own test windows, opened
and pressed by a script or the computer-use tool.

- [x] Both modes, at 100, 125, 150 and 200%, wide and narrow: every ribbon tab, key tips, File page, Print page, Page Setup, Format
      Cells, New Formatting Rule, Sort, Data Validation, Edit Chart, "Want to save your changes"; the Format, Borders, Fill
      Color and Conditional Formatting menus (at 100% also the right-click, Font Color, size and submenus).
- [x] Both modes at 100%: Insert and Delete cells, quick rules, Manage Rules, Row Height, Go To, Find and Replace, the filter's
      list, deleting a sheet; arrows, Tab, Enter and Escape in message boxes, with the button that has the keyboard marked.
- [x] Windows switched to light and back while open: the window and its menus follow.
- [ ] The look itself: whether the greens, the groups' frames and the icons please. (Owner: a matter of taste.)
- [ ] The ribbon's group style: start the app with `$env:FS_RIBBON_STYLE` set to `frame`, `line` and `panel` in turn, in dark
  and light, maximized and at the default size; keep one. Buttons are 2 px apart, groups 16.
- [x] The hint under a resting pointer, in dark mode (light: the same tokens, tested for contrast).
