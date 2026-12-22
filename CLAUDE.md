# agent86-desktop

## Keep the project plan's status table current

"Status at a glance", at the top of `docs/PROJECT_PLAN.md`, must be right after every change to the
plan or to the project. Before finishing any change, check whether it alters a row, and if it does,
update the table in the same commit or PR:

- **Work on a phase starts:** In progress.
- **A release's version is bumped:** Releasing. **It is published:** Done, with the date; mark the
  build that follows Next.
- **Something is blocked or unblocked, or a caveat is settled** (say, a platform verified by hand):
  the status and the last column.
- **A phase, build, or queue item is added, moved, renamed, or dropped** in §7, §7a, or §7b: its row,
  and the note under the table.

Set the "As of" date whenever the table changes. A change that alters no row (a small fix, a
refactor) needs no edit. Keep the plan's `Status:` line and the README's status in agreement.

`pnpm check:plan` (also in CI) finds missing rows and statuses that contradict the version. It
cannot tell that work has started or been unblocked, so passing it is not enough.
