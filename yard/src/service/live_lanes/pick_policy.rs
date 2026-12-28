//! Runner policies shared by picks of one repo under one config identity.
//! Host connections, refusals and lane tokens are applied by LiveLanes on
//! every pick, never kept here. Configs are weak keys so obsolete policies
//! disappear after their config is no longer in use.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use crate::cli::live_job_runner;
use crate::config::Config;
use crate::ports::job_runner::live::LiveJobRunner;

struct Policy {
    config: Weak<Config>,
    yard: PathBuf,
    repo: String,
    runner: LiveJobRunner,
}

static POLICIES: LazyLock<Mutex<Vec<Policy>>> = LazyLock::new(Mutex::default);

pub(super) fn runner(config: &Arc<Config>, yard: &Path, repo: &str) -> LiveJobRunner {
    // Serialize builds so concurrent picks share the first policy too.
    let mut policies = POLICIES.lock().unwrap_or_else(PoisonError::into_inner);
    policies.retain(|policy| policy.config.strong_count() != 0);
    let key = Arc::downgrade(config);
    if let Some(policy) = policies.iter().find(|policy| {
        Weak::ptr_eq(&policy.config, &key) && policy.yard == yard && policy.repo == repo
    }) {
        return policy.runner.clone();
    }
    let runner = live_job_runner(config, yard, Some(repo)).through_tool();
    policies.push(Policy {
        config: key,
        yard: yard.to_path_buf(),
        repo: repo.to_string(),
        runner: runner.clone(),
    });
    runner
}
