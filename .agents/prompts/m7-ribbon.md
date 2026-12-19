Read .agents/plans/progress.md to see where we are, then work on the next milestone in .agents/plans/roadmap.md
(M7 — Ribbon and menus).

1. If a newer NSH or IronCalc has been released, upgrade first (nsh-notes.md "Version"). With a newer NSH, check
   whether an open popup menu still loses Escape and the arrows to the grid's key capture (`Grid::show_menu` works
   around it) and whether its alert dialog now draws a text field on Windows.
2. Build M7: replace the toolbar with Excel-style tabs (I chose this over a Google Sheets-style menu bar),
   matching Excel:
   - Tabs File, Home, Insert, Formulas, Data, Review, View (only tabs that hold something yet), each one row of icon
     buttons in Excel's groups and order, group names, separators, tooltips with shortcuts. Draw our own SVG icons
     that look right in light and dark mode and at high DPI.
   - Give every command we already have a home: clipboard and Paste Special, fonts, alignment, number formats, styles,
     Insert/Delete/Format ▾ (rows, columns, sheets, hide/unhide, sizes), Find & Select ▾, AutoSum ▾, Freeze Panes on
     View, and so on.
   - A narrow window folds groups into ▾ buttons and an overflow ⋯ instead of wrapping onto a second line;
     double-clicking a tab or Ctrl+F1 collapses the ribbon.
   - File opens a Backstage-like page or menu (New, Open, Save, Save As, recent files, Exit); a Quick Access Toolbar
     with Save, Undo, Redo.
   - Alt shows key tips, and Excel's Alt sequences work (Alt+H, B, A; Alt+W, F, F).
   Speed comes first: the ribbon must not cost frame time while scrolling, and startup stays under 500 ms. Measure
   both and tell me about any trade-off.
3. Test with unit tests where the logic allows (commands, key tips, folding widths), and check it on screen yourself
   with computer use (your own test windows only; don't touch my open windows or documents). I don't have time for
   on-screen checks, so do as many as you can, and only leave in onscreen-checks.md what truly needs a person.
   Compare the result with the installed Excel's ribbon side by side in screenshots.
4. Finish with the milestone-checkpoint skill (commit and push), then stop and wait for me.
