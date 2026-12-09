//! `yard slot take`, `yard slot free` and `yard cache clear` in yardd: a
//! lane's `yard slot run` takes one of its host's build slots and frees it,
//! and a role removes a repo's build cache on a host (repos.md section 3).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;

use super::Shared;
use super::gate::Need;
use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::job_runner::slots;
use crate::store::Store;
use crate::types::TicketId;

/// How long one `slot take` waits for a slot before it answers that it is
/// still held; `yard slot run` asks again.
pub const TAKE_WAIT: Duration = Duration::from_secs(30);

/// The marker between a job's key and a `slot run`'s own part in the key
/// its slot is held under.
const MARK: &str = ".slot.";

fn output(value: serde_json::Value, text: String) -> Output {
    Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

/// The repo of `lane`'s running job `job`; refused when `job` is not one.
fn running_job_repo(store: &Store, lane: TicketId, job: &str) -> Result<String, CliError> {
    let running = store
        .jobs(lane)?
        .into_iter()
        .any(|row| row.key == job && row.state.is_none());
    if !running {
        return Err(CliError::Service(format!(
            "{job} is not a running job of {lane}: a slot is taken for the lane's own job"
        )));
    }
    Ok(store.ticket(lane)?.repo)
}

/// `yard slot take`: take a slot on `lane`'s host for its job `job`,
/// waiting at most `bound`. The answer names the key to free it by, the
/// slot's number and what the caller fills its environment with; or, when
/// none came free in time, `held` and why.
pub fn take(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lane: TicketId,
    job: &str,
    bound: Duration,
) -> Result<Output, CliError> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let repo = running_job_repo(store, lane, job)?;
    let host = shared.host_of(lane, config);
    let key = format!("{job}{MARK}{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let need = Need::of(config, &repo, lane);
    match shared.slots(&host).take(&key, bound, &need) {
        Ok(slot) => {
            let settings = config.repos.get(&repo);
            let timeout = settings.map_or_else(
                || config.check_timeout(),
                |settings| config.repo_check_timeout(settings),
            );
            let value = json!({
                "key": key,
                "slot": slot,
                "repo": repo,
                "check_env": settings.map(|settings| config.repo_check_env(settings)),
                "job_build_dir": settings.map(|settings| settings.job_build_dir),
                "cache_max_gb": settings.and_then(|settings| settings.cache_max_gb),
                "timeout_secs": timeout.as_secs(),
            });
            Ok(output(value, format!("slot {slot} of {host}")))
        }
        Err(held) => Ok(output(
            json!({ "held": held.cause(), "why": held.to_string() }),
            format!("waiting for a build slot: {held}"),
        )),
    }
}

/// `yard slot free`: free the slot `key` holds, for `lane`'s own job.
pub fn free(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lane: TicketId,
    key: &str,
) -> Result<Output, CliError> {
    let Some((job, _)) = key.split_once(MARK) else {
        return Err(CliError::Service(format!("{key} is not a slot run's key")));
    };
    let owned = store.jobs(lane)?.into_iter().any(|row| row.key == job);
    if !owned {
        return Err(CliError::Service(format!(
            "{key} is not {lane}'s: a lane frees only its own slot"
        )));
    }
    shared.slots(&shared.host_of(lane, config)).free_key(key);
    Ok(output(json!({ "key": key }), format!("freed {key}")))
}

/// `yard cache clear`: remove `repo`'s whole `{cache}` on `host`, refused
/// while a build of the repo holds a slot there. A host that runs through a
/// worker is refused: its cache is on the worker's disk.
pub fn clear_cache(
    config: &Config,
    shared: &Shared,
    repo: &str,
    host: Option<&str>,
) -> Result<Output, CliError> {
    if !config.repos.contains_key(repo) {
        return Err(CliError::Service(format!(
            "{repo} is not a repo yard serves"
        )));
    }
    let host = host.unwrap_or(&config.service.host);
    if !config.hosts.contains_key(host) {
        return Err(CliError::Service(format!(
            "host {host} is not in yardd's [hosts]"
        )));
    }
    if config.remote(host) {
        return Err(CliError::Service(format!(
            "{host} runs through a worker: clear its cache on that host"
        )));
    }
    let cache = slots::cache_of(&config.worktrees, Path::new(repo));
    let removed = shared
        .slots(host)
        .while_no_build_of(repo, || match std::fs::remove_dir_all(&cache) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        })
        .map_err(|builds| {
            CliError::Service(format!(
                "{builds} build(s) of {repo} hold a slot on {host}: clear its cache when they end"
            ))
        })?
        .map_err(|error| CliError::Service(format!("removing {repo}'s cache: {error}")))?;
    let text = match removed {
        true => format!("cleared {repo}'s cache on {host}"),
        false => format!("{repo} has no cache on {host}"),
    };
    Ok(output(
        json!({ "repo": repo, "host": host, "removed": removed }),
        text,
    ))
}

/// Each slot directory under the caches in `worktrees`, as
/// `(<owner>/<name>, its directory name, its size in GB)`.
pub fn slot_dirs(worktrees: &Path) -> Vec<(String, String, f64)> {
    let read = |path: &Path| -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        entries.sort();
        entries
    };
    let mut dirs = Vec::new();
    for owner in read(&worktrees.join(".cache")) {
        for name in read(&owner) {
            for dir in read(&name) {
                let file = dir.file_name().map(|f| f.to_string_lossy().into_owned());
                if let Some(file) = file.filter(|file| file.starts_with("slot-") && dir.is_dir()) {
                    let repo = format!(
                        "{}/{}",
                        owner.file_name().unwrap_or_default().to_string_lossy(),
                        name.file_name().unwrap_or_default().to_string_lossy()
                    );
                    dirs.push((repo, file, slots::size_gb(&dir)));
                }
            }
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{store, ticket};

    fn config(worktrees: &Path) -> Config {
        let text = crate::config::testing::text("yard.db");
        let mut config = Config::parse(&text, Path::new("/tmp")).unwrap();
        config.worktrees = worktrees.to_path_buf();
        config
    }

    /// A lane with a running build job; returns its ticket and the job's key.
    fn lane(store: &Store, host: &str) -> (TicketId, String) {
        let id = ticket(store, "t", &[]).id;
        let run = store.start_run(id, host).unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        (id, job.key)
    }

    #[test]
    fn a_slot_run_waits_while_every_slot_is_held_and_takes_one_when_it_frees() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        shared.slots(&host).set_cap(1);
        let (id, job) = lane(&store, &host);
        let first = take(&config, &store, &shared, id, &job, Duration::ZERO).unwrap();
        assert_eq!(first.value["slot"], 1);
        let key = first.value["key"].as_str().unwrap().to_string();
        // Every slot is held: the second is told to wait, and holds none.
        let held = take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_millis(50),
        )
        .unwrap();
        assert_eq!(held.value["held"], "full");
        assert_eq!(shared.slots(&host).in_use(), 1);
        // A wait that the free ends takes the slot.
        let waited = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                shared.slots(&host).free_key(&key);
            });
            take(&config, &store, &shared, id, &job, Duration::from_secs(30)).unwrap()
        });
        assert_eq!(waited.value["slot"], 1);
    }

    #[test]
    fn a_lane_takes_and_frees_slots_for_its_own_running_job_only() {
        let config = config(Path::new("/tmp/yard-none"));
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let (id, job) = lane(&store, &host);
        let (other, other_job) = lane(&store, &host);
        assert!(take(&config, &store, &shared, id, &other_job, Duration::ZERO).is_err());
        let taken = take(&config, &store, &shared, other, &other_job, Duration::ZERO).unwrap();
        let key = taken.value["key"].as_str().unwrap();
        assert!(free(&config, &store, &shared, id, key).is_err());
        assert!(free(&config, &store, &shared, id, &job).is_err());
        assert_eq!(shared.slots(&host).in_use(), 1);
    }

    #[test]
    fn cache_clear_is_refused_while_a_build_of_the_repo_runs_and_removes_the_cache_after() {
        let root = std::env::temp_dir().join(format!("yard-cache-clear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::testing::remove_at_exit(&root);
        let config = config(&root);
        let (store, _) = store();
        let shared = Shared::new(1);
        let host = config.service.host.clone();
        let repo = "example/widgets";
        let cache = slots::cache_of(&root, Path::new(repo));
        std::fs::create_dir_all(cache.join("slot-1/target")).unwrap();
        let (id, job) = lane(&store, &host);
        let taken = take(&config, &store, &shared, id, &job, Duration::ZERO).unwrap();
        let refused = clear_cache(&config, &shared, repo, None).unwrap_err();
        assert!(refused.to_string().contains("hold a slot"), "{refused}");
        assert!(cache.exists());
        free(
            &config,
            &store,
            &shared,
            id,
            taken.value["key"].as_str().unwrap(),
        )
        .unwrap();
        clear_cache(&config, &shared, repo, None).unwrap();
        assert!(!cache.exists());
    }
}
