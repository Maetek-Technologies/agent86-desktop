// Checks that "Status at a glance" in docs/PROJECT_PLAN.md keeps up with the rest of the plan and
// with the releases: `pnpm check:plan`, run in CI. It finds missing rows and statuses that
// contradict the version; whether a phase has really started is for whoever changes it (CLAUDE.md).
import { readdirSync, readFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8").replaceAll("\r\n", "\n");
const plan = read("docs/PROJECT_PLAN.md");
const { version } = JSON.parse(read("package.json"));

const STATUSES = [
  "Done",
  "Releasing",
  "In progress",
  "Next",
  "Planned",
  "Blocked",
  "Backlog",
  "Undecided",
];
const problems = [];

/** The text from a `## ` heading to the next one. */
function section(heading) {
  const start = plan.indexOf(`\n## ${heading}\n`);
  if (start < 0) {
    problems.push(`the plan has no section "${heading}"`);
    return "";
  }
  const end = plan.indexOf("\n## ", start + 1);
  return plan.slice(start, end < 0 ? undefined : end);
}

/** What `pattern` captures in a section; finding nothing means the plan's layout changed. */
function find(heading, pattern) {
  const found = [...section(heading).matchAll(pattern)].map((match) => match[1]);
  if (found.length === 0) problems.push(`nothing recognized in "${heading}"; update this script`);
  return found;
}

const compare = (a, b) => a.localeCompare(b, "en", { numeric: true });
const isVersion = (name) => /^\d+\.\d+\.\d+$/.test(name);

const status = section("Status at a glance");
const rows = new Map();
for (const line of status.split("\n").filter((text) => text.startsWith("|"))) {
  const [name = "", , state = ""] = line
    .split("|")
    .slice(1, -1)
    .map((cell) => cell.trim());
  if (name === "Phase" || name.startsWith("---") || name.startsWith("**")) continue;
  if (rows.has(name)) problems.push(`${name} is listed twice`);
  if (!STATUSES.includes(state)) problems.push(`${name} has an unknown status "${state}"`);
  rows.set(name, state);
}

const released = readdirSync(new URL("docs/releases/", root))
  .map((file) => /^v(\d+\.\d+\.\d+)\.md$/.exec(file)?.[1])
  .filter(Boolean);
const unlisted = /Queue items ([\d,\sand]+?) are not listed/.exec(status)?.[1].match(/\d+/g) ?? [];
const queue = find("7a. Next releases", /^\| (\d+) \| \*\*(?=[^|]*\|[^|]*\|$)/gm);
const expected = new Set([
  version,
  ...released,
  ...find("7. Milestones", /^\| \*\*(M\d+)\*\*/gm),
  ...find("7b. Build assignments", /^\| \*\*(\d+\.\d+\.\d+)\*\*/gm),
  ...queue.filter((item) => !unlisted.includes(item)).map((item) => `Item ${item}`),
]);
for (const name of expected) {
  if (!rows.has(name)) problems.push(`${name} has no row`);
}

for (const [name, state] of rows) {
  if (!isVersion(name)) continue;
  const order = compare(name, version);
  if (order < 0 && state !== "Done") {
    problems.push(`${name} is older than the app's version, ${version}, but is "${state}"`);
  }
  if (order === 0 && state !== "Done" && state !== "Releasing") {
    problems.push(`${name} is the app's version but is "${state}", not Releasing or Done`);
  }
  if (order > 0 && (state === "Done" || state === "Releasing")) {
    problems.push(`${name} is "${state}" but the app's version is ${version}`);
  }
}

if (problems.length > 0) {
  console.error('"Status at a glance" in docs/PROJECT_PLAN.md is out of date:');
  for (const problem of problems) console.error(`- ${problem}`);
  process.exit(1);
}
console.log(`Status at a glance: ${rows.size} rows, up to date with ${version}.`);
