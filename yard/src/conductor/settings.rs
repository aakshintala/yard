//! A repo's settings as the conductor reads them: one method per key, each
//! with the fallback a repo the config does not name reads beside it.
//!
//! The settings read the config they are given. Every caller gives the
//! config in force, `crate::settings::in_force(file, store)`: the file's
//! keys with the values `yard set` put over them.
//!
//! Holds: `Settings`, every value the conductor reads of a ticket's repo
//! settings, one method per key, each with its fallback for a repo the
//! config does not name. `yardd`, `yard --direct run` and `yard live` each
//! pass `in_force(file, store)`, so a `yard set` value is seen on every path.
//! `testing::config` is the default-settings config tests start from.
//!
//! Edit it for: A repo key the conductor reads, or its fallback.

use std::sync::Arc;
use std::time::Duration;

use super::pipeline_load::RepoPipelines;
use crate::briefs::Briefs;
use crate::config::{
    CiVerdictGate, CloseIssue, Config, Docs, EnvironmentHint, FixCancel, FlakePolicy, Generated,
    Limits, MergeMeasure, Models, PullRequests, Quota, Repo, SecondReviewGate, Waits,
};
use crate::ports::git::Migrations;
use crate::ports::github::{MergeMethod, TestPatterns};
use crate::subjects::Subjects;
use crate::templates::PrTemplate;

/// The config a pass reads its settings from: `file`'s keys with the values
/// `yard set` put over them. The one place a pass resolves it: yardd's pass
/// start and its fresh reads, and `--direct`, all call it, so none reads
/// `limits` or any other key from the file alone.
pub(crate) fn in_force(
    file: &Config,
    store: &crate::store::Store,
) -> Result<Arc<Config>, crate::store::StoreError> {
    crate::settings::in_force(file, store).map(Arc::new)
}

/// `repo`'s settings in `config`.
#[derive(Debug, Clone)]
pub struct Settings<'a> {
    config: Arc<Config>,
    repo: &'a str,
}

impl<'a> Settings<'a> {
    pub(crate) fn new(config: Arc<Config>, repo: &'a str) -> Settings<'a> {
        Settings { config, repo }
    }

    /// The config these settings read.
    pub(crate) fn config(&self) -> Arc<Config> {
        self.config.clone()
    }

    /// The repo's own table, `None` for a repo the config does not name.
    fn repo(&self) -> Option<&Repo> {
        self.config.repos.get(self.repo)
    }

    /// Whether this repo grants access without factory automation.
    pub(crate) fn access_only(&self) -> bool {
        self.repo().is_some_and(|repo| repo.access_only)
    }

    /// How long a claim lasts without renewal. Renewed at every step.
    pub(crate) fn lease(&self) -> Duration {
        self.config.lease()
    }

    /// How long the repo's merge lock lasts without renewal; renewed at a
    /// third of it. Taken only when `merge_check` is set (t-473).
    pub(crate) fn merge_lock_lease(&self) -> Duration {
        self.config.merge_lock_lease()
    }

    /// The repo's deep path prefixes. A diff under one raises the review
    /// tier. None: no path does.
    pub(crate) fn deep_paths(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.deep_paths.clone())
            .unwrap_or_default()
    }

    /// How long a PR at the pushed head may wait with no check started on
    /// it before the ticket parks as `ci_missing`.
    pub(crate) fn ci_start(&self) -> Duration {
        self.repo()
            .map_or_else(Repo::default_ci_start, Repo::ci_start)
    }

    /// The repo's Linux CI checks, empty when routing is disabled.
    pub(crate) fn linux_checks(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.linux_checks.clone())
            .unwrap_or_default()
    }

    /// Whether an empty list of checks on the pushed head is sufficient.
    pub(crate) fn no_ci(&self) -> bool {
        self.repo().is_some_and(|repo| repo.no_ci)
    }

    /// The checks every head gets: one GitHub lists no check for is
    /// pending. None: no check is required.
    pub(crate) fn required_checks(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.all_required_checks())
            .unwrap_or_default()
    }

    /// The repo's `mac_checks`: the CI checks that run only on macOS
    /// (repos.md section 2). None: no check is.
    pub(crate) fn mac_checks(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.mac_checks.clone())
            .unwrap_or_default()
    }

    /// The repo's `red_main_holds_merges`; a repo with no table holds.
    pub fn red_main_holds_merges(&self) -> bool {
        self.repo().is_none_or(|repo| repo.red_main_holds_merges)
    }

    /// The repo's `main_checks`: the failed checks on a red main that a
    /// head may wait out (order.md section 4). Empty: all of them.
    pub(crate) fn main_checks(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.main_checks.clone())
            .unwrap_or_default()
    }

    /// When a wait that lasts reaches the role that can act.
    pub(crate) fn waits(&self) -> Waits {
        self.config.waits
    }

    /// The repo's `environment_hints`, added to the `seen` of a park whose
    /// text they match.
    pub(crate) fn environment_hints(&self) -> Vec<EnvironmentHint> {
        self.repo()
            .map(|repo| repo.environment_hints.clone())
            .unwrap_or_default()
    }

    /// The repo's docs, named in each job's brief. None: no doc is named.
    pub(crate) fn docs(&self) -> Docs {
        self.repo()
            .map(|repo| repo.docs.clone())
            .unwrap_or_default()
    }

    /// The repo's measure of a merge resolution: past it the reviews run
    /// again in full.
    pub fn merge(&self) -> MergeMeasure {
        self.repo().map(Repo::merge_measure).unwrap_or_default()
    }

    /// The repo's `merge_skip_repeat`.
    pub(crate) fn merge_skip_repeat(&self) -> bool {
        self.repo().is_some_and(|repo| repo.merge_skip_repeat)
    }

    /// The limit messages a failed job is matched against, and how long a
    /// provider that refused one stays out.
    pub(crate) fn quota(&self) -> Quota {
        self.config.quota.clone()
    }

    /// The model lists: a job that hit a limit finds its entry's
    /// `quota_key` here, for the feed's reset of that limit.
    pub(crate) fn models(&self) -> Models {
        self.config.models.clone()
    }

    /// How many days a passed check's receipt answers a check of the same
    /// tree on this host; 0 uses none (pipeline.md section 5). A repo the
    /// config does not name uses none.
    pub(crate) fn receipt_days(&self) -> u32 {
        self.repo().map_or(0, |repo| repo.receipt_days)
    }

    /// The repo's keys on cancelling other PRs' CI for a red main's fix
    /// (ci-throughput.md, section 6).
    pub(crate) fn fix_cancel(&self) -> FixCancel {
        self.repo().map(Repo::fix_cancel).unwrap_or_default()
    }

    /// The repo's `merge_check`: a command the merge step runs on the
    /// pushed head merged with main before it merges. `None`: none runs.
    pub(crate) fn merge_check(&self) -> Option<String> {
        self.repo()?.merge_check.clone()
    }

    /// The repo's `host_checks`: checks that run on a named host before the
    /// merge, for a head whose diff touches their paths (repos.md section
    /// 2, t-917). Empty: none.
    pub(crate) fn host_checks(&self) -> Vec<crate::config::HostCheck> {
        self.repo()
            .map(|repo| repo.host_checks.clone())
            .unwrap_or_default()
    }

    /// The repo's `ci_covers_check_on`: the hosts whose tickets' local
    /// check CI covers whole. Empty: none.
    pub fn ci_covers_check_on(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.ci_covers_check_on.clone())
            .unwrap_or_default()
    }

    /// The repo's `skip_check_after_ci_failed`.
    pub fn skip_check_after_ci_failed(&self) -> bool {
        self.repo()
            .is_some_and(|repo| repo.skip_check_after_ci_failed)
    }

    /// The repo's `fix_before_full_check`.
    pub fn fix_before_full_check(&self) -> bool {
        self.repo().is_some_and(|repo| repo.fix_before_full_check)
    }

    /// The repo's `merge_method`: how the merge step merges the PR.
    pub(crate) fn merge_method(&self) -> MergeMethod {
        self.repo()
            .map(|repo| repo.merge_method)
            .unwrap_or_default()
    }

    /// The repo's `migrations`: set, a merge of main renumbers the
    /// branch's migrations that collide with main's. `None`: none is.
    pub(crate) fn migrations(&self) -> Option<Migrations> {
        self.repo()?.migrations.clone()
    }

    /// The repo's `generated`: a merge of main that conflicts in a file one
    /// glob matches takes main's copy, and the entry's command writes it
    /// again. Empty: generated files merge as text.
    pub(crate) fn generated(&self) -> Vec<Generated> {
        self.repo()
            .map(|repo| repo.generated.clone())
            .unwrap_or_default()
    }

    /// The repo's `split_lines`: a questions job expecting more lines than
    /// this splits the ticket, and a built branch over twice it parks
    /// `too_big` (pipeline.md, "Splitting a big ticket").
    pub(crate) fn split_lines(&self) -> u32 {
        self.repo()
            .map_or(crate::config::DEFAULT_SPLIT_LINES, |repo| repo.split_lines)
    }

    /// The repo's `rerun_failed_checks`: `false`, a failed check parks
    /// `ci_failed` once main is in the branch, with no rerun asked for. A
    /// repo the config does not name reruns them.
    pub(crate) fn rerun_failed_checks(&self) -> bool {
        self.repo().is_none_or(|repo| repo.rerun_failed_checks)
    }

    /// The repo's `[pull_requests]`: whether PRs open as drafts, with which
    /// labels, and the checks a draft's head is judged against (move.md,
    /// Amendment 2026-12-12, F9).
    pub(crate) fn pull_requests(&self) -> PullRequests {
        self.repo()
            .map(|repo| repo.pull_requests.clone())
            .unwrap_or_default()
    }

    /// The repo's `check_timeout_secs`, else `[jobs]`'s, named in a park on
    /// a check killed at it.
    pub(crate) fn check_timeout(&self) -> Duration {
        self.repo().map_or_else(
            || self.config.check_timeout(),
            |repo| self.config.repo_check_timeout(repo),
        )
    }

    /// The repo's pipelines, one per ticket kind (`[repos.<name>]
    /// pipeline`). Default: the built-in `default` for every kind.
    pub(crate) fn pipelines(&self) -> RepoPipelines {
        self.config.repo_pipelines(self.repo)
    }

    /// The repo's `pr.md` (descriptions.md, section 7): the PR body's shape.
    pub(crate) fn pr_template(&self) -> PrTemplate {
        self.config.templates.pr(self.repo).clone()
    }

    /// The repo's `pr_title` and `commit_message` (repos.md section 2).
    pub(crate) fn subjects(&self) -> Subjects {
        Subjects::of(self.repo())
    }

    /// The briefs this repo's jobs read (repos.md, "A repo's own briefs"),
    /// for the job-facing text the conductor adds to a brief.
    pub(crate) fn briefs(&self) -> Briefs {
        self.config.briefs_for(self.repo)
    }

    /// The fixed limit: the longest title yardd files, and past which
    /// the question pass's note names a ticket's title as too long.
    pub(crate) fn title_max(&self) -> usize {
        crate::config::DEFAULT_TITLE_MAX
    }

    /// `dispatch_stop_after`: jobs of one step in a row that fail on this
    /// host before any model turn, with the same error, before the step
    /// stops dispatching here (models.md, amendment 2026-12-11).
    pub(crate) fn dispatch_stop_after(&self) -> u32 {
        self.config.dispatch_stop_after
    }

    /// The repo's `failed_test_pattern`, with which main's failed CI logs
    /// are read for the known failing tests a brief names. `None`: the
    /// libtest line.
    pub(crate) fn failed_test_pattern(&self) -> Option<TestPatterns> {
        self.repo()?.failed_test_pattern.clone()
    }

    /// The repo's `fix_first_pattern`: the CI log lines only a change to the
    /// branch can clear. `None`: no line is one.
    pub(crate) fn fix_first_pattern(&self) -> Option<TestPatterns> {
        self.repo()?.fix_first_pattern.clone()
    }

    /// Output lines of local failures that can go straight to repair.
    pub(crate) fn local_fix_first_pattern(&self) -> Option<TestPatterns> {
        self.repo()?.local_fix_first_pattern.clone()
    }

    /// The repo's `second_review`, as the merge step reads it: `None` when
    /// it sets none (move.md, "A second review for named paths").
    pub(crate) fn second_review(&self) -> Option<SecondReviewGate> {
        self.repo()?.second_review_gate()
    }

    /// The repo's `overlap_wait_minutes`: the most a conflict waits for an
    /// overlapping ticket ahead before it repairs anyway. A repo the config
    /// does not name waits 240 minutes.
    pub(crate) fn overlap_wait(&self) -> Duration {
        let minutes = self.repo().map_or(240, |repo| repo.overlap_wait_minutes);
        Duration::from_secs(minutes.saturating_mul(60))
    }

    /// The repo's `close_issue`: which closes of a ticket close its issue
    /// (repos.md section 2).
    pub(crate) fn close_issue(&self) -> CloseIssue {
        self.repo().map(|repo| repo.close_issue).unwrap_or_default()
    }

    /// `[limits]` (settings.md, D-265-1).
    pub(crate) fn limits(&self) -> Limits {
        self.config.limits
    }

    /// The repo's `flake`: whether a check or CI that failed and passed its
    /// rerun passes or fails (repos.md section 2).
    pub(crate) fn flake(&self) -> FlakePolicy {
        self.repo().map(|repo| repo.flake).unwrap_or_default()
    }

    /// The repo's `file_flake_tickets`: whether a test's second sighting
    /// files a flake ticket. Sightings are recorded either way. A repo the
    /// config does not name files them.
    pub(crate) fn file_flake_tickets(&self) -> bool {
        self.repo().is_none_or(|repo| repo.file_flake_tickets)
    }

    /// The repo's `gate_jobs`: the CI jobs no flake is sighted for. A repo
    /// the config does not name has none.
    pub fn gate_jobs(&self) -> Vec<String> {
        self.repo()
            .map(|repo| repo.gate_jobs.clone())
            .unwrap_or_default()
    }

    /// The repo's `ci_verdict` and `ci_test_jobs`: set, yardd decides the
    /// head's CI and posts it as `yard/ci` (ci-throughput.md section 1).
    pub(crate) fn ci_verdict(&self) -> Option<CiVerdictGate> {
        self.repo()?.ci_verdict_gate()
    }

    /// The repo's `base_branch`, `None` for a repo the config does not name.
    pub(crate) fn base_branch(&self) -> Option<&str> {
        self.repo().map(|repo| repo.base_branch.as_str())
    }
}

/// The default settings the conductor's tests start from; a test changes
/// only the keys it tests.
#[doc(hidden)]
#[allow(clippy::expect_used)] // test helpers; the example config is parsed by a test
pub mod testing {
    use std::path::Path;
    use std::time::Duration;

    use crate::config::{Config, Repo};

    /// A config whose one repo, `repo`, sets no key: each of its settings
    /// reads its key's default. Its claims last 10 minutes, its checks are
    /// killed at 30, and its jobs read this crate's briefs.
    pub(crate) fn config(repo: &str) -> Config {
        let example = include_str!("../../yard.example.toml");
        let mut config = Config::parse(example, Path::new("")).expect("the example config loads");
        config.repos = [(repo.to_string(), unnamed())].into();
        config.lease_secs = 600;
        config.lease_override = None;
        config.merge_lock_lease_secs = 60;
        config.merge_lock_lease_override = None;
        config.dispatch_stop_after = 5;
        config.jobs.check_timeout_secs = 1800;
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        config.waits = Default::default();
        config.quota = Default::default();
        config.models = Default::default();
        config.limits = Default::default();
        config.pipelines = Default::default();
        config.templates = Default::default();
        config
    }

    /// [`config`], its claims lasting `lease`.
    pub fn config_leased(repo: &str, lease: Duration) -> Config {
        let mut config = config(repo);
        config.lease_override = Some(lease);
        config
    }

    /// A repo's table that sets no key but the two it must.
    pub(crate) fn unnamed() -> Repo {
        Repo::unnamed()
    }

    #[cfg(test)]
    thread_local! {
        static SEEN: std::cell::RefCell<Option<std::sync::Arc<Config>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// A conductor's run saw `config` as the config in force: kept for a test
    /// to read what a production path handed it.
    #[cfg(test)]
    pub(crate) fn saw(config: &std::sync::Arc<Config>) {
        SEEN.with(|seen| *seen.borrow_mut() = Some(config.clone()));
    }

    /// The config the last conductor run on this thread saw.
    #[cfg(test)]
    pub(crate) fn seen() -> Option<std::sync::Arc<Config>> {
        SEEN.with(|seen| seen.borrow_mut().take())
    }
}
