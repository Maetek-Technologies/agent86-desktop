import { describe, expect, it } from "vitest";
import type { JobRun } from "../desktop-client/backend.ts";
import { describeNow } from "./JobRunBanner.tsx";

const PARKED: JobRun = {
  jobId: "job-1",
  status: "parked",
  readOnly: true,
  question: "Allow?",
  workspace: "/w",
};

describe("describeNow", () => {
  it("says the run is still unfinished", () => {
    expect(describeNow(PARKED, { ...PARKED, status: "running" })).toBe("The run is still running.");
  });

  it("says to reopen the session once the run has moved on", () => {
    const text = describeNow(PARKED, { ...PARKED, status: "ok", readOnly: false, question: null });
    expect(text).toContain("The run is now ok.");
    expect(text).toContain("open the session again");
  });

  it("says when the session is no longer the job's last run", () => {
    expect(describeNow(PARKED, null)).toContain("no longer the job's last run");
    expect(describeNow(PARKED, { ...PARKED, jobId: "job-2" })).toContain("no longer");
  });
});
