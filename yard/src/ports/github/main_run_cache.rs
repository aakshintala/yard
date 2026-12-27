//! Shared, short-lived readings of main's workflow runs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use super::{CommitRun, GitHub};
use crate::ports::PortError;

type Entry = (Duration, Vec<CommitRun>);

type Key = (String, String);

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    readers: HashMap<Key, Weak<Mutex<()>>>,
    generation: u64,
}

/// Run lists shared between the ticket and hand-PR verdict readers.
#[derive(Default)]
pub struct MainRunCache(Mutex<State>);

impl MainRunCache {
    pub fn read(
        &self,
        github: &dyn GitHub,
        repo: &str,
        commit: &str,
        older: bool,
        clock: &dyn Fn() -> Duration,
    ) -> Result<Vec<CommitRun>, PortError> {
        self.read_with(repo, commit, older, clock, || {
            github.commit_runs(repo, commit)
        })
    }

    fn read_with(
        &self,
        repo: &str,
        commit: &str,
        older: bool,
        clock: &dyn Fn() -> Duration,
        fetch: impl Fn() -> Result<Vec<CommitRun>, PortError>,
    ) -> Result<Vec<CommitRun>, PortError> {
        let key = (repo.to_string(), commit.to_string());
        let reader = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            state.readers.retain(|_, reader| reader.strong_count() > 0);
            match state.readers.get(&key).and_then(Weak::upgrade) {
                Some(reader) => reader,
                None => {
                    let reader = Arc::new(Mutex::new(()));
                    state.readers.insert(key.clone(), Arc::downgrade(&reader));
                    reader
                }
            }
        };
        let _reader = reader.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let now = clock();
            state.entries.retain(|_, (at, _)| {
                now.checked_sub(*at)
                    .is_some_and(|age| age < Duration::from_secs(600))
            });
            if let Some((at, runs)) = state.entries.get(&key) {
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
            state.entries.remove(&key);
            let generation = state.generation;
            drop(state);
            let runs = fetch()?;
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if generation != state.generation {
                continue;
            }
            state.entries.insert(key.clone(), (now, runs.clone()));
            return Ok(runs);
        }
    }

    pub fn forget(&self, repo: &str, commit: &str) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .remove(&(repo.to_string(), commit.to_string()));
        state.generation = state.generation.wrapping_add(1);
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
    fn slow_read_does_not_block_other_repos_and_forget_discards_inflight_result() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;
        use std::thread;

        let cache = Arc::new(MainRunCache::default());
        let attempts = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let reader_cache = Arc::clone(&cache);
        let reader_attempts = Arc::clone(&attempts);
        let reader = thread::spawn(move || {
            reader_cache
                .read_with("repo", "commit", false, &|| Duration::ZERO, || {
                    let attempt = reader_attempts.fetch_add(1, Ordering::SeqCst);
                    if attempt == 0 {
                        started_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                    }
                    Ok(vec![CommitRun {
                        workflow: "ci".into(),
                        run: RunAttempt {
                            run: 1,
                            attempt: (attempt + 1) as u32,
                        },
                        event: "push".into(),
                        status: "completed".into(),
                        conclusion: Some("success".into()),
                    }])
                })
                .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let other_cache = Arc::clone(&cache);
        let (done_tx, done_rx) = mpsc::channel();
        let other = thread::spawn(move || {
            other_cache.forget("repo", "commit");
            other_cache
                .read_with("other", "commit", false, &|| Duration::ZERO, || Ok(vec![]))
                .unwrap();
            done_tx.send(()).unwrap();
        });
        let completed = done_rx.recv_timeout(Duration::from_secs(2));
        release_tx.send(()).unwrap();
        let result = reader.join().unwrap();
        other.join().unwrap();
        assert!(
            completed.is_ok(),
            "another repo or forget blocked on a network read"
        );
        assert_eq!(result[0].run.attempt, 2);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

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
        github.put_commit_run("unfinished", run(4, 1, "cancelled"));
        let mut in_progress = run(5, 1, "success");
        in_progress.status = "in_progress".into();
        in_progress.conclusion = None;
        github.put_commit_run("unfinished", in_progress);
        let read_at = |commit, older| read(&github, "repo", commit, older, &|| clock.monotonic());
        assert_eq!(read_at("unfinished", true).unwrap().len(), 2);
        assert!(read_at("empty", true).unwrap().is_empty());
        github.put_commit_run("unfinished", run(5, 2, "success"));
        github.put_commit_run("empty", run(6, 1, "success"));
        clock.advance(Duration::from_secs(59));
        assert_eq!(
            read_at("unfinished", true).unwrap()[1].status,
            "in_progress"
        );
        assert!(read_at("empty", true).unwrap().is_empty());
        assert_eq!(github.commit_run_reads("unfinished"), 1);
        assert_eq!(github.commit_run_reads("empty"), 1);
        clock.advance(Duration::from_secs(1));
        assert_eq!(read_at("unfinished", true).unwrap()[1].run.attempt, 2);
        assert_eq!(read_at("empty", true).unwrap()[0].run.run, 6);
        assert_eq!(github.commit_run_reads("unfinished"), 2);
        assert_eq!(github.commit_run_reads("empty"), 2);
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
