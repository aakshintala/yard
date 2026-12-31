//! `yard doctor`'s checks of a Mac home (identities.md section 3, "yardd's
//! host (a Mac)", "Checks").
//!
//! Holds: whether each launchd service is loaded and runs as its account,
//! the build the lane runner, the review runner and each worker run beside
//! `yardd`'s (role runners are `roles`'), and a role's tool that a Mac home
//! does not support. Every command run here only reads. What cannot be seen
//! is a "cannot check" note, never a pass.
//!
//! Edit it for: What doctor says of a Mac home's services and tools.

use std::path::{Path, PathBuf};

use super::Check;
use super::roles::{cannot, connect, daemon_build, runner_build};
use crate::config::{Config, role_tools};
use crate::worker::WorkerConfig;

/// Runs a program: its output, or why it failed.
pub(super) type Run<'a> = dyn Fn(&str, &[&str]) -> Result<String, String> + 'a;

/// What the checks ask of the host.
pub(super) struct Host<'a> {
    /// Answers `launchctl` and `ps`, as `sleep::run_command` does.
    pub run: &'a Run<'a>,
    /// An account's user ID.
    pub uid: &'a dyn Fn(&str) -> Option<u32>,
    /// The folder of launchd's daemon plists.
    pub daemons: PathBuf,
    /// The review worker's config, which names the review runner's socket.
    pub review_config: PathBuf,
}

/// Each service a Mac home runs, with the account it must run as.
fn services(config: &Config, daemons: &Path) -> Vec<(String, String)> {
    let mut services = vec![("dev.yard.yardd".to_string(), "yard".to_string())];
    let roles: Vec<(&String, &String)> = config
        .roles
        .iter()
        .flatten()
        .filter_map(|(name, role)| Some((name, role.account.as_ref()?)))
        .collect();
    for (name, account) in &roles {
        services.push((format!("dev.yard.role.{name}"), account.to_string()));
    }
    for (label, account) in [
        ("dev.yard.review-worker", "yard-review"),
        ("dev.yard.review-runner", "yard-review-run"),
        ("dev.yard.worker", "yard-worker"),
        ("dev.yard.runner", "yard-lane"),
        ("dev.yard.update", "root"),
    ] {
        services.push((label.to_string(), account.to_string()));
    }
    // A Fiber hub is there only where Fiber is used: its plist says so.
    let hubs = std::iter::once(("dev.yard.fiber-hub".to_string(), "yard-lane".to_string())).chain(
        roles
            .iter()
            .map(|(name, account)| (format!("dev.yard.fiber-hub.{name}"), account.to_string())),
    );
    services.extend(hubs.filter(|(label, _)| daemons.join(format!("{label}.plist")).exists()));
    services
}

/// The value of `key = value` among `launchctl print`'s own lines.
fn printed<'a>(out: &'a str, key: &str) -> Option<&'a str> {
    out.lines().find_map(|line| {
        line.strip_prefix('\t')?
            .strip_prefix(key)?
            .strip_prefix(" = ")
            .map(str::trim)
    })
}

/// Whether `label` is loaded and runs as `account`: the running process's
/// user when it runs, else the account launchd would start it as.
fn service(label: &str, account: &str, host: &Host<'_>) -> Check {
    let name = format!("service {label}");
    let out = match (host.run)("launchctl", &["print", &format!("system/{label}")]) {
        Ok(out) => out,
        Err(why) if why.contains("Could not find service") => {
            return Check::new(name, Err("not loaded".to_string()));
        }
        Err(why) => return cannot(name, why),
    };
    let Some(want) = (host.uid)(account) else {
        return Check::new(name, Err(format!("there is no account {account}")));
    };
    let runs_as = match printed(&out, "pid") {
        Some(pid) => (host.run)("ps", &["-o", "uid=", "-p", pid]).and_then(|uid| {
            uid.trim()
                .parse::<u32>()
                .map_err(|_| format!("ps gives no user for process {pid}"))
        }),
        // launchd names no user for a daemon that runs as root.
        None => {
            let user = printed(&out, "username").unwrap_or("root");
            (host.uid)(user).ok_or_else(|| format!("there is no account {user}"))
        }
    };
    match runs_as {
        Ok(uid) if uid == want => Check::new(name, Ok(())),
        Ok(uid) => Check::new(
            name,
            Err(format!("runs as user {uid}, not {account} ({want})")),
        ),
        Err(why) => cannot(name, why),
    }
}

fn compared(name: String, build: Result<&str, String>, daemon: &Result<String, String>) -> Check {
    match (build, daemon) {
        (Err(why), _) => cannot(name, why),
        (_, Err(why)) => cannot(name, format!("yardd build: {why}")),
        (Ok(build), Ok(daemon)) if build == daemon => Check {
            note: Some(format!("build {build}")),
            ..Check::new(name, Ok(()))
        },
        (Ok(build), Ok(daemon)) => Check::new(
            name,
            Err(format!("build {build} differs from yardd's {daemon}")),
        ),
    }
}

fn runner(name: &str, config: Result<PathBuf, String>, daemon: &Result<String, String>) -> Check {
    let build = config.and_then(|socket| {
        connect(&socket)
            .map_err(|error| error.to_string())
            .and_then(runner_build)
            .map_err(|error| format!("{}: {error}", socket.display()))
    });
    compared(
        name.to_string(),
        build.as_deref().map_err(Clone::clone),
        daemon,
    )
}

/// The build of each service that `roles` does not ask.
fn builds(
    config: &Config,
    worker: Option<&WorkerConfig>,
    status: &Result<serde_json::Value, String>,
    host: &Host<'_>,
) -> Vec<Check> {
    let daemon = daemon_build(&config.service.socket);
    let mut checks = vec![match &daemon {
        Ok(build) => Check {
            note: Some(format!("build {build}")),
            ..Check::new("yardd build", Ok(()))
        },
        Err(why) => cannot("yardd build".to_string(), why),
    }];
    let lane = worker
        .map(|worker| worker.runner.clone())
        .ok_or_else(|| "the worker's config cannot be read".to_string());
    checks.push(runner("lane runner build", lane, &daemon));
    let review = WorkerConfig::load(&host.review_config)
        .map(|worker| worker.runner)
        .map_err(|error| error.to_string());
    checks.push(runner("review runner build", review, &daemon));
    let hosts = match status {
        Ok(status) => status["hosts"]
            .as_array()
            .ok_or_else(|| "yardd's status names no hosts".to_string()),
        Err(why) => Err(why.clone()),
    };
    match hosts {
        Err(why) => checks.push(cannot("worker builds".to_string(), why)),
        Ok(hosts) => {
            for entry in hosts {
                let Some(name) = entry["name"].as_str().filter(|name| config.remote(name)) else {
                    continue;
                };
                let build = entry["worker"]["build"]
                    .as_str()
                    .ok_or_else(|| "yardd holds no build from this worker".to_string());
                let name = format!("worker build [hosts.{name}]");
                checks.push(compared(name, build, &daemon));
            }
        }
    }
    checks
}

/// A role's tool that cannot keep its login on a Mac home.
fn unsupported(config: &Config) -> Vec<Check> {
    let mut checks = Vec::new();
    for (name, role) in config.activating_roles() {
        for (tool, _) in role_tools::reached(config, role) {
            if harness::Driver::named(tool).is_some_and(|driver| !driver.mac_home_login_supported())
            {
                checks.push(Check::new(
                    format!("[roles.{name}] {tool} on a Mac home"),
                    Err(format!(
                        "{tool} is not supported there: choose another tool"
                    )),
                ));
            }
        }
    }
    checks
}

/// Every Mac home check this module makes.
pub(super) fn checks(
    config: &Config,
    worker: Option<&WorkerConfig>,
    status: &Result<serde_json::Value, String>,
    host: &Host<'_>,
) -> Vec<Check> {
    let mut checks: Vec<Check> = services(config, &host.daemons)
        .iter()
        .map(|(label, account)| service(label, account, host))
        .collect();
    checks.extend(builds(config, worker, status, host));
    checks.extend(unsupported(config));
    checks
}

#[cfg(test)]
mod tests;
