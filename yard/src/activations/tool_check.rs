//! The hold on a tool's roles until the activation check has passed the
//! installed version (`docs/design/harness.md`, "When a tool updates";
//! t-1821). On when `[jobs] activation_check` names the check.
//!
//! Edit for: when a version is checked, what holds a role, and how the
//! check's report is read.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde::Deserialize;

use crate::config::Config;
use crate::store::{Activation, Store, StoreError};
use crate::types::Tier;

/// A check still running after this is killed and counts as unavailable.
const TIMEOUT_SECS: u64 = 3600;
/// How long after a check that could not say, and after one that failed,
/// the same version is checked again.
pub(super) const RETRY_UNAVAILABLE_MS: i64 = 30 * 60_000;
const RETRY_FAILED_MS: i64 = 6 * 60 * 60_000;

/// A check that is running.
struct Running {
    child: Child,
    version: String,
    report: PathBuf,
    since: Instant,
}

/// The running checks, one per tool, by the job state dir of this `yardd`.
static RUNNING: Mutex<BTreeMap<(PathBuf, String), Running>> = Mutex::new(BTreeMap::new());

fn running() -> MutexGuard<'static, BTreeMap<(PathBuf, String), Running>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Deserialize)]
struct Report {
    result: String,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    step: u32,
    name: String,
    required: bool,
    result: String,
    #[serde(default)]
    detail: String,
}

/// The installed versions read in one tick, by tool.
pub(super) type Versions = HashMap<String, Result<String, String>>;

/// Why `row` may not start yet, or `None` when its tool lets it. Starts the
/// check of a version that has no pass, when none of the tool's is running.
pub(super) fn holds(
    store: &Store,
    config: &Config,
    row: &Activation,
    versions: &mut Versions,
) -> Result<Option<String>, StoreError> {
    let Some(check) = &config.jobs.activation_check else {
        return Ok(None);
    };
    let tool = config
        .role(&row.role)
        .model
        .as_ref()
        .and_then(|step| step.get(Tier::Normal).first())
        .and_then(|entry| config.harness_for(&entry.model));
    // A role with no model or tool is refused by the start itself.
    let Some((tool, harness)) = tool else {
        return Ok(None);
    };
    let version = versions
        .entry(tool.to_string())
        .or_insert_with(|| installed(tool, &harness.program, &config.jobs.path));
    let version = match version {
        Ok(version) => version.clone(),
        Err(why) => {
            return Ok(Some(format!("the version of {tool} cannot be read: {why}")));
        }
    };
    let host = &config.service.host;
    let kept = store.tool_check(host, tool)?;
    if kept.passed.as_ref() == Some(&version) {
        return Ok(None);
    }
    let failed = kept.failed.filter(|(failed, _)| *failed == version);
    let tried = kept.tried.filter(|(tried, _, _)| *tried == version);
    let due = tried.as_ref().is_none_or(|(_, _, at)| {
        let wait = match failed {
            Some(_) => RETRY_FAILED_MS,
            None => RETRY_UNAVAILABLE_MS,
        };
        store.now().0 - at >= wait
    });
    let key = (config.jobs.state.clone(), tool.to_string());
    let mut running = running();
    if due && !running.contains_key(&key) {
        match spawn(check, tool, &version, &config.jobs.state) {
            Ok(check) => {
                running.insert(key.clone(), check);
            }
            Err(why) => {
                let why = format!("the check did not start: {why}");
                store.tool_not_passed(host, tool, &version, &why, false)?;
                if failed.is_none() {
                    return Ok(Some(format!("{tool} {version} is not checked: {why}")));
                }
            }
        }
    }
    Ok(Some(match (failed, tried) {
        (Some((_, why)), _) => format!("{tool} {version} failed its activation check: {why}"),
        _ if running.contains_key(&key) => format!("{tool} {version} is being checked"),
        (None, Some((_, why, _))) => format!("{tool} {version} is not checked: {why}"),
        (None, None) => format!("{tool} {version} waits for its activation check"),
    }))
}

/// Record every check of this `yardd` that has ended.
pub(super) fn collect(store: &Store, config: &Config) -> Result<(), StoreError> {
    let mut ended = Vec::new();
    {
        let mut running = running();
        let keys: Vec<_> = running
            .keys()
            .filter(|(state, _)| *state == config.jobs.state)
            .cloned()
            .collect();
        for key in keys {
            let Some(check) = running.get_mut(&key) else {
                continue;
            };
            let late = check.since.elapsed().as_secs() >= TIMEOUT_SECS;
            match check.child.try_wait() {
                Ok(None) if !late => continue,
                Ok(None) => kill(&mut check.child),
                Ok(Some(_)) | Err(_) => {}
            }
            if let Some(check) = running.remove(&key) {
                ended.push((key.1, check));
            }
        }
    }
    for (tool, check) in ended {
        record(store, config, &tool, &check)?;
    }
    Ok(())
}

fn record(store: &Store, config: &Config, tool: &str, check: &Running) -> Result<(), StoreError> {
    // A tool that updated while it was checked says nothing of either
    // version: the next start checks the new one.
    let Some((_, harness)) = config.harness.iter().find(|(name, _)| *name == tool) else {
        return Ok(());
    };
    if installed(tool, &harness.program, &config.jobs.path).as_ref() != Ok(&check.version) {
        return Ok(());
    }
    let host = &config.service.host;
    let version = &check.version;
    let report = std::fs::read_to_string(&check.report)
        .ok()
        .and_then(|text| serde_json::from_str::<Report>(&text).ok());
    let Some(report) = report else {
        return store.tool_not_passed(host, tool, version, "the check gave no report", false);
    };
    let said = |step: &Step| format!("step {} {}: {}", step.step, step.name, step.detail);
    let failed: Vec<String> = report
        .steps
        .iter()
        .filter(|step| step.result == "failed")
        .map(said)
        .collect();
    let holds = report.result == "failed";
    if !failed.is_empty() {
        let before = store.tool_check(host, tool)?.passed;
        store.tool_alert(tool, before.as_deref(), version, &failed.join("; "), holds)?;
    }
    match report.result.as_str() {
        "passed" => store.tool_passed(host, tool, version),
        "failed" => store.tool_not_passed(host, tool, version, &failed.join("; "), true),
        other => {
            let why = report
                .steps
                .iter()
                .find(|step| step.required && step.result != "passed")
                .map_or_else(
                    || other.to_string(),
                    |step| format!("{}, {}", step.result, said(step)),
                );
            store.tool_not_passed(host, tool, version, &why, false)
        }
    }
}

/// The version `program` reports, looked up on the jobs' `PATH` when bare.
fn installed(tool: &str, program: &str, path: &str) -> Result<String, String> {
    let file = match Path::new(program).components().count() > 1 {
        true => PathBuf::from(program),
        false => std::env::split_paths(path)
            .map(|dir| dir.join(program))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{program} is not on [jobs] path"))?,
    };
    let driver = harness::Driver::named(tool).unwrap_or(harness::Driver::Claude);
    let version = harness::version(driver, &file.to_string_lossy())?;
    match version.is_empty() {
        true => Err("--version printed nothing".to_string()),
        false => Ok(version),
    }
}

/// Start `check` with `tool` as its last argument, its report and log kept
/// under `state`.
fn spawn(check: &[String], tool: &str, version: &str, state: &Path) -> Result<Running, String> {
    let (program, args) = check
        .split_first()
        .ok_or_else(|| "[jobs] activation_check is empty".to_string())?;
    let dir = state.join("tool-check");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let report = dir.join(format!("{tool}.json"));
    let create = |path: &Path| std::fs::File::create(path).map_err(|error| error.to_string());
    let child = Command::new(program)
        .args(args)
        .arg(tool)
        .stdin(Stdio::null())
        .stdout(create(&report)?)
        .stderr(create(&dir.join(format!("{tool}.log")))?)
        .process_group(0)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(Running {
        child,
        version: version.to_string(),
        report,
        since: Instant::now(),
    })
}

/// Stop the check and what it started: it leads its own process group.
fn kill(child: &mut Child) {
    // SAFETY: signals only the group this unreaped child leads.
    unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
    let _ = child.wait();
}

/// Wait for the checks of `state` to exit, so a test's next tick reads them.
#[cfg(test)]
pub(super) fn settle(state: &Path) {
    for ((dir, _), check) in running().iter_mut() {
        if dir == state {
            check.child.wait().unwrap();
        }
    }
}
