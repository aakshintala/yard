//! Shared, short-lived readings of main's workflow runs.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use super::{CommitRun, GitHub};
use crate::ports::PortError;

type Entry = (Duration, Vec<CommitRun>);

/// Run lists shared between the ticket and hand-PR verdict readers.
#[derive(Default)]
pub struct MainRunCache(Mutex<HashMap<(String, String), Entry>>);

impl MainRunCache {
    pub fn read(
        &self,
        github: &dyn GitHub,
        repo: &str,
        commit: &str,
        older: bool,
        clock: &dyn Fn() -> Duration,
    ) -> Result<Vec<CommitRun>, PortError> {
        let key = (repo.to_string(), commit.to_string());
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = clock();
        entries.retain(|_, (at, _)| {
            now.checked_sub(*at)
                .is_some_and(|age| age < Duration::from_secs(600))
        });
        if let Some((at, runs)) = entries.get(&key) {
            let push: Vec<_> = runs.iter().filter(|r| r.event == "push").collect();
            let cancelled = older
                && !push.is_empty()
                && push.iter().all(|r| r.status == "completed")
                && push
                    .iter()
                    .any(|r| r.conclusion.as_deref() == Some("cancelled"));
            let ttl = Duration::from_secs(if cancelled { 600 } else { 60 });
            if now.checked_sub(*at).is_some_and(|age| age < ttl) {
                return Ok(runs.clone());
            }
        }
        entries.remove(&key);
        let runs = github.commit_runs(repo, commit)?;
        entries.insert(key, (now, runs.clone()));
        Ok(runs)
    }

    pub fn forget(&self, repo: &str, commit: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(repo.to_string(), commit.to_string()));
    }
}

/// Read through the host's shared cache when it supplies one.
pub fn read(
    github: &dyn GitHub,
    repo: &str,
    commit: &str,
    older: bool,
    clock: &dyn Fn() -> Duration,
) -> Result<Vec<CommitRun>, PortError> {
    match github.main_run_cache() {
        Some(cache) => cache.read(github, repo, commit, older, clock),
        None => github.commit_runs(repo, commit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::ports::github::{RunAttempt, fake::FakeCodeHost};
    use crate::types::Timestamp;

    #[test]
    fn reruns_are_seen_at_their_deadline_and_failed_reads_are_not_cached() {
        let github = FakeCodeHost::new();
        let clock = FakeClock::new(Timestamp(0));
        let run = |id, attempt, conclusion: &str| CommitRun {
            workflow: "ci".into(),
            run: RunAttempt { run: id, attempt },
            event: "push".into(),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
        };
        github.put_commit_run("decided", run(1, 1, "success"));
        github.put_commit_run("skipped", run(2, 1, "cancelled"));
        let read_at = |commit, older| read(&github, "repo", commit, older, &|| clock.monotonic());
        assert_eq!(read_at("decided", true).unwrap()[0].run.attempt, 1);
        assert_eq!(read_at("skipped", true).unwrap()[0].run.attempt, 1);
        github.put_commit_run("decided", run(1, 2, "success"));
        github.put_commit_run("skipped", run(2, 2, "success"));
        clock.advance(Duration::from_secs(60));
        assert_eq!(read_at("decided", true).unwrap()[0].run.attempt, 2);
        assert_eq!(read_at("skipped", true).unwrap()[0].run.attempt, 1);
        clock.advance(Duration::from_secs(540));
        assert_eq!(read_at("skipped", true).unwrap()[0].run.attempt, 2);
        github.fail_workflow_reads(true);
        assert!(read_at("missing", false).is_err());
        github.fail_workflow_reads(false);
        assert!(read_at("missing", false).unwrap().is_empty());
        assert_eq!(github.commit_run_reads("missing"), 2);
        github.put_commit_run("skipped", run(2, 3, "success"));
        github.main_run_cache().unwrap().forget("repo", "skipped");
        assert_eq!(read_at("skipped", true).unwrap()[0].run.attempt, 3);
        // A different repo never takes the first repo's reading.
        github.put_commit_run("skipped", run(2, 4, "success"));
        assert_eq!(
            read(&github, "another-repo", "skipped", true, &|| clock
                .monotonic())
            .unwrap()[0]
                .run
                .attempt,
            4
        );
        // A cancelled newest commit is not eligible for the ten-minute skip.
        github.put_commit_run("newest", run(3, 1, "cancelled"));
        assert_eq!(read_at("newest", false).unwrap()[0].run.attempt, 1);
        github.put_commit_run("newest", run(3, 2, "success"));
        clock.advance(Duration::from_secs(60));
        assert_eq!(read_at("newest", false).unwrap()[0].run.attempt, 2);
    }
}
