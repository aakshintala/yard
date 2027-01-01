//! Threads placed on a machine that is down (`docs/design/role-machines.md`,
//! section 5): after `[service] role_move_after_minutes`, one that only waits
//! moves to another machine of its role's list, and one alert per machine
//! lists those a person must move.
//!
//! Edit for: when the engine moves a thread off a machine that is down, and
//! what that alert says. Which threads may leave is the store's
//! (`role_lost_hosts.rs`); which machine takes one is `pick_host`'s.

use std::collections::{BTreeMap, BTreeSet};

use super::hold_alert::Hold;
use super::host_fit::HostNow;
use super::pick_host::{Facts, Picker};
use super::tool_check;
use crate::config::{Config, shown_host};
use crate::ports::job_runner::JobRunner;
use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;
use crate::store::{ActivationState, HostThread, Leave, Store, StoreError};
use crate::types::Tier;

/// The key of a machine's alert, before its name. Not `host <name>`: that is
/// the alert on the machine itself, whatever waits for it.
const KEY: &str = "role-lost:";

pub(super) fn key(host: &str) -> String {
    format!("{KEY}{host}")
}

/// Move what may leave a machine that has been down long enough, and keep the
/// alerts on what may not. Returns the queued activations no other machine can
/// take: each is held with the reason, and this pass does not start it.
pub(super) fn pass(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    facts: &Facts,
    picker: &mut Picker,
    versions: &mut tool_check::Versions,
) -> Result<BTreeSet<i64>, StoreError> {
    let limit = (config.service.role_move_after_minutes as i64).saturating_mul(60_000);
    let now = store.now().0;
    let down: BTreeMap<&String, HostNow> = config
        .hosts
        .keys()
        .filter(|host| **host != config.service.host)
        .map(|host| (host, facts(host).0))
        .filter(|(_, now)| !now.connected && now.down_since.is_some())
        .collect();
    let due = |host: &String| {
        down.get(host)
            .and_then(|host| host.down_since)
            .is_some_and(|since| now - since >= limit)
    };
    let open: Vec<String> = store
        .open_alert_keys(AlertKind::Host)?
        .into_iter()
        .filter_map(|key| key.strip_prefix(KEY).map(str::to_string))
        .collect();
    let mut held = BTreeSet::new();
    let mut stuck: BTreeMap<String, Vec<HostThread>> = BTreeMap::new();
    if !open.is_empty() || down.keys().any(|host| due(host)) {
        for thread in store.host_threads()? {
            if !down.contains_key(&thread.host) || config.role(&thread.role).hosts.is_none() {
                continue;
            }
            if thread.leave != Leave::Free {
                stuck.entry(thread.host.clone()).or_default().push(thread);
            } else if due(&thread.host)
                && let Err(error) = leave(store, config, jobs, &thread, picker, versions, &mut held)
            {
                eprintln!("yardd: moving {} off: {error}", thread.subject);
            }
        }
    }
    for host in &open {
        // Back, resting, or with nothing left that waits for a person.
        if !stuck.contains_key(host) {
            let text = match down.contains_key(host) {
                true => "No thread is left to move off this machine.",
                false => "This machine is no longer down.",
            };
            store.end_alerts(&key(host), text)?;
        }
    }
    for (host, threads) in &stuck {
        if due(host) || open.contains(host) {
            alert(store, config, facts, host, threads)?;
        }
    }
    Ok(held)
}

/// Move `thread` to the first machine of its role's list that can take it
/// now, or hold its queued work with why none can.
fn leave(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    thread: &HostThread,
    picker: &mut Picker,
    versions: &mut tool_check::Versions,
    held: &mut BTreeSet<i64>,
) -> Result<(), StoreError> {
    let mut waiting = Vec::new();
    for row in store.active_activations()? {
        if row.state == ActivationState::Queued
            && row.role == thread.role
            && store.thread_of(&row)?.as_ref() == Some(&thread.subject)
        {
            waiting.push(row);
        }
    }
    let role = config.role(&thread.role);
    let model = role
        .model
        .as_ref()
        .and_then(|step| step.get(Tier::Normal).first());
    let (Some(first), Some(model)) = (waiting.first(), model) else {
        return Ok(());
    };
    let chosen = picker.choose(
        store,
        config,
        jobs,
        first,
        &model.recorded(),
        versions,
        Some(&thread.host),
    )?;
    let hold = match chosen {
        Ok(host) => {
            if !store.move_off_down_host(thread, &host)? {
                return Ok(());
            }
            None
        }
        Err(why) => {
            let others = match why.is_empty() {
                true => "its role lists no other machine".to_string(),
                false => format!("no other can take it: {why}"),
            };
            let down = shown_host(&thread.host);
            let why = format!("waits for a machine: {down} is down; {others}");
            Some(Hold::new("machine", why))
        }
    };
    for row in &waiting {
        store.hold_activation_diagnostic(
            row.id,
            hold.as_ref()
                .map(|hold| (hold.cause.as_str(), hold.detail.as_str(), None)),
        )?;
        if hold.is_some() {
            held.insert(row.id);
        }
    }
    Ok(())
}

/// Raise the alert on `host`, or add to it how its list changed.
fn alert(
    store: &Store,
    config: &Config,
    facts: &Facts,
    host: &str,
    threads: &[HostThread],
) -> Result<(), StoreError> {
    let mut lines = Vec::new();
    for thread in threads {
        let why = match thread.leave {
            Leave::ByHand => "its machine was, or may have been, chosen by hand",
            _ => "a session or helper may still run there",
        };
        let (role, subject) = (&thread.role, &thread.subject);
        let next = match target(store, config, facts, thread)? {
            Some(to) => {
                format!(
                    "`yard role move {role} --subject {subject} --host {to} --abandon-lost --confirm`"
                )
            }
            None => "its role lists no other machine to move it to".to_string(),
        };
        lines.push(format!("- {role} on {subject} ({why}): {next}"));
    }
    let list = lines.join("\n");
    let shown = shown_host(host);
    store.raise_alert(Raise {
        kind: AlertKind::Host,
        key: key(host),
        ticket: None,
        subject: None,
        away: None,
        card: Card {
            first: format!("Role threads are stuck on {shown}, which is down"),
            means: "An old session may still be running there, so yard moves none of them itself."
                .into(),
            act: vec!["To start one elsewhere anyway, run its command from the detail.".into()],
            controls: vec![],
            evidence: vec![],
            detail: Some(list.clone()),
            key: None,
        },
    })?;
    store.list_lost_threads(&key(host), &list)
}

/// The machine a command names: the first other of the role's list that is
/// connected and free of a startup hold, else the first other.
fn target(
    store: &Store,
    config: &Config,
    facts: &Facts,
    thread: &HostThread,
) -> Result<Option<String>, StoreError> {
    let hosts = config.role(&thread.role).hosts.unwrap_or_default();
    let others: Vec<String> = hosts.into_iter().filter(|h| *h != thread.host).collect();
    for host in &others {
        if facts(host).0.connected && !store.activations_held_on(host)? {
            return Ok(Some(host.clone()));
        }
    }
    Ok(others.into_iter().next())
}
