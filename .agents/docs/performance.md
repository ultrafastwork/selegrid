# Performance targets

Speed is the reason this app exists. Measure in the `dev-release` profile, using `criterion` or simple timed tests, and record results in `.agents/plans/progress.md`.

| What | Target | First checked at |
|---|---|---|
| Cold start to an editable empty sheet | under 500 ms | M0, then every milestone |
| Grid code per frame while scrolling 1,000,000 filled rows | under 16 ms, ideally under 4 ms | M1 |
| Recalculation after editing a cell that 10,000 formulas depend on | under 100 ms | M2 |
| Opening a 50 MB .xlsx | UI stays responsive and shows progress | M3 |
| Memory for a 1,000,000-cell workbook | report the number and look for easy wins | M3 |
| Opening / saving the 50.6 MB test .xlsx (11.3M cells) | under 5 s each | M3 performance pass |
| Peak memory while opening a file | under 1.5 × the memory once open | M3 performance pass |
| How long input waits while that file saves | under 1 s | M3 performance pass |
| Opening and saving the owner's small workbooks | under 50 ms | M3 performance pass |
| Sorting or filtering 1,000,000 rows | the window never freezes: the work is on a worker; under 0.5 s on the UI thread | M8 |
| Scrolling with conditional formats on every cell | still 60 fps, grid code under 16 ms per frame | M8 |
| Copying or pasting a 1,000,000-cell block or a whole column | the UI never freezes: under 200 ms on the UI thread, the rest on a worker | M5 |

Measure frame times in code. Then give the owner a manual check, since they're the one who can see whether scrolling looks smooth.

If a target is missed, report by how much, explain the likely cause, and propose a fix before moving on.
