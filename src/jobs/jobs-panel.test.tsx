// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cancelJob,
  continueJob,
  installScheduler,
  listJobs,
  runJob,
  schedulerStatus,
} from "../desktop-client/backend.ts";
import type { JobInfo, JobList, SchedulerStatus } from "../desktop-client/backend.ts";
import { describeRun, describeStatus, JobsPanel } from "./JobsPanel.tsx";

vi.mock("../desktop-client/backend.ts", () => ({
  listJobs: vi.fn(),
  cancelJob: vi.fn(() => Promise.resolve()),
  schedulerStatus: vi.fn(),
  installScheduler: vi.fn(),
  runJob: vi.fn(),
  continueJob: vi.fn(),
}));

const STATUS: SchedulerStatus = {
  cli: "/usr/local/bin/agent86",
  cliVersion: "agent86 1.5.0",
  cliSupportsJobs: true,
  service: "active",
  entryBinary: "/usr/local/bin/agent86",
  entryBinaryExists: true,
  detail: null,
};

function job(id: string, overrides: Partial<JobInfo> = {}): JobInfo {
  return {
    id,
    task: `task of ${id}`,
    schedule: "every 2 hours",
    workspace: "/work/repo",
    approval: "ask",
    agent: null,
    tools: null,
    model: "anthropic:claude",
    modelSource: "modelDefault",
    enabled: true,
    nextFire: 1_797_332_400,
    createdAt: 1_797_325_200,
    createdIn: "s-create",
    runCount: 0,
    lastRun: null,
    ...overrides,
  };
}

const PARKED = job("job-0000000a", {
  task: "summarize the open issues",
  approval: "auto",
  model: "ollama:small",
  modelSource: "specialist",
  agent: "triager",
  runCount: 3,
  lastRun: {
    status: "parked",
    sessionId: "s-run",
    startedAt: 1_797_325_200,
    endedAt: 1_797_325_290,
    costUsd: 0.0125,
    output: "Allow write_file on notes.md?",
  },
});

function jobs(list: JobInfo[], enabled = true): JobList {
  return { jobs: list, store: "/home/u/.agent86/schedule.json", enabled };
}

beforeEach(() => {
  vi.mocked(listJobs).mockResolvedValue(jobs([PARKED, job("job-0000000b")]));
  vi.mocked(schedulerStatus).mockResolvedValue(STATUS);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("describeStatus", () => {
  const with_ = (patch: Partial<SchedulerStatus>) => describeStatus({ ...STATUS, ...patch });

  it("says jobs will fire only when the timer is active and its binary is there", () => {
    expect(with_({})).toMatchObject({ tone: "ok", action: null });
    expect(with_({ entryBinaryExists: false })).toMatchObject({
      tone: "warn",
      action: "Repair",
    });
    expect(with_({ entryBinaryExists: false }).text).toContain("which is gone");
  });

  it("offers Install or Repair for each state the timer can be in", () => {
    expect(with_({ service: "notInstalled", entryBinary: null }).action).toBe("Install");
    expect(with_({ service: "inactive" }).action).toBe("Repair");
    expect(with_({ service: "unanswered" }).action).toBe("Repair");
    expect(with_({ service: "unknown" }).action).toBe("Install");
  });

  it("offers nothing without a CLI that has jobs", () => {
    const none = with_({ cli: null, cliVersion: null, service: "notChecked" });
    expect(none).toMatchObject({ tone: "warn", action: null });
    expect(none.text).toContain("was not found");
    const old = with_({ cliVersion: "agent86 1.4.0", cliSupportsJobs: false });
    expect(old.action).toBeNull();
    expect(old.text).toContain("agent86 1.4.0 has no scheduled jobs");
  });
});

describe("JobsPanel", () => {
  it("lists jobs with their model, last run, and a parked run's question", async () => {
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000a" });
    expect(within(card).getByText("summarize the open issues")).toBeTruthy();
    expect(within(card).getByText("every 2 hours")).toBeTruthy();
    expect(within(card).getByText("/work/repo")).toBeTruthy();
    expect(within(card).getByText("auto")).toBeTruthy();
    expect(within(card).getByText("ollama:small")).toBeTruthy();
    expect(within(card).getByText(/its specialist's/)).toBeTruthy();
    expect(within(card).getByText("triager")).toBeTruthy();
    expect(within(card).getByText("parked")).toBeTruthy();
    expect(within(card).getByText("$0.0125")).toBeTruthy();
    expect(within(card).getByText("Waiting for your approval:")).toBeTruthy();
    expect(within(card).getByText("Allow write_file on notes.md?")).toBeTruthy();

    const other = screen.getByRole("listitem", { name: "Job job-0000000b" });
    expect(within(other).getByText(/Not run yet/)).toBeTruthy();
    expect(await screen.findByText("Jobs will fire: the CLI's timer is active.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Install|Repair/ })).toBeNull();
  });

  it("cancels a job only after asking", async () => {
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    fireEvent.click(within(card).getByRole("button", { name: "cancel" }));
    const ask = within(card).getByRole("alertdialog", { name: "Cancel job job-0000000b?" });
    fireEvent.click(within(ask).getByRole("button", { name: "Keep" }));
    expect(cancelJob).not.toHaveBeenCalled();

    fireEvent.click(within(card).getByRole("button", { name: "cancel" }));
    fireEvent.click(within(card).getByRole("button", { name: "Cancel job" }));
    await waitFor(() =>
      expect(screen.queryByRole("listitem", { name: "Job job-0000000b" })).toBeNull(),
    );
    expect(cancelJob).toHaveBeenCalledWith("job-0000000b");
    expect(screen.getByRole("listitem", { name: "Job job-0000000a" })).toBeTruthy();
  });

  it("shows why a cancel failed and keeps the job", async () => {
    vi.mocked(cancelJob).mockRejectedValueOnce("There is no scheduled job job-0000000b.");
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    fireEvent.click(within(card).getByRole("button", { name: "cancel" }));
    fireEvent.click(within(card).getByRole("button", { name: "Cancel job" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no scheduled job");
    expect(screen.getByRole("listitem", { name: "Job job-0000000b" })).toBeTruthy();
  });

  it("installs the timer after asking, shows its output and the command, and checks again", async () => {
    vi.mocked(schedulerStatus)
      .mockResolvedValueOnce({ ...STATUS, service: "notInstalled", entryBinary: null })
      .mockResolvedValueOnce(STATUS);
    vi.mocked(installScheduler).mockResolvedValue({
      success: true,
      output:
        "installed com.maetek.agent86.schedule\nwarning: OPENAI_API_KEY is only in your environment",
      command: "agent86 schedule install-service",
    });
    render(<JobsPanel onClose={() => {}} />);
    expect(await screen.findByText(/timer is not installed/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Install…" }));
    const ask = screen.getByRole("alertdialog", { name: "Install the CLI's timer?" });
    fireEvent.click(within(ask).getByRole("button", { name: "Not now" }));
    expect(installScheduler).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Install…" }));
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    const output = await screen.findByLabelText("Install output");
    expect(within(output).getByText("Installed.")).toBeTruthy();
    expect(within(output).getByText(/only in your environment/)).toBeTruthy();
    expect(within(output).getByText("agent86 schedule install-service")).toBeTruthy();
    expect(await screen.findByText("Jobs will fire: the CLI's timer is active.")).toBeTruthy();
    expect(schedulerStatus).toHaveBeenCalledTimes(2);
  });

  it("says when the CLI is too old, jobs are off, or the store cannot be read", async () => {
    vi.mocked(schedulerStatus).mockResolvedValue({
      ...STATUS,
      cliVersion: "agent86 1.4.0",
      cliSupportsJobs: false,
      service: "notChecked",
      entryBinary: null,
      entryBinaryExists: null,
    });
    vi.mocked(listJobs).mockResolvedValue(jobs([], false));
    render(<JobsPanel onClose={() => {}} />);
    expect(await screen.findByText(/agent86 1.4.0 has no scheduled jobs/)).toBeTruthy();
    expect(screen.getByText(/enabled = false/)).toBeTruthy();
    expect(screen.getByText(/No scheduled jobs/)).toBeTruthy();
    cleanup();

    vi.mocked(listJobs).mockRejectedValue(
      "/home/u/.agent86/schedule.json was written by a newer agent86 (format 2)",
    );
    render(<JobsPanel onClose={() => {}} />);
    expect((await screen.findByRole("alert")).textContent).toContain("newer agent86");
  });

  it("runs a job now only after asking, shows it running, then how it ended", async () => {
    let finish: (outcome: { result: "ok"; message: string }) => void = () => {};
    vi.mocked(runJob).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    fireEvent.click(within(card).getByRole("button", { name: "run now" }));
    const ask = within(card).getByRole("alertdialog", { name: "Run job job-0000000b now?" });
    expect(ask.textContent).toContain("with approval ask");
    fireEvent.click(within(ask).getByRole("button", { name: "Not now" }));
    expect(runJob).not.toHaveBeenCalled();

    fireEvent.click(within(card).getByRole("button", { name: "run now" }));
    fireEvent.click(within(card).getByRole("button", { name: "Run now" }));
    expect(runJob).toHaveBeenCalledWith("job-0000000b");
    expect(await within(card).findByText("Running now in the agent86 CLI…")).toBeTruthy();
    expect(within(card).queryByRole("button", { name: "run now" })).toBeNull();

    const listed = vi.mocked(listJobs).mock.calls.length;
    finish({ result: "ok", message: "job job-0000000b: ok (session s1)" });
    const result = await within(card).findByLabelText("Run now");
    expect(within(result).getByText("The run finished.")).toBeTruthy();
    await waitFor(() => expect(vi.mocked(listJobs).mock.calls.length).toBeGreaterThan(listed));
    expect(within(card).queryByText("Running now in the agent86 CLI…")).toBeNull();
  });

  it("says when a run found the lock busy, or was not run, with the CLI's words", async () => {
    vi.mocked(runJob).mockResolvedValueOnce({
      result: "busy",
      message: "error: another scheduled run is in progress; try again when it ends",
    });
    render(<JobsPanel onClose={() => {}} />);
    let card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    fireEvent.click(within(card).getByRole("button", { name: "run now" }));
    fireEvent.click(within(card).getByRole("button", { name: "Run now" }));
    let result = await within(card).findByLabelText("Run now");
    expect(within(result).getByText(/Another scheduled run is in progress/)).toBeTruthy();
    cleanup();

    vi.mocked(runJob).mockRejectedValueOnce("The agent86 CLI was not found.");
    render(<JobsPanel onClose={() => {}} />);
    card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    fireEvent.click(within(card).getByRole("button", { name: "run now" }));
    fireEvent.click(within(card).getByRole("button", { name: "Run now" }));
    result = await within(card).findByLabelText("Run now");
    expect(within(result).getByText("The job was not run.")).toBeTruthy();
    expect(within(result).getByText("The agent86 CLI was not found.")).toBeTruthy();
  });

  it("offers Continue for a parked run, not Run now, and opens a terminal on it", async () => {
    vi.mocked(continueJob).mockResolvedValue({
      opened: true,
      command: "agent86 schedule continue job-0000000a",
      note: null,
    });
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000a" });
    expect(within(card).queryByRole("button", { name: "run now" })).toBeNull();
    const other = screen.getByRole("listitem", { name: "Job job-0000000b" });
    expect(within(other).queryByRole("button", { name: "Continue…" })).toBeNull();

    fireEvent.click(within(card).getByRole("button", { name: "Continue…" }));
    expect(continueJob).toHaveBeenCalledWith("job-0000000a");
    const result = await within(card).findByLabelText("Continue");
    expect(within(result).getByText(/Opened a terminal/)).toBeTruthy();
    expect(within(result).getByText("agent86 schedule continue job-0000000a")).toBeTruthy();
  });

  it("gives the command to copy when no terminal opens", async () => {
    vi.mocked(listJobs).mockResolvedValue(
      jobs([
        job("job-0000000c", {
          lastRun: {
            status: "interrupted",
            sessionId: "s-run",
            startedAt: 1_797_325_200,
            endedAt: null,
            costUsd: null,
            output: null,
          },
        }),
      ]),
    );
    vi.mocked(continueJob).mockResolvedValue({
      opened: false,
      command: "agent86 schedule continue job-0000000c",
      note: "No terminal was found; run the command in yours.",
    });
    const writeText = vi.fn(() => Promise.resolve());
    Object.assign(navigator, { clipboard: { writeText } });
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000c" });
    expect(within(card).getByRole("button", { name: "run now" })).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: "Continue…" }));
    const result = await within(card).findByLabelText("Continue");
    expect(within(result).getByText(/No terminal was found/)).toBeTruthy();
    fireEvent.click(within(result).getByRole("button", { name: "Copy" }));
    expect(writeText).toHaveBeenCalledWith("agent86 schedule continue job-0000000c");
    expect(await within(result).findByRole("button", { name: "Copied" })).toBeTruthy();
  });

  it("does not offer Run now while jobs are off", async () => {
    vi.mocked(listJobs).mockResolvedValue(jobs([job("job-0000000b")], false));
    render(<JobsPanel onClose={() => {}} />);
    const card = await screen.findByRole("listitem", { name: "Job job-0000000b" });
    expect(within(card).queryByRole("button", { name: "run now" })).toBeNull();
    expect(within(card).getByRole("button", { name: "cancel" })).toBeTruthy();
  });
});

describe("describeRun", () => {
  it("words each way Run now can end", () => {
    expect(describeRun({ result: "ok", message: "" }).tone).toBe("ok");
    expect(describeRun({ result: "parked", message: "" }).text).toContain("Continue");
    expect(describeRun({ result: "ended", message: "" }).tone).toBe("error");
    expect(describeRun({ result: "busy", message: "" }).tone).toBe("warn");
    expect(describeRun({ result: "notRun", message: "" }).text).toBe("The job was not run.");
  });
});
