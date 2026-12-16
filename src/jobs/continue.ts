import { continueJob } from "../desktop-client/backend.ts";
import type { ContinueOutcome } from "../desktop-client/backend.ts";

/**
 * Open the user's terminal on `agent86 schedule continue <jobId>`. Never rejects: a failure is an
 * outcome with the command to run by hand.
 */
export async function continueAtTerminal(jobId: string): Promise<ContinueOutcome> {
  try {
    return await continueJob(jobId);
  } catch (e) {
    return { opened: false, command: `agent86 schedule continue ${jobId}`, note: String(e) };
  }
}
