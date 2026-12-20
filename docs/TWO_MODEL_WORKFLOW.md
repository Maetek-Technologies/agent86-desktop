# Plan on frontier, code on local: a two-model workflow

How a developer runs planning on a frontier model (for example OpenRouter's Claude Opus) and code
execution on a local model (for example Ollama's Qwen), in agent86-desktop. Written 2026-12-19,
against v1.5.0. The roadmap entry is [PROJECT_PLAN.md](PROJECT_PLAN.md) §7a item 10.

## Why a dedicated workflow

The app already offers three ways to use more than one model, but none of them is a hard
"plan here, execute there" split on its own:

| Mechanism | What it does | Why it is not the split |
| --- | --- | --- |
| **Triage** (`AgentBuilder::triage(cheap, frontier)`, CLI `[model] router = "triage"`) | Registers two models; agent86 routes each turn to the cheap or frontier one automatically | Routing is per turn, by a fixed heuristic (length and keywords, agent86's `router.rs`), not by phase: "implement", "fix", and "build" go to the frontier model just as "plan" does, so most execution turns would run there too |
| **Per-thread model switch** (`ModelPicker` in the thread header) | Rebuilds the thread on any model, keeping the conversation (`set_thread_model`) | Manual, all-or-nothing: switching mid-task loses the flow, and a header choice runs the thread alone, without triage |
| **Specialist `model:` lines** | A specialist file in `~/.agent86/agents` can pin its own model | This is the mechanism the workflow is built on — see below |

## The recommended setup: a planning specialist

**In the app this needs one small code change first** (roadmap item 10, step 0). In v1.5.0
`thread_plan` (`src-tauri/src/agent_factory.rs`) registers only the default model and, under
triage, the two triage models with `AgentBuilder::model`. A specialist whose `model:` names any
other model falls back to the thread's model with an `[agent] specialty 'planner' could not use
its model ...` notice, so the plan would be written by the local model. The agent86 CLI resolves
any configured provider's model, so the same file works there today.

1. **Set up both providers** in Settings (or by importing `~/.agent86/config.toml`): the frontier
   one (for example `openrouter`, with its key) and the local one (for example `ollama` or
   `vllm`, no key needed).
2. **Set the thread default to the local model** — `ollama:qwen4-35b-a3b` (or your vLLM/llama.cpp
   reference). The default is what executes: all the tool calls, file edits, and commands.
3. **Write a planning specialist** at `~/.agent86/agents/planner.md`:

   ```markdown
   ---
   name: planner
   description: Plans a task and produces a step-by-step plan. Does not edit files.
   model: openrouter:anthropic/claude-opus-5.5
   tools: read_file, list_dir, search_files, find_files
   ---

   You plan. Read what you need to understand the task, then produce a numbered, concrete plan:
   files to change, the order of changes, how each step will be verified. Do not edit files or
   run side-effecting commands. End with the plan and nothing else.
   ```

   A user-level specialist file overrides a built-in of the same name, so this replaces agent86's
   built-in `planner` (also read-only, with no `model:` line) everywhere, the CLI included. The `model:` line is what pins Opus; the read-only tool list
   keeps the planning turn from touching the workspace.

4. **Use it.** In a thread whose default is the local model:

   - `/agent planner <task>` — Opus plans, the plan lands in the conversation, and you (or the
     agent, on your next prompt) execute it with the local model in the same thread. The plan is
     in the shared context, so the executor sees exactly what was decided.
   - Or just ask the main agent to delegate planning to the planner; it can, and the delegation's
     card shows Opus's work.

Switching between phases is then just what you type: `/agent planner ...` to plan, a plain prompt
to execute. Both models share the thread's conversation, memory, and approvals.

### Why this shape works

- **The plan is a first-class part of the conversation.** The executor model reads the plan as
  ordinary context; no hand-off format, no copy-paste.
- **Approvals stay in one place.** The planning turn is read-only by its tool list; the execution
  turn goes through the thread's approval mode as usual.
- **It matches the CLI.** The same specialist file and `/agent` command work in the agent86 CLI,
  since both read `~/.agent86/agents` and the same session database.

## What to build (roadmap item 10)

All desktop-only; none needs an agent86-core change.

### (0) Register the models specialists name (required)

In `thread_plan`, read the `model:` line of each specialist the thread will load (the user's, and
a trusted project's) and register each one that resolves against the app's providers with
`AgentBuilder::model`, as the triage models are. One that does not resolve (no such provider, no
key) must not stop the thread from opening: leave it out, so agent86's fallback notice says so.
Test: a planner file naming a second provider's model runs on that model, and one naming an
unknown provider still opens the thread.

### (a) A setup nudge

When a frontier provider and a local provider are both set up but the default model is one of
them, offer the planner-specialist pattern — in Settings, or as a note on new threads. Accepting
writes `~/.agent86/agents/planner.md` with the user's own model references (picked from the
configured providers), the read-only tool list, and the planning instructions above. The pieces
to reuse: the settings' provider list (`settings.rs`), and the specialist file format the jobs
code already parses (`jobs.rs` reads a specialist's `model:` line).

### (b) A per-phase model switch

A "Plan model" choice beside the existing `ModelPicker` in the thread header: pick the frontier
model, run one planning turn on it, and the thread switches back to the local default for the
next turn. The rebuild machinery already exists — `set_thread_model` rebuilds the agent on a
model with `.with_conversation(...)`, keeping the conversation — so the gap is only the
two-button UX and remembering the pair (stored as a `ThreadOverrides` field beside the thread's
own model choice, laid over the settings on every rebuild, as the existing overrides are).

## Caveats

- **`/agent` starts the planner without the conversation.** It sees only the task typed after its
  name. agent86 can pass a summary (`--with-context`), but the app always sends
  `withContext: false` (`src/desktop-client/commands.ts`), so put what the planner needs in the
  task.
- **Sub-agents have their own step limit** (8 by default, Settings → sub-agents), which is tight
  for planning over a large codebase; the file's `max_steps:` line sets the planner's own.
- **The executor's tool-calling is what matters.** The local model does all the tool calls and
  file edits, so its function-calling reliability counts more than its reasoning. Test it with
  the provider's **Test** button and one small real task before trusting it with the edit loop.
- **Context windows differ.** The thread is sized to its default (local) model's window; the
  planner specialist's own window is the frontier model's. A long plan can overflow the local
  model's window when it re-enters the conversation — compaction handles it, but keeping plans
  tight (the specialist's instructions ask for exactly that) helps.
- **Triage and a header model choice do not mix.** Choosing a model in the thread header runs
  the thread alone, without triage (documented behavior of `set_thread_model`). The specialist
  workflow is unaffected: the specialist's model is pinned in its file, not by the header.