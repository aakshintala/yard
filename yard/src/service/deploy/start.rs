//! `yard deploy start`, `status` and `stop` (docs/design/worker.md, section
//! 9a). Each only reads or writes the record of the deploy: [`super::Engine`]
//! runs it.
//!
//! Holds: what `start` refuses, what `status` says, and `stop` with its
//! post.
//!
//! Edit it for: What one of these commands refuses or answers.

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::ports::github::GitHub;
use crate::service::deploy_pick::{Pick, full_hash, pick, repo_of};
use crate::service::{Lanes, Shared};
use crate::store::{Deploy, DeployEnding, DeployStep, DeployStop, OWNER, Store, format_stamp};

use super::run::{apply_all, back_by, drained_by, not_back, others, running_jobs};

/// What a deploy does not install, so a hand step does when one differs: the
/// units, the plists, and the helper with the installer that writes its
/// config.
const BY_HAND: [&str; 4] = [
    "yard/deploy/systemd",
    "yard/deploy/launchd",
    "yard/deploy/yard-update.py",
    "yard/deploy/install-update-helper.sh",
];

/// What `yard deploy start` was given.
pub struct Start<'a> {
    /// The commit named, if one was.
    pub sha: Option<&'a str>,
    /// The hosts to leave out.
    pub without: &'a [String],
    /// Whether the hand step for changed units is done.
    pub units_by_hand: bool,
}

fn refused(why: impl std::fmt::Display) -> CliError {
    CliError::Service(format!("deploy start: {why}"))
}

fn output(value: serde_json::Value, text: String) -> Output {
    Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

fn runs_already(deploy: &Deploy) -> CliError {
    refused(format!(
        "{} already runs, of {}: `yard deploy status` shows it",
        deploy.name(),
        deploy.commit
    ))
}

/// Record a deploy at its first step, or refuse it with nothing recorded.
/// The new build's `config check` needs the build, so it is made at the end
/// of the fetch.
pub fn start(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lanes: &dyn Lanes,
    asked: &Start,
) -> Result<Output, CliError> {
    if let Some(deploy) = store.deploy()? {
        return Err(runs_already(&deploy));
    }
    if let Some(trace) = store.review_worker_traces()? {
        return Err(refused(format!(
            "deploys do not cover the review worker yet, and this yardd has one ({trace}): \
             use the hand steps of deploy/INSTALL.md, Upgrade"
        )));
    }
    check_hosts(config, shared, asked.without)?;
    if let Some(sha) = asked.sha {
        full_hash(sha).map_err(refused)?;
    }
    let repo = repo_of(config, None).map_err(|_| {
        refused(
            "yardd serves more than one repo, and a deploy cannot tell which is yard's: use the \
             hand steps of deploy/INSTALL.md, Upgrade",
        )
    })?;
    let running = shared.helpers.build();
    let (_, github) = lanes.move_ports(&repo)?;
    let (sha, rollback_from) = picked(&*github, &repo, asked.sha, running.as_deref())?;
    if running
        .as_deref()
        .is_some_and(|build| sha.starts_with(build))
    {
        return Err(refused(format!("yardd already runs {sha}")));
    }
    if !asked.units_by_hand {
        check_units(lanes, &repo, running.as_deref(), &sha)?;
    }
    let hosts: Vec<String> = config.hosts.keys().cloned().collect();
    let Some(deploy) = store.begin_deploy_without(&sha, &hosts, asked.without)? else {
        return Err(match store.deploy()? {
            Some(deploy) => runs_already(&deploy),
            None => refused("another deploy ran meanwhile: try again"),
        });
    };
    let mut text = format!(
        "{} started, of {sha}\n`yard deploy status` shows its steps",
        deploy.name()
    );
    if let Some(from) = &rollback_from {
        text.push_str(&format!("\nthis commit is older than the running {from}"));
    }
    let value = json!({
        "deploy": deploy.name(), "sha": sha, "without": deploy.without,
        "rollback_from": rollback_from,
    });
    Ok(output(value, text))
}

/// Refuse a host left out that no deploy could leave out, and a host of the
/// deploy whose worker is not connected.
fn check_hosts(config: &Config, shared: &Shared, without: &[String]) -> Result<(), CliError> {
    let own = &config.service.host;
    for host in without {
        if !config.hosts.contains_key(host) {
            return Err(refused(format!("{host} is not in yardd's [hosts]")));
        }
        if host == own {
            return Err(refused(format!(
                "{host} is yardd's own host, which no deploy can leave out"
            )));
        }
        if !config.remote(host) {
            return Err(refused(format!("{host} runs no worker to leave out")));
        }
    }
    let (_, down) = crate::service::daemon::workers_up(config, shared);
    if let Some(host) = down.iter().find(|host| !without.contains(host)) {
        return Err(refused(format!(
            "the worker on {host} is not connected: `--without {host}` leaves it out"
        )));
    }
    Ok(())
}

/// The commit to deploy, by the rules of `yard deploy pick`, and the running
/// build when that is a newer one.
fn picked(
    github: &dyn GitHub,
    repo: &str,
    sha: Option<&str>,
    running: Option<&str>,
) -> Result<(String, Option<String>), CliError> {
    match pick(github, repo, sha, running).map_err(refused)? {
        Pick::Picked { sha, rollback_from } => Ok((sha, rollback_from)),
        Pick::Refused { reason, last_green } => Err(refused(match last_green {
            Some(green) => format!("{reason}; the last green commit is {green}"),
            None => reason,
        })),
    }
}

/// Refuse a commit that changes what a deploy does not install. Every
/// connected worker is of yardd's build, so one comparison is every host's.
fn check_units(
    lanes: &dyn Lanes,
    repo: &str,
    running: Option<&str>,
    sha: &str,
) -> Result<(), CliError> {
    let then = "do the hand step in deploy/INSTALL.md, Upgrade, on each host, then add \
                `--units-by-hand`";
    let Some(running) = running else {
        return Err(refused(format!(
            "yardd's build names no commit, so its units cannot be compared: {then}"
        )));
    };
    let differ = lanes.paths_between(repo, running, sha, &BY_HAND)?;
    if differ.is_empty() {
        return Ok(());
    }
    Err(refused(format!(
        "a deploy does not install these, and they differ from the running build: {}. {then}",
        differ.join(", ")
    )))
}

/// The build `host` is on, as far as yardd knows.
fn build_of(config: &Config, shared: &Shared, host: &str) -> String {
    let own = shared.helpers.build().unwrap_or("unknown".to_string());
    if host == config.service.host || !config.remote(host) {
        return own;
    }
    if shared.workers.get(host).is_some() {
        return own;
    }
    // One refused for its build says which it is, and is not connected.
    match shared.workers.sent(host) {
        Some(sent) if sent.refused.is_some() => format!(
            "{}, refused",
            sent.build.unwrap_or_else(|| "unknown".to_string())
        ),
        _ => "not connected".to_string(),
    }
}

/// `yard deploy status`.
pub fn status(
    config: &Config,
    store: &Store,
    shared: &Shared,
    clock: &dyn Clock,
) -> Result<Output, CliError> {
    let hosts: serde_json::Map<String, serde_json::Value> = config
        .hosts
        .keys()
        .map(|host| (host.clone(), json!(build_of(config, shared, host))))
        .collect();
    let Some((deploy, outcome)) = store.newest_deploy()? else {
        let value = json!({"deploy": null, "hosts": hosts});
        return Ok(output(
            value,
            with_hosts("no deploy yet".to_string(), &hosts),
        ));
    };
    let waits = match outcome {
        Some(_) => Vec::new(),
        None => waits_on(config, store, shared, clock, &deploy)?,
    };
    let state = match &outcome {
        Some(outcome) => format!("ended: {outcome}"),
        None => format!("step {}", deploy.step.as_str()),
    };
    let mut text = format!("{} of {}: {state}", deploy.name(), deploy.commit);
    for wait in &waits {
        text.push_str(&format!("\nwaits on {wait}"));
    }
    if !deploy.without.is_empty() {
        text.push_str(&format!("\nleft out: {}", deploy.without.join(", ")));
    }
    let value = json!({
        "deploy": deploy.name(), "sha": deploy.commit, "outcome": outcome,
        "step": deploy.step.as_str(), "waits_on": waits, "without": deploy.without,
        "started_at": deploy.started_at, "hosts": hosts,
    });
    Ok(output(value, with_hosts(text, &hosts)))
}

fn with_hosts(mut text: String, hosts: &serde_json::Map<String, serde_json::Value>) -> String {
    for (host, build) in hosts {
        text.push_str(&format!(
            "\n{host}: build {}",
            build.as_str().unwrap_or_default()
        ));
    }
    text
}

/// What the deploy that runs waits on, each in words.
fn waits_on(
    config: &Config,
    store: &Store,
    shared: &Shared,
    clock: &dyn Clock,
    deploy: &Deploy,
) -> Result<Vec<String>, CliError> {
    if deploy.confirmed_at.is_some() || deploy.step == DeployStep::Caps {
        return Ok(vec!["the caps to go back: the build is kept".to_string()]);
    }
    let until = |at: crate::types::Timestamp| {
        let left = at.0.saturating_sub(clock.now().0).max(0) / 60_000;
        format!("until {} ({left} minutes left)", format_stamp(at))
    };
    let answer = || match shared.helpers.own_answer() {
        Ok(last) => format!(
            "the update helper on yardd's host, whose last result is `{}` for {}",
            last.outcome,
            last.id.as_deref().unwrap_or("no request")
        ),
        Err(error) => format!("the update helper on yardd's host: no result to read ({error})"),
    };
    let mut waits = match (deploy.step, deploy.ending) {
        (DeployStep::Fetch, _) => {
            let mut hosts = vec![config.service.host.clone()];
            hosts.extend(others(config, deploy));
            vec![format!("the build's download on {}", hosts.join(", "))]
        }
        (DeployStep::Drain, _) => {
            let limit = until(drained_by(config, deploy));
            running_jobs(store, config, shared, deploy)?
                .iter()
                .map(|(host, job)| format!("{} of {} on {host}, {limit}", job.key, job.ticket))
                .collect()
        }
        (DeployStep::Workers, None) => {
            let limit = until(back_by(deploy));
            not_back(config, shared, deploy)
                .iter()
                .map(|host| format!("{host} to come back on the new build, {limit}"))
                .collect()
        }
        (DeployStep::Workers, Some(DeployEnding::Undo)) => {
            vec![format!("the undo on every host: {}", answer())]
        }
        _ => vec![answer()],
    };
    if deploy.told_at.is_some() {
        waits.push("`yard deploy stop`: yardd cannot end this deploy by itself".to_string());
    }
    Ok(waits)
}

/// `yard deploy stop` by `caller`. The chief hears of it unless they are the
/// caller.
pub fn stop(
    config: &Config,
    store: &Store,
    shared: &Shared,
    caller: &str,
) -> Result<Output, CliError> {
    let to = config.chief().unwrap_or(OWNER);
    // An unconfirmed deploy's end revokes tokens, so the links held on them
    // close with it.
    let stop = shared.workers.revoking(|| {
        store.atomically(|| {
            let stop = store.stop_deploy()?;
            if let DeployStop::Stopped(deploy) = &stop
                && caller != to
            {
                let body = format!(
                    "{} was stopped by {caller}\n\n\
                     The old caps are back, and work goes on.\n\n\
                     It was a deploy of {}, in its {} step.",
                    deploy.name(),
                    deploy.commit,
                    deploy.step.as_str(),
                );
                store.alert_naming_hosts(to, body)?;
            }
            Ok::<_, crate::store::StoreError>(stop)
        })
    })?;
    let refused = |why: String| Err(CliError::Service(format!("deploy stop: {why}")));
    match stop {
        DeployStop::Stopped(deploy) => {
            apply_all(store, config, shared)?;
            shared.wake.raise();
            let value = json!({"deploy": deploy.name(), "stopped_in": deploy.step.as_str()});
            Ok(output(
                value,
                format!("{} is stopped; the old caps are back", deploy.name()),
            ))
        }
        DeployStop::NoneRuns => refused("no deploy runs".to_string()),
        DeployStop::Changing(deploy) => refused(format!(
            "{} is changing the hosts' build, so it ends by itself: kept on every host or \
             undone on every host. `yard deploy status` shows it",
            deploy.name()
        )),
        DeployStop::Kept(deploy) => refused(format!(
            "every host already runs the build of {}, which is kept",
            deploy.name()
        )),
    }
}
