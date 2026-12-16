import { useState } from "react";
import type { ContinueOutcome } from "../desktop-client/backend.ts";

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

/** What Continue did: a terminal opened, or why not; and the command, to copy, either way. */
export function ContinueResult({ outcome, done }: { outcome: ContinueOutcome; done: string }) {
  return (
    <div aria-label="Continue" className="space-y-1 text-xs">
      <p className={outcome.opened ? "text-muted" : "text-warn"}>
        {outcome.opened
          ? `Opened a terminal on the command below; ${done}`
          : (outcome.note ?? "No terminal was opened.")}
      </p>
      <div className="flex items-center gap-1">
        <code className="font-mono break-all">{outcome.command}</code>
        <CopyCommand command={outcome.command} />
      </div>
    </div>
  );
}
