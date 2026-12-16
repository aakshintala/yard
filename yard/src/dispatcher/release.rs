//! The release hold (`docs/design/order.md`, Amendment 2026-12-09): for
//! each repo with a `release_hold`, the dispatcher lists the workflow's runs
//! on the default branch every [`READ_EVERY`], reads a completed run's jobs
//! once per attempt, and keeps what the newest counting run says in memory
//! ([`Release`]). A red run opens `release:<repo>`, which alerts flywheel at
//! once; a later counting run that passes closes it.

use std::collections::HashMap;
use std::time::Duration;

use super::Dispatcher;
use crate::config::ReleaseHold;
use crate::ports::github::{RunAttempt, RunJob, WORKFLOW_RUNS, WorkflowRun};
use crate::service::hold::{RedRun, Release};

/// How often each repo's release runs are listed.
pub const READ_EVERY: Duration = Duration::from_secs(5 * 60);

/// The conclusions of a run, or a job, that make it red.
const RED: [&str; 3] = ["failure", "timed_out", "startup_failure"];

/// What the dispatcher keeps between reads: when each repo was last read,
/// and the jobs of each completed run attempt it has read.
#[derive(Default)]
pub struct Reads {
    last: HashMap<String, Duration>,
    /// The repos whose last read failed, whose `github` conditions this
    /// read opened.
    failing: std::collections::HashSet<String>,
    jobs: HashMap<(String, i64, u32), Vec<RunJob>>,
}

/// The run that decides, and whether it is red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub run: WorkflowRun,
    pub red: bool,
}

/// Of `runs`, the completed run that counts and was created last
/// (order.md, Amendment 2026-12-09): on `branch`, of one of the hold's
/// `events`, ended `success` (green) or `failure`, `timed_out` or
/// `startup_failure` (red), and, when the hold names `jobs`, with a job
/// for each name that was not skipped. A run still in progress, and one
/// that ended any other way, is passed over. At most [`WORKFLOW_RUNS`] runs
/// are looked at, newest created first; `None` when none of them counts.
/// `jobs_of` reads a run's jobs, and is asked only when the hold names some.
pub fn decide<E>(
    hold: &ReleaseHold,
    branch: &str,
    runs: &[WorkflowRun],
    mut jobs_of: impl FnMut(&WorkflowRun) -> Result<Vec<RunJob>, E>,
) -> Result<Option<Decided>, E> {
    let mut runs: Vec<&WorkflowRun> = runs.iter().collect();
    runs.sort_by_key(|run| std::cmp::Reverse((run.created_at, run.id)));
    for run in runs.into_iter().take(WORKFLOW_RUNS) {
        if run.branch != branch || !hold.events.contains(&run.event) || run.status != "completed" {
            continue;
        }
        let red = match run.conclusion.as_deref() {
            Some("success") => false,
            Some(conclusion) if RED.contains(&conclusion) => true,
            _ => continue,
        };
        if !hold.jobs.is_empty() {
            let jobs = jobs_of(run)?;
            let did = |name: &String| {
                jobs.iter().any(|job| {
                    job.name.starts_with(name.as_str())
                        && job.conclusion.as_deref() != Some("skipped")
                })
            };
            if !hold.jobs.iter().all(did) {
                continue;
            }
        }
        return Ok(Some(Decided {
            run: run.clone(),
            red,
        }));
    }
    Ok(None)
}

/// The names of the jobs that failed, in the order listed.
pub fn failed_jobs(jobs: &[RunJob]) -> Vec<String> {
    jobs.iter()
        .filter(|job| job.conclusion.as_deref().is_some_and(|c| RED.contains(&c)))
        .map(|job| job.name.clone())
        .collect()
}

/// What `release:<repo>` names for red run `run`: the run, linked, and its
/// failed jobs.
pub fn detail(run: &RedRun) -> String {
    let link = match run.url.is_empty() {
        true => format!("Run {}", run.run),
        false => format!("Run {} ({})", run.run, run.url),
    };
    match run.failed.is_empty() {
        true => format!("{link} failed; no failed job is listed."),
        false => format!("{link} failed: {}.", run.failed.join(", ")),
    }
}

impl Dispatcher {
    /// Mark each repo with a `release_hold` as `Unread` until its first
    /// read: its merges wait, but a marked ticket's.
    pub(super) fn start_releases(&self) {
        let mut state = self.shared.lock();
        for (repo, settings) in &self.config.repos {
            if settings.release_hold.is_some() {
                state.release.entry(repo.clone()).or_insert(Release::Unread);
            }
        }
    }

    /// Read the release runs of each repo with a `release_hold` whose read
    /// is due, and keep what they say. A read that fails changes nothing:
    /// the last state read stands. A repo with no setting is never read.
    pub(super) fn read_releases(&mut self) {
        let now = self.clock.monotonic();
        let due: Vec<(String, String, ReleaseHold)> = self
            .config
            .repos
            .iter()
            .filter_map(|(repo, settings)| {
                let hold = settings.release_hold.clone()?;
                let last = self.releases.last.get(repo);
                last.is_none_or(|last| now >= *last + READ_EVERY)
                    .then(|| (repo.clone(), settings.base_branch.clone(), hold))
            })
            .collect();
        for (repo, branch, hold) in due {
            self.releases.last.insert(repo.clone(), now);
            match self.read_release(&repo, &branch, &hold) {
                Ok(release) => {
                    self.keep_release(&repo, release);
                    self.read_answered(&repo);
                }
                Err(error) => {
                    eprintln!("yardd: reading the release runs of {repo}: {error}");
                    self.read_failed(&repo);
                }
            }
        }
    }

    /// A failed read is the `github` condition's, as any read's: `github`
    /// (switchyard's) and `github:<repo>` (the owner's) open, each alerted
    /// once open `[waits] alert_after_minutes`. The last state read stands.
    fn read_failed(&mut self, repo: &str) {
        let after = self.config.waits.alert_after_minutes;
        for name in ["github".to_string(), format!("github:{repo}")] {
            let kept = self
                .store
                .condition_open(&name, None)
                .and_then(|()| self.store.condition_alert(&name, after, None));
            if let Err(error) = kept {
                eprintln!("yardd: the {name} condition: {error}");
            }
        }
        self.releases.failing.insert(repo.to_string());
    }

    /// A read answered: the outage this repo's failed read opened is over.
    fn read_answered(&mut self, repo: &str) {
        if !self.releases.failing.remove(repo) {
            return;
        }
        for name in ["github".to_string(), format!("github:{repo}")] {
            if let Err(error) = self.store.condition_close(&name) {
                eprintln!("yardd: the {name} condition: {error}");
                self.releases.failing.insert(repo.to_string());
            }
        }
    }

    /// What `repo`'s release runs say now.
    fn read_release(
        &mut self,
        repo: &str,
        branch: &str,
        hold: &ReleaseHold,
    ) -> Result<Release, crate::conductor::ConductorError> {
        let runs = self.lanes.workflow_runs(repo, &hold.workflow, branch)?;
        // The jobs of a run attempt no longer listed are not needed again.
        let listed: Vec<RunAttempt> = runs
            .iter()
            .map(|run| RunAttempt {
                run: run.id,
                attempt: run.attempt,
            })
            .collect();
        self.releases.jobs.retain(|(of, run, attempt), _| {
            of != repo
                || listed.contains(&RunAttempt {
                    run: *run,
                    attempt: *attempt,
                })
        });
        let lanes = self.lanes.clone();
        let cache = &mut self.releases.jobs;
        let mut jobs_of = |run: &WorkflowRun| {
            let attempt = RunAttempt {
                run: run.id,
                attempt: run.attempt,
            };
            let key = (repo.to_string(), run.id, run.attempt);
            if let Some(jobs) = cache.get(&key) {
                return Ok(jobs.clone());
            }
            let jobs = lanes.run_jobs(repo, attempt)?;
            cache.insert(key, jobs.clone());
            Ok::<_, crate::conductor::ConductorError>(jobs)
        };
        let decided = decide(hold, branch, &runs, &mut jobs_of)?;
        Ok(match decided {
            Some(Decided { run, red: true }) => {
                let failed = failed_jobs(&jobs_of(&run)?);
                let since = match self.shared.lock().release_red(repo) {
                    Some(held) => held.since,
                    None => self.clock.now(),
                };
                Release::Red(RedRun {
                    run: run.id,
                    url: run.url,
                    failed,
                    since,
                })
            }
            _ => Release::Green,
        })
    }

    /// Keep `release` as `repo`'s state, and `release:<repo>` with it: open
    /// with the run's detail and alerted at once while red, closed with its
    /// clearing line once green.
    fn keep_release(&self, repo: &str, release: Release) {
        let name = crate::store::release_condition(repo);
        let kept = match &release {
            Release::Red(run) => {
                let detail = detail(run);
                self.store
                    .condition_open(&name, Some(&detail))
                    .and_then(|()| self.store.condition_alert(&name, 0, Some(&detail)))
                    .map(|_| ())
            }
            _ => self.store.condition_close(&name).map(|_| ()),
        };
        match kept {
            // The state moves once the store says so, so a priority read
            // from the store and the hold agree.
            Ok(()) => {
                self.shared.lock().release.insert(repo.to_string(), release);
            }
            Err(error) => eprintln!("yardd: the {name} condition: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Timestamp;

    fn hold(jobs: &[&str]) -> ReleaseHold {
        ReleaseHold {
            workflow: "release.yml".to_string(),
            events: vec!["schedule".to_string(), "workflow_dispatch".to_string()],
            jobs: jobs.iter().map(|job| job.to_string()).collect(),
        }
    }

    fn run(id: i64, created: i64, event: &str, conclusion: Option<&str>) -> WorkflowRun {
        WorkflowRun {
            id,
            attempt: 1,
            event: event.to_string(),
            branch: "main".to_string(),
            status: match conclusion {
                Some(_) => "completed",
                None => "in_progress",
            }
            .to_string(),
            conclusion: conclusion.map(str::to_string),
            created_at: Timestamp(created),
            url: format!("https://github.com/example/widgets/actions/runs/{id}"),
        }
    }

    fn decided(hold: &ReleaseHold, runs: &[WorkflowRun]) -> Option<(i64, bool)> {
        decided_with(hold, runs, &HashMap::new())
    }

    fn decided_with(
        hold: &ReleaseHold,
        runs: &[WorkflowRun],
        jobs: &HashMap<i64, Vec<(&str, &str)>>,
    ) -> Option<(i64, bool)> {
        let jobs_of = |run: &WorkflowRun| {
            Ok::<_, ()>(
                jobs.get(&run.id)
                    .into_iter()
                    .flatten()
                    .map(|(name, conclusion)| RunJob {
                        name: name.to_string(),
                        conclusion: Some(conclusion.to_string()),
                        seconds: 0,
                    })
                    .collect(),
            )
        };
        decide(hold, "main", runs, jobs_of)
            .unwrap()
            .map(|decided| (decided.run.id, decided.red))
    }

    #[test]
    fn the_newest_counting_run_decides_and_none_holds_nothing() {
        let red = run(1, 100, "schedule", Some("failure"));
        assert_eq!(decided(&hold(&[]), &[]), None);
        assert_eq!(
            decided(&hold(&[]), std::slice::from_ref(&red)),
            Some((1, true))
        );
        for conclusion in ["timed_out", "startup_failure"] {
            let run = run(2, 200, "schedule", Some(conclusion));
            assert_eq!(decided(&hold(&[]), &[red.clone(), run]), Some((2, true)));
        }
        let green = run(2, 200, "workflow_dispatch", Some("success"));
        assert_eq!(decided(&hold(&[]), &[red, green]), Some((2, false)));
    }

    #[test]
    fn a_later_green_run_whose_jobs_were_skipped_does_not_end_the_hold() {
        let hold = hold(&["preflight", "publish"]);
        let red = run(1, 100, "schedule", Some("failure"));
        let skipped = run(2, 200, "schedule", Some("success"));
        let jobs = HashMap::from([
            (
                1,
                vec![("preflight", "success"), ("publish (linux)", "failure")],
            ),
            (
                2,
                vec![("preflight", "success"), ("publish (linux)", "skipped")],
            ),
        ]);
        assert_eq!(
            decided_with(&hold, &[red.clone(), skipped], &jobs),
            Some((1, true))
        );
        // A run that did the work, matched by the start of a job's name,
        // ends it.
        let did = run(3, 300, "schedule", Some("success"));
        let mut jobs = jobs;
        jobs.insert(
            3,
            vec![("preflight", "success"), ("publish (linux)", "success")],
        );
        assert_eq!(decided_with(&hold, &[red, did], &jobs), Some((3, false)));
    }

    #[test]
    fn an_older_run_that_completes_after_a_newer_one_does_not_change_what_it_decided() {
        // The dispatched run started later and passed; the scheduled one,
        // created before it, fails after it.
        let scheduled = run(1, 100, "schedule", None);
        let dispatched = run(2, 200, "workflow_dispatch", Some("success"));
        assert_eq!(
            decided(&hold(&[]), &[scheduled.clone(), dispatched.clone()]),
            Some((2, false))
        );
        let failed = WorkflowRun {
            status: "completed".to_string(),
            conclusion: Some("failure".to_string()),
            ..scheduled
        };
        assert_eq!(decided(&hold(&[]), &[failed, dispatched]), Some((2, false)));
    }

    #[test]
    fn a_run_in_progress_is_passed_over_until_it_completes() {
        let red = run(1, 100, "schedule", Some("failure"));
        let running = run(2, 200, "schedule", None);
        assert_eq!(decided(&hold(&[]), &[red, running]), Some((1, true)));
    }

    #[test]
    fn a_later_run_of_another_event_or_on_another_branch_changes_nothing() {
        let red = run(1, 100, "schedule", Some("failure"));
        let push = run(2, 200, "push", Some("success"));
        let other = WorkflowRun {
            branch: "stable".to_string(),
            ..run(3, 300, "schedule", Some("success"))
        };
        assert_eq!(decided(&hold(&[]), &[red, push, other]), Some((1, true)));
    }

    #[test]
    fn a_cancelled_run_changes_nothing() {
        let red = run(1, 100, "schedule", Some("failure"));
        for conclusion in ["cancelled", "skipped", "neutral", "action_required"] {
            let later = run(2, 200, "schedule", Some(conclusion));
            assert_eq!(
                decided(&hold(&[]), &[red.clone(), later]),
                Some((1, true)),
                "{conclusion}"
            );
        }
    }

    #[test]
    fn a_rerun_that_passes_ends_the_hold() {
        let red = run(1, 100, "schedule", Some("failure"));
        assert_eq!(
            decided(&hold(&[]), std::slice::from_ref(&red)),
            Some((1, true))
        );
        let rerun = WorkflowRun {
            attempt: 2,
            conclusion: Some("success".to_string()),
            ..red
        };
        assert_eq!(decided(&hold(&[]), &[rerun]), Some((1, false)));
    }

    #[test]
    fn at_most_twenty_runs_are_looked_at() {
        let red = run(1, 1, "schedule", Some("failure"));
        let mut runs = vec![red];
        runs.extend((2..=21).map(|id| run(id, id, "push", Some("success"))));
        assert_eq!(decided(&hold(&[]), &runs), None);
        runs.pop();
        assert_eq!(decided(&hold(&[]), &runs), Some((1, true)));
    }
}
