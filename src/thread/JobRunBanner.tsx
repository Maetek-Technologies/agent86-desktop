import { useState } from "react";
import { jobRun } from "../desktop-client/backend.ts";
import type { ContinueOutcome, JobRun } from "../desktop-client/backend.ts";
import { continueAtTerminal } from "../jobs/continue.ts";
import { ContinueResult } from "../jobs/ContinueResult.tsx";

/** What the job store says of the run now, for Check again. */
export function describeNow(opened: JobRun, now: JobRun | null): string {
  if (now === null || now.jobId !== opened.jobId) {
    return "This session is no longer the job's last run (the job ran again, or was cancelled). Close this tab and open the session again from the list to carry on here.";
  }
  if (now.readOnly) {
    return `The run is still ${now.status}.`;
  }
  return `The run is now ${now.status}. Close this tab and open the session again from the list to carry on here from its latest steps.`;
}

/**
 * In place of the composer, for a thread opened on a scheduled job's unfinished run. The run is
 * continued by `agent86 schedule continue`, which keeps the job's record right; a turn here would
 * not, so the app refuses one (in Rust too). The thread stays read-only even after the run moves
 * on, since the CLI may have added to the session since it was read: reopening it reads it again.
 * Continue opens the user's terminal on that command; Check again says where the run is now.
 */
export function JobRunBanner({ run, sessionId }: { run: JobRun; sessionId: string }) {
  const [continued, setContinued] = useState<ContinueOutcome | null>(null);
  const [checking, setChecking] = useState(false);
  const [now, setNow] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function check() {
    setChecking(true);
    setError(null);
    try {
      setNow(describeNow(run, await jobRun(sessionId)));
    } catch (e) {
      setError(String(e));
    } finally {
      setChecking(false);
    }
  }

  return (
    <div
      role="region"
      aria-label="Job run"
      className="space-y-2 border-t border-border bg-panel px-4 py-3 text-sm"
    >
      <div className="mx-auto max-w-4xl space-y-2">
        <p>
          <span aria-hidden>⏰ </span>
          This session is scheduled job <span className="font-mono">{run.jobId}</span>&apos;s run,
          which is <strong>{run.status}</strong>. It is read-only here: the run is continued with{" "}
          <code className="font-mono">agent86 schedule continue</code>, which keeps the job&apos;s
          record right. Once it has been, close this tab and open the session again to carry on.
        </p>
        {run.question && (
          <div className="rounded border border-warn/50 bg-warn/10 p-2 text-xs">
            <div className="font-semibold text-warn">Waiting for your approval:</div>
            <div className="break-words whitespace-pre-wrap">{run.question}</div>
          </div>
        )}
        <div className="flex gap-2 text-xs">
          <button
            type="button"
            onClick={() => void continueAtTerminal(run.jobId).then(setContinued)}
            title="Opens your terminal on agent86 schedule continue"
            className="rounded border border-warn px-2 py-0.5 text-warn hover:bg-warn/10"
          >
            Continue…
          </button>
          <button
            type="button"
            disabled={checking}
            onClick={() => void check()}
            className="rounded border border-border px-2 py-0.5 text-muted hover:border-accent hover:text-text disabled:opacity-50"
          >
            {checking ? "Checking…" : "Check again"}
          </button>
        </div>
        {continued && <ContinueResult outcome={continued} done="check again when it is done." />}
        {now && (
          <p role="status" className="text-xs text-muted">
            {now}
          </p>
        )}
        {error && (
          <p role="alert" className="text-xs text-error">
            {error}
          </p>
        )}
      </div>
    </div>
  );
}
