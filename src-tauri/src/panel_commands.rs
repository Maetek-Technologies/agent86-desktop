//! Commands behind the memory and secrets panels and project trust. Thin, like commands.rs.

use crate::cli::{self, Cli, InstallOutcome, RunNowOutcome, SchedulerStatus, SystemCli};
use crate::desktop;
use crate::jobs::{self, JobList};
use crate::jobs_seen::JobsSince;
use crate::memory_panel::{self, MemoryEntry, MemoryKind, MemoryPage};
use crate::secrets::SecretList;
use crate::sessions::Sessions;
use crate::settings::SettingsStore;
use crate::terminal::{self, ContinueOutcome};
use crate::threads::ThreadManager;
use crate::trust::{self, ProjectContent, TrustStore, TrustedProject};
use agent86_core::sdk::Memory;
use std::path::PathBuf;
use tauri::{Manager, State};

/// The shared memory database, opened as the settings say.
fn memory(app: &tauri::AppHandle) -> Result<Memory, String> {
    let settings = app.state::<SettingsStore>().require()?;
    Ok(app.state::<Sessions>().memory(&settings.memory)?.memory)
}

/// Run `f` off the async workers (the database and the keyring can block).
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|error| error.to_string())?
}

/// A page of facts or episodes, newest first.
#[tauri::command]
pub async fn list_memory(
    app: tauri::AppHandle,
    kind: MemoryKind,
    pinned_only: bool,
    offset: usize,
    limit: usize,
) -> Result<MemoryPage, String> {
    blocking(move || memory_panel::page(&memory(&app)?, kind, pinned_only, offset, limit)).await
}

/// Pin an entry (retention never prunes it) or unpin it. Resolves to the entry as it stands.
#[tauri::command]
pub async fn pin_memory(
    app: tauri::AppHandle,
    kind: MemoryKind,
    id: i64,
    pinned: bool,
) -> Result<MemoryEntry, String> {
    blocking(move || memory_panel::pin(&memory(&app)?, kind, id, pinned)).await
}

/// Delete a fact or episode for good.
#[tauri::command]
pub async fn forget_memory(app: tauri::AppHandle, kind: MemoryKind, id: i64) -> Result<(), String> {
    blocking(move || memory_panel::forget(&memory(&app)?, kind, id)).await
}

/// The agent86 CLI's scheduled jobs, each with the model a run will use.
#[tauri::command]
pub async fn list_jobs() -> Result<JobList, String> {
    blocking(|| jobs::list(&home()?)).await
}

/// Remove a scheduled job (the panel asks first). A run under way finishes.
#[tauri::command]
pub async fn cancel_job(id: String) -> Result<(), String> {
    blocking(move || {
        let cli = SystemCli::for_jobs().ok();
        jobs::cancel(&home()?, &id, cli.as_ref().map(|cli| cli as &dyn Cli))
    })
    .await
}

/// What the scheduled jobs did since the user last looked (new jobs, runs ended, runs waiting
/// for approval), for the Jobs badge; the tray's line is brought up to date too.
#[tauri::command]
pub async fn jobs_since(app: tauri::AppHandle) -> Result<JobsSince, String> {
    blocking(move || Ok(desktop::refresh_jobs(&app))).await
}

/// The user is looking at the jobs (the panel opened or closed): what they have seen moves up to
/// now. Returns what is left (runs still waiting for approval).
#[tauri::command]
pub async fn mark_jobs_seen(app: tauri::AppHandle) -> Result<JobsSince, String> {
    blocking(move || Ok(desktop::refresh_jobs_with(&app, true))).await
}

/// Run a scheduled job once, now, through the CLI (`agent86 schedule run`), and wait for it to
/// end: a whole turn, so this can take minutes. The CLI records it as the job's last run.
#[tauri::command]
pub async fn run_job(id: String) -> Result<RunNowOutcome, String> {
    blocking(move || Ok(cli::run_job(&SystemCli::for_jobs()?, &id))).await
}

/// Open the user's terminal on `agent86 schedule continue <id>`, which asks a parked run's
/// question there and continues the run under the job's own setup (see terminal.rs).
#[tauri::command]
pub async fn continue_job(id: String) -> Result<ContinueOutcome, String> {
    blocking(move || {
        let command = terminal::command_text(&id);
        let cli = match SystemCli::for_jobs() {
            Ok(cli) => cli,
            Err(why) => {
                return Ok(ContinueOutcome {
                    opened: false,
                    command,
                    note: Some(why),
                })
            }
        };
        // The binary's directory resolved, as for install: a version manager's per-shell
        // directory may not outlive the shell the app read its environment from.
        let cli = cli.for_install();
        Ok(terminal::continue_in_terminal(
            terminal::Os::current(),
            cli.binary(),
            &id,
            cli.environment(),
            &terminal::SystemOpener,
        ))
    })
    .await
}

/// Install (or repair) the CLI's per-user OS entry that fires jobs: `agent86 schedule
/// install-service`, with the user's environment (see cli.rs). The panel asks first.
#[tauri::command]
pub async fn install_scheduler() -> Result<InstallOutcome, String> {
    blocking(|| Ok(cli::install_service(&SystemCli::for_jobs()?.for_install()))).await
}

/// Whether scheduled jobs will fire: the CLI the user's environment runs, and its OS entry.
/// Reads the login shell's environment and runs the CLI twice, so it can take a few seconds.
#[tauri::command]
pub async fn scheduler_status() -> Result<SchedulerStatus, String> {
    blocking(|| {
        let (cli, note) = SystemCli::for_user();
        Ok(cli::status(cli.as_ref().map(|cli| cli as &dyn Cli), note))
    })
    .await
}

fn home() -> Result<PathBuf, String> {
    crate::settings::home_dir().ok_or_else(|| "There is no home directory.".to_owned())
}

/// The secrets thread `thread_id` holds or its project remembers: names only.
#[tauri::command]
pub async fn list_secrets(
    threads: State<'_, ThreadManager>,
    thread_id: String,
) -> Result<SecretList, String> {
    let secrets = threads.secrets(&thread_id)?;
    blocking(move || Ok(secrets.list())).await
}

/// Hold a secret for thread `thread_id` (tools get it as the environment variable `name`; the
/// model sees only `${secret:NAME}`), and keep it for the project too if `remember`.
#[tauri::command]
pub async fn set_secret(
    threads: State<'_, ThreadManager>,
    thread_id: String,
    name: String,
    value: String,
    remember: bool,
) -> Result<SecretList, String> {
    let secrets = threads.secrets(&thread_id)?;
    blocking(move || {
        secrets.set(name.trim(), value, remember)?;
        Ok(secrets.list())
    })
    .await
}

/// Drop a secret from the thread and from the project's keyring entries.
#[tauri::command]
pub async fn forget_secret(
    threads: State<'_, ThreadManager>,
    thread_id: String,
    name: String,
) -> Result<SecretList, String> {
    let secrets = threads.secrets(&thread_id)?;
    blocking(move || {
        secrets.forget(&name)?;
        Ok(secrets.list())
    })
    .await
}

/// Everything thread `thread_id`'s workspace would load once trusted, for review; `None` when
/// it brings nothing.
#[tauri::command]
pub async fn review_project(
    threads: State<'_, ThreadManager>,
    thread_id: String,
) -> Result<Option<ProjectContent>, String> {
    let workspace = threads.workspace(&thread_id)?;
    blocking(move || trust::scan(&workspace)).await
}

/// Trust thread `thread_id`'s workspace as reviewed (`sha256`). Refused if it changed since.
/// Reload the thread for it to take effect.
#[tauri::command]
pub async fn trust_project(
    app: tauri::AppHandle,
    thread_id: String,
    sha256: String,
) -> Result<(), String> {
    let workspace = app.state::<ThreadManager>().workspace(&thread_id)?;
    blocking(move || {
        app.state::<TrustStore>().trust(&workspace, &sha256)?;
        Ok(())
    })
    .await
}

/// The projects trusted so far.
#[tauri::command]
pub fn trusted_projects(store: State<'_, TrustStore>) -> Vec<TrustedProject> {
    store.list()
}

/// Stop trusting `workspace`; threads opened there afterwards load none of what it brings.
#[tauri::command]
pub fn forget_trust(store: State<'_, TrustStore>, workspace: String) -> Result<bool, String> {
    store.forget(&PathBuf::from(&workspace).display().to_string())
}
