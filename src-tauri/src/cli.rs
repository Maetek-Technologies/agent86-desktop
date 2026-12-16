//! The agent86 CLI, which runs scheduled jobs (docs/PROJECT_PLAN.md §7a, "1.5.0", step 2).
//!
//! The app never runs a job: the CLI's per-user OS entry calls `agent86 schedule tick` every
//! minute. The app finds the CLI, asks it whether that entry is installed and active
//! (`agent86 schedule status`), and later asks it to install the entry, run a job now, or cancel
//! one, so the run lock and the records stay the CLI's.
//!
//! A Finder-launched macOS app (or a Linux desktop session) does not have the user's shell
//! environment: its `PATH` lacks npm's, cargo's, and fnm's directories, and none of the user's
//! exported variables are set. `install-service` records `PATH` into the OS entry and warns about
//! keys found only in the environment, so the CLI must run with the environment the user's
//! terminal would give it. On macOS and Linux, that environment is read once from the user's
//! login shell (`$SHELL -i -l -c`, printing `env -0` between markers), and every CLI command then
//! runs directly with it: never through a shell string, so a job id is only ever an argument.
//! On Windows, apps already get the user's environment.
//!
//! The environment may hold secrets (provider keys exported in a shell profile). It is kept in
//! memory only to start the CLI with, and never logged, shown, or sent to the webview.
//!
//! `schedule status` prints text for people (agent86#229 asks for `--json`), so it is parsed
//! here defensively: anything not recognised is "unknown", with the CLI's own words.

use serde::Serialize;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use ts_rs::TS;

/// The first CLI with scheduled jobs.
pub const MIN_VERSION: (u64, u64, u64) = (1, 5, 0);

/// How long the login shell may take to print its environment.
const SHELL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a quick CLI command (`--version`, `schedule status`) may take.
pub const QUICK: Duration = Duration::from_secs(20);

/// What marks the environment in the login shell's output, around whatever its profile prints.
const MARK: &str = "__AGENT86_DESKTOP_ENV__";

/// A process environment. Its values may be secrets, so `Debug` shows only how many there are.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment(Vec<(OsString, OsString)>);

impl std::fmt::Debug for Environment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Environment({} variables)", self.0.len())
    }
}

impl Environment {
    /// The app's own.
    pub fn current() -> Self {
        Self(std::env::vars_os().collect())
    }

    pub fn var(&self, name: &str) -> Option<&OsStr> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key_matches(key, name))
            .map(|(_, value)| value.as_os_str())
    }

    /// Only tests build environments by hand.
    #[cfg(test)]
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self(
            pairs
                .iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                .collect(),
        )
    }
}

/// Environment names are case-insensitive on Windows.
fn key_matches(key: &OsStr, name: &str) -> bool {
    if cfg!(windows) {
        key.to_string_lossy().eq_ignore_ascii_case(name)
    } else {
        key == name
    }
}

/// The environment the user's terminal would give the CLI: on Windows the app's own; elsewhere
/// the login shell's, falling back to the app's own (with why) when the shell cannot give it.
pub fn user_environment() -> (Environment, Option<String>) {
    if cfg!(windows) {
        return (Environment::current(), None);
    }
    let current = Environment::current();
    let shell = current
        .var("SHELL")
        .filter(|shell| !shell.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    match login_environment(&shell, SHELL_TIMEOUT) {
        Ok(environment) => (environment, None),
        Err(why) => (
            current,
            Some(format!(
                "Could not read your login shell's environment ({why}), so the app's own is used."
            )),
        ),
    }
}

/// The environment `shell` prints as an interactive login shell, as a terminal would set it up.
pub fn login_environment(shell: &Path, timeout: Duration) -> Result<Environment, String> {
    let script = format!("printf '%s' '{MARK}'; env -0; printf '%s' '{MARK}'");
    let mut command = Command::new(shell);
    command.args(["-i", "-l", "-c", &script]);
    let output = run_with_timeout(command, timeout)?;
    if !output.success {
        return Err(format!("{} exited with an error", shell.display()));
    }
    parse_env_dump(&output.stdout_bytes)
        .ok_or_else(|| format!("{} printed no environment", shell.display()))
}

/// The variables between the two markers of `env -0` output; whatever a profile prints around
/// them is ignored.
fn parse_env_dump(bytes: &[u8]) -> Option<Environment> {
    let mark = MARK.as_bytes();
    let start = find(bytes, mark)? + mark.len();
    let length = find(&bytes[start..], mark)?;
    let vars = bytes[start..start + length]
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (key, value) = entry.split_once('=')?;
            (!key.is_empty()).then(|| (OsString::from(key), OsString::from(value)))
        })
        .collect::<Vec<_>>();
    (!vars.is_empty()).then_some(Environment(vars))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The `agent86` that `environment`'s `PATH` would run, as a shell would find it.
pub fn find_agent86(environment: &Environment) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["agent86.exe", "agent86.cmd"]
    } else {
        &["agent86"]
    };
    find_on_path(environment, names)
}

/// The first executable named one of `names` in `environment`'s `PATH`'s absolute directories.
pub fn find_on_path(environment: &Environment, names: &[&str]) -> Option<PathBuf> {
    let path = environment.var("PATH")?;
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// What a CLI command printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
    stdout_bytes: Vec<u8>,
}

impl CliOutput {
    #[cfg(test)]
    pub fn for_test(success: bool, stdout: &str, stderr: &str) -> Self {
        Self {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            stdout_bytes: stdout.as_bytes().to_vec(),
        }
    }
}

/// The agent86 CLI. Behind a trait so tests use a fake, and never install a real OS entry.
pub trait Cli: Send + Sync {
    /// The executable.
    fn binary(&self) -> &Path;
    /// Run `agent86 <args>`, waiting at most `timeout`.
    fn run(&self, args: &[&str], timeout: Duration) -> Result<CliOutput, String>;
}

/// The CLI at `binary`, run with `environment` (the user's, see the module's notes).
pub struct SystemCli {
    binary: PathBuf,
    environment: Environment,
}

impl SystemCli {
    pub fn new(binary: PathBuf, environment: Environment) -> Self {
        Self {
            binary,
            environment,
        }
    }

    /// The environment it runs with.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The user's CLI, if their environment can run one.
    pub fn for_user() -> (Option<Self>, Option<String>) {
        let (environment, note) = user_environment();
        let cli = find_agent86(&environment).map(|binary| Self::new(binary, environment));
        (cli, note)
    }

    /// The user's CLI if it has scheduled jobs (1.5.0 or later), else why not.
    pub fn for_jobs() -> Result<Self, String> {
        let (cli, _) = Self::for_user();
        let cli = cli.ok_or_else(|| "The agent86 CLI was not found.".to_owned())?;
        let version = cli.run(&["--version"], QUICK)?;
        let text = version.stdout.trim();
        if version.success && parse_version(text).is_some_and(|v| v >= MIN_VERSION) {
            Ok(cli)
        } else {
            Err(format!(
                "{} is too old for scheduled jobs; update it to 1.5.0 or later.",
                if text.is_empty() {
                    "The agent86 CLI"
                } else {
                    text
                }
            ))
        }
    }

    /// This CLI for `install-service`, with each `PATH` directory that is or passes through a
    /// symlink replaced by where it leads. The OS entry records `PATH`, and an npm install's
    /// binary is found on it; a version manager's per-shell directory (fnm's
    /// `fnm_multishells/<id>`) would otherwise be recorded, and it does not outlive the shell
    /// (agent86#232). The cost: the entry keeps today's Node version until it is installed again.
    pub fn for_install(&self) -> Self {
        Self::new(
            resolve_symlinks(&self.binary),
            self.environment.with_resolved_path(),
        )
    }
}

impl Environment {
    /// Every variable, to start a process with.
    pub fn vars(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.0.iter().map(|(k, v)| (k.as_os_str(), v.as_os_str()))
    }

    /// This environment with every `PATH` directory resolved through its symlinks.
    pub fn with_resolved_path(&self) -> Self {
        let Some(path) = self.var("PATH") else {
            return self.clone();
        };
        let dirs: Vec<PathBuf> = std::env::split_paths(path)
            .map(|dir| resolve_symlinks(&dir))
            .collect();
        let Ok(resolved) = std::env::join_paths(dirs) else {
            return self.clone();
        };
        let vars = self
            .0
            .iter()
            .map(|(key, value)| {
                if key_matches(key, "PATH") {
                    (key.clone(), resolved.clone())
                } else {
                    (key.clone(), value.clone())
                }
            })
            .collect();
        Self(vars)
    }
}

/// `path` with its directory resolved through symlinks, and its file name kept: a launcher is
/// itself a symlink (npm's points at a `.js` file), so only the directory is resolved. A path
/// that cannot be resolved is kept as it is.
fn resolve_symlinks(path: &Path) -> PathBuf {
    if path.is_dir() {
        return std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    }
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) if !dir.as_os_str().is_empty() => std::fs::canonicalize(dir)
            .map(|dir| dir.join(name))
            .unwrap_or_else(|_| path.to_owned()),
        _ => path.to_owned(),
    }
}

/// How long `install-service` may take (it asks the service manager to load the entry).
const INSTALL: Duration = Duration::from_secs(120);

/// The command a user can run themselves instead of Install.
pub const INSTALL_COMMAND: &str = "agent86 schedule install-service";

/// What `install-service` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InstallOutcome {
    pub success: bool,
    /// Everything it printed, warnings included (a key only in the shell's environment, which
    /// the OS entry will not have).
    pub output: String,
    /// The command to run at a terminal instead.
    pub command: String,
}

/// Install (or replace) the CLI's per-user OS entry with `cli`.
pub fn install_service(cli: &dyn Cli) -> InstallOutcome {
    let (success, output) = match cli.run(&["schedule", "install-service"], INSTALL) {
        Ok(output) => {
            let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
            (output.success, text.trim().to_owned())
        }
        Err(why) => (
            false,
            format!("agent86 schedule install-service failed: {why}"),
        ),
    };
    InstallOutcome {
        success,
        output,
        command: INSTALL_COMMAND.to_owned(),
    }
}

/// Cancel job `id` through `cli` (`agent86 schedule cancel`), so the CLI's run log and trace
/// record it.
pub fn cancel_job(cli: &dyn Cli, id: &str) -> Result<(), String> {
    let output = cli.run(&["schedule", "cancel", "--", id], QUICK)?;
    if output.success {
        Ok(())
    } else {
        Err(failure_text(&output))
    }
}

/// How long Run now may take. A run is a whole turn under the CLI's own limits; this only stops
/// one that never ends (the CLI then records it as interrupted, and Continue picks it up).
const RUN: Duration = Duration::from_secs(6 * 60 * 60);

/// How a Run now ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RunNowResult {
    /// The run finished `ok`.
    Ok,
    /// The run parked at a side effect, waiting for the user's approval.
    Parked,
    /// The run ended `failed`, `stopped`, or otherwise not `ok`; the job's last run says how.
    Ended,
    /// Another scheduled run holds the run lock; nothing ran.
    Busy,
    /// The CLI refused (the job's last run is running or parked, there is no such job, jobs are
    /// off) or could not be run; nothing ran.
    NotRun,
}

/// What Run now did, with what the CLI said about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunNowOutcome {
    pub result: RunNowResult,
    pub message: String,
}

/// Run job `id` once, now, through `cli` (`agent86 schedule run`), and wait for it to end. The
/// CLI takes the run lock and records the run as the job's last run, exactly as a timer run;
/// its input is not a terminal, so under `ask` it parks at its first side effect, as a timer
/// run does. The CLI sends its own notifications.
pub fn run_job(cli: &dyn Cli, id: &str) -> RunNowOutcome {
    let output = match cli.run(&["schedule", "run", "--", id], RUN) {
        Ok(output) => output,
        Err(why) => {
            return RunNowOutcome {
                result: RunNowResult::NotRun,
                message: format!("agent86 schedule run failed: {why}"),
            }
        }
    };
    // agent86 1.5.0's `print_job_run`: `job <id>: ok (session …)` on success, else
    // `job <id>: <status> (session …)`; refusals are `StoreError`s, printed before any run.
    let said = output.stderr.trim();
    let ran = format!("job {id}: ");
    let result = if output.success {
        RunNowResult::Ok
    } else if said.contains("another scheduled run is in progress") {
        RunNowResult::Busy
    } else if said.contains(&format!("{ran}parked (session ")) {
        RunNowResult::Parked
    } else if said.contains(&ran) && said.contains("(session ") {
        RunNowResult::Ended
    } else {
        RunNowResult::NotRun
    };
    let message = if said.is_empty() && !output.success {
        failure_text(&output)
    } else {
        said.to_owned()
    };
    RunNowOutcome { result, message }
}

impl Cli for SystemCli {
    fn binary(&self) -> &Path {
        &self.binary
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<CliOutput, String> {
        let mut command = Command::new(&self.binary);
        command.args(args).env_clear().envs(self.environment.vars());
        run_with_timeout(command, timeout)
    }
}

/// Run `command` with no input, collecting its output. After `timeout`, it is killed with
/// everything it started: the npm launcher is a Node script that starts the real agent86, and
/// killing only the launcher would leave that running.
fn run_with_timeout(mut command: Command, timeout: Duration) -> Result<CliOutput, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group, so the whole tree can be killed at once.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    // Read both pipes on their own threads, so a full pipe never stalls the child, and hand the
    // bytes back over a channel, so a grandchild that keeps a pipe open cannot hold us forever.
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = send.send(bytes);
        });
        receive
    };
    let stdout = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                kill_tree(&mut child);
                return Err(format!(
                    "it did not finish within {} s",
                    timeout.as_secs().max(1)
                ));
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    // The pipes close when the last process holding them ends; wait a little past the child.
    let drain = Duration::from_secs(2);
    let stdout_bytes = stdout.recv_timeout(drain).unwrap_or_default();
    let stderr_bytes = stderr.recv_timeout(drain).unwrap_or_default();
    Ok(CliOutput {
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        stdout_bytes,
    })
}

/// Kill `child` and every process it started.
fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id().to_string();
    #[cfg(unix)]
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The version in `agent86 --version`'s output (`agent86 1.5.0`).
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let word = text.split_whitespace().nth(1)?;
    let mut parts = word.split(['.', '-', '+']);
    let mut next = || parts.next()?.parse::<u64>().ok();
    Some((next()?, next()?, next()?))
}

/// Whether the OS entry that fires jobs is there and loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ServiceState {
    /// Not asked: there is no CLI, or one too old for scheduled jobs.
    NotChecked,
    NotInstalled,
    Active,
    /// Installed, but the service manager does not have it loaded.
    Inactive,
    /// Installed; the service manager could not be asked.
    Unanswered,
    /// The CLI's answer was not understood (see `detail`).
    Unknown,
}

/// Whether scheduled jobs will fire, as far as the app can tell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SchedulerStatus {
    /// The CLI the user's environment runs, when there is one.
    pub cli: Option<String>,
    /// Its version, as `agent86 --version` printed it.
    pub cli_version: Option<String>,
    /// Whether it is new enough for scheduled jobs (1.5.0).
    pub cli_supports_jobs: bool,
    pub service: ServiceState,
    /// The binary the OS entry runs, and whether it is still there.
    pub entry_binary: Option<String>,
    pub entry_binary_exists: Option<bool>,
    /// What else the user should know: why something could not be checked, the CLI's words
    /// when they were not understood, or its warnings.
    pub detail: Option<String>,
}

/// The status `cli` reports, or what is known without it.
pub fn status(cli: Option<&dyn Cli>, note: Option<String>) -> SchedulerStatus {
    let mut status = SchedulerStatus {
        cli: None,
        cli_version: None,
        cli_supports_jobs: false,
        service: ServiceState::NotChecked,
        entry_binary: None,
        entry_binary_exists: None,
        detail: note,
    };
    let Some(cli) = cli else {
        return status;
    };
    status.cli = Some(cli.binary().display().to_string());
    let version = match cli.run(&["--version"], QUICK) {
        Ok(output) if output.success => output.stdout.trim().to_owned(),
        Ok(output) => return with_detail(status, failure_text(&output)),
        Err(why) => return with_detail(status, format!("agent86 --version failed: {why}")),
    };
    status.cli_supports_jobs = parse_version(&version).is_some_and(|v| v >= MIN_VERSION);
    status.cli_version = Some(version);
    if !status.cli_supports_jobs {
        return status;
    }
    match cli.run(&["schedule", "status"], QUICK) {
        Ok(output) if output.success => {
            apply_status_text(&mut status, &output.stdout);
            let warnings = output.stderr.trim();
            if !warnings.is_empty() {
                status = with_detail(status, warnings.to_owned());
            }
            status
        }
        Ok(output) => {
            status.service = ServiceState::Unknown;
            with_detail(status, failure_text(&output))
        }
        Err(why) => {
            status.service = ServiceState::Unknown;
            with_detail(status, format!("agent86 schedule status failed: {why}"))
        }
    }
}

fn with_detail(mut status: SchedulerStatus, text: String) -> SchedulerStatus {
    status.detail = Some(match status.detail.take() {
        Some(earlier) => format!("{earlier}\n{text}"),
        None => text,
    });
    status
}

fn failure_text(output: &CliOutput) -> String {
    let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    let text = text.trim();
    if text.is_empty() {
        "agent86 exited with an error and said nothing".to_owned()
    } else {
        text.to_owned()
    }
}

/// Read `agent86 schedule status`'s text (agent86 1.5.0's `service_status`) into `status`.
fn apply_status_text(status: &mut SchedulerStatus, text: &str) {
    let mut service = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("service: ") {
            service = Some(if rest.starts_with("not installed") {
                ServiceState::NotInstalled
            } else if rest.ends_with(" installed but not active") {
                ServiceState::Inactive
            } else if rest.ends_with(" installed (could not ask the service manager)") {
                ServiceState::Unanswered
            } else if rest.ends_with(" active") {
                ServiceState::Active
            } else {
                ServiceState::Unknown
            });
        } else if let Some(rest) = line.strip_prefix("binary: ") {
            let (binary, exists) = match rest.strip_suffix(" (missing)") {
                Some(binary) => (binary, false),
                None => (rest, true),
            };
            status.entry_binary = Some(binary.to_owned());
            status.entry_binary_exists = Some(exists);
        }
    }
    status.service = service.unwrap_or(ServiceState::Unknown);
    if status.service == ServiceState::Unknown {
        let said = text.trim();
        status.detail = Some(match status.detail.take() {
            Some(earlier) => format!("{earlier}\n{said}"),
            None => said.to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A CLI that answers from a table and records what it was asked.
    struct FakeCli {
        answers: Vec<(&'static str, Result<CliOutput, String>)>,
        asked: Mutex<Vec<String>>,
    }

    fn said(success: bool, stdout: &str, stderr: &str) -> Result<CliOutput, String> {
        Ok(CliOutput {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            stdout_bytes: stdout.as_bytes().to_vec(),
        })
    }

    impl FakeCli {
        fn new(answers: Vec<(&'static str, Result<CliOutput, String>)>) -> Self {
            Self {
                answers,
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl Cli for FakeCli {
        fn binary(&self) -> &Path {
            Path::new("/opt/fake/agent86")
        }
        fn run(&self, args: &[&str], _timeout: Duration) -> Result<CliOutput, String> {
            let joined = args.join(" ");
            self.asked.lock().unwrap().push(joined.clone());
            self.answers
                .iter()
                .find(|(asked, _)| *asked == joined)
                .map(|(_, answer)| answer.clone())
                .unwrap_or_else(|| Err(format!("unexpected: {joined}")))
        }
    }

    fn cli_with_status(stdout: &str, stderr: &str) -> FakeCli {
        FakeCli::new(vec![
            ("--version", said(true, "agent86 1.5.0\n", "")),
            ("schedule status", said(true, stdout, stderr)),
        ])
    }

    // The status texts below are agent86 1.5.0's (`service_status` in src/main.rs).

    #[test]
    fn an_active_entry() {
        let cli = cli_with_status(
            "service: com.maetek.agent86.schedule active\nbinary: /usr/local/bin/agent86\nevery: 60 s\ninstalled: 2026-12-15T09:00:00Z\n",
            "",
        );
        let status = status(Some(&cli), None);
        assert_eq!(status.cli.as_deref(), Some("/opt/fake/agent86"));
        assert_eq!(status.cli_version.as_deref(), Some("agent86 1.5.0"));
        assert!(status.cli_supports_jobs);
        assert_eq!(status.service, ServiceState::Active);
        assert_eq!(
            status.entry_binary.as_deref(),
            Some("/usr/local/bin/agent86")
        );
        assert_eq!(status.entry_binary_exists, Some(true));
        assert_eq!(status.detail, None);
    }

    #[test]
    fn not_installed() {
        let cli = cli_with_status(
            "service: not installed (agent86 schedule install-service)\n",
            "",
        );
        let status = status(Some(&cli), None);
        assert_eq!(status.service, ServiceState::NotInstalled);
        assert_eq!(status.entry_binary, None);
    }

    #[test]
    fn inactive_unanswered_and_a_missing_binary() {
        let cli = cli_with_status(
            "service: agent86-schedule installed but not active\nbinary: /home/u/.npm/bin/agent86 (missing)\n",
            "warning: the binary is gone; run `agent86 schedule install-service` again\nwarning: [schedule] enabled = false\n",
        );
        let status = status(Some(&cli), None);
        assert_eq!(status.service, ServiceState::Inactive);
        assert_eq!(
            status.entry_binary.as_deref(),
            Some("/home/u/.npm/bin/agent86")
        );
        assert_eq!(status.entry_binary_exists, Some(false));
        assert!(status.detail.unwrap().contains("enabled = false"));

        let cli = cli_with_status(
            "service: agent86-schedule installed (could not ask the service manager)\nbinary: C:\\a\\agent86.exe\n",
            "",
        );
        assert_eq!(status_of(&cli).service, ServiceState::Unanswered);
    }

    fn status_of(cli: &FakeCli) -> SchedulerStatus {
        status(Some(cli), None)
    }

    #[test]
    fn text_that_is_not_understood_is_unknown_with_the_clis_words() {
        let cli = cli_with_status("Service is happy :)\n", "");
        let status = status_of(&cli);
        assert_eq!(status.service, ServiceState::Unknown);
        assert_eq!(status.detail.as_deref(), Some("Service is happy :)"));
    }

    #[test]
    fn a_failing_status_is_unknown_with_why() {
        let cli = FakeCli::new(vec![
            ("--version", said(true, "agent86 1.5.0", "")),
            (
                "schedule status",
                said(false, "", "error: cannot read ~/.agent86/config.toml"),
            ),
        ]);
        let status = status_of(&cli);
        assert_eq!(status.service, ServiceState::Unknown);
        assert!(status.detail.unwrap().contains("config.toml"));
    }

    #[test]
    fn an_old_cli_is_not_asked_about_the_schedule() {
        let cli = FakeCli::new(vec![("--version", said(true, "agent86 1.4.0\n", ""))]);
        let status = status_of(&cli);
        assert!(!status.cli_supports_jobs);
        assert_eq!(status.cli_version.as_deref(), Some("agent86 1.4.0"));
        assert_eq!(status.service, ServiceState::NotChecked);
        assert_eq!(*cli.asked.lock().unwrap(), ["--version"]);
    }

    #[test]
    fn no_cli_is_not_checked_and_keeps_the_note() {
        let status = status(None, Some("no shell".to_owned()));
        assert_eq!(status.cli, None);
        assert_eq!(status.service, ServiceState::NotChecked);
        assert_eq!(status.detail.as_deref(), Some("no shell"));
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert_eq!(parse_version("agent86 1.5.0"), Some((1, 5, 0)));
        assert_eq!(parse_version("agent86 1.10.2-rc.1\n"), Some((1, 10, 2)));
        assert_eq!(parse_version("agent86"), None);
        assert!(parse_version("agent86 1.10.0").unwrap() >= MIN_VERSION);
        assert!(parse_version("agent86 1.4.9").unwrap() < MIN_VERSION);
    }

    #[test]
    fn the_environment_is_read_between_the_markers() {
        let dump =
            format!("Welcome back!\n{MARK}PATH=/usr/bin:/opt/bin\0SECRET=a=b\0\0{MARK}bye\n");
        let env = parse_env_dump(dump.as_bytes()).unwrap();
        assert_eq!(env.var("PATH"), Some(OsStr::new("/usr/bin:/opt/bin")));
        assert_eq!(env.var("SECRET"), Some(OsStr::new("a=b")));
        assert_eq!(format!("{env:?}"), "Environment(2 variables)");
        assert_eq!(parse_env_dump(b"no markers here"), None);
        assert_eq!(parse_env_dump(format!("{MARK}{MARK}").as_bytes()), None);
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn agent86_is_found_on_the_environments_path_only_if_executable() {
        use std::os::unix::fs::PermissionsExt as _;
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let plain = first.path().join("agent86");
        std::fs::write(&plain, "not executable").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let real = script(second.path(), "agent86", "exit 0");
        let path = std::env::join_paths([first.path(), second.path()]).unwrap();
        let env = Environment::from_pairs(&[("PATH", path.to_str().unwrap())]);
        assert_eq!(find_agent86(&env), Some(real));
        assert_eq!(
            find_agent86(&Environment::from_pairs(&[("PATH", "relative/dir")])),
            None
        );
        assert_eq!(find_agent86(&Environment::default()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_fake_agent86_runs_with_only_the_given_environment_and_its_args_as_args() {
        let dir = tempfile::tempdir().unwrap();
        let fake = script(
            dir.path(),
            "agent86",
            r#"case "$1 $2" in
  "--version ") echo "agent86 1.5.0" ;;
  "schedule status") echo "service: agent86-schedule active"; echo "binary: $GIVEN" ;;
  *) printf '%s|' "$@"; echo "HOME=${HOME:-unset}" ;;
esac"#,
        );
        let cli = SystemCli::new(
            fake,
            Environment::from_pairs(&[("GIVEN", "/given/agent86"), ("PATH", "/usr/bin:/bin")]),
        );
        let status = status(Some(&cli), None);
        assert_eq!(status.service, ServiceState::Active);
        assert_eq!(status.entry_binary.as_deref(), Some("/given/agent86"));

        // An argument is never a shell string, and the app's own environment is not passed on.
        let output = cli
            .run(&["schedule", "run", "job-1; touch pwned"], QUICK)
            .unwrap();
        assert_eq!(
            output.stdout.trim(),
            "schedule|run|job-1; touch pwned|HOME=unset"
        );
        assert!(!dir.path().join("pwned").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_hangs_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        // A launcher that starts the real work as a child, as npm's does, and records its pid.
        let pid_file = dir.path().join("child.pid");
        let slow = script(
            dir.path(),
            "agent86",
            &format!("sleep 30 &\necho $! > '{}'\nwait", pid_file.display()),
        );
        let cli = SystemCli::new(slow, Environment::from_pairs(&[("PATH", "/usr/bin:/bin")]));
        let started = Instant::now();
        let error = cli
            .run(&["--version"], Duration::from_millis(500))
            .unwrap_err();
        assert!(error.contains("did not finish"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        // The child is gone too: `kill -0` finds no such process.
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let alive = Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(
            !alive,
            "the launcher's child {} is still running",
            pid.trim()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_login_shells_environment_is_read_past_what_its_profile_prints() {
        // A stand-in for the user's shell: it prints a greeting, as a profile might, then runs
        // the command it was given (`-i -l -c <command>`) with a known environment.
        let dir = tempfile::tempdir().unwrap();
        let shell = script(
            dir.path(),
            "fake-shell",
            r#"echo "Last login: today"
[ "$1 $2 $3" = "-i -l -c" ] || exit 3
exec env -i PATH=/login/bin:/usr/bin:/bin FROM_PROFILE=yes /bin/sh -c "$4""#,
        );
        let env = login_environment(&shell, SHELL_TIMEOUT).unwrap();
        assert_eq!(
            env.var("PATH"),
            Some(OsStr::new("/login/bin:/usr/bin:/bin"))
        );
        assert_eq!(env.var("FROM_PROFILE"), Some(OsStr::new("yes")));

        let broken = script(dir.path(), "broken-shell", "exit 1");
        assert!(login_environment(&broken, SHELL_TIMEOUT).is_err());
    }

    #[test]
    fn install_shows_everything_the_cli_said_and_the_command() {
        let cli = FakeCli::new(vec![(
            "schedule install-service",
            said(
                true,
                "installed com.maetek.agent86.schedule\n",
                "warning: OPENAI_API_KEY is only in your environment; the service will not see it\n",
            ),
        )]);
        let outcome = install_service(&cli);
        assert!(outcome.success);
        assert!(outcome
            .output
            .contains("installed com.maetek.agent86.schedule"));
        assert!(outcome.output.contains("only in your environment"));
        assert_eq!(outcome.command, "agent86 schedule install-service");

        let failing = FakeCli::new(vec![(
            "schedule install-service",
            said(false, "", "error: launchctl bootstrap failed"),
        )]);
        let outcome = install_service(&failing);
        assert!(!outcome.success);
        assert_eq!(outcome.output, "error: launchctl bootstrap failed");

        let missing = FakeCli::new(vec![]);
        assert!(!install_service(&missing).success);
    }

    #[cfg(unix)]
    #[test]
    fn install_resolves_a_version_managers_per_shell_directory() {
        // As fnm sets it up: a per-shell symlink to one Node installation, first on PATH, with
        // the launcher inside it a symlink to a script.
        let root = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root.path()).unwrap();
        let installation = root.join("node-versions").join("v22").join("installation");
        let bin = installation.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let target = script(&installation, "agent86.js", "exit 0");
        std::os::unix::fs::symlink(&target, bin.join("agent86")).unwrap();
        let shells = root.join("fnm_multishells");
        std::fs::create_dir_all(&shells).unwrap();
        let per_shell = shells.join("1853_1797346059249");
        std::os::unix::fs::symlink(&installation, &per_shell).unwrap();
        let path = format!("{}:/usr/bin:/no/such/dir", per_shell.join("bin").display());
        let env = Environment::from_pairs(&[("PATH", &path), ("HOME", "/home/u")]);

        let cli = SystemCli::new(find_agent86(&env).unwrap(), env);
        assert_eq!(cli.binary(), per_shell.join("bin").join("agent86"));
        let install = cli.for_install();
        // The directory is resolved; the launcher's own name is kept.
        assert_eq!(install.binary(), bin.join("agent86"));
        let resolved = install
            .environment
            .var("PATH")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let usr_bin = resolve_symlinks(Path::new("/usr/bin"));
        assert_eq!(
            resolved,
            format!("{}:{}:/no/such/dir", bin.display(), usr_bin.display())
        );
        // Everything else is as it was.
        assert_eq!(install.environment.var("HOME"), Some(OsStr::new("/home/u")));
    }

    // What agent86 1.5.0's `schedule run` prints (`print_job_run` and `StoreError` in its
    // src/main.rs and schedule.rs), and how Run now reads it.

    fn run_now(success: bool, stdout: &str, stderr: &str) -> (RunNowOutcome, Vec<String>) {
        let cli = FakeCli::new(vec![(
            "schedule run -- job-1",
            said(success, stdout, stderr),
        )]);
        let outcome = run_job(&cli, "job-1");
        let asked = cli.asked.lock().unwrap().clone();
        (outcome, asked)
    }

    #[test]
    fn run_now_passes_the_id_after_a_double_dash() {
        let (_, asked) = run_now(true, "done\n", "job job-1: ok (session s1)\n");
        assert_eq!(asked, ["schedule run -- job-1"]);
    }

    #[test]
    fn run_now_reads_each_way_a_run_ends() {
        let cases = [
            (true, "job job-1: ok (session s1)", RunNowResult::Ok),
            (
                false,
                "job job-1: parked (session s1), waiting for your approval:\nAllow write_file?\n\
                 `agent86 schedule continue job-1` at a terminal answers it",
                RunNowResult::Parked,
            ),
            (
                false,
                "error: job job-1: failed (session s1): the model said no",
                RunNowResult::Ended,
            ),
            (
                false,
                "error: job job-1: stopped (session s1): turn limit",
                RunNowResult::Ended,
            ),
        ];
        for (success, stderr, expected) in cases {
            let (outcome, _) = run_now(success, "", stderr);
            assert_eq!(outcome.result, expected, "{stderr}");
            assert_eq!(outcome.message, stderr);
        }
    }

    #[test]
    fn run_now_reports_a_busy_run_lock_and_refusals_as_not_run() {
        let (busy, _) = run_now(
            false,
            "",
            "error: another scheduled run is in progress; try again when it ends\n",
        );
        assert_eq!(busy.result, RunNowResult::Busy);
        for refusal in [
            "error: job 'job-1' has a run waiting for you; continue it before starting another",
            "error: job 'job-1' is already running",
            "error: no scheduled job 'job-1'",
            "error: scheduled jobs are off ([schedule] enabled = false)",
        ] {
            let (outcome, _) = run_now(false, "", refusal);
            assert_eq!(outcome.result, RunNowResult::NotRun, "{refusal}");
            assert_eq!(outcome.message, refusal);
        }
    }

    #[test]
    fn run_now_that_cannot_start_or_says_nothing_is_not_run() {
        let cli = FakeCli::new(vec![("schedule run -- job-1", Err("no such file".into()))]);
        let outcome = run_job(&cli, "job-1");
        assert_eq!(outcome.result, RunNowResult::NotRun);
        assert!(
            outcome.message.contains("no such file"),
            "{}",
            outcome.message
        );
        let (silent, _) = run_now(false, "", "");
        assert_eq!(silent.result, RunNowResult::NotRun);
        assert!(!silent.message.is_empty());
    }
}
