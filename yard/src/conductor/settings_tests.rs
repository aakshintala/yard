//! Every value the conductor reads of a repo's settings, pinned: for a repo
//! the config does not name, whose values are the fallbacks, and for one
//! that sets every key the conductor reads.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::briefs::Briefs;
use crate::conductor::pipeline_load::{PipelineSetting, RepoPipelines};
use crate::conductor::settings::Settings;
use crate::config::{
    CiVerdict, CiVerdictGate, CloseIssue, Config, Docs, EnvironmentHint, FixCancel, FlakePolicy,
    Fraction, Generated, MergeMeasure, PullRequests, SecondReviewGate, TestJob, glob::Glob,
};
use crate::ports::git::{Migrations, VersionFormat};
use crate::ports::github::{MergeMethod, TestPatterns};
use crate::subjects::{Subject, Subjects};

/// What the conductor reads for one repo.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Read {
    lease: Duration,
    deep_paths: Vec<String>,
    ci_start: Duration,
    required_checks: Vec<String>,
    main_checks: Vec<String>,
    waits: crate::config::Waits,
    environment_hints: Vec<EnvironmentHint>,
    docs: Docs,
    merge: MergeMeasure,
    quota: crate::config::Quota,
    models: crate::config::Models,
    receipt_days: u32,
    fix_cancel: FixCancel,
    merge_check: Option<String>,
    merge_method: MergeMethod,
    migrations: Option<Migrations>,
    generated: Vec<Generated>,
    merge_lock_lease: Duration,
    rerun_failed_checks: bool,
    pull_requests: PullRequests,
    pub(crate) check_timeout: Duration,
    pipelines: RepoPipelines,
    pr_template: crate::templates::PrTemplate,
    subjects: Subjects,
    pub(crate) briefs: Briefs,
    title_max: usize,
    dispatch_stop_after: u32,
    failed_test_pattern: Option<TestPatterns>,
    fix_first_pattern: Option<TestPatterns>,
    second_review: Option<SecondReviewGate>,
    overlap_wait: Duration,
    close_issue: CloseIssue,
    pub(crate) limits: crate::config::Limits,
    flake: FlakePolicy,
    file_flake_tickets: bool,
    merge_skip_repeat: bool,
    ci_verdict: Option<CiVerdictGate>,
}

/// What the conductor reads of `config` for a ticket in `repo`.
pub(crate) fn read(config: &Config, repo: &str) -> Read {
    let read = Settings::new(Arc::new(config.clone()), repo);
    Read {
        lease: read.lease(),
        deep_paths: read.deep_paths(),
        ci_start: read.ci_start(),
        required_checks: read.required_checks(),
        main_checks: read.main_checks(),
        waits: read.waits(),
        environment_hints: read.environment_hints(),
        docs: read.docs(),
        merge: read.merge(),
        quota: read.quota(),
        models: read.models(),
        receipt_days: read.receipt_days(),
        fix_cancel: read.fix_cancel(),
        merge_check: read.merge_check(),
        merge_method: read.merge_method(),
        migrations: read.migrations(),
        generated: read.generated(),
        merge_lock_lease: read.merge_lock_lease(),
        rerun_failed_checks: read.rerun_failed_checks(),
        pull_requests: read.pull_requests(),
        check_timeout: read.check_timeout(),
        pipelines: read.pipelines(),
        pr_template: read.pr_template(),
        subjects: read.subjects(),
        briefs: read.briefs(),
        title_max: read.title_max(),
        dispatch_stop_after: read.dispatch_stop_after(),
        failed_test_pattern: read.failed_test_pattern(),
        fix_first_pattern: read.fix_first_pattern(),
        second_review: read.second_review(),
        overlap_wait: read.overlap_wait(),
        close_issue: read.close_issue(),
        limits: read.limits(),
        flake: read.flake(),
        file_flake_tickets: read.file_flake_tickets(),
        merge_skip_repeat: read.merge_skip_repeat(),
        ci_verdict: read.ci_verdict(),
    }
}

fn example() -> Config {
    Config::parse(&crate::config::testing::full("yard.db"), Path::new("/yard")).unwrap()
}

fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(60 * minutes)
}

/// A repo the config does not name reads each key's fallback, the global
/// keys as the config sets them.
#[test]
fn a_repo_with_no_settings_reads_each_fallback() {
    let config = example();
    assert_eq!(
        read(&config, "example/unnamed"),
        Read {
            lease: Duration::from_secs(7200),
            deep_paths: Vec::new(),
            ci_start: minutes(u64::from(crate::config::DEFAULT_CI_START_MINUTES)),
            required_checks: Vec::new(),
            main_checks: Vec::new(),
            waits: config.waits,
            environment_hints: Vec::new(),
            docs: Docs::default(),
            merge: MergeMeasure {
                limit: 30,
                uncounted: Vec::new(),
                always_full: Vec::new(),
            },
            quota: config.quota.clone(),
            models: config.models.clone(),
            receipt_days: 0,
            fix_cancel: FixCancel {
                after_secs: 60,
                max_fraction: Fraction(0.5),
            },
            merge_check: None,
            merge_method: MergeMethod::Squash,
            migrations: None,
            generated: Vec::new(),
            merge_lock_lease: Duration::from_secs(60),
            rerun_failed_checks: true,
            pull_requests: PullRequests::default(),
            check_timeout: Duration::from_secs(1800),
            pipelines: RepoPipelines {
                loaded: config.pipelines.clone(),
                setting: None,
            },
            pr_template: config.templates.pr.clone(),
            subjects: Subjects::default(),
            briefs: Briefs::new(Path::new("/yard/briefs"), None),
            title_max: 80,
            dispatch_stop_after: config.dispatch_stop_after,
            failed_test_pattern: None,
            fix_first_pattern: None,
            second_review: None,
            overlap_wait: minutes(240),
            close_issue: CloseIssue::Always,
            limits: config.limits,
            flake: FlakePolicy::PassOnRerun,
            file_flake_tickets: true,
            merge_skip_repeat: false,
            ci_verdict: None,
        }
    );
}

/// A pipeline beside the built-in `default`, with no review node.
const LEAN: &str = r#"
[pipeline.lean]
unreviewed = true

[pipeline.lean.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "build"

[pipeline.lean.build]
type = "job"
brief = "build"
done = "check"

[pipeline.lean.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.lean.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.lean.publish]
type = "publish"
done = "wait_ci"

[pipeline.lean.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.lean.merge]
type = "merge"
"#;

/// The example repo with every key the conductor reads set.
pub(crate) fn every_key_text() -> String {
    let text = crate::config::testing::full("yard.db").replacen(
        "main_checks = [\"ci\"]\n",
        "main_checks = [\"ci\"]\n\
         merge_check = \"scripts/merge-check --all\"\n\
         merge_method = \"merge\"\n\
         migrations = { dir = \"db/migrations\", version = \"YYYYMMDDHHMM\" }\n\
         generated = [{ paths = \"web/*.snap\", regenerate = \"make snaps\" }]\n\
         check_timeout_secs = 900\n\
         failed_test_pattern = '^FAIL (.+)$'\n\
         fix_first_pattern = '^MISSED +(.+)$'\n\
         merge_always_full = [\"schema/*\"]\n\
         flake = \"fail\"\n\
         file_flake_tickets = false\n\
         merge_skip_repeat = true\n\
         ci_verdict = \"strict\"\n\
         ci_test_jobs = [{ job = \"test (linux)\", artifact = \"yard-junit-linux\" }]\n\
         rerun_failed_checks = false\n\
         close_issue = \"merged\"\n\
         receipt_days = 7\n\
         overlap_wait_minutes = 30\n\
         pipeline = \"lean\"\n\
         pr_title = \"feat: {title}\"\n\
         commit_message = \"PROJ-{issue}: {title}\"\n\
         briefs = \"own-briefs\"\n\
         fix_cancel_after_secs = 120\n\
         fix_cancel_max_fraction = 0.25\n",
        1,
    );
    // Distinct from the example's own values, so a read that ignored the
    // file would show.
    let text = text
        .replacen("alert_after_minutes = 30", "alert_after_minutes = 45", 1)
        .replacen("ci_minutes = 60", "ci_minutes = 90", 1)
        .replacen(
            "questions = { model = \"model-a\", family = \"family-a\" }",
            "questions = { model = \"model-a-small\", effort = \"low\", family = \"family-a\" }",
            1,
        );
    let text = format!(
        "dispatch_stop_after = 7\n{text}\n{LEAN}\n\
         [limits]\npass_errors = 4\nno_progress = 6\nmerge_refusals = 9\n\
         spend_factor = 12\nsaved_work_days = 45\ngit_timeout_secs = 900\n\
         github_timeout_secs = 50\n\n\
         [quota]\nbackoff_minutes = 77\nlimit_patterns = [\"usage cap\"]\n\n\
         [[repos.\"example/widgets\".environment_hints]]\n\
         pattern = \"No space left\"\nhint = \"the disk is full\"\n\n\
         [repos.\"example/widgets\".docs]\nalways = [\"README.md\"]\n\n\
         [repos.\"example/widgets\".pull_requests]\n\
         draft = true\nlabels = [\"yard\"]\ndraft_checks = [\"lint\"]\n\n\
         [repos.\"example/widgets\".second_review]\n\
         paths = [\"src/store\"]\nrole = \"surveyor\"\n"
    );
    text
}

pub(crate) fn every_key() -> Config {
    Config::parse(&every_key_text(), Path::new("/yard")).unwrap()
}

/// A repo that sets every key reads each as set.
#[test]
fn a_repo_with_every_key_set_reads_each_as_set() {
    let config = every_key();
    let read = read(&config, "example/widgets");
    // Gate paths are derived from the repo's commands: pinned by their own
    // tests in config, and here only by the role and paths.
    let second = read.second_review.clone().unwrap();
    assert_eq!(second.paths, ["src/store"]);
    assert_eq!(second.role, "surveyor");
    assert!(
        second
            .check_paths
            .contains(&"scripts/merge-check".to_string())
    );
    // Each non-default global, asserted as written and not as the fixture
    // loaded it.
    assert_eq!(read.waits.alert_after_minutes, 45);
    assert_eq!(read.waits.ci_minutes, 90);
    assert_eq!(read.quota.backoff_minutes, 77);
    assert_eq!(read.quota.limit_patterns, ["usage cap"]);
    assert_eq!(
        read.models.questions.get(crate::types::Tier::Normal)[0].model,
        "model-a-small"
    );
    assert_eq!(
        read.models.questions.get(crate::types::Tier::Normal)[0]
            .effort
            .as_deref(),
        Some("low")
    );
    assert_eq!(read.dispatch_stop_after, 7);
    assert_eq!(
        read.limits,
        crate::config::Limits {
            pass_errors: 4,
            no_progress: 6,
            merge_refusals: 9,
            spend_factor: 12,
            saved_work_days: 45,
            git_timeout_secs: 900,
            github_timeout_secs: 50,
        }
    );
    assert!(read.pipelines.loaded.pipelines.contains_key("lean"));
    assert_eq!(
        read,
        Read {
            lease: Duration::from_secs(7200),
            deep_paths: [
                "yard/src/conductor",
                "yard/src/store",
                "yard/src/service",
                "yard/src/ports"
            ]
            .map(String::from)
            .to_vec(),
            ci_start: minutes(15),
            required_checks: vec!["ci".to_string()],
            main_checks: vec!["ci".to_string()],
            waits: config.waits,
            environment_hints: vec![EnvironmentHint {
                pattern: "No space left".to_string(),
                hint: "the disk is full".to_string(),
            }],
            docs: Docs {
                always: vec!["README.md".to_string()],
                ..Docs::default()
            },
            merge: MergeMeasure {
                limit: 30,
                uncounted: vec![Glob::parse("Cargo.lock").unwrap()],
                always_full: vec![Glob::parse("schema/*").unwrap()],
            },
            quota: config.quota.clone(),
            models: config.models.clone(),
            receipt_days: 7,
            fix_cancel: FixCancel {
                after_secs: 120,
                max_fraction: Fraction(0.25),
            },
            merge_check: Some("scripts/merge-check --all".to_string()),
            merge_method: MergeMethod::Merge,
            migrations: Some(Migrations {
                dir: "db/migrations".to_string(),
                version: VersionFormat::Minute,
            }),
            generated: vec![Generated {
                paths: Glob::parse("web/*.snap").unwrap(),
                regenerate: "make snaps".to_string(),
            }],
            merge_lock_lease: Duration::from_secs(60),
            rerun_failed_checks: false,
            pull_requests: PullRequests {
                draft: true,
                labels: vec!["yard".to_string()],
                draft_checks: vec!["lint".to_string()],
            },
            check_timeout: Duration::from_secs(900),
            pipelines: RepoPipelines {
                loaded: config.pipelines.clone(),
                setting: Some(PipelineSetting::One("lean".to_string())),
            },
            pr_template: config.templates.pr.clone(),
            subjects: Subjects {
                pr_title: Subject::parse("feat: {title}").unwrap(),
                commit_message: Some(Subject::parse("PROJ-{issue}: {title}").unwrap()),
            },
            briefs: Briefs::new(
                Path::new("/yard/briefs"),
                Some(Path::new("/yard/own-briefs"))
            ),
            title_max: 80,
            dispatch_stop_after: config.dispatch_stop_after,
            failed_test_pattern: Some(TestPatterns::One("^FAIL (.+)$".to_string())),
            fix_first_pattern: Some(TestPatterns::One("^MISSED +(.+)$".to_string())),
            second_review: Some(second),
            overlap_wait: minutes(30),
            close_issue: CloseIssue::Merged,
            limits: config.limits,
            flake: FlakePolicy::Fail,
            file_flake_tickets: false,
            merge_skip_repeat: true,
            ci_verdict: Some(CiVerdictGate {
                mode: CiVerdict::Strict,
                test_jobs: vec![TestJob {
                    job: "test (linux)".to_string(),
                    artifact: "yard-junit-linux".to_string(),
                    parts: vec![],
                }],
            }),
        }
    );
}

/// A store in which the flywheel has lowered `limits.pass_errors` to 2 under `file`.
fn store_with_a_set_limit(file: &Config) -> crate::store::Store {
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1_000),
    ));
    let store = crate::store::Store::in_memory(clock).unwrap();
    crate::settings::set(
        file,
        &store,
        "limits.pass_errors",
        Some("2"),
        "flywheel",
        "fewer failed passes before a park",
    )
    .unwrap();
    store
}

/// What `--direct` reads: the config in force, resolved once.
fn direct(file: &Config, store: &crate::store::Store, repo: &str) -> Read {
    read(
        &crate::conductor::settings::in_force(file, store).unwrap(),
        repo,
    )
}

/// What yardd reads: the pass starts on the config in force, and a fresh
/// read during it resolves the live file and the store again.
fn yardd(file: &Config, store: &crate::store::Store, repo: &str) -> (Read, Read) {
    let live = crate::config::Live::loaded(file.clone(), toml::Table::new());
    let started = crate::conductor::settings::in_force(&live.get(), store).unwrap();
    let fresh = crate::service::pass::Fresh::new(Some(&live), store, started.clone());
    (read(&started, repo), read(&fresh.get(), repo))
}

#[test]
fn yardd_and_direct_read_the_same_values_for_the_same_config_and_store() {
    let repo = "example/widgets";
    let file = crate::conductor::settings::testing::config(repo);
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1_000),
    ));
    let bare = crate::store::Store::in_memory(clock).unwrap();
    let set = store_with_a_set_limit(&file);
    for store in [&bare, &set] {
        let (started, fresh) = yardd(&file, store, repo);
        assert_eq!(started, direct(&file, store, repo));
        assert_eq!(fresh, direct(&file, store, repo));
    }
}

#[test]
fn a_set_limit_is_seen_by_yardd_and_by_direct() {
    let repo = "example/widgets";
    let file = crate::conductor::settings::testing::config(repo);
    assert_ne!(file.limits.pass_errors, 2);
    let store = store_with_a_set_limit(&file);
    let (started, fresh) = yardd(&file, &store, repo);
    assert_eq!(started.limits.pass_errors, 2);
    assert_eq!(fresh.limits.pass_errors, 2);
    assert_eq!(direct(&file, &store, repo).limits.pass_errors, 2);
}
