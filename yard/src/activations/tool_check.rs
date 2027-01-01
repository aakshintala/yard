//! The hold on a tool's roles until the activation check has passed the
//! installed version (`docs/design/harness.md`, "When a tool updates";
//! t-1821). On when `[jobs] activation_check` names the check.
//!
//! A role placed on another machine is checked there, by its own account's
//! runner: this module asks for an attempt and records how it ended.
//!
//! Edit for: when a version is checked, what holds a role, and how the
//! check's report is read.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::hold_alert::Hold;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::job_runner::{JobRunner, TargetTool};
use crate::store::{Store, StoreError, ToolAlertAudience, ToolCheck};
use crate::worker::protocol::TargetCheck;

/// A check still running after this is killed and counts as unavailable.
const TIMEOUT_SECS: u64 = 3600;
/// A `--version` still running after this is killed: it holds the tick.
const PROBE_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// How long a program whose `--version` hung is not asked again.
const PROBE_AGAIN_MS: i64 = 60_000;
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

/// The programs whose `--version` hung: when, and what was said.
static HUNG: Mutex<BTreeMap<PathBuf, (i64, String)>> = Mutex::new(BTreeMap::new());

fn running() -> MutexGuard<'static, BTreeMap<(PathBuf, String), Running>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    driver: String,
    #[serde(default)]
    version: Option<String>,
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

/// The installed versions read in one tick, with the file each was read
/// from, by tool.
pub(super) type Versions = HashMap<String, Result<(String, PathBuf), String>>;

/// Why the run `key` of `role` on `model` may not start yet, or `None` when its
/// tool lets it. A run placed on another machine is held by what that
/// machine's runner finds and checks in the role's account. For one on this host, starts
/// the check of a version that has no pass, when none of the tool's is
/// running.
pub(super) fn holds(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    (role, key): (&str, &str),
    model: &str,
    versions: &mut Versions,
) -> Result<Option<Hold>, StoreError> {
    let check = config.jobs.activation_check.as_deref();
    // A model no tool serves is refused by the start itself.
    let Some((tool, harness)) = config.harness_for(model) else {
        return Ok(None);
    };
    // `[]` turns the version hold off, not another machine's readiness.
    let off = check.is_some_and(<[String]>::is_empty);
    match jobs.target_tool(key, tool, &harness.program) {
        Ok(Some(target)) => {
            let ask = |version: &str, run: &str| {
                jobs.target_check(key, tool, &harness.program, version, run)
            };
            return target_holds(store, config, role, tool, &target, off, &ask);
        }
        Ok(None) => {}
        Err(error) => {
            return Ok(Some(Hold::new(
                Hold::port_error(&error, "runner"),
                format!("{tool} cannot be asked about: {error}"),
            )));
        }
    }
    local_holds(store, config, tool, &harness.program, versions)
        .map(|hold| hold.map(|why| Hold::new(why.clone(), why)))
}

/// The existing local preflight; its diagnostics and behaviour are unchanged.
fn local_holds(
    store: &Store,
    config: &Config,
    tool: &str,
    program: &str,
    versions: &mut Versions,
) -> Result<Option<String>, StoreError> {
    let check = config.jobs.activation_check.as_deref();
    let off = check.is_some_and(<[String]>::is_empty);
    if off {
        return Ok(None);
    }
    let installed = versions
        .entry(tool.to_string())
        .or_insert_with(|| installed(store, config, tool, program));
    let (version, program) = match installed {
        Ok((version, program)) => (version.clone(), program.clone()),
        Err(why) => {
            return Ok(Some(format!("the version of {tool} cannot be read: {why}")));
        }
    };
    let host = &config.service.host;
    let kept = store.tool_check(host, tool)?;
    if kept.passed.as_ref() == Some(&version) {
        return Ok(None);
    }
    let Some(check) = check else {
        return unchecked(store, config, host, tool, &kept, &version);
    };
    let Known { failed, tried, due } = known(store, kept, &version);
    let key = (config.jobs.state.clone(), tool.to_string());
    let mut running = running();
    if due && !running.contains_key(&key) {
        match spawn(check, tool, &program, &version, &config.jobs.state) {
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

/// What earlier checks said of one version, and whether another is due.
struct Known {
    failed: Option<(String, String)>,
    tried: Option<(String, String, i64)>,
    due: bool,
}

fn known(store: &Store, kept: ToolCheck, version: &str) -> Known {
    let failed = kept.failed.filter(|(failed, _)| failed == version);
    let tried = kept.tried.filter(|(tried, _, _)| tried == version);
    let due = tried.as_ref().is_none_or(|(_, _, at)| {
        let wait = match failed {
            Some(_) => RETRY_FAILED_MS,
            None => RETRY_UNAVAILABLE_MS,
        };
        store.now().0 - at >= wait
    });
    Known { failed, tried, due }
}

/// Tell the chief of each machine whose roles' shared sign-in is nearly a year
/// old, whether or not a role is due to start there.
pub(super) fn old_sign_ins(store: &Store, config: &Config) -> Result<(), StoreError> {
    let chief = config.chief().unwrap_or(&config.tickets.unknown_filer);
    for host in config.hosts.keys() {
        let used = |role: &&str| config.role(role).machines.contains_key(host);
        if config.role_names().iter().any(used) {
            store.warn_of_old_sign_in(host, chief)?;
        }
    }
    Ok(())
}

/// Why `target` does not let `role` run `tool`. Its pass is the one kept for
/// that machine, account and policy revision: a pass held anywhere else counts
/// for nothing. When a check of the version is due, `ask` asks the runner
/// there for the attempt, by a name that changes only once an attempt is
/// recorded: asked again after a lost link or a restart, the runner answers
/// for the same attempt and starts no other.
/// The key a placed role's check is stored under: a pass counts only on that
/// machine, for that account, under that policy.
pub(crate) fn machine_key(host: &str, account: &str, policy_digest: &str) -> String {
    format!("{host}/{account}/{policy_digest}")
}

fn target_holds(
    store: &Store,
    config: &Config,
    role: &str,
    tool: &str,
    target: &TargetTool,
    off: bool,
    ask: &dyn Fn(&str, &str) -> Result<TargetCheck, PortError>,
) -> Result<Option<Hold>, StoreError> {
    let TargetTool {
        host,
        account,
        policy_digest,
        report,
    } = target;
    let place = format!("for account {account} on {host}");
    if let Some(made) = &report.sign_in_made {
        store.saw_machine_sign_in(host, made)?;
    }
    if !report.found {
        return Ok(Some(Hold::new(
            format!("tool-missing:{tool}"),
            format!("{tool} is not installed {place}"),
        )));
    }
    if report.signed_in == Some(false) {
        return Ok(Some(Hold::new(
            format!("tool-signin:{tool}"),
            format!("{tool} is not logged in {place}"),
        )));
    }
    if report.login_unread {
        return Ok(Some(Hold::new(
            format!("tool-signin-unread:{tool}"),
            format!("whether {tool} is logged in cannot be checked {place}"),
        )));
    }
    if off {
        return Ok(None);
    }
    let Some(version) = &report.version else {
        return Ok(Some(Hold::new(
            format!("tool-version:{tool}"),
            format!("the version of {tool} cannot be read {place}"),
        )));
    };
    let key = machine_key(host, account, policy_digest);
    let kept = store.tool_check(&key, tool)?;
    if kept.passed.as_ref() == Some(version) {
        return Ok(None);
    }
    let last = kept.tried.as_ref().map_or(0, |(_, _, at)| *at);
    let mut known = known(store, kept, version);
    let mut running = false;
    if known.due {
        match ask(version, &format!("{policy_digest} {version} after {last}")) {
            Err(why) => {
                let cause = Hold::port_error(&why, "runner");
                return Ok(Some(Hold::new(
                    cause,
                    format!("{tool} {version} cannot be checked {place}: {why}"),
                )));
            }
            Ok(TargetCheck::Unset) => {
                store.tool_unset_alert(
                    &key,
                    tool,
                    version,
                    true,
                    &audience(config, role, false),
                )?;
                return Ok(Some(Hold::checking(
                    tool,
                    version,
                    format!(
                        "{tool} {version} has no activation check {place}: the administrator there must set activation_check under [role.target] in the role's runner config and restart the runner"
                    ),
                )));
            }
            Ok(TargetCheck::Running) => running = true,
            Ok(TargetCheck::Ended { failure, report }) => {
                match failure {
                    Some(why) => store.tool_not_passed(&key, tool, version, &why, false)?,
                    None => {
                        let report = report.as_deref();
                        record_report(store, config, &key, role, tool, version, report)?;
                    }
                }
                let kept = store.tool_check(&key, tool)?;
                if kept.passed.as_ref() == Some(version) {
                    return Ok(None);
                }
                known = self::known(store, kept, version);
            }
        }
    }
    Ok(Some(Hold::checking(
        tool,
        version,
        match (known.failed, known.tried) {
            (Some((_, why)), _) => {
                format!("{tool} {version} failed its activation check {place}: {why}")
            }
            (None, Some((_, why, _))) if !running => {
                format!("{tool} {version} is not checked {place}: {why}")
            }
            _ => format!("{tool} {version} is being checked {place}"),
        },
    )))
}

/// With no check set: the first version seen goes on unchecked, so that
/// gaining the hold stops no role, and any other version is held. The chief
/// is alerted either way.
fn unchecked(
    store: &Store,
    config: &Config,
    host: &str,
    tool: &str,
    kept: &ToolCheck,
    version: &str,
) -> Result<Option<String>, StoreError> {
    let first = match (&kept.passed, &kept.unchecked) {
        (None, None) => {
            store.tool_unchecked(host, tool, version)?;
            true
        }
        (_, seen) => seen.as_deref() == Some(version),
    };
    let roles = roles_for(config, tool);
    let audience = audience(config, &roles, false);
    store.tool_unset_alert(host, tool, version, !first, &audience)?;
    Ok((!first).then(|| {
        format!("{tool} {version} has no activation check: [jobs] activation_check is not set")
    }))
}

fn roles_for(config: &Config, tool: &str) -> String {
    let mut roles: Vec<_> = config
        .activating_roles()
        .into_iter()
        .filter(|(_, role)| {
            crate::config::role_tools::reached(config, role)
                .iter()
                .any(|(name, _)| *name == tool)
        })
        .map(|(name, _)| name)
        .collect();
    roles.sort_unstable();
    if roles.is_empty() {
        "none currently configured".to_string()
    } else {
        roles.join(", ")
    }
}

fn audience<'a>(config: &'a Config, roles: &'a str, sign_in: bool) -> ToolAlertAudience<'a> {
    ToolAlertAudience {
        chief: config.chief().unwrap_or(&config.tickets.unknown_filer),
        roles,
        sign_in,
    }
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
            let failure = match check.child.try_wait() {
                Ok(None) if !late => continue,
                Ok(None) => {
                    kill(&mut check.child);
                    Some("the check timed out")
                }
                Ok(Some(_)) => None,
                Err(_) => {
                    kill(&mut check.child);
                    Some("the check could not be observed")
                }
            };
            if let Some(check) = running.remove(&key) {
                ended.push((key.1, check, failure));
            }
        }
    }
    for (tool, check, failure) in ended {
        record(store, config, &tool, &check, failure)?;
    }
    Ok(())
}

fn record(
    store: &Store,
    config: &Config,
    tool: &str,
    check: &Running,
    failure: Option<&str>,
) -> Result<(), StoreError> {
    // A tool that updated while it was checked says nothing of either
    // version: the next start checks the new one.
    let Some((_, harness)) = config.harness.iter().find(|(name, _)| *name == tool) else {
        return Ok(());
    };
    let now = installed(store, config, tool, &harness.program);
    if now.map(|(version, _)| version).as_ref() != Ok(&check.version) {
        return Ok(());
    }
    if let Some(why) = failure {
        return store.tool_not_passed(&config.service.host, tool, &check.version, why, false);
    }
    let report = std::fs::read_to_string(&check.report).ok();
    record_report(
        store,
        config,
        &config.service.host,
        &roles_for(config, tool),
        tool,
        &check.version,
        report.as_deref(),
    )
}

/// The number in a `--version` line: the line's first word, or its second
/// when the first is the tool's own name (`fiber 1.2.0 (5cfc3f3)`). `None`
/// when the line has no such word (`fiber` alone).
fn version_number<'a>(version: &'a str, tool: &str) -> Option<&'a str> {
    let mut words = version.split_whitespace();
    match words.next()? {
        first if first == tool => words.next(),
        first => Some(first),
    }
}

/// Apply a completed check's report to its place, where `roles` use the tool. Callers must first verify
/// that the version checked is still installed on that place.
fn record_report(
    store: &Store,
    config: &Config,
    host: &str,
    roles: &str,
    tool: &str,
    version: &str,
    report: Option<&str>,
) -> Result<(), StoreError> {
    let report = report.and_then(|text| serde_json::from_str::<Report>(text).ok());
    let Some(report) = report else {
        return store.tool_not_passed(host, tool, version, "the check gave no report", false);
    };
    // A report of another tool or version says nothing of this one. A run
    // that reached no session reports no version, and passes nothing.
    let same = |said: &String| {
        version == said
            || version.split_whitespace().next() == Some(said.as_str())
            || version_number(version, tool) == Some(said.as_str())
    };
    let ran = report.version.as_ref();
    let other = report.driver != tool || ran.is_some_and(|said| !same(said));
    if other || (report.result == "passed" && ran.is_none()) {
        let why = format!(
            "the check reported {} {}, not this version",
            report.driver,
            ran.map_or("of no version", String::as_str)
        );
        return store.tool_not_passed(host, tool, version, &why, false);
    }
    let said = |step: &Step| format!("step {} {}: {}", step.step, step.name, step.detail);
    let failed: Vec<String> = report
        .steps
        .iter()
        .filter(|step| step.result == "failed")
        .map(said)
        .collect();
    let failed = failed.join("; ");
    let before = store.tool_check(host, tool)?.passed;
    // Only explicit sign-in failures are routed to the owner. A mixture of
    // failures or an ambiguous report remains the chief's to investigate.
    let failures: Vec<_> = report
        .steps
        .iter()
        .filter(|s| s.result == "failed")
        .collect();
    let sign_in = !failures.is_empty()
        && failures.iter().all(|step| {
            let detail = step.detail.to_ascii_lowercase();
            [
                "not logged in",
                "not signed in",
                "please log in",
                "please sign in",
                "login required",
                "sign-in required",
                "sign in required",
            ]
            .iter()
            .any(|text| detail.contains(text))
        });
    let audience = audience(config, roles, sign_in);
    let alert = |holds| match failed.is_empty() {
        true => Ok(()),
        false => store.tool_alert(
            host,
            tool,
            before.as_deref(),
            version,
            &failed,
            holds,
            &audience,
        ),
    };
    match report.result.as_str() {
        // The pass ends the earlier alerts, so this one is raised after it.
        "passed" => {
            store.tool_passed(host, tool, version)?;
            alert(false)
        }
        "failed" => {
            alert(true)?;
            store.tool_not_passed(host, tool, version, &failed, true)
        }
        other => {
            alert(false)?;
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

/// The version `program` reports and the file it is, looked up on the jobs'
/// `PATH` when bare.
fn installed(
    store: &Store,
    config: &Config,
    tool: &str,
    program: &str,
) -> Result<(String, PathBuf), String> {
    let file = match Path::new(program).components().count() > 1 {
        true => PathBuf::from(program),
        false => std::env::split_paths(&config.jobs.path)
            .map(|dir| dir.join(program))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{program} is not on [jobs] path"))?,
    };
    let now = store.now().0;
    let mut hung = HUNG.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, why)) = hung.get(&file)
        && now - at < PROBE_AGAIN_MS
    {
        return Err(why.clone());
    }
    let driver = harness::Driver::named(tool).unwrap_or(harness::Driver::Claude);
    let out = config.jobs.state.join("tool-check");
    std::fs::create_dir_all(&out).map_err(|error| error.to_string())?;
    let out = out.join(format!("{tool}.version"));
    match probe(driver, &file, &out)? {
        Some(version) if version.is_empty() => Err("--version printed nothing".to_string()),
        Some(version) => Ok((version, file)),
        None => {
            let why = format!("--version did not end in {} s", PROBE_LIMIT.as_secs());
            hung.insert(file, (now, why.clone()));
            Err(why)
        }
    }
}

/// The first line `file --version` prints, or `None` when it had to be
/// killed. It writes to `out`, so what it starts cannot keep a pipe open.
fn probe(driver: harness::Driver, file: &Path, out: &Path) -> Result<Option<String>, String> {
    let text = |error: std::io::Error| error.to_string();
    let mut command = Command::new(file);
    harness::env::clean(driver, &mut command);
    if driver == harness::Driver::Grok {
        command.arg("--no-auto-update");
    }
    let mut child = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(out).map_err(text)?)
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(text)?;
    let since = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(text)? {
            break status;
        }
        if since.elapsed() >= PROBE_LIMIT {
            kill(&mut child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err(format!("--version exited {status}"));
    }
    let said = std::fs::read_to_string(out).map_err(text)?;
    Ok(Some(said.lines().next().unwrap_or("").trim().to_string()))
}

/// Start `check` with the tool and the program it is to run added, its report
/// and log kept under `state`.
fn spawn(
    check: &[String],
    tool: &str,
    file: &Path,
    version: &str,
    state: &Path,
) -> Result<Running, String> {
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
        .arg("--program")
        .arg(file)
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

/// Make a running check reach its time limit on the next collection.
#[cfg(test)]
pub(super) fn expire(state: &Path, tool: &str) {
    let mut checks = running();
    let check = checks
        .get_mut(&(state.to_path_buf(), tool.to_string()))
        .unwrap();
    check.since = Instant::now() - Duration::from_secs(TIMEOUT_SECS);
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
