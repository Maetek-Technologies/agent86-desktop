# Coding-agent gaps

What agent86-desktop would need to add to feel like a coding agent rather than a chat app with
file tools. Written 2026-12-19, against v1.5.0 (agent86-core 1.5.0).

The agent half is already there: the app embeds `agent86-core` with `Builtins::All`
(`src-tauri/src/agent_factory.rs`), so file read/write/edit, shell, search, sub-agents, skills,
and MCP all work today. What is missing is everything around the edit loop — the features that
make a coding session feel like one. This document expands the gap list; the roadmap entries in
[PROJECT_PLAN.md](PROJECT_PLAN.md) §7a point back here.

## What is already present

- File tools with diffs, approvals, the workspace jail, the sandbox, and the secret vault
  (all in agent86-core, kept by building on the SDK)
- Tool cards with diffs, the Markdown viewer, `@` file mentions, `/` commands
- Sub-agents with isolated git-worktree runs, shown on the delegation's card
- Per-thread model switching and approval modes (Ask, Auto, Read-only)
- Sessions and memory shared with the CLI, skills, project trust

## Where each item lives: core vs desktop

The split follows the project's stated philosophy (PROJECT_PLAN.md §1): the agent's behavior and
the safety model live in `agent86-core`, so the CLI and every embedder share them; the UI lives
in desktop. The rule of thumb: **anything that changes what the agent does or knows, or touches
the shared session, jail, or safety model, belongs in core; anything that changes what the user
sees or clicks belongs in desktop.**

| Item | Lives in | Why |
| --- | --- | --- |
| Checkpointing / workspace snapshots (§5) | **core** | Core owns the file tools, the jail, and the approval gate; a jail-aware restore must be enforced there. The CLI gets undo for free. Desktop draws the button |
| Conversation rewind (§5) | **core** | Truncating a session is a data operation on the shared `memory.db`; core already has `.with_conversation(...)`. Desktop owns the "rewind to here" affordance |
| Post-turn checks (§3) | **core**, one command already there | `AgentBuilder::verify` (the CLI's `[verify]`) runs one command after a turn that changed the workspace and feeds a failure back; the app does not set it yet. Several named checks need core. Desktop adds the settings UI and display |
| Git context in the system prompt (§1) | **core** | Same kind of thing as the platform in the environment line; helps every embedder |
| A first-class commit tool (§1) | **core** (optional, deferrable) | A tool is core material; but the shell tool covers `git commit` today, so this can wait |
| Symbol navigation as an agent tool (§4) | **core** (optional, deferrable) | A `find_symbols` tool built on tree-sitter helps the agent; the existing search builtins cover the ground today |
| Turn continuation (§6) | **desktop** | `Agent::continue_turn` is in the SDK since agent86-core 1.3.0 (the app has had it since its 1.3.0, on core 1.4.0); desktop just has not wired it up. The cheapest item on the list |
| Whole-turn review view (§1) | **desktop** | Pure UI over data core already emits (`ApprovalPreview.change`, tool results) |
| Repo/branch display (§1) | **desktop** | UI over the git-context data (or a cheap `git` call in Rust) |
| Commit button, PR hand-off (§1) | **desktop** | The button and its approval flow; only the underlying tool (if ever built) is core |
| Apply-kept-worktree (§1) | **desktop** | The worktree-note parsing already lives in `threads/manager.rs`; applying can be a shell command through the existing approval gate |
| Problems panel (§3) | **desktop** | Parsing output into structured entries is UI; core's job is only to get the output back into the loop (post-turn checks) |
| Per-project tasks (§3) | **desktop** | Reading `package.json` scripts; execution is just `run_command` |
| File editing in the app (§2) | **desktop** | Core's file tools already cover the agent side; the open question (who owns the file mid-turn) is handled by desktop's read-only rules |
| UX polish (§7) | **desktop** | All UI |

The core items would join the existing upstream asks (PROJECT_PLAN.md §7a item 6: promote things
out of `unstable.rs` into `sdk`), since the CLI is by the same author.

## 1. Git integration (the biggest gap)

The app has no git awareness at all. `git` appears in the codebase only through the sub-agent
worktree notes (`src-tauri/src/threads/manager.rs` parses agent86's `[worktree]` note to record
kept worktrees). A coding agent needs:

- **Repo awareness.** Detect the workspace's repository; show the branch and a dirty-file count
  in the thread header.
- **A whole-turn review view.** Aggregate the diff across every edit a turn made into one
  reviewable change set, with hunk-level accept or reject — not just per-card approve/deny.
  Today a turn that touches twelve files is approved file by file, and there is no way to take
  half of one file's changes.
- **Commit from the app.** A commit button with a message box, scoped to the thread's workspace
  and going through the same approval gate as any other side effect. A PR hand-off (open the
  branch on the forge) is a natural follow-on.
- **Apply a kept worktree.** The worktree panel shows an isolated sub-agent's diff, but there is
  no "apply this worktree's changes to my workspace" flow — the diff is displayed, then the user
  is on their own. This is the missing half of the `isolate: true` delegate story.

## 2. File editing in the app

[PROJECT_PLAN.md](PROJECT_PLAN.md) §1 lists "editing files in the app" as a v1 non-goal: the app
shows diffs and approves changes; it is not an IDE. For a coding agent that boundary is worth
revisiting, at least minimally:

- Open a file the agent edited and make a small manual fix, with the agent told (or able to
  re-read) the change. Today the user bounces to an external editor and hopes the agent notices.
- The Markdown viewer already reads and renders workspace files; a read-only or lightly
  editable code view is a smaller step than it sounds, but it reopens the question of who owns
  the file while a turn runs (see the read-only rules for job runs, §5 of the plan).

## 3. The test / lint / build loop

The agent can run commands, but nothing coding-specific is built around that:

- **A problems panel.** Parse compiler, test-runner, and linter output into structured entries
  (file, line, severity, message) the way an IDE does, instead of raw command output in a tool
  card. Clicking an entry opens the file at the line (the `file:line` plumbing exists in the
  Markdown viewer's link handling).
- **Checks after a turn.** Auto-run the project's configured checks (e.g. `pnpm test`,
  `cargo test`) when a turn ends, and feed failures back to the agent automatically, so the
  edit-fix-verify loop closes without the user prompting "now run the tests". For one command,
  `AgentBuilder::verify` does this today and needs only a setting; several named checks are an
  upstream ask.
- **Per-project tasks.** The README's development rituals (`pnpm app:dev`, `pnpm lint`,
  `cargo clippy ...`) are exactly what a "Run task" button list, discovered from the project's
  `package.json` scripts or a config file, should encode.

## 4. Code navigation

`@` mentions and `file:line` links exist, but there is no symbol-level view:

- No file tree of the workspace, no definition peek, no references list.
- A lightweight version is cheap in Rust: ripgrep for search (the agent's own search tool
  already uses this idea) plus tree-sitter for symbols. Full LSP integration is a much larger
  commitment and probably not worth it while the agent itself navigates the code.

## 5. Checkpointing and undo

No "revert the workspace to before this turn" and no "rewind the conversation to this message".
Coding agents live and die on this: a bad turn that touched twelve files currently has no
one-click recovery. The pieces to build on:

- A snapshot of the workspace (or just the files a turn touched) before each turn, with a
  restore action behind the approval gate.
- Conversation rewind: the session history is already in the shared database; dropping messages
  after a chosen point and rebuilding the agent with `.with_conversation(...)` (the mechanism
  model switching already uses) is most of it.

## 6. Turn continuation

`Agent::continue_turn` shipped in agent86-core 1.3.0 but the app does not offer it (noted in the
1.3.0 section of the plan). Interrupted or failed coding turns — a stalled local model, a
cancelled long edit — should be continuable in-app rather than restarted. Not for a scheduled job's unfinished run:
`ThreadManager`'s guard covers `prompt` and `ui_action` only, so the new path must ask it too
(agent86#227).

## 7. Coding-specific UX polish

- **A per-turn file-changes summary.** Files touched with +/− line counts, as a collapsible
  section at the end of the turn, linking each to its diff card.
- **Diff view improvements.** Side-by-side mode, per-hunk approve, syntax-aware rendering
  (highlighting exists; diffs are line-level today).
- **Command output cards.** Collapsible, scrollable output with the exit code surfaced
  prominently (worth checking how `run_command` results render before building this).
- **A plan-mode affordance.** The planner sub-agent exists, but there is no first-class
  plan-then-execute flow with a checklist the user can watch tick off.

## 8. Already on the backlog

From the README's status list, relevant to shipping a credible coding tool but not features
per se: end-to-end tests (Playwright, then `tauri-driver`), code signing, and math/Mermaid in
the Markdown viewer.

## Suggested order

1. **Git integration** — the largest gap and the one users feel first; the whole-turn review
   view and worktree-apply are the two pieces with the most leverage. Both are desktop-only, so
   this needs no upstream work.
2. **Checkpointing** — safety net that makes everything else bolder to try. Core work (an
   upstream ask), so it can start in parallel with 1.
3. **The test/lint loop** — closes the edit-fix-verify cycle; the problems panel is the visible
   part. Split: one check through `AgentBuilder::verify` and the panel in desktop, several named checks
   in core.
4. **Turn continuation** — small, and the upstream API is already pinned.
5. **Code navigation and UX polish** — incremental; each item stands alone.
6. **File editing** — revisit the non-goal deliberately; it interacts with approvals, the
   read-only rules, and the jail, and should not be the first thing touched.