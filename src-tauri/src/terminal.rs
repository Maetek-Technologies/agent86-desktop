//! Continue a job's run at the user's terminal (docs/PROJECT_PLAN.md §7a, "1.5.0", step 4).
//!
//! `agent86 schedule continue <id>` takes the run lock, runs under the job's own setup and
//! scope, and updates its last run; at a terminal it asks a parked run's question first. The app
//! cannot ask that question itself until agent86 gives it a way to (agent86#227, #228), so
//! Continue opens the user's terminal on that command:
//!
//! - macOS: Terminal, on a temporary `.command` file that deletes itself when it starts;
//! - Windows: a new console running `cmd /k`;
//! - Linux: `$TERMINAL`, `x-terminal-emulator`, `gnome-terminal`, or `konsole`, given the
//!   command as arguments, never as a shell string.
//!
//! When none opens, the panel shows the command to copy. A job id is put in a command only if it
//! is plain (letters, digits, `-`, `_`; agent86 makes `job-` and eight hex digits), so it cannot
//! be read as anything but itself by a shell, `cmd`, or a terminal; and it always follows `--`,
//! so it is never an option. The job store is a file a user (or a shell) can edit, so this is
//! checked, not assumed.

use crate::cli::{find_on_path, Environment};
use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use ts_rs::TS;

/// What Continue did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ContinueOutcome {
    /// Whether a terminal was opened on the command.
    pub opened: bool,
    /// The command, to run at a terminal by hand.
    pub command: String,
    /// Why no terminal was opened, when none was.
    pub note: Option<String>,
}

/// The command a user runs to continue job `id`.
pub fn command_text(id: &str) -> String {
    format!("agent86 schedule continue {id}")
}

/// Whether `id` is safe to put in a terminal command as it is.
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    /// Linux and the other Unix desktops.
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// One way to open a terminal on the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// macOS: write `script` to a temporary `.command` file and `open -a Terminal` it. Terminal
    /// runs it in the user's login shell, which has the `PATH` the CLI's launcher needs.
    CommandFile { script: String },
    /// Windows: a new console running `cmd /k <line>` (`line` is passed to `cmd` as it is).
    Console { line: String },
    /// Linux: run `program` with `args`, and with the user's environment.
    Program {
        program: PathBuf,
        args: Vec<OsString>,
    },
}

/// The ways to open a terminal on `binary schedule continue -- <id>`, in the order to try them.
/// None when `id` is not plain, or (on Windows) the binary's path has a character `cmd` would
/// expand.
pub fn launches(os: Os, binary: &Path, id: &str, environment: &Environment) -> Vec<Launch> {
    if !is_plain_id(id) {
        return Vec::new();
    }
    match os {
        Os::Mac => vec![Launch::CommandFile {
            script: format!(
                "#!/bin/sh\nrm -f -- \"$0\"\n{} schedule continue -- {}\n",
                sh_quote(&binary.to_string_lossy()),
                sh_quote(id)
            ),
        }],
        Os::Windows => {
            let path = binary.to_string_lossy();
            if path.contains(['"', '%']) {
                return Vec::new();
            }
            // `cmd /k` strips the outer quotes, leaving the quoted path and the arguments.
            vec![Launch::Console {
                line: format!("\"\"{path}\" schedule continue -- {id}\""),
            }]
        }
        Os::Linux => {
            let command: Vec<OsString> = vec![
                binary.as_os_str().to_owned(),
                "schedule".into(),
                "continue".into(),
                "--".into(),
                id.into(),
            ];
            let with = |flag: &str| {
                let mut args = vec![OsString::from(flag)];
                args.extend(command.iter().cloned());
                args
            };
            let mut found = Vec::new();
            if let Some(terminal) = environment
                .var("TERMINAL")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
            {
                let program = if terminal.is_absolute() {
                    Some(terminal)
                } else {
                    terminal
                        .to_str()
                        .and_then(|name| find_on_path(environment, &[name]))
                };
                if let Some(program) = program {
                    found.push(Launch::Program {
                        program,
                        args: with("-e"),
                    });
                }
            }
            for (name, flag) in [
                ("x-terminal-emulator", "-e"),
                ("gnome-terminal", "--"),
                ("konsole", "-e"),
            ] {
                if let Some(program) = find_on_path(environment, &[name]) {
                    found.push(Launch::Program {
                        program,
                        args: with(flag),
                    });
                }
            }
            found
        }
    }
}

/// `text` in single quotes for `/bin/sh`.
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Opens terminals. Behind a trait so tests never open one.
pub trait Opener {
    fn open(&self, launch: &Launch, environment: &Environment) -> Result<(), String>;
}

/// Open a terminal on `binary schedule continue -- <id>` with the first launch that works, else
/// say why not; the command to run by hand is always given.
pub fn continue_in_terminal(
    os: Os,
    binary: &Path,
    id: &str,
    environment: &Environment,
    opener: &dyn Opener,
) -> ContinueOutcome {
    let command = command_text(id);
    if !is_plain_id(id) {
        return ContinueOutcome {
            opened: false,
            command,
            note: Some(
                "This job's id has characters the app will not put in a terminal command; run \
                 the command yourself."
                    .to_owned(),
            ),
        };
    }
    let candidates = launches(os, binary, id, environment);
    if candidates.is_empty() {
        return ContinueOutcome {
            opened: false,
            command,
            note: Some(match os {
                Os::Linux => "No terminal was found ($TERMINAL, x-terminal-emulator, \
                              gnome-terminal, konsole); run the command in yours."
                    .to_owned(),
                _ => "The app could not build a terminal command for this CLI; run the \
                      command yourself."
                    .to_owned(),
            }),
        };
    }
    let mut failures = Vec::new();
    for launch in &candidates {
        match opener.open(launch, environment) {
            Ok(()) => {
                return ContinueOutcome {
                    opened: true,
                    command,
                    note: None,
                }
            }
            Err(why) => failures.push(why),
        }
    }
    ContinueOutcome {
        opened: false,
        command,
        note: Some(format!(
            "No terminal could be opened ({}); run the command yourself.",
            failures.join("; ")
        )),
    }
}

/// How long a launcher has to fail before it is taken to have opened its terminal. `open` and
/// `gnome-terminal` return at once; `xterm` and `cmd` stay until their window closes.
const SETTLE: Duration = Duration::from_secs(3);

/// The real opener.
pub struct SystemOpener;

impl Opener for SystemOpener {
    fn open(&self, launch: &Launch, environment: &Environment) -> Result<(), String> {
        match launch {
            Launch::CommandFile { script } => {
                let file = write_command_file(&std::env::temp_dir(), script)?;
                let mut command = Command::new("/usr/bin/open");
                command.args(["-a", "Terminal"]).arg(&file);
                let opened = start(command);
                if opened.is_err() {
                    let _ = std::fs::remove_file(&file);
                }
                opened
            }
            Launch::Console { line } => console(line),
            Launch::Program { program, args } => {
                let mut command = Command::new(program);
                command.args(args).env_clear().envs(environment.vars());
                start(command)
            }
        }
    }
}

#[cfg(windows)]
fn console(line: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let mut command = Command::new("cmd");
    command
        .raw_arg("/k")
        .raw_arg(line)
        .creation_flags(CREATE_NEW_CONSOLE);
    start(command)
}

#[cfg(not(windows))]
fn console(_line: &str) -> Result<(), String> {
    Err("a Windows console is only opened on Windows".to_owned())
}

/// Start `command` with no input or output. It fails if it cannot start, or ends unsuccessfully
/// within `SETTLE`; one still running then is left to run, and reaped when it ends.
fn start(mut command: Command) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let deadline = Instant::now() + SETTLE;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{program} exited with {status}")),
            Ok(None) if Instant::now() >= deadline => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
}

/// Write `script` to a new executable `.command` file in `dir`, readable by the user only.
fn write_command_file(dir: &Path, script: &str) -> Result<PathBuf, String> {
    use std::io::Write as _;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let file = dir.join(format!(
        "agent86-continue-{}-{nanos}.command",
        std::process::id()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o700);
    }
    let mut handle = options
        .open(&file)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    handle
        .write_all(script.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Records each launch, failing the first `fail` of them.
    struct FakeOpener {
        fail: usize,
        tried: RefCell<Vec<Launch>>,
    }

    impl FakeOpener {
        fn new(fail: usize) -> Self {
            Self {
                fail,
                tried: RefCell::new(Vec::new()),
            }
        }
    }

    impl Opener for FakeOpener {
        fn open(&self, launch: &Launch, _environment: &Environment) -> Result<(), String> {
            let mut tried = self.tried.borrow_mut();
            tried.push(launch.clone());
            if tried.len() <= self.fail {
                Err(format!("launch {} failed", tried.len()))
            } else {
                Ok(())
            }
        }
    }

    fn nothing() -> Environment {
        Environment::from_pairs(&[])
    }

    #[test]
    fn only_plain_ids_go_into_a_command() {
        for id in ["job-1a2b3c4d", "job_7", "J9"] {
            assert!(is_plain_id(id), "{id}");
        }
        for id in [
            "",
            "-x",
            "--help",
            "job 1",
            "job;rm",
            "a'b",
            "a\"b",
            "$(x)",
            "a%PATH%",
            "a&b",
            "jöb",
            "a\nb",
            &"j".repeat(65),
        ] {
            assert!(!is_plain_id(id), "{id:?}");
            for os in [Os::Mac, Os::Windows, Os::Linux] {
                assert!(launches(os, Path::new("/bin/agent86"), id, &nothing()).is_empty());
            }
        }
    }

    #[test]
    fn an_id_that_is_not_plain_is_given_to_copy_and_nothing_opens() {
        let opener = FakeOpener::new(0);
        let outcome = continue_in_terminal(
            Os::Mac,
            Path::new("/bin/agent86"),
            "a;b",
            &nothing(),
            &opener,
        );
        assert!(!outcome.opened);
        assert_eq!(outcome.command, "agent86 schedule continue a;b");
        assert!(outcome.note.is_some());
        assert!(opener.tried.borrow().is_empty());
    }

    #[test]
    fn macos_writes_a_command_file_that_deletes_itself_and_quotes_the_path() {
        let launches = launches(
            Os::Mac,
            Path::new("/Users/o'neil/My Tools/agent86"),
            "job-1a2b3c4d",
            &nothing(),
        );
        assert_eq!(
            launches,
            [Launch::CommandFile {
                script: "#!/bin/sh\nrm -f -- \"$0\"\n'/Users/o'\\''neil/My Tools/agent86' \
                         schedule continue -- 'job-1a2b3c4d'\n"
                    .to_owned()
            }]
        );
    }

    #[test]
    fn windows_runs_cmd_k_with_the_quoted_path_and_refuses_a_path_cmd_would_expand() {
        let path = Path::new(r"C:\Users\me\AppData\Roaming\npm\agent86.cmd");
        assert_eq!(
            launches(Os::Windows, path, "job-1", &nothing()),
            [Launch::Console {
                line:
                    r#"""C:\Users\me\AppData\Roaming\npm\agent86.cmd" schedule continue -- job-1""#
                        .to_owned()
            }]
        );
        let odd = Path::new(r"C:\%USERNAME%\agent86.cmd");
        assert!(launches(Os::Windows, odd, "job-1", &nothing()).is_empty());
        let outcome =
            continue_in_terminal(Os::Windows, odd, "job-1", &nothing(), &FakeOpener::new(0));
        assert!(!outcome.opened);
        assert_eq!(outcome.command, "agent86 schedule continue job-1");
    }

    #[test]
    fn an_opener_that_fails_falls_through_to_the_next_then_to_copying() {
        let environment = nothing();
        let opener = FakeOpener::new(5);
        let outcome = continue_in_terminal(
            Os::Mac,
            Path::new("/bin/agent86"),
            "job-1",
            &environment,
            &opener,
        );
        assert!(!outcome.opened);
        assert!(outcome.note.unwrap().contains("launch 1 failed"));
        let opener = FakeOpener::new(0);
        let outcome = continue_in_terminal(
            Os::Mac,
            Path::new("/bin/agent86"),
            "job-1",
            &environment,
            &opener,
        );
        assert!(outcome.opened);
        assert_eq!(outcome.note, None);
    }

    #[test]
    fn linux_with_no_terminal_says_so() {
        let opener = FakeOpener::new(0);
        let outcome = continue_in_terminal(
            Os::Linux,
            Path::new("/bin/agent86"),
            "job-1",
            &nothing(),
            &opener,
        );
        assert!(!outcome.opened);
        assert!(outcome.note.unwrap().contains("No terminal was found"));
        assert!(opener.tried.borrow().is_empty());
    }

    #[test]
    fn the_command_file_is_new_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let file = write_command_file(dir.path(), "#!/bin/sh\necho hi\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "#!/bin/sh\necho hi\n"
        );
        assert!(file.to_string_lossy().ends_with(".command"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt as _;

        fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn path_env(dirs: &[&Path], extra: &[(&str, &str)]) -> Environment {
            let path = std::env::join_paths(dirs).unwrap();
            let path = path.to_str().unwrap();
            let mut pairs = vec![("PATH", path)];
            pairs.extend_from_slice(extra);
            Environment::from_pairs(&pairs)
        }

        #[test]
        fn linux_tries_terminal_then_the_usual_terminals_with_the_command_as_arguments() {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path();
            for name in ["x-terminal-emulator", "gnome-terminal", "konsole", "kitty"] {
                script(bin, name, "exit 0");
            }
            let environment = path_env(&[bin], &[("TERMINAL", "kitty")]);
            let agent86 = Path::new("/opt/agent86 dir/agent86");
            let found = launches(Os::Linux, agent86, "job-1", &environment);
            let tail = |flag: &str| -> Vec<OsString> {
                [
                    flag,
                    "/opt/agent86 dir/agent86",
                    "schedule",
                    "continue",
                    "--",
                    "job-1",
                ]
                .iter()
                .map(OsString::from)
                .collect()
            };
            assert_eq!(
                found,
                [
                    Launch::Program {
                        program: bin.join("kitty"),
                        args: tail("-e")
                    },
                    Launch::Program {
                        program: bin.join("x-terminal-emulator"),
                        args: tail("-e")
                    },
                    Launch::Program {
                        program: bin.join("gnome-terminal"),
                        args: tail("--")
                    },
                    Launch::Program {
                        program: bin.join("konsole"),
                        args: tail("-e")
                    },
                ]
            );
        }

        #[test]
        fn a_terminal_gets_the_id_as_its_own_argument_and_the_users_environment() {
            let dir = tempfile::tempdir().unwrap();
            let seen = dir.path().join("seen");
            script(
                dir.path(),
                "konsole",
                &format!(
                    "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{0}'; \
                     printf 'MARKER=%s\\n' \"$MARKER\" >> '{0}'",
                    seen.display()
                ),
            );
            let environment = path_env(&[dir.path()], &[("MARKER", "from the login shell")]);
            let outcome = continue_in_terminal(
                Os::Linux,
                Path::new("/opt/bin/agent86"),
                "job-1a2b3c4d",
                &environment,
                &SystemOpener,
            );
            assert!(outcome.opened, "{:?}", outcome.note);
            assert_eq!(
                std::fs::read_to_string(&seen).unwrap(),
                "-e\n/opt/bin/agent86\nschedule\ncontinue\n--\njob-1a2b3c4d\n\
                 MARKER=from the login shell\n"
            );
        }

        #[test]
        fn a_terminal_that_fails_at_once_is_a_failure() {
            let dir = tempfile::tempdir().unwrap();
            script(dir.path(), "x-terminal-emulator", "exit 3");
            script(dir.path(), "konsole", "exit 0");
            let environment = path_env(&[dir.path()], &[]);
            let outcome = continue_in_terminal(
                Os::Linux,
                Path::new("/opt/bin/agent86"),
                "job-1",
                &environment,
                &SystemOpener,
            );
            assert!(outcome.opened, "konsole should have been tried next");
        }
    }
}
