---
name: milestone-checkpoint
description: Close out a FastSpreadsheet milestone. Use when a milestone's items from .agents/plans/roadmap.md seem done, before telling the owner it's finished.
---

# Milestone checkpoint

Run these steps in order. If one fails, fix the problem and start again from step 1. Don't report the milestone as done while anything here fails.

1. **Scope:** compare the milestone's items in `.agents/plans/roadmap.md` with what was built. Anything missing either gets done or goes under "Known gaps" in `progress.md`, with a reason.
2. **Checks:** run `./scripts/check.ps1`. Formatting, clippy with `-D warnings`, and all tests must pass.
3. **No leftovers:** search the workspace for `todo!(`, `unimplemented!(`, `dbg!(`, and new `unwrap()` or `expect(` calls on user data or file contents. Remove them or justify each one in a code comment.
4. **Performance:** for any target in `.agents/docs/performance.md` that applies to this milestone or an earlier one, measure in the `dev-release` profile and add the results to the Measurements table in `progress.md`. If a target is missed, report it, don't hide it.
5. **Docs:** update `progress.md` (done, known gaps, next step). Update `.agents/docs/` if the design changed, and the Commands section of `AGENTS.md` if commands changed.
6. **Commit and push:** commit with a message like `M<n>: <summary>`, then `git push` (remote `origin`, SSH). Never force-push.
7. **Report to the owner**, briefly:
   - what was built
   - measured numbers against their targets
   - known gaps
   - a checklist of things to click on screen, each with what should happen
   - any decision the owner needs to make before the next milestone

Then stop and wait for the owner.
