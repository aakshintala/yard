//! `yard deploy start`, `status` and `stop` (docs/design/worker.md, section
//! 9a). Each only reads or writes the record of the deploy: [`super::Engine`]
//! runs it. `rollback` is in `rollback.rs`, and what it and `start` both refuse
//! in `checks.rs`.
//!
//! Holds: `start` with the commit it picks, what `status` says, and `stop`
//! with its post.
//!
//! Edit it for: What one of these commands refuses or answers.

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::{Config, HostKind};
use crate::dispatcher::host_kind;
use crate::ports::clock::Clock;
use crate::ports::github::MAC_CHECK;
use crate::service::deploy_pick::{Pick, full_hash, pick};
use crate::service::{Lanes, Shared};
use crate::store::{
    Deploy, DeployEnding, DeployStep, DeployStop, OWNER, REVIEW_WORKER, Store, format_stamp,
};

use super::checks::{Checks, asleep_line, named, review_worker_counts};
use super::rehearsal;
use super::run::{apply_all, back_by, drained_by, not_back, others, running_jobs};

/// What `yard deploy start` was given.
pub(crate) struct Start<'a> {
    /// The commit named, if one was.
    pub(crate) sha: Option<&'a str>,
    /// The hosts to leave out.
    pub(crate) without: &'a [String],
    /// Whether the hand step for changed units is done.
    pub(crate) units_by_hand: bool,
}

pub(super) fn output(value: serde_json::Value, text: String) -> Output {
    Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

/// Record a deploy at its first step, or refuse it with nothing recorded.
/// The new build's `config check` needs the build, so it is made at the end
/// of the fetch.
pub(crate) fn start(
    config: &Config,
    store: &Store,
    shared: &Shared,
    lanes: &dyn Lanes,
    asked: &Start,
) -> Result<Output, CliError> {
    let checks = Checks {
        command: "start",
        config,
        store,
        shared,
        lanes,
        without: asked.without,
        units_by_hand: asked.units_by_hand,
    };
    let refused = |why| checks.refused(why);
    checks.ready()?;
    if let Some(sha) = asked.sha {
        full_hash(sha).map_err(refused)?;
    }
    let repo = checks.repo()?;
    let running = shared.helpers.build();
    let (_, github) = lanes.move_ports(&repo)?;
    let picked = pick(&*github, &repo, asked.sha, running.as_deref())
        .map_err(|error| refused(error.to_string()))?;
    let (sha, rollback_from) = match picked {
        Pick::Picked { sha, rollback_from } => (sha, rollback_from),
        Pick::Refused { reason, last_green } => {
            return Err(refused(match last_green {
                Some(green) => format!("{reason}; the last green commit is {green}"),
                None => reason,
            }));
        }
    };
    if running
        .as_deref()
        .is_some_and(|build| sha.starts_with(build))
    {
        return Err(refused(format!("yardd already runs {sha}")));
    }
    let asleep = super::checks::asleep(config, store)?;
    let macs: Vec<&str> = config
        .hosts
        .keys()
        .map(String::as_str)
        .filter(|host| !asked.without.iter().chain(&asleep).any(|out| out == host))
        .filter(|host| host_kind(config, shared, host) == Some(HostKind::Mac))
        .collect();
    let tested = macs.is_empty()
        || github
            .commit_check_passed(&repo, &sha, MAC_CHECK)
            .map_err(|error| refused(error.to_string()))?;
    if !tested {
        return Err(refused(untested(&repo, &sha, &macs, &config.service.host)));
    }
    checks.units(Some(&repo), running.as_deref(), &sha)?;
    let deploy = checks.begin(&sha, Store::begin_deploy_without)?;
    let mut text = format!(
        "{} started, of {sha}\n`yard deploy status` shows its steps",
        deploy.name()
    );
    if let Some(from) = &rollback_from {
        text.push_str(&format!("\nthis commit is older than the running {from}"));
    }
    if let Some(asleep) = asleep_line(&deploy) {
        text.push_str(&format!("\n{asleep}"));
    }
    let value = json!({
        "deploy": deploy.name(), "sha": sha, "without": deploy.without, "asleep": deploy.asleep,
        "rollback_from": rollback_from,
    });
    Ok(output(value, text))
}

/// Why `sha`, which no Mac has tested, does not go on `macs`.
fn untested(repo: &str, sha: &str, macs: &[&str], own: &str) -> String {
    let mut why = format!(
        "{MAC_CHECK} has not passed on {sha}, so it does not go on {}: `gh workflow run \
         yard-macos.yml --repo {repo} --ref main` starts it by hand, on main's newest commit",
        macs.join(", ")
    );
    // yardd's own host cannot be left out.
    if !macs.contains(&own) {
        why.push_str(", or leave out with");
        for host in macs {
            why.push_str(&format!(" `--without {host}`"));
        }
    }
    why
}

/// What `status` shows for a host left out asleep in place of its build.
const ASLEEP_SHOWN: &str = "asleep, updated when it wakes";

/// The build `host` is on, as far as yardd knows. A host the deploy left out
/// asleep is shown as [`ASLEEP_SHOWN`] rather than as not connected.
fn build_of(config: &Config, shared: &Shared, host: &str, asleep: &[String]) -> String {
    let own = shared.helpers.build().unwrap_or("unknown".to_string());
    // The review worker is no host of the config, and always a worker.
    if host != REVIEW_WORKER && (host == config.service.host || !config.remote(host)) {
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
        _ if asleep.iter().any(|sleeper| sleeper == host) => ASLEEP_SHOWN.to_string(),
        _ => "not connected".to_string(),
    }
}

/// `yard deploy status`.
pub(crate) fn status(
    config: &Config,
    store: &Store,
    shared: &Shared,
    clock: &dyn Clock,
) -> Result<Output, CliError> {
    let newest = store.newest_deploy()?;
    // Only a host still wanted asleep shows as asleep: one the deploy left out
    // that has since woken and lost its worker is not connected.
    let asleep: Vec<String> = match &newest {
        Some((deploy, _)) => {
            let now = super::checks::asleep(config, store)?;
            deploy
                .asleep
                .iter()
                .filter(|host| now.contains(host))
                .cloned()
                .collect()
        }
        None => Vec::new(),
    };
    // One the running deploy began with is shown until that deploy ends.
    let review = review_worker_counts(store)?
        || matches!(&newest, Some((deploy, None)) if deploy.caps.contains_key(REVIEW_WORKER));
    let hosts: serde_json::Map<String, serde_json::Value> = config
        .hosts
        .keys()
        .map(String::as_str)
        .chain(review.then_some(REVIEW_WORKER))
        .map(|host| {
            (
                host.to_string(),
                json!(build_of(config, shared, host, &asleep)),
            )
        })
        .collect();
    let Some((deploy, outcome)) = newest else {
        let value = json!({"deploy": null, "hosts": hosts});
        return Ok(output(
            value,
            with_hosts("no deploy yet".to_string(), &hosts),
        ));
    };
    let verification =
        super::verification::read(&config.database, deploy.id).unwrap_or_else(|reason| {
            Some(super::verification::ResultState::Failed {
                reason: format!("report unavailable: {reason}"),
            })
        });
    let rehearsal = rehearsal::shown(&config.database, deploy.id, outcome.is_some());
    let waits = match outcome {
        Some(_) => Vec::new(),
        // The rehearsal is the last part of the fetch.
        None if deploy.step == DeployStep::Fetch
            && rehearsal == Some(rehearsal::State::Running) =>
        {
            vec!["the new build's rehearsal".to_string()]
        }
        None => waits_on(config, store, shared, clock, &deploy, verification.as_ref())?,
    };
    let state = match &outcome {
        Some(outcome) => format!("ended: {outcome}"),
        None => format!("step {}", deploy.step.as_str()),
    };
    let mut text = match deploy.rollback {
        true => format!("{}, {}: {state}", deploy.name(), deploy.what()),
        false => format!("{} of {}: {state}", deploy.name(), deploy.commit),
    };
    if let Some(state) = &rehearsal {
        text.push_str(&format!("\n{}", rehearsal::describe(state)));
    }
    if let Some(result) = &verification {
        text.push_str(&format!("\n{}", super::verification::describe(result)));
    }
    for wait in &waits {
        text.push_str(&format!("\nwaits on {wait}"));
    }
    let named = named(&deploy);
    if !named.is_empty() {
        text.push_str(&format!("\nleft out: {}", named.join(", ")));
    }
    if !deploy.asleep.is_empty() {
        let shown: Vec<String> = deploy
            .asleep
            .iter()
            .map(|host| crate::config::shown_host(host))
            .collect();
        text.push_str(&format!("\nleft out asleep: {}", shown.join(", ")));
    }
    let value = json!({
        "rehearsal": rehearsal, "verification": verification,
        "deploy": deploy.name(), "sha": deploy.commit, "outcome": outcome,
        "step": deploy.step.as_str(), "waits_on": waits, "without": deploy.without,
        "asleep": deploy.asleep,
        "started_at": deploy.started_at, "rollback": deploy.rollback, "hosts": hosts,
    });
    Ok(output(value, with_hosts(text, &hosts)))
}

fn with_hosts(mut text: String, hosts: &serde_json::Map<String, serde_json::Value>) -> String {
    for (host, build) in hosts {
        let build = build.as_str().unwrap_or_default();
        let host = crate::config::shown_host(host);
        match build == ASLEEP_SHOWN {
            true => text.push_str(&format!("\n{host}: {build}")),
            false => text.push_str(&format!("\n{host}: build {build}")),
        }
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
    verification: Option<&super::verification::ResultState>,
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
        (DeployStep::Fetch, _) if deploy.rollback => {
            vec!["the older build's check of yardd's config".to_string()]
        }
        (DeployStep::Fetch, _) => {
            let mut hosts = vec![config.service.host.clone()];
            hosts.extend(others(config, deploy));
            vec![format!("the build's download on {}", hosts.join(", "))]
        }
        (DeployStep::Drain, _) => {
            let limit = until(drained_by(config, deploy));
            running_jobs(store, config, shared, deploy)?
                .iter()
                .map(|(host, job)| {
                    format!(
                        "{} of {} on {host}, {limit}",
                        job.key,
                        job.ticket,
                        host = crate::config::shown_host(host)
                    )
                })
                .collect()
        }
        (DeployStep::Workers, None) => {
            let limit = until(back_by(deploy));
            let mut waits: Vec<String> = not_back(config, shared, deploy)
                .iter()
                .map(|waited| format!("{waited}, {limit}"))
                .collect();
            if matches!(
                verification,
                Some(super::verification::ResultState::Waiting)
            ) {
                waits.push(format!("state verification, {limit}"));
            }
            waits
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
pub(crate) fn stop(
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
                     It was {}, in its {} step.",
                    deploy.name(),
                    deploy.what(),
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
