Read .agents/plans/progress.md to see where we are. M3 (files) is built. Before M4, do a performance and fidelity pass on opening and saving files. Performance is important to me.

My on-screen check of M3: not done yet. (If I add notes here, fix what they report first.)

Test files: generate the big ones as AGENTS.md "Commands" describes (1M cells, 50.6 MB). My real workbooks are in <owner's workbooks folder> — copy them to D:\cargo-target\real-files (never edit the originals, never commit them).

I approve writing our own .xlsx reader and writer inside sg-calc (the only crate that imports IronCalc), building IronCalc's Workbook directly, if the spike below shows it meets the targets.

Order of work:
1. If a newer NSH has been released, upgrade as "Version" in .agents/docs/nsh-notes.md describes.
2. Spike first. Profile where opening the 50.6 MB file (about 23 s in IronCalc's importer) and saving it (15–22 s in IronCalc's exporter) spend their time, then try a streaming reader that parses sheets in parallel and a writer that writes and compresses sheets in parallel. Targets in dev-release: the 50.6 MB file opens in under 5 s and saves in under 5 s; peak memory while opening under 1.5 times the memory once open; my small files stay under 50 ms. Check the new reader cell by cell against IronCalc's importer on the generated files and my real files. If the spike misses a target, stop and report the numbers and the options before building on it.
3. Saving must not hold input for long: measure how long input waits while the 50.6 MB file saves, and get it under 1 second if you can (for example by exporting from a snapshot), or report what it would take.
4. Formula text: keep each formula as written in the file for cells not edited since opening, so saving doesn't rewrite `=(7*14)+B12` as `=7*14+B12` (engine-gaps.md #23).
5. Don't keep the kept parts (pictures, charts) in memory: read them from the original file at save time when it hasn't changed since it was opened; otherwise keep today's behaviour.
6. Prove it: scripts/excel-check.ps1 and scripts/excel-compare.ps1 on every generated file and every real file must pass (all 14 real files identical in Excel, cell by cell). Record the numbers in progress.md.
7. Finish with the milestone-checkpoint skill (commit and push), then stop and wait for me.

This prompt is complete as written. Don't stop to ask about it unless something in it contradicts progress.md.
