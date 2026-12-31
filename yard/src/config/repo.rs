//! `[repos.<name>]`: one repo's settings and the tables inside it.

use super::*;

fn default_policy_on() -> bool {
    true
}

impl Repo {
    /// The repo's rules (`docs/design/repo-policy.md`, sections 1 and 3): the
    /// keys whose changes are recorded, each with its value, null when unset.
    pub(crate) fn rules(&self) -> [(&'static str, serde_json::Value); 8] {
        let check = Some(&self.check).filter(|check| !check.is_empty());
        [
            ("check", serde_json::json!(check)),
            ("check_build", serde_json::json!(self.check_build)),
            ("check_test", serde_json::json!(self.check_test)),
            ("check_tests", serde_json::json!(self.check_tests)),
            ("required_checks", serde_json::json!(self.required_checks)),
            ("added_checks", serde_json::json!(self.added_checks)),
            ("review", serde_json::json!(self.review)),
            ("merge_approval", serde_json::json!(self.merge_approval)),
        ]
    }

    pub(crate) fn all_required_checks(&self) -> Vec<String> {
        self.required_checks
            .iter()
            .cloned()
            .chain(self.added_checks.iter().map(|check| check.name.clone()))
            .collect()
    }

    pub(crate) fn check_policy(&self) -> Result<(), String> {
        if let Some(review) = &self.review {
            if !["different", "prefer_different", "off"].contains(&review.as_str()) {
                return Err("review must be different, prefer_different or off".into());
            }
            return Err("review: this version of yard cannot carry it out yet".into());
        }
        if let Some(approval) = &self.merge_approval {
            if !["none", "owner"].contains(&approval.as_str()) {
                return Err("merge_approval must be none or owner".into());
            }
            if approval == "owner" {
                return Err("merge_approval: this version of yard cannot carry it out yet".into());
            }
        }
        if !self.on {
            return Err("on: this version of yard cannot carry it out yet".into());
        }
        if !self.added_checks.is_empty() && self.ci_verdict.is_some() {
            return Err("added_checks cannot be used with ci_verdict".into());
        }
        let mut names = std::collections::HashSet::new();
        for check in &self.added_checks {
            if check.name.trim().is_empty()
                || !names.insert(&check.name)
                || self.required_checks.contains(&check.name)
            {
                return Err(format!(
                    "added_checks has a blank or duplicate name {:?}",
                    check.name
                ));
            }
        }
        Ok(())
    }
}

/// One `[repos.<name>] generated` entry: the files `paths` matches are
/// written by `regenerate`, a shell command run in the worktree, and never
/// merged as text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generated {
    pub paths: Glob,
    pub regenerate: String,
}

impl Generated {
    /// The first entry of `generated` whose glob matches `path`.
    pub(crate) fn matching<'a>(generated: &'a [Generated], path: &str) -> Option<&'a Generated> {
        generated.iter().find(|entry| entry.paths.matches(path))
    }
}

/// A role-added CI check and the decision that authorized it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AddedCheck {
    pub name: String,
    pub decision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// The branch lanes merge in and PRs are opened against.
    pub base_branch: String,
    /// Grant the repo's role access without running factory automation.
    #[serde(default)]
    pub(crate) access_only: bool,
    /// The role that owns the repo: it takes every park of a ticket of the
    /// repo that no fixed route or role's `parks` list takes
    /// (`docs/design/parks.md`, section 2), and triages its imported issues
    /// when `[repos.<name>.import] triage` is unset. Config load fails when
    /// it is missing or names no configured role. Read through
    /// [`crate::config::Config::repo_role`].
    #[serde(default)]
    pub(crate) role: Option<String>,
    /// The bare local check, run as a shell command in the worktree. Unset
    /// in a repo that splits its check into `check_build` and `check_test`;
    /// one of the two forms is required (ci-throughput.md section 5).
    #[serde(default)]
    pub check: String,
    /// The build half of a split check: it builds and ends in an archive of
    /// the test binaries at `{archive}`. Set with `check_test`, in place of
    /// `check`.
    #[serde(default)]
    pub(crate) check_build: Option<String>,
    /// The test half of a split check: it runs the tests from the archive at
    /// `{archive}` against the checkout at `{source}`, after `check_build`
    /// passed, under a timeout of its own.
    #[serde(default)]
    pub(crate) check_test: Option<String>,
    /// Optional: a shell command that runs the tests named in its arguments,
    /// as a failed check's failing tests run again on the base branch: the
    /// runner calls it as `sh -c '<check_tests> "$@"' sh <name>...`. Unset,
    /// a failed check gets no base run and names no test failing there.
    #[serde(default)]
    pub(crate) check_tests: Option<String>,
    /// Optional: a shell command that writes the repo's formatting, such as
    /// `cargo fmt`. A build or fix job runs it in its worktree as it ends,
    /// before its change is committed, so the change is committed formatted
    /// (pipeline.md section 1). A run that fails logs one line in the job's
    /// log and fails nothing. Unset: nothing runs.
    #[serde(default)]
    pub(crate) format: Option<String>,
    /// This repo's check timeout. Unset: `[jobs] check_timeout_secs`.
    #[serde(default)]
    pub(crate) check_timeout_secs: Option<u64>,
    /// The base run's own timeout. Unset: this repo's check timeout.
    #[serde(default)]
    pub(crate) base_timeout_secs: Option<u64>,
    /// Environment names this repo's check inherits besides the built-in
    /// list. Unset: `[jobs] check_env`.
    #[serde(default)]
    pub(crate) check_env: Option<Vec<String>>,
    /// A regex with one group, the test's name, matched against each line
    /// of a failed check's log, or a list of them, so one repo can read
    /// several runners: a line is read by the first that matches. Unset: the
    /// libtest line `test <name> ... FAILED`. Each is checked to compile,
    /// with a group, at load.
    #[serde(default)]
    pub failed_test_pattern: Option<crate::ports::github::TestPatterns>,
    /// As `failed_test_pattern`, for a passing test: a regex with one group,
    /// the test's name, or a list of them, matched against each line of a
    /// rerun's log. A failed test passes its rerun only when the rerun's log
    /// names it so. Unset: the libtest line `test <name> ... ok`. Checked as
    /// `failed_test_pattern` is.
    #[serde(default)]
    pub(crate) passed_test_pattern: Option<crate::ports::github::TestPatterns>,
    /// Optional: the CI log lines only a change to the branch can clear, as
    /// `failed_test_pattern` is written: a regex with one group, the
    /// failure's name, or a list of them. A failed check whose log has a
    /// match goes to the fix with no merge of main and no CI rerun
    /// (repos.md section 2). Unset: none. Checked as `failed_test_pattern`
    /// is; the local check does not read it.
    #[serde(default)]
    pub fix_first_pattern: Option<crate::ports::github::TestPatterns>,
    /// Failed local test output lines that only a branch repair can clear.
    /// Unset: the local check takes its usual path.
    #[serde(default)]
    pub local_fix_first_pattern: Option<crate::ports::github::TestPatterns>,
    /// Optional: a shell command run at the merge step, before the merge
    /// call, on the pushed head merged with the base branch as fetched then,
    /// as a check is: under a build slot, with `check_env` and the check
    /// timeout. A failure is a failed check on the merge with main
    /// (contracts.md). Unset, the merge step runs none.
    #[serde(default)]
    pub merge_check: Option<String>,
    /// Checks run before the merge on a named host, for a ticket built
    /// elsewhere whose diff with main touches their paths (repos.md section
    /// 2). Empty: none.
    #[serde(default)]
    pub host_checks: Vec<crate::config::HostCheck>,
    /// Hosts where CI covers every part of the local check: a ticket placed
    /// on one runs no local check after a clean merge of main while it waits
    /// for CI (repos.md section 2). Empty: the check runs.
    #[serde(default)]
    pub ci_covers_check_on: Vec<String>,
    /// Also run none when CI's failure is why main was merged. Needs
    /// `ci_covers_check_on`.
    #[serde(default)]
    pub skip_check_after_ci_failed: bool,
    /// A failed own check goes straight to the fix job, which first reruns
    /// what failed (pipeline.md section 1). Off: main is merged and the
    /// whole check runs again first.
    #[serde(default)]
    pub fix_before_full_check: bool,
    /// How GitHub merges this repo's PRs: `squash` (default) or `merge`
    /// (repos.md section 2). `rebase` and `queue` fail config load.
    #[serde(default)]
    pub merge_method: crate::ports::github::MergeMethod,
    /// Optional: the repo's migrations, `{ dir = "<path>", version =
    /// "YYYYMMDDHHMM" | "YYYYMMDDHHMMSS" | "number" }`. Set, a merge of main
    /// renumbers a migration the branch adds that takes a version main's
    /// newest has or sorts after (contracts.md, the merge step). Unset, none
    /// is renumbered.
    #[serde(default)]
    pub migrations: Option<crate::ports::git::Migrations>,
    /// Optional: files a command writes, `[{ paths = "<glob>", regenerate =
    /// "<command>" }]` (repos.md section 2). A merge of main that conflicts
    /// in a file one glob matches takes main's copy of it, and the
    /// entry's command, run in the worktree once the rest is resolved,
    /// writes it again from the merged code (contracts.md, the merge step).
    /// Unset: generated files are merged as text, as any other.
    #[serde(default)]
    pub generated: Vec<Generated>,
    /// A regex with one group, the test's name, matched against each line
    /// of a check's log once it is killed at its timeout: the tests still
    /// running then. Unset: libtest's
    /// `test <name> has been running for over 60 seconds`. Checked as
    /// `failed_test_pattern` is.
    #[serde(default)]
    pub(crate) running_test_pattern: Option<String>,
    /// The path, from the worktree root, of the JUnit XML file the check
    /// writes (cargo-nextest's, say). Set, the job runner reads a check
    /// run's failed and passed tests from it in place of
    /// `failed_test_pattern`; a run whose report is missing or does not
    /// parse names no test (repos.md section 2). Unset: the log is read.
    #[serde(default)]
    pub(crate) test_report: Option<String>,
    /// Path prefixes, relative to the repo root. A change to any file under
    /// one raises the ticket's review tier to deep.
    #[serde(default)]
    pub deep_paths: Vec<String>,
    /// Minutes a PR at the pushed head may wait with no check started on it
    /// before its ticket parks as `ci_missing`. At least 1.
    #[serde(
        default = "default_ci_start_minutes",
        deserialize_with = "at_least_one_minute"
    )]
    pub(crate) ci_start_minutes: u32,
    /// The checks every head gets, by check run name or status context. CI is
    /// green only once each has passed: one GitHub has not created yet is
    /// pending.
    #[serde(default)]
    pub required_checks: Vec<String>,
    /// Additional required checks and their decisions.
    #[serde(default)]
    pub added_checks: Vec<AddedCheck>,
    #[serde(default)]
    pub review: Option<String>,
    #[serde(default)]
    pub merge_approval: Option<String>,
    #[serde(default = "default_policy_on")]
    pub on: bool,
    /// The checks that decide whether main is red (repos.md section 4). While
    /// main is red, a pushed head whose failed checks all fail on main among
    /// these waits for main to be green instead of going to a fix round
    /// (order.md section 4). Empty: `required_checks`, and with both empty
    /// every failed check on main counts.
    #[serde(default)]
    pub main_checks: Vec<String>,
    /// Text to add to a park's `seen` when the park's text
    /// matches, in config order (move.md section 9).
    #[serde(default)]
    pub environment_hints: Vec<EnvironmentHint>,
    /// The repo docs a job's brief names (move.md section 9).
    #[serde(default)]
    pub docs: Docs,
    /// A resolution of a conflict with main that adds, or drops, more lines
    /// than this, conflict markers left out, resets the reviews
    /// (conductor-holes.md section 4). At least 1.
    #[serde(
        default = "default_merge_full_review_lines",
        deserialize_with = "at_least_one_line"
    )]
    pub merge_full_review_lines: u32,
    /// The most lines a ticket's change may be expected to hold before its
    /// questions step splits it into slices; a built branch over twice it
    /// parks `too_big` (pipeline.md, "Splitting a big ticket"). At least 1.
    /// Default 800.
    #[serde(
        default = "default_split_lines",
        deserialize_with = "at_least_one_split_line"
    )]
    pub(crate) split_lines: u32,
    /// Files whose lines a resolution's counts leave out: lockfiles,
    /// snapshots, formatter output.
    #[serde(default)]
    pub merge_uncounted: Vec<Glob>,
    /// Files in which any line a resolution adds or drops resets the reviews.
    #[serde(default)]
    pub merge_always_full: Vec<Glob>,
    /// The issue labels a ticket carries (move.md section 2); `*` matches
    /// any run of characters.
    #[serde(default)]
    pub(crate) labels: Vec<Glob>,
    /// Labels a workflow of the repo reads. The import refuses to run when
    /// `labels` does not carry one.
    #[serde(default)]
    pub(crate) ci_labels: Vec<String>,
    /// While set, the import takes only issues carrying this label (move.md
    /// section 3, the fence).
    #[serde(default)]
    pub(crate) only_label: Option<String>,
    /// GitHub logins of the owner, the yard Apps and the roles. An imported
    /// ticket whose issue, ruling or plan comment was written by any other
    /// login is `outside` (identities.md section 3). Unset, every author is
    /// outside.
    #[serde(default)]
    pub(crate) team_logins: Vec<String>,
    /// GitHub logins whose comment on a ticket's issue is a sighting: it
    /// ends the ticket's `sighting` hold (move.md section 3).
    #[serde(default)]
    pub(crate) sighting_logins: Vec<String>,
    /// `quiet_close = { days, base_runs }` (move.md section 4a): a ticket
    /// whose `sighting` hold has lasted both closes with reason `quiet`.
    /// Absent: no quiet close.
    #[serde(default)]
    pub(crate) quiet_close: Option<QuietClose>,
    /// The repo's milestones in release order, read once, by the store's
    /// first open after the `milestones` migration, to rank them first
    /// (order.md section 3). After that the `milestones` table orders work
    /// and this key is not read: it is accepted so an older file still
    /// loads, and `yard doctor` says so.
    #[serde(default)]
    pub(crate) milestones: Vec<String>,
    /// `[repos.<repo>.import]`: how `yard import github` maps an issue.
    #[serde(default)]
    pub(crate) import: Import,
    /// `[repos.<repo>.export]`: the process label `yard export github` and
    /// `yard ticket return` put back for a ticket's state (move.md section 8).
    #[serde(default)]
    pub(crate) export: Export,
    /// `[repos.<repo>.release_hold]` (order.md, Amendment 2026-12-09): the
    /// workflow whose newest counting run, while red, holds the repo's
    /// merges. Absent: no release run holds anything, and none is read.
    #[serde(default)]
    pub(crate) release_hold: Option<ReleaseHold>,
    /// `[[repos.<repo>.alert_workflows]]` (order.md, "A failed listed
    /// workflow starts the repo's role"): the workflows whose failed runs
    /// alert at once and hold no merge. Empty: none is read.
    #[serde(default)]
    pub alert_workflows: Vec<AlertWorkflow>,
    /// `[repos.<repo>.report]` (console-api.md, Standing reports): who
    /// writes the repo's standing report. Absent: it has none.
    #[serde(default)]
    pub(crate) report: Option<ReportSetting>,
    /// Whether a red main holds the repo's merges, all but a `fixes_main`
    /// ticket's (order.md, Amendment 2026-12-12). `false` turns off the
    /// hold alone: main is still red by `main_checks`, alerts, orders its
    /// fix first and lets a head that fails only main's checks wait
    /// `main_red`. Default `true`.
    /// Optional cap on open ticket PRs before new tickets stop starting.
    #[serde(default, deserialize_with = "open_pr_limit")]
    pub(crate) open_pr_limit: Option<u32>,
    #[serde(default = "default_red_main_holds_merges")]
    pub red_main_holds_merges: bool,
    /// What a check that failed and passed its rerun counts as (repos.md
    /// section 2): `pass_on_rerun`, a pass, or `fail`, a failure as a real
    /// one is. Either way its flaky tests are recorded as sightings.
    #[serde(default)]
    pub flake: FlakePolicy,
    /// Whether a test's second sighting files a "Flaky test: X" ticket (or
    /// opens one closed quiet). `false` still records every sighting.
    /// Default `true`.
    #[serde(default = "default_file_flake_tickets")]
    pub file_flake_tickets: bool,
    /// Whether, after a repeat of the code and behaviour reviews that found
    /// nothing blocking, a conflict repair gets the `merge` review alone
    /// unless it adds over 100 lines, holds a binary conflict or changes a
    /// `merge_always_full` file (conductor-holes.md section 4). Default
    /// `false`.
    #[serde(default)]
    pub merge_skip_repeat: bool,
    /// CI jobs that fail on purpose, each as `<workflow>/<job>`, the name
    /// after `job:` in a flake's: a failed one is never sighted and never
    /// files or reopens a flake ticket. It fails CI all the same.
    #[serde(default)]
    pub gate_jobs: Vec<String>,
    /// The window, in hours, in which one test failing on two or more of
    /// the repo's tickets raises one alert to the repo's role, and within
    /// which that group alerts no more (pipeline.md, "One failure on many
    /// tickets"). Default 24.
    #[serde(default = "default_failure_group_hours")]
    pub(crate) failure_group_hours: u64,
    /// Whether yardd decides the repo's CI and posts it as `yard/ci`
    /// (ci-throughput.md section 1): unset, the checks decide as before;
    /// `known_failing`, failures main has now are forgiven; `strict`, any
    /// failed test fails it.
    #[serde(default)]
    pub ci_verdict: Option<CiVerdict>,
    /// The repo's test jobs, each with the artifact it uploads its JUnit
    /// report and binary list in (D-858-1). A job named here that ran and
    /// has no such artifact fails the verdict; a job not named is judged
    /// by its conclusion alone.
    #[serde(default)]
    pub ci_test_jobs: Vec<TestJob>,
    /// Whether a failed Actions check is rerun once, after main is merged
    /// in, before its ticket parks `ci_failed` (repos.md section 2).
    /// `false`: the failed check parks with no rerun. Default `true`.
    #[serde(default = "default_rerun_failed_checks")]
    pub rerun_failed_checks: bool,
    /// `[repos.<repo>.pull_requests]` (move.md, Amendment 2026-12-12, F9):
    /// whether yard opens the repo's PRs as drafts, with which labels, and
    /// the checks a draft's head is judged against. Absent: PRs open ready.
    #[serde(default)]
    pub pull_requests: PullRequests,
    /// Whether yard closes a ticket's issue when the ticket closes
    /// (repos.md section 2): `always`, `merged` (only on a merge) or
    /// `never`. The resolution note is posted whichever it is. Default
    /// `always`.
    #[serde(default)]
    pub close_issue: CloseIssue,
    /// `[repos.<repo>.second_review]` (move.md, "A second review for named
    /// paths"): the path prefixes whose change waits at merge for a second
    /// review or the approval of `role`. Absent: no head waits for one.
    #[serde(default)]
    pub second_review: Option<SecondReview>,
    /// Optional: this repo's most lanes on any one host, under the host's
    /// own cap (repos.md section 5). Unset, it may use the whole host.
    #[serde(default)]
    pub lanes: Option<u32>,
    /// `host_for_label = { "area:app" = "mac" }` (worker.md section 6): a
    /// ticket carrying a named label is placed only on a host of that kind,
    /// and a ticket carrying none prefers the other kinds. A kind other
    /// than `mac` or `linux` fails load. Empty: placement ignores labels.
    #[serde(default)]
    pub(crate) host_for_label: BTreeMap<String, HostKind>,
    /// `mac_checks = ["check-macos"]` (repos.md section 2; t-940): the CI
    /// checks that run only on macOS. A CI failure in these alone sends the
    /// next fix job to a connected Mac host. Empty: no check is.
    #[serde(default)]
    pub mac_checks: Vec<String>,
    /// Optional: this repo's most builds at once on any one host.
    #[serde(default)]
    pub(crate) builds: Option<u32>,
    /// Available memory a build of this repo needs before it starts, in GB:
    /// its measured peak. 0 checks only the host's floor.
    #[serde(default)]
    pub(crate) build_mem_gb: u64,
    /// Free space the lanes disk must have, over its floor, before a build
    /// of this repo starts, in GB: one cold build directory's size.
    #[serde(default)]
    pub(crate) build_free_gb: u64,
    /// Available memory a split check's `check_test` needs before it takes
    /// a test slot, in GB: its measured peak (ci-throughput.md section 5).
    /// 0 checks only the host's floor.
    #[serde(default)]
    pub(crate) test_mem_gb: u64,
    /// Free space the lanes disk must have, over its floor, before a split
    /// check's `check_test` takes a test slot, in GB: its checkout and the
    /// archive.
    #[serde(default)]
    pub(crate) test_free_gb: u64,
    /// How many days a passed check's receipt answers a later check of the
    /// same tree on the same host (pipeline.md section 5). 0 uses none.
    #[serde(default = "default_receipt_days")]
    pub receipt_days: u32,
    /// The most minutes a conflict waits for an overlapping ticket ahead
    /// before it repairs anyway (conductor-holes.md section 4, "Overlap
    /// waits for the ticket ahead"). Default 240.
    #[serde(default = "default_overlap_wait_minutes")]
    pub(crate) overlap_wait_minutes: u64,
    /// The pipeline its tickets run: a `[pipeline.<name>]`'s name, or one
    /// per kind (`{ task = "default", bug = "default", sweep = "sweep" }`).
    /// Unset, or a kind not named: the built-in `default`, or the
    /// `[pipeline.default]` config gives.
    #[serde(default)]
    pub pipeline: Option<crate::conductor::pipeline_load::PipelineSetting>,
    /// This repo's own `ticket.md` and `pr.md` (descriptions.md, section
    /// 7), each resolved as `[jobs] briefs` is. Unset: `[jobs] templates`'.
    #[serde(default)]
    pub(crate) ticket_template: Option<PathBuf>,
    #[serde(default)]
    pub(crate) pr_template: Option<PathBuf>,
    /// The PR's title and the squash commit's subject (repos.md section
    /// 2), templates over `{id}`, `{title}` and `{issue}`. Unset: the
    /// ticket's title, and the PR's title.
    #[serde(default)]
    pub pr_title: Option<crate::subjects::Subject>,
    #[serde(default)]
    pub commit_message: Option<crate::subjects::Subject>,
    /// This repo's own briefs directory (repos.md, "A repo's own briefs"),
    /// resolved as `[jobs] briefs` is: a file in it wins over the same file
    /// in `[jobs] briefs` for jobs of this repo's tickets. Unset: none.
    #[serde(default)]
    pub(crate) briefs: Option<PathBuf>,
    /// Where a build a job runs through `yard slot run` keeps its output
    /// (repos.md section 3): `slot`, the slot's directory through
    /// `check_env`; `worktree`, the lane's worktree, taking only the slot;
    /// `slot_copy`, the slot's own copy of the job's files.
    #[serde(default)]
    pub(crate) job_build_dir: JobBuildDir,
    /// The most a slot directory (`{slot_dir}`) may hold, in GB: one over it
    /// is removed before the next build in it. Unset: no cap.
    #[serde(default)]
    pub(crate) cache_max_gb: Option<u64>,
    /// The build directories, relative to the worktree, an idle worktree
    /// loses (repos.md section 5). Unset: every cargo-tagged `target`
    /// directory at any depth, as before the key.
    #[serde(default)]
    pub(crate) park_clean: Option<Vec<String>>,
    /// How long a park keeps them. Default 24 hours.
    #[serde(default)]
    pub(crate) park_clean_after: park_clean::ParkCleanAfter,
    /// How long a red main's fix waits for a runner before yard cancels
    /// other PRs' runs for it, in seconds (ci-throughput.md, section 6).
    #[serde(default = "default_fix_cancel_after_secs")]
    pub(crate) fix_cancel_after_secs: u64,
    /// The share of its workflow's median time past which a run is never
    /// cancelled for a fix.
    #[serde(default = "default_fix_cancel_max_fraction")]
    pub(crate) fix_cancel_max_fraction: Fraction,
    /// The milestones that get a share of this repo's lanes (order.md
    /// section 3, "A share of lanes for some milestones"). Empty: no share.
    #[serde(default)]
    pub(crate) share_milestones: Vec<String>,
    /// That share, a percent of the lanes the repo's tickets hold, 0 to 90.
    /// 0: no share.
    #[serde(default, deserialize_with = "share_percent")]
    pub(crate) share_percent: u32,
}

/// A share, such as `fix_cancel_max_fraction`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct Fraction(pub f64);

impl Eq for Fraction {}

/// A repo's two keys on cancelling CI for a red main's fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FixCancel {
    pub(crate) after_secs: u64,
    pub(crate) max_fraction: Fraction,
}

impl Default for FixCancel {
    fn default() -> Self {
        FixCancel {
            after_secs: default_fix_cancel_after_secs(),
            max_fraction: default_fix_cancel_max_fraction(),
        }
    }
}

impl Repo {
    /// Its `fix_cancel_after_secs` and `fix_cancel_max_fraction`.
    pub(crate) fn fix_cancel(&self) -> FixCancel {
        FixCancel {
            after_secs: self.fix_cancel_after_secs,
            max_fraction: self.fix_cancel_max_fraction,
        }
    }
}

fn open_pr_limit<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u32>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    match Option::<u32>::deserialize(de)? {
        Some(0) => Err(D::Error::custom("open_pr_limit must be at least 1")),
        value => Ok(value),
    }
}

fn share_percent<'de, D: serde::Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    use serde::de::Error as _;

    match u32::deserialize(de)? {
        percent @ 0..=90 => Ok(percent),
        _ => Err(D::Error::custom("share_percent must be from 0 to 90")),
    }
}

fn default_fix_cancel_after_secs() -> u64 {
    60
}

fn default_fix_cancel_max_fraction() -> Fraction {
    Fraction(0.5)
}

/// `[repos.<name>] job_build_dir`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobBuildDir {
    #[default]
    Slot,
    Worktree,
    /// The command runs in `{slot_dir}/src`, a copy of the job's worktree.
    SlotCopy,
}

/// `[repos.<name>] close_issue`: which closes of a ticket close its issue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseIssue {
    /// Every close: `completed` on a merge, `not_planned` without one.
    #[default]
    Always,
    /// A merge closes it `completed`; a close without a merge leaves it open.
    Merged,
    /// No close does: the issue is left open for the repo's people.
    Never,
}

impl CloseIssue {
    /// Whether a ticket closing, `merged` or not, closes its issue.
    pub(crate) fn closes(self, merged: bool) -> bool {
        match self {
            CloseIssue::Always => true,
            CloseIssue::Merged => merged,
            CloseIssue::Never => false,
        }
    }
}

fn default_red_main_holds_merges() -> bool {
    true
}

fn default_file_flake_tickets() -> bool {
    true
}

fn default_failure_group_hours() -> u64 {
    24
}

/// A host's kind, as its worker reports its OS (`capacity.os`), and as
/// `[repos.<name>] host_for_label` names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    /// macOS.
    Mac,
    Linux,
}

impl HostKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            HostKind::Mac => "mac",
            HostKind::Linux => "linux",
        }
    }

    /// The kind `os`, as a worker reports it, names; `None` for any other.
    pub(crate) fn of(os: &str) -> Option<HostKind> {
        match os {
            "mac" => Some(HostKind::Mac),
            "linux" => Some(HostKind::Linux),
            _ => None,
        }
    }
}

impl std::fmt::Display for HostKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The OS this binary was built for, as a worker reports it in `capacity`
/// and an in-process host is taken to run: `mac` for macOS, else the build
/// target's own name (`linux`).
pub(crate) fn own_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "mac",
        other => other,
    }
}

/// `[repos.<name>] flake`: what a pass on rerun counts as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlakePolicy {
    /// A check or CI that failed and passed its rerun passes.
    #[default]
    PassOnRerun,
    /// It fails, as a check whose rerun failed too would.
    Fail,
}

/// `[repos.<name>] ci_verdict` (ci-throughput.md section 1, Settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CiVerdict {
    /// A failed test main fails now, by its full identity, is forgiven.
    KnownFailing,
    /// Any failed test fails the verdict.
    Strict,
}

/// One entry of `[repos.<name>] ci_test_jobs`: a test job, by its name as
/// the Actions API gives it, and the artifact it uploads, named
/// `<suite>-junit-<os>` (D-858-1).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestJob {
    pub job: String,
    pub artifact: String,
    #[serde(default)]
    pub parts: Vec<String>,
}

/// What the conductor reads of a repo's verdict settings: `None` when
/// `ci_verdict` is unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiVerdictGate {
    pub mode: CiVerdict,
    pub test_jobs: Vec<TestJob>,
}

fn default_rerun_failed_checks() -> bool {
    true
}

fn default_receipt_days() -> u32 {
    3
}

fn default_overlap_wait_minutes() -> u64 {
    240
}

/// `[repos.<repo>.report]` (console-api.md, Standing reports).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportSetting {
    /// The role that writes it. Config load fails when it names no
    /// configured role.
    pub(crate) owner: String,
    /// The report's name on the page.
    pub(crate) title: String,
}

/// `[repos.<repo>.release_hold]` (order.md, Amendment 2026-12-09).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReleaseHold {
    /// The workflow's file name, such as `release.yml`. Required.
    pub(crate) workflow: String,
    /// The run events that may count. A run of any other event never does.
    #[serde(default = "default_release_events")]
    pub(crate) events: Vec<String>,
    /// Job names: a run counts only when, for each, it has a job whose name
    /// is that name or begins with it and whose conclusion is not `skipped`.
    /// Empty: every run of a listed event counts.
    #[serde(default)]
    pub(crate) jobs: Vec<String>,
}

/// One `[[repos.<repo>.alert_workflows]]` entry. Its keys are
/// [`ReleaseHold`]'s.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertWorkflow {
    /// The workflow's file name, such as `scheduled.yml`. Required.
    pub(crate) workflow: String,
    /// The run events that may count.
    #[serde(default = "default_release_events")]
    pub(crate) events: Vec<String>,
    /// Job names: a green run closes an alert only when, for each, it has a
    /// job whose name is that name or begins with it and was not skipped.
    /// A red run alerts whatever it skipped.
    #[serde(default)]
    pub(crate) jobs: Vec<String>,
}

/// `[repos.<repo>.pull_requests]` (move.md, Amendment 2026-12-12, F9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullRequests {
    /// Open each PR as a draft, and mark it ready once the last review round
    /// ends with no open finding.
    #[serde(default)]
    pub draft: bool,
    /// Labels a PR is opened with, so a workflow that reads one sees it from
    /// the first run.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The checks a draft's head is judged against, in place of
    /// `required_checks`, until yard marks the PR ready.
    #[serde(default)]
    pub draft_checks: Vec<String>,
}

impl PullRequests {
    /// Why the setting cannot be used: `draft` with no `draft_checks`
    /// (D-631-1), or an empty name in a list.
    pub(super) fn check(&self) -> Result<(), String> {
        if self.draft && self.draft_checks.is_empty() {
            return Err(
                "draft = true needs draft_checks: the checks a draft's head is judged \
                        against"
                    .into(),
            );
        }
        if self.labels.iter().any(|label| label.trim().is_empty()) {
            return Err("labels holds an empty name".into());
        }
        if self
            .draft_checks
            .iter()
            .any(|check| check.trim().is_empty())
        {
            return Err("draft_checks holds an empty name".into());
        }
        Ok(())
    }

    /// The checks a head is judged against: `draft_checks` while GitHub shows
    /// the PR as a draft, else `required`. A PR that is ready is judged on
    /// `required` however it became ready.
    pub(crate) fn expected<'a>(&'a self, required: &'a [String], is_draft: bool) -> &'a [String] {
        match self.draft && is_draft {
            true => &self.draft_checks,
            false => required,
        }
    }
}

fn default_release_events() -> Vec<String> {
    vec!["schedule".to_string(), "workflow_dispatch".to_string()]
}

impl Repo {
    /// Whether the dispatcher reads any workflow's runs for this repo.
    pub(crate) fn reads_runs(&self) -> bool {
        !self.access_only && (self.release_hold.is_some() || !self.alert_workflows.is_empty())
    }

    /// Why `alert_workflows` cannot be used: an entry
    /// [`ReleaseHold::check`] would refuse, a workflow name with a `:`, one
    /// listed twice, or one that is also `release_hold`'s. `name` is the
    /// repo's, for the message.
    pub(super) fn check_alert_workflows(&self, name: &str) -> Result<(), String> {
        let key = format!("[repos.{name:?}.alert_workflows]");
        let mut seen = std::collections::BTreeSet::new();
        for entry in &self.alert_workflows {
            let form = ReleaseHold {
                workflow: entry.workflow.clone(),
                events: entry.events.clone(),
                jobs: entry.jobs.clone(),
            };
            form.check().map_err(|error| format!("{key} {error}"))?;
            let workflow = &entry.workflow;
            // The alert's condition is named `workflow:<repo>:<workflow>:...`.
            if workflow.contains(':') {
                return Err(format!("{key} workflow {workflow:?} holds a ':'"));
            }
            if !seen.insert(workflow) {
                return Err(format!("{key} lists {workflow:?} twice"));
            }
            if self
                .release_hold
                .as_ref()
                .is_some_and(|hold| &hold.workflow == workflow)
            {
                return Err(format!(
                    "{key} and [repos.{name:?}.release_hold] both name workflow {workflow:?}"
                ));
            }
        }
        Ok(())
    }
}

impl ReleaseHold {
    /// Why the setting cannot be used, naming the key: a blank `workflow`,
    /// an empty `events`, or an empty name in `events` or `jobs`.
    pub(super) fn check(&self) -> Result<(), String> {
        if self.workflow.trim().is_empty() {
            return Err("workflow is empty: name the workflow's file, such as release.yml".into());
        }
        if self.events.is_empty() {
            return Err("events is empty: no run could count".into());
        }
        if self.events.iter().any(|event| event.trim().is_empty()) {
            return Err("events holds an empty name".into());
        }
        if self.jobs.iter().any(|job| job.trim().is_empty()) {
            return Err("jobs holds an empty name".into());
        }
        Ok(())
    }
}

/// `[repos.<repo>.second_review]` (move.md, "A second review for named
/// paths").
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondReview {
    /// Path prefixes, relative to the repo root, matched as `deep_paths`
    /// are. A head whose diff touches one waits for a review by a model
    /// family no build, fix or first review of the ticket used, or for
    /// `role`'s approval (`yard approve`).
    #[serde(default)]
    pub paths: Vec<String>,
    /// The role whose approval of the head stands in for the second review,
    /// and the only approval a change to what a required check does takes.
    pub role: String,
    /// Path prefixes, besides the files the repo's `check`, `check_tests`,
    /// `format` and `merge_check` name, whose change changes what a
    /// required check does: such a head waits for `role`'s approval.
    #[serde(default)]
    pub check_paths: Vec<String>,
}

impl SecondReview {
    /// Why the setting cannot be used, naming the key: a blank `role` or
    /// an empty prefix.
    pub(super) fn check(&self) -> Result<(), String> {
        if self.role.trim().is_empty() {
            return Err("role is empty: name the role whose approval stands in".into());
        }
        let blank = |list: &[String]| {
            list.iter()
                .any(|path| path.trim_matches('/').trim().is_empty())
        };
        if blank(&self.paths) {
            return Err("paths holds an empty prefix, which would match every file".into());
        }
        if blank(&self.check_paths) {
            return Err("check_paths holds an empty prefix, which would match every file".into());
        }
        Ok(())
    }
}

/// The prefix every repo's check-change gate holds: GitHub Actions workflows.
pub(crate) const WORKFLOW_PATH: &str = ".github/workflows";

/// The paths besides the workflows that decide a repo's CI verdict: a
/// head that changes one is held as a workflow change is, for a repo that
/// sets `ci_verdict`. Each is a prefix (`paths_under`), so the quarantine
/// directory holds every entry file in it.
pub(crate) const VERDICT_PATHS: [&str; 2] = [".config/nextest.toml", QUARANTINE_DIR];

/// The quarantine directory: one file per flaky test CI and the local check
/// skip, named by the test's full name, whose first line is the ticket that
/// fixes it. The conductor reads main's copy before it files a flake ticket
/// (t-978).
pub const QUARANTINE_DIR: &str = "yard/scripts/quarantine";

/// The folders of the quarantine directory an entry file sits in: the
/// directory itself (the old place) and the workspace folders (t-1228).
pub(crate) const QUARANTINE_FOLDERS: [&str; 3] = ["", "yard", "app"];

/// What the conductor's merge step reads of a repo's `second_review`: the
/// review paths, the paths that change what a required check does (the
/// key's `check_paths` and the files the repo's commands name), and the
/// role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SecondReviewGate {
    pub(crate) paths: Vec<String>,
    pub(crate) check_paths: Vec<String>,
    pub(crate) role: String,
}

/// `[repos.<repo>] quiet_close` (move.md section 4a). `days` is required;
/// `base_runs` absent is 0, days alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuietClose {
    /// Whole days since the sighting hold was set.
    pub(crate) days: u32,
    /// Different commits of the base branch with a workflow run on it that
    /// finished `success` or `failure` since the hold was set.
    #[serde(default)]
    pub(crate) base_runs: u32,
}

/// `[repos.<repo>.export]` (move.md section 8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Export {
    /// One process label per state. The import's map is many to one, so it
    /// cannot be read backwards.
    #[serde(default)]
    pub(crate) state: BTreeMap<ExportState, String>,
}

/// The coarse state an export compares: never the taker (D-166-1, item 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExportState {
    Ready,
    Blocked,
    Parked,
}

impl ExportState {
    pub(crate) fn word(self) -> &'static str {
        match self {
            ExportState::Ready => "ready",
            ExportState::Blocked => "blocked",
            ExportState::Parked => "parked",
        }
    }
}

impl ImportState {
    /// The coarse state this import entry gives.
    pub(crate) fn coarse(&self) -> ExportState {
        match self {
            ImportState::Word(StateWord::Ready) => ExportState::Ready,
            ImportState::Word(StateWord::Blocked) => ExportState::Blocked,
            ImportState::Park { .. } => ExportState::Parked,
        }
    }
}

/// `[repos.<repo>.import]` (move.md section 3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Import {
    /// Label to kind.
    #[serde(default)]
    pub(crate) kind: BTreeMap<String, crate::store::TicketKind>,
    /// Rules that set `diagnose_first`.
    #[serde(default)]
    pub(crate) diagnose_first: Vec<DiagnoseFirst>,
    /// An issue with one of these is never imported.
    #[serde(default)]
    pub(crate) skip_labels: Vec<String>,
    /// An issue with one of these is imported `low` (order.md section 5).
    #[serde(default)]
    pub(crate) low_labels: Vec<String>,
    /// An issue with one of these is imported marked `fixes_main`.
    #[serde(default)]
    pub(crate) fixes_main_labels: Vec<String>,
    /// The kind of an issue with no mapped label, or two that disagree.
    #[serde(default = "default_kind")]
    pub(crate) default_kind: crate::store::TicketKind,
    /// Process label to the state at import.
    #[serde(default)]
    pub(crate) state: BTreeMap<String, ImportState>,
    /// What a blocking sentence that matches a pattern does, in order.
    #[serde(default)]
    pub(crate) blockers: Vec<BlockerRule>,
    /// Who takes the park of a blocked issue nothing else resolved; the
    /// triage role when unset.
    #[serde(default)]
    pub(crate) unmapped_blocker: Option<String>,
    /// A regex over a comment: its first group is a ruling's id.
    #[serde(default)]
    pub(crate) ruling_pattern: Option<String>,
    /// A regex over a comment that marks it as a plan.
    #[serde(default)]
    pub(crate) plan_pattern: Option<String>,
    /// A regex: a sentence or list item it matches is a blocking sentence.
    #[serde(default = "default_blocked_marker")]
    pub(crate) blocked_marker: String,
    /// The role that triages the repo's imported issues: takes the parks of
    /// unmapped issues and gates and its bugs' milestone asks. Unset, the
    /// repo's `role` does; read it through
    /// [`crate::config::Config::repo_triage`] (D-741-1, D-1064-1).
    #[serde(default)]
    pub(crate) triage: Option<String>,
    /// The role that takes a park file's park when it names none. Unset,
    /// the repo's `role` does; read it through
    /// [`crate::config::Config::repo_scheduler`] (D-1708-1).
    #[serde(default)]
    pub(crate) scheduler: Option<String>,
}

impl Default for Import {
    fn default() -> Import {
        Import {
            kind: BTreeMap::new(),
            diagnose_first: Vec::new(),
            skip_labels: Vec::new(),
            low_labels: Vec::new(),
            fixes_main_labels: Vec::new(),
            default_kind: default_kind(),
            state: BTreeMap::new(),
            blockers: Vec::new(),
            unmapped_blocker: None,
            ruling_pattern: None,
            plan_pattern: None,
            blocked_marker: default_blocked_marker(),
            triage: None,
            scheduler: None,
        }
    }
}

/// The default `blocked_marker` (D-70-1).
pub(crate) const DEFAULT_BLOCKED_MARKER: &str = r"(?i)\bblock(s|ed|er|ing)?\b";

fn default_kind() -> crate::store::TicketKind {
    crate::store::TicketKind::Task
}

fn default_blocked_marker() -> String {
    DEFAULT_BLOCKED_MARKER.to_string()
}

impl Import {
    /// Each regex compiles, and those that must have a group have one.
    pub(super) fn check(&self) -> Result<(), String> {
        let compile = |what: &str, pattern: &str, groups: bool| {
            let regex = regex::Regex::new(pattern).map_err(|error| format!("{what}: {error}"))?;
            match groups && regex.captures_len() < 2 {
                true => Err(format!("{what} {pattern:?} has no group")),
                false => Ok(()),
            }
        };
        compile("blocked_marker", &self.blocked_marker, false)?;
        if let Some(pattern) = &self.ruling_pattern {
            compile("ruling_pattern", pattern, true)?;
        }
        if let Some(pattern) = &self.plan_pattern {
            compile("plan_pattern", pattern, false)?;
        }
        for rule in &self.blockers {
            let date = rule.then == BlockerThen::Hold(HoldWord::Date);
            compile("a blocker pattern", &rule.pattern, date)?;
        }
        Ok(())
    }
}

/// `{ title_prefix = "..." }`: an issue whose title starts so gets the
/// diagnose step.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DiagnoseFirst {
    pub(crate) title_prefix: String,
}

/// A state map's value: `"ready"`, `"blocked"` or `{ park = "<taker>" }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(crate) enum ImportState {
    Word(StateWord),
    Park { park: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StateWord {
    Ready,
    Blocked,
}

/// `[[repos.<repo>.import.blockers]]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BlockerRule {
    pub(crate) pattern: String,
    pub(crate) then: BlockerThen,
}

/// `{ hold = "date" }`, `{ hold = "sighting" }`, `{ gate = "<title>" }` or
/// `{ park = "<taker>" }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BlockerThen {
    Hold(HoldWord),
    Gate(String),
    Park(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HoldWord {
    Date,
    Sighting,
}

/// What resets the reviews after a merge of main that git does not make
/// itself: a repo's `merge_full_review_lines`, `merge_uncounted` and
/// `merge_always_full`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeMeasure {
    pub limit: u32,
    pub uncounted: Vec<Glob>,
    pub always_full: Vec<Glob>,
}

impl Default for MergeMeasure {
    fn default() -> MergeMeasure {
        MergeMeasure {
            limit: DEFAULT_MERGE_FULL_REVIEW_LINES,
            uncounted: Vec::new(),
            always_full: Vec::new(),
        }
    }
}

/// The default `merge_full_review_lines`.
pub(crate) const DEFAULT_MERGE_FULL_REVIEW_LINES: u32 = 30;

fn default_merge_full_review_lines() -> u32 {
    DEFAULT_MERGE_FULL_REVIEW_LINES
}

pub(crate) use crate::values::constants::DEFAULT_SPLIT_LINES;

fn default_split_lines() -> u32 {
    DEFAULT_SPLIT_LINES
}

/// A limit of zero would split every ticket.
fn at_least_one_split_line<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    use serde::de::Error;
    match u32::deserialize(deserializer)? {
        0 => Err(D::Error::custom("split_lines must be at least 1")),
        lines => Ok(lines),
    }
}

/// A limit of zero would reset the reviews on every resolution.
fn at_least_one_line<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    match u32::deserialize(deserializer)? {
        0 => Err(D::Error::custom(
            "merge_full_review_lines must be at least 1",
        )),
        lines => Ok(lines),
    }
}

/// `[repos."<owner>/<name>".docs]`: the files a job's brief names for it to
/// read, never their text (move.md section 9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Docs {
    /// Named to every job.
    #[serde(default)]
    pub(crate) always: Vec<String>,
    /// Named to a job of the step, by job kind: `build`, `fix`, `review` and
    /// so on.
    #[serde(default)]
    pub(crate) by_step: HashMap<JobKind, Vec<String>>,
    /// Named when the ticket carries the label.
    #[serde(default)]
    pub(crate) by_label: BTreeMap<String, Vec<String>>,
    /// Named to a fix, review or verify when the branch's diff touches a path
    /// under the key: a path prefix in which `*` matches one directory.
    #[serde(default)]
    pub(crate) by_path: BTreeMap<String, Vec<String>>,
    /// A line given after the list.
    #[serde(default)]
    pub(crate) rule: Option<String>,
}

impl Docs {
    /// Whether a job of `kind` is named the `by_path` lists: a fix, review
    /// or verify, which read a diff.
    pub(crate) fn reads_diff(kind: JobKind) -> bool {
        matches!(
            kind,
            JobKind::Fix | JobKind::Review | JobKind::Behaviour | JobKind::Verify
        )
    }

    /// The files named to a job of `kind` on a ticket with `labels` whose
    /// branch changes `changed`, each once, in order: `always`, the step's
    /// list, the lists of the labels the ticket carries, then, for a job
    /// [`Docs::reads_diff`] holds for, the lists of the paths `changed`
    /// touches.
    pub(crate) fn named(
        &self,
        kind: JobKind,
        labels: &[String],
        changed: &[String],
    ) -> Vec<String> {
        let by_label = self
            .by_label
            .iter()
            .filter(|(label, _)| labels.contains(label))
            .flat_map(|(_, files)| files);
        let by_path = self
            .by_path
            .iter()
            .filter(|(prefix, _)| {
                Docs::reads_diff(kind) && changed.iter().any(|path| under(prefix, path))
            })
            .flat_map(|(_, files)| files);
        let mut named: Vec<String> = Vec::new();
        for file in self
            .always
            .iter()
            .chain(self.by_step.get(&kind).into_iter().flatten())
            .chain(by_label)
            .chain(by_path)
        {
            if !named.contains(file) {
                named.push(file.clone());
            }
        }
        named
    }
}

/// Whether `path` is under the `by_path` key `prefix`: a path prefix in which
/// a `*` part matches one whole directory. The last part is a plain prefix:
/// `crates/*/tests/` covers `crates/a/tests/x.rs`, `Cargo.toml` covers only
/// the root's `Cargo.toml` and names that begin with it.
pub(super) fn under(prefix: &str, path: &str) -> bool {
    let mut rest = path;
    let mut parts = prefix.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return match part {
                // One directory: a file directly under the parent is no match.
                "*" => rest
                    .split_once('/')
                    .is_some_and(|(directory, _)| !directory.is_empty()),
                part => rest.starts_with(part),
            };
        }
        let Some((directory, after)) = rest.split_once('/') else {
            return false;
        };
        if part != "*" && part != directory {
            return false;
        }
        rest = after;
    }
    true
}

pub use crate::values::environment_hint::EnvironmentHint;

/// The default `ci_start_minutes`, and the window for a repo not in the config.
pub(crate) const DEFAULT_CI_START_MINUTES: u32 = 15;

/// How long a model job may run when `[jobs]` names no `job_timeout_secs`:
/// four hours.
pub(crate) const DEFAULT_JOB_TIMEOUT_SECS: u64 = 4 * 3600;

pub(super) fn default_job_timeout_secs() -> u64 {
    DEFAULT_JOB_TIMEOUT_SECS
}

/// A timeout of zero would fail every model job as soon as it starts.
pub(super) fn at_least_one_second<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("job_timeout_secs must be at least 1")),
        secs => Ok(secs),
    }
}

/// The default `[jobs] session_keep_days`.
pub(crate) const DEFAULT_SESSION_KEEP_DAYS: u64 = 60;

pub(super) fn default_session_keep_days() -> u64 {
    DEFAULT_SESSION_KEEP_DAYS
}

/// Zero days would let a harness delete a session at its next start.
pub(super) fn keep_days_at_least_one<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    use serde::de::Error;
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("session_keep_days must be at least 1")),
        days => Ok(days),
    }
}

fn default_ci_start_minutes() -> u32 {
    DEFAULT_CI_START_MINUTES
}

/// A window of zero would park every PR with no checks as soon as it is pushed.
fn at_least_one_minute<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    match u32::deserialize(deserializer)? {
        0 => Err(D::Error::custom("ci_start_minutes must be at least 1")),
        minutes => Ok(minutes),
    }
}

impl Repo {
    /// The repo's split check, when it sets `check_build` and `check_test`.
    pub(crate) fn check_split(&self) -> Option<crate::ports::job_runner::CheckSplit> {
        Some(crate::ports::job_runner::CheckSplit {
            build: self.check_build.clone()?,
            test: self.check_test.clone()?,
        })
    }

    /// The check as one line: `check`, or for a split check its two
    /// commands joined by `&&`. It keys the check's receipt and is what a
    /// reader is shown; a split check's runner runs the two apart.
    pub(crate) fn check_line(&self) -> String {
        match self.check_split() {
            Some(split) => split.line(),
            None => self.check.clone(),
        }
    }

    /// Refuses a repo that sets neither form of the check, both, or one
    /// half of a split check, or a half that does not name `{archive}`.
    pub(crate) fn check_form(&self) -> Result<(), String> {
        let set = !self.check.trim().is_empty();
        match (&self.check_build, &self.check_test) {
            (None, None) if set => Ok(()),
            (None, None) => {
                Err("sets no check: set `check`, or `check_build` and `check_test`".to_string())
            }
            (Some(_), Some(_)) if set => Err(
                "sets `check` and `check_build` with `check_test`: a split check sets only the two"
                    .to_string(),
            ),
            (Some(build), Some(test)) => {
                for (key, command) in [("check_build", build), ("check_test", test)] {
                    if !command.contains(crate::ports::job_runner::ARCHIVE) {
                        return Err(format!(
                            "`{key}` does not name {{archive}}, where the test binaries' archive is"
                        ));
                    }
                }
                Ok(())
            }
            (Some(_), None) => Err("sets `check_build` without `check_test`".to_string()),
            (None, Some(_)) => Err("sets `check_test` without `check_build`".to_string()),
        }
    }

    /// The table of a repo the config does not name: `main` its base
    /// branch, a check that fails, and every other key its default.
    #[allow(clippy::expect_used)] // a fixed table, parsed by a test
    pub(crate) fn unnamed() -> Repo {
        toml::from_str("base_branch = \"main\"\ncheck = \"false\"\n")
            .expect("a repo table with only its two needed keys parses")
    }

    /// How long a PR at the pushed head may wait with no check started on it.
    pub(crate) fn ci_start(&self) -> Duration {
        Duration::from_secs(60 * u64::from(self.ci_start_minutes))
    }

    /// Part names must identify exactly one report job and never a job itself.
    pub(crate) fn check_ci_test_parts(&self) -> Result<(), String> {
        let mut parts = std::collections::BTreeSet::new();
        for part in self.ci_test_jobs.iter().flat_map(|job| &job.parts) {
            if !parts.insert(part) {
                return Err(format!("ci_test_jobs part {part:?} is named twice"));
            }
            if self.ci_test_jobs.iter().any(|job| job.job == *part) {
                return Err(format!("ci_test_jobs part {part:?} is also a test job"));
            }
        }
        Ok(())
    }

    /// What `ci_verdict` needs beside it. Without `ci_test_jobs` no test
    /// job's report would be read and `yard/ci` could go green on nothing;
    /// without `second_review` nothing would hold a change to the files the
    /// verdict reads (`VERDICT_PATHS`).
    pub(crate) fn check_ci_verdict(&self) -> Result<(), String> {
        if self.ci_test_jobs.is_empty() {
            return Err("ci_verdict needs ci_test_jobs, at least one test job".to_string());
        }
        if self.second_review.is_none() {
            return Err(
                "ci_verdict needs a second_review section: it holds a change to the files \
                 that decide which tests run"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// The repo's verdict settings as the conductor reads them, or `None`
    /// when `ci_verdict` is unset.
    pub(crate) fn ci_verdict_gate(&self) -> Option<CiVerdictGate> {
        Some(CiVerdictGate {
            mode: self.ci_verdict?,
            test_jobs: self.ci_test_jobs.clone(),
        })
    }

    /// The repo's second review as the merge step reads it, or `None` when
    /// it sets none. A command names a file when its first word holds a
    /// `/`: `scripts/check --all` names `scripts/check`. Yard reads no
    /// further into a command (D-630-1, item 2).
    pub(crate) fn second_review_gate(&self) -> Option<SecondReviewGate> {
        let second = self.second_review.as_ref()?;
        // A workflow file defines the required checks: a change under it is
        // always a check change, listed or not (D-630-1, item 2 (a)).
        let mut check_paths = vec![WORKFLOW_PATH.to_string()];
        // The files that decide which tests run and how they are retried
        // are the verdict's inputs (ci-throughput.md section 1, "What a
        // lane cannot change").
        if self.ci_verdict.is_some() {
            check_paths.extend(VERDICT_PATHS.iter().map(|p| p.to_string()));
        }
        for path in &second.check_paths {
            if !check_paths.contains(path) {
                check_paths.push(path.clone());
            }
        }
        let commands = [
            Some(&self.check),
            self.check_build.as_ref(),
            self.check_test.as_ref(),
            self.check_tests.as_ref(),
            self.format.as_ref(),
            self.merge_check.as_ref(),
        ];
        for command in commands.into_iter().flatten() {
            let Some(first) = command.split_whitespace().next() else {
                continue;
            };
            let path = first.trim_start_matches("./");
            if first.contains('/')
                && !first.starts_with('/')
                && !check_paths.iter().any(|p| p == path)
            {
                check_paths.push(path.to_string());
            }
        }
        Some(SecondReviewGate {
            paths: second.paths.clone(),
            check_paths,
            role: second.role.clone(),
        })
    }

    /// The repo's measure of a merge resolution.
    pub(crate) fn merge_measure(&self) -> MergeMeasure {
        MergeMeasure {
            limit: self.merge_full_review_lines,
            uncounted: self.merge_uncounted.clone(),
            always_full: self.merge_always_full.clone(),
        }
    }

    /// [`Repo::ci_start`] at the default window, for a repo not in the config.
    pub(crate) fn default_ci_start() -> Duration {
        Duration::from_secs(60 * u64::from(DEFAULT_CI_START_MINUTES))
    }
}

#[allow(unused_imports)] // Keep the former pure hint-selection path.
pub(crate) use crate::values::environment_hint::environment_hints;

/// Whether any of `paths` is under one of `deep_paths`. A prefix matches
/// whole path components: `yard/src/store` covers `yard/src/store/mod.rs`,
/// not `yard/src/storefront.rs`.
pub(crate) fn touches_deep(deep_paths: &[String], paths: &[String]) -> bool {
    !paths_under(deep_paths, paths).is_empty()
}

/// The paths of `paths` under one of `prefixes`, in their order, matched as
/// [`touches_deep`] matches.
pub(crate) fn paths_under(prefixes: &[String], paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            prefixes.iter().any(|prefix| {
                let prefix = prefix.trim_end_matches('/');
                *path == prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .cloned()
        .collect()
}
