import { useState } from "react";
import type { SessionList, SessionSummary, UpdateInfo } from "../desktop-client/events.ts";
import { modLabel } from "./shortcuts.ts";
import { SIDEBAR_DEFAULT, SIDEBAR_MAX, SIDEBAR_MIN } from "./layout.ts";
import { ResizeHandle } from "./ResizeHandle.tsx";
import { folderName } from "./tabs.ts";
import { RenameInput } from "./Tabs.tsx";

/** "just now", "5 min ago", "3 h ago", "yesterday", or a date. */
export function ago(seconds: number, now = Date.now() / 1000): string {
  const delta = Math.max(0, now - seconds);
  if (delta < 60) return "just now";
  if (delta < 3600) return `${Math.floor(delta / 60)} min ago`;
  if (delta < 86400) return `${Math.floor(delta / 3600)} h ago`;
  if (delta < 172800) return "yesterday";
  return new Date(seconds * 1000).toLocaleDateString();
}

/**
 * The sessions saved in the memory database the agent86 CLI shares, newest first: click one to
 * reopen it (in its own folder when the app knows it, else after asking), or its ✎ to rename it.
 * Sessions open in a tab are marked.
 */
export function Sidebar({
  list,
  width = SIDEBAR_DEFAULT,
  onResize,
  openSessions,
  busy,
  onNew,
  onOpen,
  onRename,
  onRefresh,
  onSettings,
  settingsOpen,
  onMemory,
  memoryOpen,
  onJobs,
  jobsBadge = 0,
  jobsOpen = false,
  update = null,
  onUpdate,
  onLogs,
  logsOpen = false,
}: {
  list: SessionList | null;
  /** Pixels; the right edge drags between the panel's limits. */
  width?: number;
  onResize?: (width: number) => void;
  /** Session ids open in tabs. */
  openSessions: ReadonlySet<string>;
  /** A thread is being opened; the buttons wait. */
  busy: boolean;
  onNew: () => void;
  onOpen: (session: SessionSummary) => void;
  /** Give a saved session a new title. */
  onRename?: (session: SessionSummary, title: string) => void;
  onRefresh: () => void;
  onSettings: () => void;
  /** The settings view is showing. */
  settingsOpen: boolean;
  onMemory: () => void;
  memoryOpen: boolean;
  /** The scheduled jobs panel. */
  onJobs?: () => void;
  jobsOpen?: boolean;
  /** How many jobs have news since the user last looked (new, ended, or waiting). */
  jobsBadge?: number;
  /** A newer version the startup check found. */
  update?: UpdateInfo | null;
  onUpdate?: () => void;
  onLogs?: () => void;
  logsOpen?: boolean;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  return (
    <aside
      style={{ width }}
      className="relative flex shrink-0 flex-col border-r border-border bg-panel text-sm"
    >
      <div className="flex items-center gap-2 border-b border-border p-2">
        <img src="/agent86-logo.png" alt="" width={24} height={24} />
        <button
          type="button"
          onClick={onNew}
          disabled={busy}
          title={`New thread (${modLabel()}T)`}
          className="flex-1 rounded bg-accent px-2 py-1 text-sm font-medium text-bg disabled:opacity-50"
        >
          New thread…
        </button>
      </div>
      <div className="flex items-center justify-between px-3 pt-2 pb-1 text-xs text-muted">
        <span>Sessions</span>
        <button
          type="button"
          onClick={onRefresh}
          className="rounded px-1 hover:bg-panel-2 hover:text-text"
          title="Refresh"
          aria-label="Refresh sessions"
        >
          ↻
        </button>
      </div>
      <nav className="flex-1 overflow-y-auto pb-2" aria-label="Sessions">
        {list?.problem && <p className="px-3 py-1 text-xs text-muted">{list.problem}</p>}
        {list && !list.problem && list.sessions.length === 0 && (
          <p className="px-3 py-1 text-xs text-muted">No saved sessions yet.</p>
        )}
        <ul>
          {list?.sessions.map((session) => {
            const open = openSessions.has(session.id);
            const title = session.title ?? "(untitled)";
            if (editing === session.id) {
              return (
                <li key={session.id} className="flex px-3 py-1.5">
                  <RenameInput
                    initial={session.title ?? ""}
                    onDone={(value) => {
                      setEditing(null);
                      if (value && value !== session.title) onRename?.(session, value);
                    }}
                  />
                </li>
              );
            }
            return (
              <li key={session.id} className="group relative">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onOpen(session)}
                  className="block w-full px-3 py-1.5 text-left hover:bg-panel-2 disabled:opacity-60"
                  title={session.workspace ?? "Folder not known: you will be asked for it"}
                >
                  <span className="flex items-center gap-1.5 pr-5">
                    {open && (
                      <span className="text-accent" aria-label="open">
                        ●
                      </span>
                    )}
                    <span className="truncate">{title}</span>
                    {session.jobRun && (
                      <span
                        className={`shrink-0 rounded px-1 text-xs ${
                          session.jobRun.status === "parked"
                            ? "bg-warn/20 text-warn"
                            : "bg-panel-2 text-muted"
                        }`}
                        title={`The last run of scheduled job ${session.jobRun.jobId} (${session.jobRun.status})${
                          session.jobRun.readOnly ? ": read-only until it is continued" : ""
                        }`}
                      >
                        {session.jobRun.status === "parked" ? "⏰ waiting" : "⏰ job"}
                      </span>
                    )}
                  </span>
                  <span className="flex gap-2 text-xs text-muted">
                    <span className="truncate">
                      {session.workspace ? folderName(session.workspace) : "folder unknown"}
                    </span>
                    <span className="ml-auto shrink-0">{ago(session.updatedAt)}</span>
                  </span>
                </button>
                {onRename && (
                  <button
                    type="button"
                    onClick={() => setEditing(session.id)}
                    title="Rename"
                    aria-label={`Rename ${title}`}
                    className="absolute top-1 right-1 rounded px-1 text-xs text-muted opacity-0 group-hover:opacity-100 hover:bg-panel hover:text-text focus:opacity-100"
                  >
                    ✎
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      </nav>
      {list?.note && (
        <p className="border-t border-border px-3 py-2 text-xs text-warn" role="note">
          {list.note}
        </p>
      )}
      <div className="space-y-0.5 border-t border-border p-2">
        {update && (
          <button
            type="button"
            onClick={onUpdate}
            className="w-full rounded border border-accent px-2 py-1 text-left text-xs text-accent hover:bg-panel-2"
          >
            Version {update.version} is available…
          </button>
        )}
        <button
          type="button"
          onClick={onMemory}
          aria-pressed={memoryOpen}
          className={`w-full rounded px-2 py-1 text-left text-sm hover:bg-panel-2 ${
            memoryOpen ? "bg-panel-2 text-text" : "text-muted"
          }`}
        >
          🧠 Memory
        </button>
        {onJobs && (
          <button
            type="button"
            onClick={onJobs}
            aria-pressed={jobsOpen}
            className={`w-full rounded px-2 py-1 text-left text-sm hover:bg-panel-2 ${
              jobsOpen ? "bg-panel-2 text-text" : "text-muted"
            }`}
          >
            ⏰ Jobs
            {jobsBadge > 0 && (
              <span
                aria-label={`${jobsBadge} ${jobsBadge === 1 ? "job" : "jobs"} to look at`}
                className="ml-1.5 rounded-full bg-warn/25 px-1.5 text-xs text-warn"
              >
                {jobsBadge}
              </span>
            )}
          </button>
        )}
        <button
          type="button"
          onClick={onLogs}
          aria-pressed={logsOpen}
          className={`w-full rounded px-2 py-1 text-left text-sm hover:bg-panel-2 ${
            logsOpen ? "bg-panel-2 text-text" : "text-muted"
          }`}
        >
          📜 Logs
        </button>
        <button
          type="button"
          onClick={onSettings}
          aria-pressed={settingsOpen}
          title={`Settings (${modLabel()},)`}
          className={`w-full rounded px-2 py-1 text-left text-sm hover:bg-panel-2 ${
            settingsOpen ? "bg-panel-2 text-text" : "text-muted"
          }`}
        >
          ⚙ Settings
        </button>
      </div>
      {onResize && (
        <ResizeHandle
          width={width}
          onResize={onResize}
          label="Resize sessions panel"
          min={SIDEBAR_MIN}
          max={SIDEBAR_MAX}
          reset={SIDEBAR_DEFAULT}
          edge="right"
        />
      )}
    </aside>
  );
}
