//! Scheduled jobs (agent86 1.5.0; docs/PROJECT_PLAN.md §7a, "1.5.0"): the store the agent86 CLI
//! keeps, listed and cancelled through agent86-core's `Scheduler` (in unstable.rs, under the
//! store's lock), with each job's model as a run will resolve it.
//!
//! The app never runs a job. The CLI's per-user OS entry runs them, under the CLI's
//! configuration, not the app's settings, so the store's path, the default models, and whether
//! jobs are on all come from the CLI's `~/.agent86/config.toml`. That file is read here with
//! `toml`, as `cli_import.rs` reads it, and only for those few keys.

use crate::cli::Cli;
use crate::settings::Approval;
use crate::unstable;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// How a job's last run ended, or that it has not (agent86's `RunStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RunState {
    Running,
    Ok,
    Failed,
    /// Stopped by a limit or a cancel.
    Stopped,
    /// Waiting for the user's approval of a side effect.
    Parked,
    /// Parked past `[schedule] park_expiry_h`, and answered as declined.
    Expired,
    /// The process running it ended mid-run.
    Interrupted,
    /// A one-shot that fired too late, and was not run.
    Missed,
}

impl RunState {
    /// The status as agent86 writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Parked => "parked",
            Self::Expired => "expired",
            Self::Interrupted => "interrupted",
            Self::Missed => "missed",
        }
    }
}

/// Where a job's model comes from, in the order a run tries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ModelSource {
    /// The job names its own.
    Job,
    /// The job's specialist sub-agent names one.
    Specialist,
    /// The CLI's `[schedule] default_model`.
    ScheduleDefault,
    /// The CLI's `[model] default` (or agent86's built-in default).
    ModelDefault,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LastRun {
    pub status: RunState,
    /// The run's session in the memory database.
    pub session_id: Option<String>,
    /// Seconds since the Unix epoch.
    pub started_at: f64,
    pub ended_at: Option<f64>,
    pub cost_usd: Option<f64>,
    /// The answer or the error, redacted by agent86 and cut to 2,000 characters; for a parked
    /// run, the question it waits on.
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobInfo {
    pub id: String,
    pub task: String,
    /// The schedule as agent86 describes it ("every 2 hours", "at 09:00 in Europe/Paris on mon").
    pub schedule: String,
    /// The workspace a run is jailed to: the creating session's.
    pub workspace: String,
    pub approval: Approval,
    /// The specialist sub-agent a run becomes.
    pub agent: Option<String>,
    /// The tools a run may use, for a job with no specialist.
    pub tools: Option<Vec<String>>,
    /// The model a run will use (`provider:model`), and where that comes from.
    pub model: String,
    pub model_source: ModelSource,
    pub enabled: bool,
    /// Seconds since the Unix epoch; `None` once a one-shot has fired or been missed.
    pub next_fire: Option<f64>,
    pub created_at: f64,
    /// The session whose approval created it; `None` for a job the user added at a terminal.
    pub created_in: Option<String>,
    #[ts(type = "number")]
    pub run_count: u64,
    pub last_run: Option<LastRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobList {
    pub jobs: Vec<JobInfo>,
    /// The store's file.
    pub store: String,
    /// The CLI's `[schedule] enabled`: off, nothing runs, though jobs can still be cancelled.
    pub enabled: bool,
}

/// A job as the store holds it, before its model is resolved (filled in unstable.rs).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredJob {
    pub id: String,
    pub task: String,
    pub schedule: String,
    pub workspace: PathBuf,
    pub approval: Approval,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub tools: Option<Vec<String>>,
    pub enabled: bool,
    pub next_fire: Option<f64>,
    pub created_at: f64,
    pub created_in: Option<String>,
    pub run_count: u64,
    pub last_run: Option<LastRun>,
}

/// What jobs take from the CLI's configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSchedule {
    pub store: PathBuf,
    pub enabled: bool,
    /// `[schedule] default_model`, trimmed; empty when unset.
    pub default_model: String,
    /// `[model] default`.
    pub model_default: String,
}

#[derive(Debug, Default, Deserialize)]
struct CliFile {
    #[serde(default)]
    schedule: ScheduleSection,
    #[serde(default)]
    model: ModelSection,
}

#[derive(Debug, Default, Deserialize)]
struct ScheduleSection {
    path: Option<String>,
    enabled: Option<bool>,
    default_model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ModelSection {
    default: Option<String>,
}

impl CliSchedule {
    /// The CLI's settings under `home`: its `.agent86/config.toml` over agent86's defaults. A
    /// missing file is the defaults; a file that does not parse is an error, since the CLI
    /// would not run jobs under it either.
    pub fn under_home(home: &Path) -> Result<Self, String> {
        let file = home.join(".agent86").join("config.toml");
        let parsed: CliFile = match std::fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).map_err(|error| {
                format!("cannot read the agent86 CLI's {}: {error}", file.display())
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => CliFile::default(),
            Err(error) => return Err(format!("cannot read {}: {error}", file.display())),
        };
        let defaults = unstable::schedule_defaults();
        let path = parsed.schedule.path.unwrap_or(defaults.store_path);
        Ok(Self {
            store: under(home, &path),
            enabled: parsed.schedule.enabled.unwrap_or(defaults.enabled),
            default_model: parsed
                .schedule
                .default_model
                .unwrap_or_default()
                .trim()
                .to_owned(),
            model_default: parsed.model.default.unwrap_or(defaults.model_default),
        })
    }
}

/// `path` with a leading `~` meaning `home`, as the CLI expands `[schedule] path`.
fn under(home: &Path, path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let mut expanded = home.to_owned();
            for part in rest.split(['/', '\\']).filter(|part| !part.is_empty()) {
                expanded.push(part);
            }
            expanded
        }
        _ => PathBuf::from(path),
    }
}

/// The model a run uses, as agent86's runner picks it: the job's, else its specialist's, else
/// `[schedule] default_model`, else `[model] default`.
pub fn resolve_model(
    job: Option<&str>,
    specialist: Option<&str>,
    cli: &CliSchedule,
) -> (String, ModelSource) {
    if let Some(model) = job {
        (model.to_owned(), ModelSource::Job)
    } else if let Some(model) = specialist {
        (model.to_owned(), ModelSource::Specialist)
    } else if !cli.default_model.is_empty() {
        (cli.default_model.clone(), ModelSource::ScheduleDefault)
    } else {
        (cli.model_default.clone(), ModelSource::ModelDefault)
    }
}

/// Every job in the CLI's store under `home`, in the order they were added.
pub fn list(home: &Path) -> Result<JobList, String> {
    let cli = CliSchedule::under_home(home)?;
    let jobs = unstable::stored_jobs(&cli.store)?
        .into_iter()
        .map(|job| {
            let specialist = match (&job.model, &job.agent) {
                (None, Some(name)) => unstable::specialist_model(&job.workspace, home, name),
                _ => None,
            };
            let (model, model_source) =
                resolve_model(job.model.as_deref(), specialist.as_deref(), &cli);
            JobInfo {
                id: job.id,
                task: job.task,
                schedule: job.schedule,
                workspace: job.workspace.display().to_string(),
                approval: job.approval,
                agent: job.agent,
                tools: job.tools,
                model,
                model_source,
                enabled: job.enabled,
                next_fire: job.next_fire,
                created_at: job.created_at,
                created_in: job.created_in,
                run_count: job.run_count,
                last_run: job.last_run,
            }
        })
        .collect();
    Ok(JobList {
        jobs,
        store: cli.store.display().to_string(),
        enabled: cli.enabled,
    })
}

/// A session that is a scheduled job's last run.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobRun {
    pub job_id: String,
    pub status: RunState,
    /// The app adds nothing to the session while this is true: see [`is_read_only`].
    pub read_only: bool,
    /// A parked run's question.
    pub question: Option<String>,
    /// The job's workspace, where the run was jailed.
    pub workspace: String,
}

/// Whether a job's last run in `status` keeps its session read-only in the app. `agent86
/// schedule continue` takes such a run up from its last saved step, under the job's own setup,
/// and updates the job's record; a turn the app ran in the session would do none of that, so a
/// parked job would stay held for up to 72 hours, and the next continue would start from a
/// session the app had changed (agent86#227). Finished runs (ok, expired, missed) are ordinary
/// sessions.
pub fn is_read_only(status: RunState) -> bool {
    matches!(
        status,
        RunState::Running
            | RunState::Parked
            | RunState::Interrupted
            | RunState::Stopped
            | RunState::Failed
    )
}

/// Each job's last run in the CLI's store under `home`, by its session id.
pub fn runs_by_session(home: &Path) -> Result<HashMap<String, JobRun>, String> {
    let cli = CliSchedule::under_home(home)?;
    Ok(unstable::stored_jobs(&cli.store)?
        .into_iter()
        .filter_map(|job| {
            let run = job.last_run?;
            let session = run.session_id?;
            let mark = JobRun {
                job_id: job.id,
                status: run.status,
                read_only: is_read_only(run.status),
                question: (run.status == RunState::Parked)
                    .then_some(run.output)
                    .flatten(),
                workspace: job.workspace.display().to_string(),
            };
            Some((session, mark))
        })
        .collect())
}

/// The job run session `session_id` is, if it is one. A store that cannot be read marks
/// nothing: the CLI cannot run jobs from it either.
pub fn run_for_session(home: &Path, session_id: &str) -> Option<JobRun> {
    runs_by_session(home).ok()?.remove(session_id)
}

/// Refuse a turn in session `session_id` while it is a job's run that is not finished (see
/// [`is_read_only`]). The store is read each time, so the session opens up as soon as the run
/// ends, or the job runs again.
pub fn refuse_held_run(home: &Path, session_id: &str) -> Result<(), String> {
    match run_for_session(home, session_id) {
        Some(run) if run.read_only => Err(format!(
            "This session is scheduled job {}'s run, which is {}. It is read-only in the app \
             until that run is continued with `agent86 schedule continue {}` (Continue), so the \
             job's record stays right.",
            run.job_id,
            run.status.as_str(),
            run.job_id
        )),
        _ => Ok(()),
    }
}

/// Remove job `id`. A run already under way finishes, and its session is kept. With a CLI that
/// has scheduled jobs, through `agent86 schedule cancel`, so the CLI's run log and trace record
/// it; without one, straight from the store under `home`, under its lock.
pub fn cancel(home: &Path, id: &str, cli: Option<&dyn Cli>) -> Result<(), String> {
    if let Some(cli) = cli {
        return crate::cli::cancel_job(cli, id);
    }
    let settings = CliSchedule::under_home(home)?;
    if unstable::cancel_job(&settings.store, id)? {
        Ok(())
    } else {
        Err(format!("There is no scheduled job {id}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store the agent86 CLI would write, with `jobs` as its jobs.
    fn store_text(jobs: &str) -> String {
        format!("{{\"version\": 1, \"jobs\": [{jobs}]}}")
    }

    /// A job in the store's JSON form; `extra` adds fields.
    fn job_json(id: &str, workspace: &Path, extra: &str) -> String {
        let workspace = serde_json::to_string(&workspace.display().to_string()).unwrap();
        format!(
            r#"{{"id": "{id}", "task": "summarize the open issues",
                "schedule": {{"kind": "every", "every_s": 7200}},
                "workspace": {workspace},
                "project": {{"state": "none"}},
                "created_at": "2026-12-15T09:00:00Z",
                "created_by": {{"by": "model", "session_id": "s-create"}},
                "next_fire": "2026-12-15T11:00:00Z"{extra}}}"#
        )
    }

    fn home_with(store: Option<&str>, config: Option<&str>) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".agent86");
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(store) = store {
            std::fs::write(dir.join("schedule.json"), store).unwrap();
        }
        if let Some(config) = config {
            std::fs::write(dir.join("config.toml"), config).unwrap();
        }
        home
    }

    fn cli(default_model: &str) -> CliSchedule {
        CliSchedule {
            store: PathBuf::from("schedule.json"),
            enabled: true,
            default_model: default_model.to_owned(),
            model_default: "anthropic:model-default".to_owned(),
        }
    }

    #[test]
    fn no_store_is_no_jobs() {
        let home = home_with(None, None);
        let list = list(home.path()).unwrap();
        assert!(list.jobs.is_empty());
        assert!(list.enabled);
        assert_eq!(
            PathBuf::from(&list.store),
            home.path().join(".agent86").join("schedule.json")
        );
    }

    #[test]
    fn jobs_are_listed_with_their_schedule_last_run_and_model() {
        let workspace = tempfile::tempdir().unwrap();
        let parked = r#", "approval": "auto", "model": "openai:gpt-x", "run_count": 3,
            "last_run": {"status": "parked", "session_id": "s-run", "started_at": "2026-12-15T09:00:00Z",
                         "ended_at": "2026-12-15T09:01:30Z", "pid": 4242, "cost_usd": 0.0125,
                         "output": "Allow write_file on notes.md?"}"#;
        let store = store_text(&job_json("job-0000000a", workspace.path(), parked));
        let home = home_with(Some(&store), None);

        let list = list(home.path()).unwrap();
        assert_eq!(list.jobs.len(), 1);
        let job = &list.jobs[0];
        assert_eq!(job.id, "job-0000000a");
        assert_eq!(job.task, "summarize the open issues");
        assert_eq!(job.schedule, "every 2 hours");
        assert_eq!(job.workspace, workspace.path().display().to_string());
        assert_eq!(job.approval, Approval::Auto);
        assert_eq!(
            (job.model.as_str(), job.model_source),
            ("openai:gpt-x", ModelSource::Job)
        );
        assert!(job.enabled);
        assert_eq!(job.next_fire, Some(1_797_332_400.0));
        assert_eq!(job.created_at, 1_797_325_200.0);
        assert_eq!(job.created_in.as_deref(), Some("s-create"));
        assert_eq!(job.run_count, 3);
        let run = job.last_run.as_ref().unwrap();
        assert_eq!(run.status, RunState::Parked);
        assert_eq!(run.session_id.as_deref(), Some("s-run"));
        assert_eq!(run.started_at, 1_797_325_200.0);
        assert_eq!(run.ended_at, Some(1_797_325_290.0));
        assert_eq!(run.cost_usd, Some(0.0125));
        assert_eq!(run.output.as_deref(), Some("Allow write_file on notes.md?"));
    }

    #[test]
    fn control_characters_in_a_job_are_shown_not_obeyed() {
        // The store is a file a shell can edit; a task must not hide text with bidi controls.
        let workspace = tempfile::tempdir().unwrap();
        let store = store_text(&job_json("job-0000000b", workspace.path(), ""))
            .replace("summarize the open issues", "fine\\u202e txt.exe\\u001b[2J");
        let home = home_with(Some(&store), None);
        let task = list(home.path()).unwrap().jobs.remove(0).task;
        assert!(
            !task.contains('\u{202e}') && !task.contains('\u{1b}'),
            "{task}"
        );
        assert!(task.starts_with("fine"));
    }

    #[test]
    fn a_job_is_cancelled_and_others_kept() {
        let workspace = tempfile::tempdir().unwrap();
        let store = store_text(&format!(
            "{},{}",
            job_json("job-00000001", workspace.path(), ""),
            job_json("job-00000002", workspace.path(), "")
        ));
        let home = home_with(Some(&store), None);

        cancel(home.path(), "job-00000001", None).unwrap();
        let ids: Vec<String> = list(home.path())
            .unwrap()
            .jobs
            .into_iter()
            .map(|job| job.id)
            .collect();
        assert_eq!(ids, ["job-00000002"]);
        let error = cancel(home.path(), "job-00000001", None).unwrap_err();
        assert!(error.contains("no scheduled job job-00000001"), "{error}");
    }

    #[test]
    fn with_a_cli_a_job_is_cancelled_through_it() {
        struct Recorder(std::sync::Mutex<Vec<String>>, bool);
        impl Cli for Recorder {
            fn binary(&self) -> &Path {
                Path::new("agent86")
            }
            fn run(
                &self,
                args: &[&str],
                _: std::time::Duration,
            ) -> Result<crate::cli::CliOutput, String> {
                self.0.lock().unwrap().push(args.join(" "));
                Ok(crate::cli::CliOutput::for_test(
                    self.1,
                    "",
                    if self.1 {
                        "cancelled job-1"
                    } else {
                        "error: no scheduled job job-1"
                    },
                ))
            }
        }
        // No store at all: the CLI is asked, not the file.
        let home = home_with(None, None);
        let cli = Recorder(std::sync::Mutex::new(Vec::new()), true);
        cancel(home.path(), "job-1", Some(&cli)).unwrap();
        assert_eq!(*cli.0.lock().unwrap(), ["schedule cancel -- job-1"]);
        assert!(!home.path().join(".agent86").join("schedule.json").exists());

        let failing = Recorder(std::sync::Mutex::new(Vec::new()), false);
        let error = cancel(home.path(), "job-1", Some(&failing)).unwrap_err();
        assert!(error.contains("no scheduled job"), "{error}");
    }

    /// A store this build must not write: listing and cancelling fail, and the file is left as
    /// it was, byte for byte.
    fn assert_left_alone(store: &str, expect: &str) {
        let home = home_with(Some(store), None);
        let file = home.path().join(".agent86").join("schedule.json");
        let error = list(home.path()).unwrap_err();
        assert!(error.contains(expect), "{error}");
        let error = cancel(home.path(), "job-00000001", None).unwrap_err();
        assert!(error.contains(expect), "{error}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), store);
    }

    #[test]
    fn a_broken_store_is_reported_and_never_written() {
        assert_left_alone(
            "{\"version\": 1, \"jobs\": [",
            "cannot read the scheduled jobs",
        );
    }

    #[test]
    fn a_newer_store_is_reported_and_never_written() {
        let workspace = tempfile::tempdir().unwrap();
        let store = store_text(&job_json("job-00000001", workspace.path(), ""))
            .replace("\"version\": 1", "\"version\": 2");
        assert_left_alone(&store, "newer agent86");
    }

    #[test]
    fn the_model_order_is_the_runners() {
        let cli_with_default = cli("ollama:sched");
        assert_eq!(
            resolve_model(Some("a:job"), Some("a:spec"), &cli_with_default),
            ("a:job".to_owned(), ModelSource::Job)
        );
        assert_eq!(
            resolve_model(None, Some("a:spec"), &cli_with_default),
            ("a:spec".to_owned(), ModelSource::Specialist)
        );
        assert_eq!(
            resolve_model(None, None, &cli_with_default),
            ("ollama:sched".to_owned(), ModelSource::ScheduleDefault)
        );
        assert_eq!(
            resolve_model(None, None, &cli("")),
            (
                "anthropic:model-default".to_owned(),
                ModelSource::ModelDefault
            )
        );
    }

    #[test]
    fn the_specialists_model_comes_from_its_definition() {
        let workspace = tempfile::tempdir().unwrap();
        let agents = workspace.path().join(".agent86").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("triager.md"),
            "---\nname: triager\ndescription: sorts issues\nmodel: ollama:small\n---\nSort them.",
        )
        .unwrap();
        let jobs = format!(
            "{},{}",
            job_json("job-00000001", workspace.path(), r#", "agent": "triager""#),
            job_json("job-00000002", workspace.path(), r#", "agent": "nobody""#)
        );
        let config = "[schedule]\ndefault_model = \" ollama:sched \"\n";
        let home = home_with(Some(&store_text(&jobs)), Some(config));

        let list = list(home.path()).unwrap();
        assert_eq!(
            (list.jobs[0].model.as_str(), list.jobs[0].model_source),
            ("ollama:small", ModelSource::Specialist)
        );
        // A specialist that is not there names no model; the run itself will fail and say so.
        assert_eq!(
            (list.jobs[1].model.as_str(), list.jobs[1].model_source),
            ("ollama:sched", ModelSource::ScheduleDefault)
        );
    }

    #[test]
    fn the_clis_config_sets_the_store_the_defaults_and_whether_jobs_run() {
        let home = home_with(
            None,
            Some(
                "[model]\ndefault = \"ollama:main\"\n\n[schedule]\npath = \"~/jobs/mine.json\"\nenabled = false\n",
            ),
        );
        let cli = CliSchedule::under_home(home.path()).unwrap();
        assert_eq!(cli.store, home.path().join("jobs").join("mine.json"));
        assert!(!cli.enabled);
        assert_eq!(cli.default_model, "");
        assert_eq!(cli.model_default, "ollama:main");

        let defaults = CliSchedule::under_home(home_with(None, None).path()).unwrap();
        assert!(defaults.enabled);
        assert!(!defaults.model_default.is_empty());
    }

    #[test]
    fn a_cli_config_that_does_not_parse_is_an_error() {
        let home = home_with(None, Some("[schedule\n"));
        let error = list(home.path()).unwrap_err();
        assert!(error.contains("config.toml"), "{error}");
    }

    fn run_json(status: &str, session: &str, output: &str) -> String {
        format!(
            r#", "last_run": {{"status": "{status}", "session_id": "{session}",
                "started_at": "2026-12-15T09:00:00Z", "ended_at": "2026-12-15T09:01:30Z",
                "output": "{output}"}}"#
        )
    }

    #[test]
    fn each_jobs_last_run_marks_its_session_and_only_unfinished_runs_are_read_only() {
        let workspace = tempfile::tempdir().unwrap();
        let statuses = [
            ("running", true),
            ("parked", true),
            ("interrupted", true),
            ("stopped", true),
            ("failed", true),
            ("ok", false),
            ("expired", false),
            ("missed", false),
        ];
        let jobs: Vec<String> = statuses
            .iter()
            .enumerate()
            .map(|(n, (status, _))| {
                job_json(
                    &format!("job-{n}"),
                    workspace.path(),
                    &run_json(
                        status,
                        &format!("s-{status}"),
                        "Allow write_file on notes.md?",
                    ),
                )
            })
            .chain([job_json("job-never", workspace.path(), "")])
            .collect();
        let home = home_with(Some(&store_text(&jobs.join(","))), None);
        let runs = runs_by_session(home.path()).unwrap();
        assert_eq!(runs.len(), statuses.len());
        for (n, (status, read_only)) in statuses.iter().enumerate() {
            let run = &runs[&format!("s-{status}")];
            assert_eq!(run.job_id, format!("job-{n}"));
            assert_eq!(run.status.as_str(), *status);
            assert_eq!(run.read_only, *read_only, "{status}");
            assert_eq!(run.workspace, workspace.path().display().to_string());
            assert_eq!(
                run.question.is_some(),
                *status == "parked",
                "only a parked run has a question: {status}"
            );
            assert_eq!(
                refuse_held_run(home.path(), &format!("s-{status}")).is_err(),
                *read_only
            );
        }
        let refused = refuse_held_run(home.path(), "s-parked").unwrap_err();
        assert!(refused.contains("job-1"), "{refused}");
        assert!(
            refused.contains("agent86 schedule continue job-1"),
            "{refused}"
        );
        assert_eq!(
            runs["s-parked"].question.as_deref(),
            Some("Allow write_file on notes.md?")
        );
    }

    #[test]
    fn other_sessions_and_unreadable_stores_are_not_held() {
        let workspace = tempfile::tempdir().unwrap();
        let store = store_text(&job_json(
            "job-1",
            workspace.path(),
            &run_json("parked", "s-run", "Allow?"),
        ));
        let home = home_with(Some(&store), None);
        assert!(refuse_held_run(home.path(), "s-mine").is_ok());
        assert_eq!(run_for_session(home.path(), "s-mine"), None);

        let none = home_with(None, None);
        assert!(refuse_held_run(none.path(), "s-run").is_ok());
        let broken = home_with(Some("{not json"), None);
        assert!(refuse_held_run(broken.path(), "s-run").is_ok());
        assert!(runs_by_session(broken.path()).is_err());
    }
}
