//! The live adapters a command runs a ticket with outside `yardd`: git, GitHub
//! and the job runner for a repo, built from the config, and the name a
//! `--direct` record carries.
//!
//! Edit it for: A new port the command line builds, or a change to how one is
//! built from the config.

use super::*;

/// The name records written with `--direct` carry: `direct:<uid>`.
pub(crate) fn direct_name() -> String {
    format!("direct:{}", crate::service::actor::own_uid())
}

/// The live adapters for a ticket in `repo`.
pub struct LivePorts {
    pub(crate) git: LiveGit,
    pub(crate) code_host: LiveGitHub,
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
    let jobs = live_job_runner(config, yard, repo);
    let repo = repo.and_then(|repo| config.repos.get(repo).cloned());
    let repo = repo.unwrap_or_else(crate::config::Repo::unnamed);
    let git = live_git(config, yard, &repo.base_branch);
    let github = live_github(config, &repo.base_branch, tokens)?;
    Ok(LivePorts {
        git,
        code_host: github,
        jobs,
    })
}

#[cfg(test)]
thread_local! {
    static RUNNER_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn runner_builds() -> u64 {
    RUNNER_BUILDS.with(std::cell::Cell::get)
}

/// The job runner of [`live_ports`] alone, which opens no store: what a pick
/// needs.
pub fn live_job_runner(config: &Config, yard: &Path, repo: Option<&str>) -> LiveJobRunner {
    #[cfg(test)]
    RUNNER_BUILDS.with(|n| n.set(n.get() + 1));
    // The base branch and check are the ticket's repo's; with no ticket, or
    // one in a repo the config does not name, nothing runs that reads them.
    let repo = repo.and_then(|repo| config.repos.get(repo).cloned());
    let repo = repo.unwrap_or_else(crate::config::Repo::unnamed);
    LiveJobRunner::new(live_jobs::LiveConfig {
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
        check: repo.check_line(),
        check_split: repo.check_split(),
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
        sender_uid: None,
        // The service host's; a pass on another host in this process sets
        // that host's (`LiveJobRunner::with_test_threads`).
        test_threads: crate::config::Host::test_threads_of(config, &config.service.host),
    })
}

/// How `yardd` reaches GitHub: with its Apps' keys, or, with no `[github]`,
/// not at all.
pub(crate) fn github_config(config: &Config, base_branch: &str) -> live_github::LiveConfig {
    let app = |app: &crate::config::App| AppConfig {
        app_id: app.app_id,
        key_path: app.key_file(),
    };
    let (api, agents, reviewer) = match &config.github {
        Some(github) => (
            github.api.clone(),
            TokenSource::Key(app(&github.agents)),
            app(github.posting()),
        ),
        None => (
            String::new(),
            TokenSource::NotConnected,
            AppConfig {
                app_id: 0,
                key_path: Err(crate::ports::github::NOT_CONNECTED.to_string()),
            },
        ),
    };
    live_github::LiveConfig {
        api,
        base_branch: base_branch.to_string(),
        agents,
        reviewer,
    }
}

/// The GitHub adapter with its Apps' keys, opening PRs against
/// `base_branch`. Calls are logged through a connection of their own to the
/// same database. Its tokens are kept in `tokens`.
pub(crate) fn live_github(
    config: &Config,
    base_branch: &str,
    tokens: &TokenCache,
) -> Result<LiveGitHub, StoreError> {
    let log = Store::open_configured(config, Arc::new(SystemClock))?;
    Ok(LiveGitHub::new(
        github_config(config, base_branch),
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

/// What the installation of each of yard's Apps on `repo` was granted, each
/// read now with the App's key.
pub(crate) fn installation_grants(
    config: &Config,
    repo: &str,
    tokens: &TokenCache,
) -> Result<crate::service::Grants, StoreError> {
    use crate::values::tokens::App;
    let github = live_github(config, "", tokens)?;
    let apps = config.github.iter().flat_map(|github| github.apps());
    Ok(apps
        .map(|(name, _)| {
            let app = match name {
                "reviewer" => App::Reviewer,
                _ => App::Agents,
            };
            let granted = github.installation_permissions(app, repo);
            (name.to_string(), granted.map_err(|error| error.to_string()))
        })
        .collect())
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
        equal: model.equal,
    };
    let steps = [
        (JobKind::Diagnose, &models.diagnose),
        (JobKind::Build, &models.build),
        (JobKind::Questions, &models.questions),
        (JobKind::Fix, &models.fix),
        (JobKind::Review, &models.review),
        (JobKind::Behaviour, &models.behaviour),
        (JobKind::Verify, &models.verify),
        // A plan job runs on the build list and a plan-verify on the
        // verify list, unless its node names another (models.md, section 1).
        (JobKind::Plan, &models.build),
        (JobKind::PlanVerify, &models.verify),
    ];
    let mut map = HashMap::new();
    for tier in Tier::ALL {
        for (kind, step) in steps {
            map.insert((kind, tier), step.get(tier).iter().map(model).collect());
        }
    }
    map
}
