//! The live adapters a command runs a ticket with outside `yardd`: git, GitHub
//! and the job runner for a repo, built from the config, and the name a
//! `--direct` record carries.
//!
//! Edit it for: A new port the command line builds, or a change to how one is
//! built from the config.

use super::*;

/// The name records written with `--direct` carry: `direct:<uid>`.
pub fn direct_name() -> String {
    format!("direct:{}", crate::service::actor::own_uid())
}

/// The live adapters for a ticket in `repo`.
pub struct LivePorts {
    pub git: LiveGit,
    pub github: LiveGitHub,
    pub jobs: LiveJobRunner,
}

/// The git adapter as `yardd` wires it, with `base_branch` as main. It opens
/// no store, so a process beside a running `yardd` may build it.
pub fn live_git(config: &Config, yard: &Path, base_branch: &str) -> LiveGit {
    let mut git = LiveGit::new(&config.clones, &config.worktrees);
    git.main = base_branch.to_string();
    git.credential_config = config.source.clone();
    git.credential_socket = true;
    git.yard = Some(crate::ports::git::live::cli_binary(yard));
    git
}

/// Wire the live adapters from the config for a ticket in `repo`, with
/// `yard` as the binary the job runner starts supervisors with. GitHub calls
/// are logged through a connection of their own, and use the tokens in
/// `tokens`, which a long-lived caller passes on every call.
pub fn live_ports(
    config: &Config,
    yard: &Path,
    repo: Option<&str>,
    tokens: &TokenCache,
) -> Result<LivePorts, StoreError> {
    // The base branch and check are the ticket's repo's; with no ticket, or
    // one in a repo the config does not name, nothing runs that reads them.
    let repo = repo.and_then(|repo| config.repos.get(repo).cloned());
    let repo = repo.unwrap_or_else(|| crate::config::Repo {
        merge_check: None,
        merge_method: Default::default(),
        migrations: None,
        generated: Vec::new(),
        base_branch: "main".to_string(),
        check: "false".to_string(),
        check_tests: None,
        format: None,
        check_timeout_secs: None,
        base_timeout_secs: None,
        check_env: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        deep_paths: Vec::new(),
        ci_start_minutes: crate::config::DEFAULT_CI_START_MINUTES,
        required_checks: Vec::new(),
        main_checks: Vec::new(),
        environment_hints: Vec::new(),
        docs: Default::default(),
        merge_full_review_lines: crate::config::DEFAULT_MERGE_FULL_REVIEW_LINES,
        split_lines: crate::config::DEFAULT_SPLIT_LINES,
        merge_uncounted: Vec::new(),
        merge_always_full: Vec::new(),
        labels: Vec::new(),
        ci_labels: Vec::new(),
        only_label: None,
        team_logins: Vec::new(),
        sighting_logins: Vec::new(),
        quiet_close: None,
        milestones: Vec::new(),
        import: crate::config::Import::default(),
        export: crate::config::Export::default(),
        release_hold: None,
        red_main_holds_merges: true,
        close_issue: Default::default(),
        rerun_failed_checks: true,
        pull_requests: Default::default(),
        second_review: None,
        flake: Default::default(),
        file_flake_tickets: true,
        ci_verdict: None,
        ci_test_jobs: Vec::new(),
        lanes: None,
        builds: None,
        build_mem_gb: 0,
        build_free_gb: 0,
        receipt_days: 3,
        overlap_wait_minutes: 240,
        pipeline: None,
        ticket_template: None,
        pr_template: None,
        pr_title: None,
        commit_message: None,
        briefs: None,
        job_build_dir: crate::config::JobBuildDir::Slot,
        cache_max_gb: None,
        park_clean: None,
        park_clean_after: Default::default(),
        fix_cancel_after_secs: 60,
        fix_cancel_max_fraction: crate::config::Fraction(0.5),
        host_for_label: Default::default(),
    });
    let git = live_git(config, yard, &repo.base_branch);
    let github = live_github(config, &repo.base_branch, tokens)?;
    let jobs = LiveJobRunner::new(live_jobs::LiveConfig {
        builds: None,
        yard: yard.to_path_buf(),
        path: config.jobs.path.clone().into(),
        state: config.jobs.state.clone(),
        briefs: crate::briefs::Briefs::new(&config.jobs.briefs, repo.briefs.as_deref()),
        models: models(&config.models),
        base_branch: repo.base_branch.clone(),
        clones: config.clones.clone(),
        worktrees: config.worktrees.clone(),
        check_env: config.repo_check_env(&repo),
        check: repo.check.clone(),
        check_tests: repo.check_tests.clone(),
        format: repo.format.clone(),
        check_tmp: config.jobs.check_tmp.clone(),
        check_timeout: config.repo_check_timeout(&repo),
        base_timeout: config.repo_base_timeout(&repo),
        failed_test_pattern: repo.failed_test_pattern.clone(),
        passed_test_pattern: repo.passed_test_pattern.clone(),
        cache_max_gb: repo.cache_max_gb,
        measure_build: repo.job_build_dir != crate::config::JobBuildDir::Worktree,
        running_test_pattern: repo.running_test_pattern.clone(),
        test_report: repo.test_report.clone(),
        job_timeout: Some(config.job_timeout()),
        session_keep_days: config.jobs.session_keep_days,
        lease: None,
        harness: live_jobs::Harnesses {
            table: config.harness.clone(),
            idle_secs: config.jobs.idle_secs,
            tool_idle_secs: config.jobs.tool_idle_secs,
            refuse: Vec::new(),
            session_log: config.session_log.rules(),
        },
        credential_config: config.source.clone(),
        url: None,
        token: None,
        api_url: Some(config.job_api_url()),
        // yardd runs these jobs itself, as their own user: a one-user host.
        own_uid_sends: true,
        send_dir: None,
        // The service host's; a pass on another host in this process sets
        // that host's (`LiveJobRunner::with_test_threads`).
        test_threads: crate::config::Host::test_threads_of(config, &config.service.host),
    });
    Ok(LivePorts { git, github, jobs })
}

/// The GitHub adapter with both App keys, opening PRs against
/// `base_branch`. Calls are logged through a connection of their own to the
/// same database. Its tokens are kept in `tokens`.
pub fn live_github(
    config: &Config,
    base_branch: &str,
    tokens: &TokenCache,
) -> Result<LiveGitHub, StoreError> {
    let log = Store::open_configured(config, Arc::new(SystemClock))?;
    let app = |app: &crate::config::App| AppConfig {
        app_id: app.app_id,
        key_path: app.key_file(),
    };
    Ok(LiveGitHub::new(
        live_github::LiveConfig {
            api: config.github.api.clone(),
            base_branch: base_branch.to_string(),
            agents: TokenSource::Key(app(&config.github.agents)),
            reviewer: app(&config.github.reviewer),
        },
        Arc::new(SystemClock),
        Box::new(move |call| log.record_github_call(call)),
    )
    .with_cache(tokens.clone())
    .with_failed_test_patterns(
        config
            .repos
            .iter()
            .filter_map(|(name, repo)| {
                let patterns = repo.failed_test_pattern.as_ref()?;
                Some((name.clone(), patterns.compile().ok()?))
            })
            .collect(),
    ))
}

/// The list of each model job kind at each ticket tier.
pub(crate) fn models(
    models: &crate::config::Models,
) -> HashMap<(JobKind, Tier), Vec<live_jobs::Model>> {
    let model = |model: &crate::config::Model| live_jobs::Model {
        model: model.model.clone(),
        effort: model.effort.clone(),
        family: model.family.clone(),
        provider: model.provider(),
        quota_key: model.quota_key.clone(),
        harness: model.harness.clone(),
    };
    let steps = [
        (JobKind::Diagnose, &models.diagnose),
        (JobKind::Build, &models.build),
        (JobKind::Questions, &models.questions),
        (JobKind::Fix, &models.fix),
        (JobKind::Review, &models.review),
        (JobKind::Behaviour, &models.behaviour),
        (JobKind::Verify, &models.verify),
        (JobKind::Summarise, models.summarise()),
    ];
    let mut map = HashMap::new();
    for tier in Tier::ALL {
        for (kind, step) in steps {
            map.insert((kind, tier), step.get(tier).iter().map(model).collect());
        }
    }
    map
}
