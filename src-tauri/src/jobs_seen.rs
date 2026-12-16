//! Since you last looked (docs/PROJECT_PLAN.md §7a, "1.5.0", step 6): what happened to the
//! scheduled jobs since the user last opened the jobs panel, for a line in the tray menu and a
//! badge on the Jobs entry. The CLI already notifies about runs (`[schedule] notify`), so the app
//! sends no notifications of its own.
//!
//! What the user has seen is the app's own record, `jobs-seen.json` in its data folder; the CLI's
//! `schedule-seen.json` is the CLI's and is never read or written. The first time, the jobs as
//! they are become the record, so nothing that was there before counts as new.

use crate::jobs::{CliSchedule, RunState};
use crate::unstable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// What happened since the user last looked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobsSince {
    /// Jobs added since.
    pub new_jobs: u32,
    /// Runs that ended since (parked runs are counted apart).
    pub ended: u32,
    /// Of those, the ones that did not end `ok`.
    pub not_ok: u32,
    /// Runs waiting for the user's approval, however long they have waited.
    pub parked: u32,
    /// How many jobs have any of the above: the badge's number.
    pub jobs: u32,
}

impl JobsSince {
    /// The tray's line: "Jobs: 1 waiting for approval, 2 runs ended (1 not ok), 1 new".
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if self.parked > 0 {
            parts.push(format!("{} waiting for approval", self.parked));
        }
        if self.ended > 0 {
            let runs = if self.ended == 1 { "run" } else { "runs" };
            let mut part = format!("{} {runs} ended", self.ended);
            if self.not_ok > 0 {
                part.push_str(&format!(" ({} not ok)", self.not_ok));
            }
            parts.push(part);
        }
        if self.new_jobs > 0 {
            parts.push(format!("{} new", self.new_jobs));
        }
        if parts.is_empty() {
            "Jobs: nothing new".to_owned()
        } else {
            format!("Jobs: {}", parts.join(", "))
        }
    }
}

/// A job as this module needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub id: String,
    pub status: Option<RunState>,
    /// Seconds since the Unix epoch.
    pub ended_at: Option<f64>,
}

/// What the user had seen when they last looked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    /// Seconds since the Unix epoch.
    pub looked_at: f64,
    /// The jobs there were.
    pub jobs: BTreeSet<String>,
}

impl Seen {
    /// The record of having looked at `jobs` at `now`.
    pub fn of(jobs: &[Snapshot], now: f64) -> Self {
        Self {
            looked_at: now,
            jobs: jobs.iter().map(|job| job.id.clone()).collect(),
        }
    }
}

/// What happened to `jobs` since `seen`.
pub fn since(jobs: &[Snapshot], seen: &Seen) -> JobsSince {
    let mut result = JobsSince::default();
    for job in jobs {
        let new = !seen.jobs.contains(&job.id);
        let parked = job.status == Some(RunState::Parked);
        let ended = match (job.status, job.ended_at) {
            (Some(RunState::Running | RunState::Parked) | None, _) | (_, None) => false,
            (Some(_), Some(at)) => at > seen.looked_at,
        };
        result.new_jobs += u32::from(new);
        result.parked += u32::from(parked);
        result.ended += u32::from(ended);
        result.not_ok += u32::from(ended && job.status != Some(RunState::Ok));
        result.jobs += u32::from(new || parked || ended);
    }
    result
}

/// The jobs in the CLI's store under `home`; none when there is no store or it cannot be read
/// (the jobs panel says why).
pub fn snapshots(home: &Path) -> Vec<Snapshot> {
    let Ok(cli) = CliSchedule::under_home(home) else {
        return Vec::new();
    };
    unstable::stored_jobs(&cli.store)
        .unwrap_or_default()
        .into_iter()
        .map(|job| Snapshot {
            id: job.id,
            status: job.last_run.as_ref().map(|run| run.status),
            ended_at: job.last_run.and_then(|run| run.ended_at),
        })
        .collect()
}

/// The app's record of what the user has seen.
pub struct SeenStore {
    /// `None` when the app has no data folder: then the record is kept in memory only.
    file: Option<PathBuf>,
    memory: std::sync::Mutex<Option<Seen>>,
}

impl SeenStore {
    pub fn new(data_dir: Option<&Path>) -> Self {
        Self {
            file: data_dir.map(|dir| dir.join("jobs-seen.json")),
            memory: std::sync::Mutex::new(None),
        }
    }

    fn load(&self) -> Option<Seen> {
        if let Some(seen) = self.lock().clone() {
            return Some(seen);
        }
        let text = std::fs::read_to_string(self.file.as_ref()?).ok()?;
        let seen: Seen = serde_json::from_str(&text).ok()?;
        *self.lock() = Some(seen.clone());
        Some(seen)
    }

    fn save(&self, seen: Seen) {
        if let Some(file) = &self.file {
            let written = file
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| {
                    let text =
                        serde_json::to_string_pretty(&seen).map_err(std::io::Error::other)?;
                    std::fs::write(file, text)
                });
            if let Err(error) = written {
                log::warn!("Could not save {}: {error}", file.display());
            }
        }
        *self.lock() = Some(seen);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Seen>> {
        self.memory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What happened to `jobs` since the user last looked. With no record yet (or one that does
    /// not read), `jobs` as they are at `now` become it.
    pub fn since(&self, jobs: &[Snapshot], now: f64) -> JobsSince {
        let seen = match self.load() {
            Some(seen) => seen,
            None => {
                let seen = Seen::of(jobs, now);
                self.save(seen.clone());
                seen
            }
        };
        since(jobs, &seen)
    }

    /// The user has looked at `jobs` at `now`.
    pub fn looked(&self, jobs: &[Snapshot], now: f64) -> JobsSince {
        let seen = Seen::of(jobs, now);
        self.save(seen.clone());
        since(jobs, &seen)
    }
}

/// Now, in seconds since the Unix epoch.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixed clock: 2026-12-15 09:00 UTC.
    const NOW: f64 = 1_797_325_200.0;

    fn job(id: &str, status: Option<RunState>, ended_at: Option<f64>) -> Snapshot {
        Snapshot {
            id: id.to_owned(),
            status,
            ended_at,
        }
    }

    fn seen(looked_at: f64, jobs: &[&str]) -> Seen {
        Seen {
            looked_at,
            jobs: jobs.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    #[test]
    fn new_jobs_ended_runs_and_parked_runs_are_counted() {
        let jobs = [
            job("a", None, None),                                    // new, never run
            job("b", Some(RunState::Ok), Some(NOW + 60.0)),          // ended ok since
            job("c", Some(RunState::Failed), Some(NOW + 120.0)),     // ended not ok since
            job("d", Some(RunState::Ok), Some(NOW - 60.0)),          // ended before the look
            job("e", Some(RunState::Parked), Some(NOW - 3600.0)),    // parked long ago
            job("f", Some(RunState::Running), None),                 // running
            job("g", Some(RunState::Interrupted), Some(NOW + 30.0)), // ended not ok since
        ];
        let result = since(&jobs, &seen(NOW, &["b", "c", "d", "e", "f", "g"]));
        assert_eq!(
            result,
            JobsSince {
                new_jobs: 1,
                ended: 3,
                not_ok: 2,
                parked: 1,
                jobs: 5,
            }
        );
        assert_eq!(
            result.line(),
            "Jobs: 1 waiting for approval, 3 runs ended (2 not ok), 1 new"
        );
    }

    #[test]
    fn a_parked_run_counts_until_it_is_answered_and_a_job_counts_once() {
        let parked_new = [job("a", Some(RunState::Parked), Some(NOW + 10.0))];
        let result = since(&parked_new, &seen(NOW, &[]));
        assert_eq!((result.new_jobs, result.parked, result.ended), (1, 1, 0));
        assert_eq!(result.jobs, 1);
        // Looking does not clear a parked run: it still waits.
        let later = since(&parked_new, &Seen::of(&parked_new, NOW + 3600.0));
        assert_eq!((later.parked, later.jobs, later.new_jobs), (1, 1, 0));
    }

    #[test]
    fn nothing_new_says_so() {
        let jobs = [job("a", Some(RunState::Ok), Some(NOW - 1.0))];
        let result = since(&jobs, &seen(NOW, &["a"]));
        assert_eq!(result, JobsSince::default());
        assert_eq!(result.line(), "Jobs: nothing new");
        let one = JobsSince {
            ended: 1,
            jobs: 1,
            ..JobsSince::default()
        };
        assert_eq!(one.line(), "Jobs: 1 run ended");
    }

    #[test]
    fn the_first_look_is_the_record_and_looking_again_moves_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = SeenStore::new(Some(dir.path()));
        let jobs = vec![job("a", Some(RunState::Ok), Some(NOW - 60.0))];
        // No record yet: what is there now is not news.
        assert_eq!(store.since(&jobs, NOW), JobsSince::default());
        let file = dir.path().join("jobs-seen.json");
        assert!(file.is_file());

        // A new job, and a.'s next run ends.
        let later = vec![
            job("a", Some(RunState::Failed), Some(NOW + 600.0)),
            job("b", None, None),
        ];
        let result = store.since(&later, NOW + 900.0);
        assert_eq!((result.new_jobs, result.ended, result.not_ok), (1, 1, 1));

        // The record survives a restart.
        let reopened = SeenStore::new(Some(dir.path()));
        assert_eq!(reopened.since(&later, NOW + 900.0), result);

        // Looking clears it.
        assert_eq!(reopened.looked(&later, NOW + 1000.0), JobsSince::default());
        assert_eq!(
            SeenStore::new(Some(dir.path())).since(&later, NOW + 1200.0),
            JobsSince::default()
        );
    }

    #[test]
    fn a_broken_record_starts_again_and_no_folder_keeps_it_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("jobs-seen.json"), "{not json").unwrap();
        let store = SeenStore::new(Some(dir.path()));
        let jobs = vec![job("a", None, None)];
        assert_eq!(store.since(&jobs, NOW), JobsSince::default());

        let memory = SeenStore::new(None);
        assert_eq!(memory.since(&[], NOW), JobsSince::default());
        assert_eq!(memory.since(&jobs, NOW + 1.0).new_jobs, 1);
    }

    #[test]
    fn snapshots_come_from_the_clis_store_and_a_missing_one_is_none() {
        let home = tempfile::tempdir().unwrap();
        assert!(snapshots(home.path()).is_empty());
        let dir = home.path().join(".agent86");
        std::fs::create_dir_all(&dir).unwrap();
        let workspace = serde_json::to_string(&home.path().display().to_string()).unwrap();
        std::fs::write(
            dir.join("schedule.json"),
            format!(
                r#"{{"version": 1, "jobs": [{{"id": "job-1", "task": "t",
                    "schedule": {{"kind": "every", "every_s": 7200}},
                    "workspace": {workspace}, "project": {{"state": "none"}},
                    "created_at": "2026-12-15T09:00:00Z",
                    "created_by": {{"by": "model", "session_id": "s"}},
                    "last_run": {{"status": "parked", "session_id": "s-run",
                        "started_at": "2026-12-15T09:00:00Z",
                        "ended_at": "2026-12-15T09:01:30Z"}}}}]}}"#
            ),
        )
        .unwrap();
        assert_eq!(
            snapshots(home.path()),
            [job("job-1", Some(RunState::Parked), Some(NOW + 90.0))]
        );
        std::fs::write(dir.join("schedule.json"), "{broken").unwrap();
        assert!(snapshots(home.path()).is_empty());
    }
}
