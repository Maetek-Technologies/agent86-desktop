import { useCallback, useEffect, useState } from "react";
import {
  cancelJob,
  continueJob,
  installScheduler,
  listJobs,
  runJob,
  schedulerStatus,
} from "../desktop-client/backend.ts";
import type {
  ContinueOutcome,
  InstallOutcome,
  JobInfo,
  JobList,
  RunNowOutcome,
  RunState,
  SchedulerStatus,
} from "../desktop-client/backend.ts";

function when(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString();
}

const MODEL_SOURCE: Record<JobInfo["modelSource"], string> = {
  job: "the job's own",
  specialist: "its specialist's",
  scheduleDefault: "the CLI's [schedule] default_model",
  modelDefault: "the CLI's [model] default",
};

const RUN_TONE: Record<RunState, string> = {
  running: "bg-accent/20 text-accent",
  ok: "bg-ok/15 text-ok",
  parked: "bg-warn/20 text-warn",
  stopped: "bg-warn/20 text-warn",
  interrupted: "bg-warn/20 text-warn",
  failed: "bg-error/15 text-error",
  expired: "bg-error/15 text-error",
  missed: "bg-error/15 text-error",
};

/** The last runs `agent86 schedule continue` takes up. */
const CONTINUABLE: ReadonlySet<RunState> = new Set([
  "parked",
  "interrupted",
  "stopped",
  "failed",
  "expired",
]);

/** The last runs that stop a job from starting another (agent86's `RunStatus::holds_job`). */
const HOLDS: ReadonlySet<RunState> = new Set(["running", "parked"]);

/** What Run now's outcome means, in words. */
export function describeRun(outcome: RunNowOutcome): {
  text: string;
  tone: "ok" | "warn" | "error";
} {
  switch (outcome.result) {
    case "ok":
      return { text: "The run finished.", tone: "ok" };
    case "parked":
      return {
        text: "The run is waiting for your approval: Continue answers it at a terminal.",
        tone: "warn",
      };
    case "ended":
      return { text: "The run ended without finishing.", tone: "error" };
    case "busy":
      return {
        text: "Another scheduled run is in progress, so this one did not start; try again when it ends.",
        tone: "warn",
      };
    default:
      return { text: "The job was not run.", tone: "error" };
  }
}

/** Whether jobs will fire, in words, and whether Install (or Repair) would help. */
export function describeStatus(status: SchedulerStatus): {
  text: string;
  tone: "ok" | "warn";
  action: "Install" | "Repair" | null;
} {
  if (status.cli === null) {
    return {
      text: "The agent86 CLI was not found, so jobs will not fire. Jobs run in the CLI: install agent86 1.5.0 or later.",
      tone: "warn",
      action: null,
    };
  }
  if (!status.cliSupportsJobs) {
    return {
      text: `${status.cliVersion ?? "The agent86 CLI"} has no scheduled jobs; update it to 1.5.0 or later.`,
      tone: "warn",
      action: null,
    };
  }
  if (status.entryBinaryExists === false) {
    return {
      text: `The CLI's timer runs ${status.entryBinary ?? "a binary"}, which is gone, so jobs will not fire.`,
      tone: "warn",
      action: "Repair",
    };
  }
  switch (status.service) {
    case "active":
      return { text: "Jobs will fire: the CLI's timer is active.", tone: "ok", action: null };
    case "notInstalled":
      return {
        text: "The CLI's timer is not installed, so jobs will not fire.",
        tone: "warn",
        action: "Install",
      };
    case "inactive":
      return {
        text: "The CLI's timer is installed but not active, so jobs will not fire.",
        tone: "warn",
        action: "Repair",
      };
    case "unanswered":
      return {
        text: "The CLI's timer is installed, but the service manager could not be asked whether it is active.",
        tone: "warn",
        action: "Repair",
      };
    default:
      return {
        text: "Could not tell whether jobs will fire.",
        tone: "warn",
        action: "Install",
      };
  }
}

/**
 * The agent86 CLI's scheduled jobs (agent86 1.5.0). The app does not run them: the CLI's per-user
 * OS timer does, under the CLI's configuration. The panel says whether that timer will fire,
 * offers to install or repair it, lists every job with the model a run will use and its last run
 * (a parked run's question included), runs a job now or cancels it after asking, and continues
 * a job's last run by opening the user's terminal on `agent86 schedule continue`.
 */
export function JobsPanel({ onClose }: { onClose: () => void }) {
  const [list, setList] = useState<JobList | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [status, setStatus] = useState<SchedulerStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<{ id: string; action: "cancel" | "run" } | null>(
    null,
  );
  const [running, setRunning] = useState<ReadonlySet<string>>(new Set());
  const [ran, setRan] = useState<Record<string, RunNowOutcome>>({});
  const [continued, setContinued] = useState<Record<string, ContinueOutcome>>({});
  const [installAsked, setInstallAsked] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [installed, setInstalled] = useState<InstallOutcome | null>(null);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadJobs = useCallback(() => {
    listJobs().then(
      (jobs) => {
        setList(jobs);
        setListError(null);
      },
      (e: unknown) => setListError(String(e)),
    );
  }, []);

  // Sets state only when the answer comes; callers clear what they want cleared first.
  const loadStatus = useCallback(() => {
    schedulerStatus().then(
      (answer) => {
        setStatus(answer);
        setStatusError(null);
      },
      (e: unknown) => setStatusError(String(e)),
    );
  }, []);

  useEffect(() => {
    loadJobs();
    loadStatus();
  }, [loadJobs, loadStatus]);

  /** Check the status again, showing "Checking…" meanwhile. */
  const recheck = () => {
    setStatus(null);
    setStatusError(null);
    loadStatus();
  };

  const refresh = () => {
    setConfirming(null);
    setError(null);
    setRan({});
    setContinued({});
    loadJobs();
    recheck();
  };

  /** Run `job` now and wait for the run to end; the list shows it running meanwhile. */
  async function runNow(job: JobInfo) {
    setConfirming(null);
    setRunning((current) => new Set(current).add(job.id));
    setRan(({ [job.id]: _, ...rest }) => rest);
    setContinued(({ [job.id]: _, ...rest }) => rest);
    // The CLI records the run as running once it starts; show that while it goes on.
    const shown = setTimeout(loadJobs, 1500);
    let outcome: RunNowOutcome;
    try {
      outcome = await runJob(job.id);
    } catch (e) {
      outcome = { result: "notRun", message: String(e) };
    }
    clearTimeout(shown);
    setRan((current) => ({ ...current, [job.id]: outcome }));
    setRunning((current) => {
      const next = new Set(current);
      next.delete(job.id);
      return next;
    });
    loadJobs();
  }

  async function continueAtTerminal(job: JobInfo) {
    let outcome: ContinueOutcome;
    try {
      outcome = await continueJob(job.id);
    } catch (e) {
      outcome = {
        opened: false,
        command: `agent86 schedule continue ${job.id}`,
        note: String(e),
      };
    }
    setContinued((current) => ({ ...current, [job.id]: outcome }));
  }

  async function cancel(job: JobInfo) {
    setConfirming(null);
    setWorking(true);
    try {
      await cancelJob(job.id);
      setError(null);
      setList((current) =>
        current ? { ...current, jobs: current.jobs.filter((j) => j.id !== job.id) } : current,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setWorking(false);
    }
  }

  async function install() {
    setInstallAsked(false);
    setInstalling(true);
    setInstalled(null);
    try {
      setInstalled(await installScheduler());
    } catch (e) {
      setInstalled({
        success: false,
        output: String(e),
        command: "agent86 schedule install-service",
      });
    } finally {
      setInstalling(false);
      recheck();
    }
  }

  const described = status ? describeStatus(status) : null;

  return (
    <aside aria-label="Scheduled jobs" className="flex min-h-0 flex-col bg-panel text-sm">
      <div className="flex items-center gap-2 border-b border-border px-3 py-2 font-semibold">
        <span aria-hidden>⏰</span>
        <span>Scheduled jobs</span>
        <button
          type="button"
          aria-label="Refresh jobs"
          title="Refresh"
          onClick={refresh}
          className="ml-auto rounded px-1 text-muted hover:text-text"
        >
          ↻
        </button>
        <button
          type="button"
          aria-label="Close scheduled jobs"
          onClick={onClose}
          className="rounded px-1 text-muted hover:text-text"
        >
          ✕
        </button>
      </div>

      <section
        aria-label="Scheduler"
        className="space-y-1.5 border-b border-border px-3 py-2 text-xs"
      >
        {status === null && statusError === null && (
          <p role="status" className="text-muted">
            Checking whether jobs will fire…
          </p>
        )}
        {statusError && (
          <p role="alert" className="text-error">
            {statusError}
          </p>
        )}
        {described && (
          <p role="status" className={described.tone === "ok" ? "text-ok" : "text-warn"}>
            {described.text}
          </p>
        )}
        {list && !list.enabled && (
          <p className="text-warn">
            Jobs are off in the CLI&apos;s config ([schedule] enabled = false): nothing runs.
          </p>
        )}
        {status?.detail && (
          <pre className="max-h-32 overflow-auto rounded bg-panel-2 p-1.5 whitespace-pre-wrap text-muted">
            {status.detail}
          </pre>
        )}
        {described?.action && !installAsked && !installing && (
          <button
            type="button"
            onClick={() => setInstallAsked(true)}
            className="rounded border border-accent px-2 py-0.5 text-accent hover:bg-panel-2"
          >
            {described.action}…
          </button>
        )}
        {installAsked && (
          <div
            role="alertdialog"
            aria-label="Install the CLI's timer?"
            className="space-y-1.5 rounded border border-border bg-panel-2 p-2"
          >
            <p>
              This runs <code className="font-mono">agent86 schedule install-service</code> with
              your login shell&apos;s environment. It adds one entry to your own user&apos;s
              scheduler (a LaunchAgent, a systemd user timer, or a Task Scheduler task) that runs
              due jobs every minute, or replaces the one there.
            </p>
            <div className="flex gap-1">
              <button
                type="button"
                onClick={() => setInstallAsked(false)}
                className="rounded border border-border px-1.5 hover:border-accent"
              >
                Not now
              </button>
              <button
                type="button"
                onClick={() => void install()}
                className="rounded border border-accent px-1.5 text-accent hover:bg-panel"
              >
                {described?.action ?? "Install"}
              </button>
            </div>
          </div>
        )}
        {installing && (
          <p role="status" className="text-muted">
            Running agent86 schedule install-service…
          </p>
        )}
        {installed && (
          <div aria-label="Install output" className="space-y-1">
            <p className={installed.success ? "text-ok" : "text-error"}>
              {installed.success ? "Installed." : "Install failed."}
            </p>
            {installed.output && (
              <pre className="max-h-48 overflow-auto rounded bg-panel-2 p-1.5 whitespace-pre-wrap">
                {installed.output}
              </pre>
            )}
            <p className="text-muted">
              You can also run it yourself at a terminal:{" "}
              <code className="font-mono">{installed.command}</code>
            </p>
          </div>
        )}
      </section>

      <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-3 py-2">
        {listError && (
          <p role="alert" className="text-xs text-error">
            {listError}
          </p>
        )}
        {list && list.jobs.length === 0 && (
          <p className="text-xs text-muted">
            No scheduled jobs. In the agent86 CLI, ask the agent to do something later or on a
            schedule; the jobs it creates show here.
          </p>
        )}
        {list && list.jobs.length > 0 && (
          <ul className="space-y-1.5" aria-label="Jobs">
            {list.jobs.map((job) => (
              <JobCard
                key={job.id}
                job={job}
                confirming={confirming?.id === job.id ? confirming.action : null}
                working={working}
                canRun={list.enabled && status?.cliSupportsJobs !== false}
                running={running.has(job.id)}
                ran={ran[job.id] ?? null}
                continued={continued[job.id] ?? null}
                onAsk={(action) => setConfirming({ id: job.id, action })}
                onKeep={() => setConfirming(null)}
                onCancel={() => void cancel(job)}
                onRun={() => void runNow(job)}
                onContinue={() => void continueAtTerminal(job)}
              />
            ))}
          </ul>
        )}
        {error && (
          <p role="alert" className="text-xs text-error">
            {error}
          </p>
        )}
        {list && (
          <p className="text-xs text-muted">
            Jobs run in the agent86 CLI, under its configuration, not the app&apos;s settings.
            Store: <span className="font-mono break-all">{list.store}</span>
          </p>
        )}
      </div>
    </aside>
  );
}

function CopyCommand({ command }: { command: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      onClick={() => {
        void navigator.clipboard?.writeText(command).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        });
      }}
      className="rounded px-1.5 text-muted hover:text-text"
    >
      {copied ? "Copied" : "Copy"}
    </button>
  );
}

const RAN_TONE = { ok: "text-ok", warn: "text-warn", error: "text-error" } as const;

function JobCard({
  job,
  confirming,
  working,
  canRun,
  running,
  ran,
  continued,
  onAsk,
  onKeep,
  onCancel,
  onRun,
  onContinue,
}: {
  job: JobInfo;
  confirming: "cancel" | "run" | null;
  working: boolean;
  canRun: boolean;
  running: boolean;
  ran: RunNowOutcome | null;
  continued: ContinueOutcome | null;
  onAsk: (action: "cancel" | "run") => void;
  onKeep: () => void;
  onCancel: () => void;
  onRun: () => void;
  onContinue: () => void;
}) {
  const run = job.lastRun;
  const held = run !== null && HOLDS.has(run.status);
  const canContinue = run !== null && CONTINUABLE.has(run.status) && !running;
  const described = ran ? describeRun(ran) : null;
  const next = !job.enabled
    ? "disabled"
    : job.nextFire === null
      ? "no more runs"
      : `next ${when(job.nextFire)}`;
  return (
    <li
      aria-label={`Job ${job.id}`}
      className="space-y-1 rounded border border-border bg-panel-2 p-2"
    >
      <div className="break-words whitespace-pre-wrap">{job.task}</div>
      <div className="flex flex-wrap gap-x-2 text-xs text-muted">
        <span>{job.schedule}</span>
        <span>·</span>
        <span>{next}</span>
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-x-2 text-xs text-muted">
        <dt>workspace</dt>
        <dd className="font-mono break-all">{job.workspace}</dd>
        <dt>approval</dt>
        <dd>{job.approval}</dd>
        <dt>model</dt>
        <dd>
          <span className="font-mono">{job.model}</span> ({MODEL_SOURCE[job.modelSource]})
        </dd>
        {job.agent && (
          <>
            <dt>specialist</dt>
            <dd>{job.agent}</dd>
          </>
        )}
        {job.tools && (
          <>
            <dt>tools</dt>
            <dd className="font-mono break-all">{job.tools.join(", ")}</dd>
          </>
        )}
      </dl>
      {run ? (
        <div className="space-y-1 text-xs">
          <div className="flex flex-wrap items-center gap-2 text-muted">
            <span className={`rounded px-1 ${RUN_TONE[run.status]}`}>{run.status}</span>
            <span>{when(run.endedAt ?? run.startedAt)}</span>
            {run.costUsd !== null && <span>${run.costUsd.toFixed(4)}</span>}
            <span className="font-mono">#{job.id}</span>
          </div>
          {run.status === "parked" && run.output ? (
            <div className="rounded border border-warn/50 bg-warn/10 p-1.5">
              <div className="font-semibold text-warn">Waiting for your approval:</div>
              <div className="break-words whitespace-pre-wrap">{run.output}</div>
            </div>
          ) : (
            run.output && (
              <details>
                <summary className="cursor-pointer text-muted">Output</summary>
                <div className="mt-1 break-words whitespace-pre-wrap">{run.output}</div>
              </details>
            )
          )}
        </div>
      ) : (
        <div className="text-xs text-muted">
          Not run yet. <span className="font-mono">#{job.id}</span>
        </div>
      )}
      {running && (
        <p role="status" className="text-xs text-accent">
          Running now in the agent86 CLI…
        </p>
      )}
      {ran && described && (
        <div aria-label="Run now" className="space-y-1 text-xs">
          <p className={RAN_TONE[described.tone]}>{described.text}</p>
          {ran.result !== "ok" && ran.result !== "parked" && ran.message && (
            <pre className="max-h-32 overflow-auto rounded bg-panel p-1.5 whitespace-pre-wrap text-muted">
              {ran.message}
            </pre>
          )}
        </div>
      )}
      {continued && (
        <div aria-label="Continue" className="space-y-1 text-xs">
          <p className={continued.opened ? "text-muted" : "text-warn"}>
            {continued.opened
              ? "Opened a terminal on the command below; refresh when it is done."
              : (continued.note ?? "No terminal was opened.")}
          </p>
          <div className="flex items-center gap-1">
            <code className="font-mono break-all">{continued.command}</code>
            <CopyCommand command={continued.command} />
          </div>
        </div>
      )}
      <div className="flex justify-end gap-1 text-xs">
        {confirming === "run" ? (
          <span
            role="alertdialog"
            aria-label={`Run job ${job.id} now?`}
            className="flex flex-wrap items-center gap-1"
          >
            Run this job now? It runs in the agent86 CLI as its schedule would, with approval{" "}
            {job.approval}.
            <button
              type="button"
              onClick={onKeep}
              className="rounded border border-border px-1.5 text-text hover:border-accent"
            >
              Not now
            </button>
            <button
              type="button"
              onClick={onRun}
              className="rounded border border-accent px-1.5 text-accent hover:bg-panel"
            >
              Run now
            </button>
          </span>
        ) : confirming === "cancel" ? (
          <span
            role="alertdialog"
            aria-label={`Cancel job ${job.id}?`}
            className="flex items-center gap-1"
          >
            Cancel this job? A run under way finishes.
            <button
              type="button"
              onClick={onKeep}
              className="rounded border border-border px-1.5 text-text hover:border-accent"
            >
              Keep
            </button>
            <button
              type="button"
              onClick={onCancel}
              className="rounded border border-error px-1.5 text-error hover:bg-error/10"
            >
              Cancel job
            </button>
          </span>
        ) : (
          <>
            {canContinue && (
              <button
                type="button"
                onClick={onContinue}
                title="Opens your terminal on agent86 schedule continue"
                className="rounded border border-warn px-1.5 text-warn hover:bg-warn/10"
              >
                Continue…
              </button>
            )}
            {canRun && !held && !running && (
              <button
                type="button"
                disabled={working}
                onClick={() => onAsk("run")}
                className="rounded px-1.5 text-muted hover:text-accent disabled:opacity-50"
              >
                run now
              </button>
            )}
            <button
              type="button"
              disabled={working}
              onClick={() => onAsk("cancel")}
              className="rounded px-1.5 text-muted hover:text-error disabled:opacity-50"
            >
              cancel
            </button>
          </>
        )}
      </div>
    </li>
  );
}
