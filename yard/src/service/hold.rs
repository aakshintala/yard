//! Holding merges while a repo's main is red, or its release run is
//! (`docs/design/order.md`, section 4 and Amendment 2026-12-09).

use std::sync::Arc;
use std::time::Duration;

use super::Shared;
use crate::ports::PortError;
use crate::ports::github::{
    BaseCi, Check, FailedLog, GitHub, IssueClose, OpenPr, PrSnapshot, Rerun, Reruns, ReviewStatus,
    Squash,
};
use crate::store::Store;
use crate::types::{CommitSha, IssueNumber, LockWatch, PrNumber, TicketId, Timestamp};

/// What a repo's release run reads (order.md, Amendment 2026-12-09).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Release {
    /// No read has succeeded since `yardd` started: merges wait, but a
    /// marked ticket's.
    Unread,
    /// No counting run is red: nothing is held.
    Green,
    /// The newest counting run is red: merges wait, but a marked ticket's.
    Red(RedRun),
}

/// The red run that holds a repo's merges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RedRun {
    pub(crate) run: i64,
    /// Its page, which the alert links.
    pub(crate) url: String,
    /// The names of its failed jobs.
    pub(crate) failed: Vec<String>,
    /// When the hold started: kept while a later red run decides.
    pub(crate) since: Timestamp,
}

/// A GitHub port that refuses to merge into a repo whose main is red. The
/// refusal is a [`PortError::RateLimited`] for `wait`, which the conductor
/// turns into a wait at the merge step, so the ticket keeps its place and
/// merges on a later pass once main is green.
///
/// The merge of `pass`'s ticket goes through when the ticket is marked as
/// the fix for its repo's red main and no ticket marked before it is open,
/// and is recorded, first, with [`Store::record_hold_passed`] (`docs/design/order.md`, section 4).
pub(crate) struct HoldMerges<'a> {
    pub(crate) code_host: &'a dyn GitHub,
    pub(crate) shared: &'a Shared,
    pub(crate) wait: Duration,
    /// The store and the ticket of the pass this port serves.
    pub(crate) pass: Option<(&'a Store, TicketId)>,
    /// Whether a repo's red main holds its merges: its
    /// `red_main_holds_merges` in the config in force at the merge
    /// (order.md, Amendment 2026-12-12). When it does not, a red main
    /// passes every merge, and a marked ticket's merge passes no hold.
    pub(crate) red_main_holds: &'a dyn Fn(&str) -> bool,
}

impl HoldMerges<'_> {
    fn send_merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        lost: Option<&Arc<LockWatch>>,
    ) -> Result<CommitSha, PortError> {
        match lost {
            Some(lost) => self
                .code_host
                .merge_unless_lost(repo, pr, head, squash, lost),
            None => self.code_host.merge(repo, pr, head, squash),
        }
    }

    fn merge_through(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        lost: Option<&Arc<LockWatch>>,
    ) -> Result<CommitSha, PortError> {
        // The pass's ticket merges through a red main, or a red release run,
        // when it is marked as the fix and no earlier-marked ticket of the
        // repo is still open. The mark is checked and the record written
        // before the merge, in one store transaction, so a record that cannot
        // be written holds the merge, which a later pass tries again, and a
        // mark cleared a moment ago passes nothing.
        let holds = (self.red_main_holds)(repo);
        let (main_red, release) = {
            let state = self.shared.lock();
            (
                holds && state.red.contains(repo),
                state.release.get(repo).cloned(),
            )
        };
        let release_red = matches!(release, Some(Release::Red(_)));
        if let Some((store, ticket)) = self.pass
            && (main_red || release_red)
        {
            let cause = match main_red {
                true => crate::store::HOLD_MAIN,
                false => crate::store::HOLD_RELEASE,
            };
            match store.record_hold_passed_for(ticket, "merge", cause) {
                Ok(Some(_)) => return self.send_merge(repo, pr, head, squash, lost),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("yardd: recording {ticket}'s merge through a hold: {error}");
                }
            }
        }
        // Before the release run is first read, nothing is known to hold:
        // only a marked ticket merges, with nothing to record.
        if !main_red && release == Some(Release::Unread) && self.marked() {
            return self.send_merge(repo, pr, head, squash, lost);
        }
        self.refuse_held(repo, pr)?;
        self.send_merge(repo, pr, head, squash, lost)
    }

    /// Whether the pass's ticket is marked as the fix, with no ticket marked
    /// before it open. One that cannot be read is not.
    fn marked(&self) -> bool {
        let Some((store, ticket)) = self.pass else {
            return false;
        };
        let marked = store
            .ticket(ticket)
            .and_then(|read| Ok(read.fixes_main && !store.marked_earlier(&read)?));
        marked.unwrap_or_else(|error| {
            eprintln!("yardd: reading {ticket}'s mark: {error}");
            false
        })
    }

    /// The refusal of an unmarked ticket's merge into `repo` while its main
    /// or its release run holds merges.
    fn refuse_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        let holds = (self.red_main_holds)(repo);
        let mut state = self.shared.lock();
        if holds && state.red.contains(repo) {
            state.held.entry(repo.to_string()).or_default().insert(pr);
            // The pass waits on the red main: it holds `main:<repo>`.
            if let Some((store, ticket)) = self.pass
                && let Err(error) = store.condition_hold(&format!("main:{repo}"), ticket)
            {
                eprintln!("yardd: {ticket} waits on main of {repo}: {error}");
            }
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: self.wait,
                message: format!("merges into {repo} are held: CI on its main is red"),
                held_by: crate::ports::HeldBy::MainRed,
            });
        }
        if state.release_held(repo) {
            // The pass waits on the red release run: it holds
            // `release:<repo>`, which the dispatcher opened when the run
            // read red. Before the first read there is none to hold.
            let red = state.release_red(repo).is_some();
            if red
                && let Some((store, ticket)) = self.pass
                && let Err(error) =
                    store.condition_hold(&crate::store::release_condition(repo), ticket)
            {
                eprintln!("yardd: {ticket} waits on the release run of {repo}: {error}");
            }
            let why = match red {
                true => "its release run is red",
                false => "its release run is not read yet",
            };
            return Err(PortError::RateLimited {
                port: "yardd",
                wait: self.wait,
                message: format!("merges into {repo} are held: {why}"),
                held_by: crate::ports::HeldBy::ReleaseRed,
            });
        }
        Ok(())
    }
}

impl GitHub for HoldMerges<'_> {
    fn main_state_cache(
        &self,
    ) -> Option<(
        &crate::ports::github::main_state_cache::MainStateCache,
        &str,
    )> {
        self.code_host.main_state_cache()
    }
    fn base_reading(
        &self,
        repo: &str,
    ) -> Result<crate::ports::github::main_state_cache::BaseReading, PortError> {
        self.code_host.base_reading(repo)
    }
    fn main_run_cache(&self) -> Option<&crate::ports::github::main_run_cache::MainRunCache> {
        self.code_host.main_run_cache()
    }
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        self.code_host.open_pr(request)
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.code_host.find_pr(repo, branch, created_since)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr(repo, pr)
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr_within(repo, pr, within)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.code_host.post_status(repo, commit, status)
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        self.code_host.pr_body(repo, pr)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.code_host.set_pr_body(repo, pr, body)
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.code_host.set_pr_title(repo, pr, title)
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.code_host.mark_ready(repo, pr)
    }

    fn merge_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        let held = {
            let state = self.shared.lock();
            state.red.contains(repo) || state.release_held(repo)
        };
        // A marked ticket's merge is judged, and its record written, as it
        // is sent.
        if held && !self.marked() {
            self.refuse_held(repo, pr)?;
        }
        Ok(())
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        self.merge_through(repo, pr, head, squash, None)
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        lost: &Arc<LockWatch>,
    ) -> Result<CommitSha, PortError> {
        self.merge_through(repo, pr, head, squash, Some(lost))
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.code_host.post_resolution(repo, issue, marker, body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.code_host.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.code_host.close_pr(repo, pr, marker, body)
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.code_host.past_reruns(repo, commit)
    }

    fn job_failures(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<crate::ports::github::JobFailure>, PortError> {
        self.code_host.job_failures(repo, commit)
    }

    fn failed_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<crate::ports::github::FailedRuns, PortError> {
        self.code_host.failed_runs(repo, commit)
    }

    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed_jobs(repo, commit, runs)
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Vec<crate::ports::github::RunAttempt>, PortError> {
        self.code_host.ended_runs(repo, commit, runs)
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.ended_failed_logs(repo, commit)
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.failed_logs(repo, commit)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.code_host.base_ci(repo)
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<crate::ports::github::Issue>, PortError> {
        self.code_host.open_issues(repo)
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<crate::ports::github::IssueComment>, PortError> {
        self.code_host.issue_comments(repo, issue)
    }

    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<crate::ports::github::ExternalIssue, PortError> {
        self.code_host.external_issue(as_repo, repo, number)
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, crate::ports::github::IssueComment)>>, PortError> {
        self.code_host.repo_comments(repo, instead_of)
    }

    fn issue_state(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<crate::ports::github::IssueState, PortError> {
        self.code_host.issue_state(repo, issue)
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.code_host.issue_labels(repo, issue)
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.code_host.reopen_issue(repo, issue)
    }

    fn base_runs_since(
        &self,
        repo: &str,
        since: crate::types::Timestamp,
    ) -> Result<u32, PortError> {
        self.code_host.base_runs_since(repo, since)
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        self.code_host.set_milestones_closed(repo, closed)
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<crate::ports::github::CommentWrite, PortError> {
        self.code_host.upsert_comment(repo, issue, marker, body)
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.add_label(repo, issue, label)
    }

    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.remove_label(repo, issue, label)
    }

    fn base_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, PortError> {
        self.code_host.base_finished_run(repo)
    }

    fn last_finished_run(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::ports::github::FinishedMainRun>>, PortError> {
        self.code_host.last_finished_run(repo)
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<crate::ports::github::FailedLog>, PortError> {
        self.code_host.finished_run_logs(repo, commit, run, attempt)
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.base_failed(repo)
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.code_host.base_head(repo)
    }

    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<crate::types::PrNumber>,
    ) -> Result<Option<crate::ports::github::PrText>, PortError> {
        self.code_host.merged_pr(repo, commit, pr)
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<crate::ports::github::ActiveRun>, PortError> {
        self.code_host.active_runs(repo)
    }

    fn cancel_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<crate::ports::github::RunAttempt, PortError> {
        self.code_host.cancel_run(repo, run)
    }

    fn rerun_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<(), PortError> {
        self.code_host.rerun_run(repo, run)
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.pending_runs(repo, reference)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_runs(repo, workflow, branch)
    }

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, PortError> {
        self.code_host.releases(repo)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, PortError> {
        self.code_host.commit_contains(repo, tag, commit)
    }

    fn workflow_run(
        &self,
        repo: &str,
        run: i64,
    ) -> Result<Option<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_run(repo, run)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, PortError> {
        self.code_host.run_jobs(repo, run)
    }

    fn commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<crate::ports::github::CommitRun>, PortError> {
        self.code_host.commit_runs(repo, commit)
    }

    fn open_prs(
        &self,
        repo: &str,
        base: &str,
    ) -> Result<Vec<crate::ports::github::OpenPull>, PortError> {
        self.code_host.open_prs(repo, base)
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<crate::ports::github::ArtifactFiles>, PortError> {
        self.code_host.run_artifact(repo, run, name)
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.code_host
            .post_ci_status(repo, commit, state, description)
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.code_host.base_commits(repo, n)
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.code_host.base_commits_from(repo, commit)
    }

    fn commit_ci(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<crate::ports::github::CommitCi, PortError> {
        self.code_host.commit_ci(repo, commit)
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<BaseCi, PortError> {
        self.code_host.commit_main_state(repo, commit, counted)
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.code_host.commit_check_passed(repo, commit, name)
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.code_host.commit_passed(repo, commit, counted)
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.commit_failed(repo, commit)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.code_host.set_ticket(ticket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::store::testing::TicketEvents;

    #[test]
    fn a_merge_into_a_red_repo_is_a_wait_and_others_go_through() {
        let fake = FakeCodeHost::new();
        let shared = Shared::new(1);
        let hold = HoldMerges {
            code_host: &fake,
            shared: &shared,
            wait: Duration::from_secs(60),
            pass: None,
            red_main_holds: &|_| true,
        };
        let pr = hold
            .open_pr(&OpenPr {
                draft: false,
                labels: Vec::new(),
                repo: "example/widgets".to_string(),
                branch: "yard/t-1".to_string(),
                head: CommitSha("c1".to_string()),
                title: "t".to_string(),
                body: String::new(),
            })
            .unwrap();
        let head = CommitSha("c1".to_string());
        hold.post_status("example/widgets", &head, ReviewStatus::Approved)
            .unwrap();
        shared.lock().red.insert("example/widgets".to_string());

        let held = hold
            .merge("example/widgets", pr, &head, &Squash::default())
            .unwrap_err();
        assert!(
            matches!(held, PortError::RateLimited { wait, .. } if wait.as_secs() == 60),
            "{held}"
        );
        // The wait names its limit: the red main (worker.md 6b).
        assert!(
            matches!(
                held,
                PortError::RateLimited {
                    held_by: crate::ports::HeldBy::MainRed,
                    ..
                }
            ),
            "{held}"
        );

        shared.lock().red.clear();
        assert!(
            hold.merge("example/widgets", pr, &head, &Squash::default())
                .is_ok()
        );
    }

    #[test]
    fn a_later_marked_fix_does_not_merge_before_the_earlier_one() {
        let (store, clock) = crate::store::testing::store();
        let fake = FakeCodeHost::new();
        let shared = Shared::new(1);
        let repo = "example/widgets";
        let mut prs = Vec::new();
        for n in 1..=2 {
            let ticket = crate::store::testing::ticket(&store, &format!("fix {n}"), &[]).id;
            store
                .set_fixes_main(ticket, true, "surveyor", Some("red"))
                .unwrap();
            clock.advance(Duration::from_secs(1));
            let head = CommitSha(format!("c{n}"));
            let pr = fake
                .open_pr(&OpenPr {
                    draft: false,
                    labels: Vec::new(),
                    repo: repo.to_string(),
                    branch: format!("yard/t-{n}"),
                    head: head.clone(),
                    title: "t".to_string(),
                    body: String::new(),
                })
                .unwrap();
            fake.post_status(repo, &head, ReviewStatus::Approved)
                .unwrap();
            prs.push((ticket, pr, head));
        }
        shared.lock().red.insert(repo.to_string());
        let hold = |ticket| HoldMerges {
            code_host: &fake,
            shared: &shared,
            wait: Duration::from_secs(60),
            pass: Some((&store, ticket)),
            red_main_holds: &|_| true,
        };
        let (first, second) = (&prs[0], &prs[1]);
        // Both are green; the one marked second waits for the first.
        let held = hold(second.0)
            .merge(repo, second.1, &second.2, &Squash::default())
            .unwrap_err();
        assert!(matches!(held, PortError::RateLimited { .. }), "{held}");
        assert!(
            hold(first.0)
                .merge(repo, first.1, &first.2, &Squash::default())
                .is_ok()
        );
        store.close_ticket(first.0).unwrap();
        assert!(
            hold(second.0)
                .merge(repo, second.1, &second.2, &Squash::default())
                .is_ok()
        );
    }

    #[test]
    fn the_report_names_the_mark_the_hold_check_read_though_it_is_cleared_after() {
        let (store, _) = crate::store::testing::store();
        let fake = FakeCodeHost::new();
        let shared = Shared::new(1);
        let repo = "example/widgets";
        let ticket = crate::store::testing::ticket(&store, "fix", &[]).id;
        store
            .set_fixes_main(ticket, true, "surveyor", Some("the base is broken"))
            .unwrap();
        let head = CommitSha("c1".to_string());
        let pr = fake
            .open_pr(&OpenPr {
                draft: false,
                labels: Vec::new(),
                repo: repo.to_string(),
                branch: "yard/t-1".to_string(),
                head: head.clone(),
                title: "t".to_string(),
                body: String::new(),
            })
            .unwrap();
        fake.post_status(repo, &head, ReviewStatus::Approved)
            .unwrap();
        shared.lock().red.insert(repo.to_string());
        let hold = HoldMerges {
            code_host: &fake,
            shared: &shared,
            wait: Duration::from_secs(60),
            pass: Some((&store, ticket)),
            red_main_holds: &|_| true,
        };
        assert!(hold.merge(repo, pr, &head, &Squash::default()).is_ok());
        // A role clears the mark once the merge is under way (D-135-2).
        store
            .set_fixes_main(ticket, false, "flywheel", None)
            .unwrap();
        // The record is the report (t-697): Activity shows it, no post.
        let posts = store.posts_since(crate::types::Timestamp(0)).unwrap();
        assert!(posts.is_empty(), "{posts:?}");
        let passed: Vec<(String, String)> = store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "main.hold_passed")
            .map(|event| {
                let text = |key: &str| event.payload[key].as_str().unwrap().to_string();
                (text("by"), text("why"))
            })
            .collect();
        assert_eq!(
            passed,
            [("surveyor".to_string(), "the base is broken".to_string())]
        );
    }

    #[test]
    fn hold_merges_passes_base_commits_and_commit_ci_through() {
        let fake = FakeCodeHost::new();
        let shared = Shared::new(1);
        let hold = HoldMerges {
            code_host: &fake,
            shared: &shared,
            wait: Duration::from_secs(60),
            pass: None,
            red_main_holds: &|_| true,
        };
        assert!(hold.base_commits("r", 5).is_ok());
        // Main's commits and their CI reach the verdict through every
        // wrapper the service puts round the live port (t-950).
        let sha = CommitSha("c1".to_string());
        fake.set_history(vec![(sha.clone(), crate::ports::github::CommitCi::Green)]);
        let redactor = crate::ports::github::redact::Redactor::new(
            Vec::new(),
            Box::new(|_| false),
            None,
            Vec::new(),
        );
        let redacting = crate::ports::github::redact::Redacting {
            code_host: &hold,
            redactor: &redactor,
            failed: &|| {},
        };
        let outer: &dyn GitHub = &redacting;
        let scoped = outer.for_ticket(TicketId(1));
        assert_eq!(
            scoped.base_commits("r", 5).unwrap(),
            std::slice::from_ref(&sha)
        );
        assert_eq!(
            scoped.base_commits_from("r", "c1").unwrap(),
            Some(vec![sha])
        );
        assert!(scoped.commit_passed("r", "c1", &[]).unwrap());
        assert_eq!(
            scoped.commit_ci("r", "c1").unwrap(),
            crate::ports::github::CommitCi::Green
        );
    }
}
