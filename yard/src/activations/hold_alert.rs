//! Stable, public reasons for a remote role start that is held.
//!
//! Edit for: reporting remote activation holds without publishing route details.

use super::*;

/// An internal diagnostic and the stable, non-sensitive cause shown publicly.
pub(super) struct Hold {
    pub(super) cause: String,
    pub(super) detail: String,
    /// A checked version identifies existing activation-check alerts internally.
    pub(super) check_version: Option<String>,
}

impl Hold {
    pub(super) fn new(cause: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            detail: detail.into(),
            check_version: None,
        }
    }

    pub(super) fn checking(tool: &str, version: &str, detail: String) -> Self {
        Self {
            cause: format!("check:{tool}"),
            detail,
            check_version: Some(version.to_owned()),
        }
    }

    /// HostDown is the port's explicit indication that no worker link exists.
    pub(super) fn port_error(error: &crate::ports::PortError, otherwise: &str) -> &'static str {
        if matches!(error, crate::ports::PortError::HostDown { .. }) {
            "link"
        } else if otherwise == "relay" {
            "relay"
        } else {
            "runner"
        }
    }
}

/// Reconcile alerts for remote holds after each pass's observations.
pub(super) fn reconcile(store: &Store, config: &Config, started: &[i64]) -> Result<(), StoreError> {
    use crate::store::Labels;
    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Default)]
    struct Group {
        count: usize,
        since: i64,
        error: Option<String>,
        versions: BTreeSet<Option<String>>,
    }
    let mut started_on = BTreeSet::new();
    for id in started {
        let row = store.activation(*id)?;
        started_on.insert((row.role, store.activation_placement(*id)?.host));
    }
    let mut groups: BTreeMap<(String, String, String), Group> = BTreeMap::new();
    let mut waiting: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unobserved: Vec<(String, String)> = Vec::new();
    for row in store.active_activations()? {
        if row.state != ActivationState::Queued {
            continue;
        }
        // New work that waits for a machine of its role's list is held on none.
        let Some(placed) = store.placed(row.id)? else {
            continue;
        };
        let host = placed.host;
        if host == config.service.host {
            continue;
        }
        waiting
            .entry(host.clone())
            .or_default()
            .insert(row.role.clone());
        let hold = match store.activation_host_hold(&host)? {
            Some((_, error)) => {
                store.hold_activation_cause(row.id, Some(("startup", "startup failure hold")))?;
                store
                    .activation_hold(row.id)?
                    .map(|(cause, since)| (cause, since, error))
            }
            None => {
                let saved = store.activation_hold(row.id)?;
                if saved.as_ref().is_some_and(|(cause, _)| cause == "startup") {
                    store.hold_activation_cause(row.id, None)?;
                    None
                } else {
                    saved.map(|(cause, since)| (cause, since, None))
                }
            }
        };
        let Some((cause, since, error)) = hold else {
            unobserved.push((row.role, host));
            continue;
        };
        let version = store.activation_hold_check_version(row.id)?;
        let group = groups
            .entry((row.role.clone(), host, cause))
            .or_insert_with(|| Group {
                since,
                error,
                ..Group::default()
            });
        group.count += 1;
        group.since = group.since.min(since);
        group.versions.insert(version);
    }
    // Runs not independently attempted are counted with an observed hold for
    // the same role and host, when that observation is unambiguous.
    for (role, host) in unobserved {
        let matches: Vec<_> = groups
            .keys()
            .filter(|(r, h, _)| r == &role && h == &host)
            .cloned()
            .collect();
        if let [key] = matches.as_slice()
            && let Some(group) = groups.get_mut(key)
        {
            group.count += 1;
        }
    }
    let mut live = BTreeSet::new();
    let open = store.open_alert_keys(AlertKind::Host)?;
    let hosts: BTreeSet<_> = open
        .iter()
        .filter_map(|key| key.strip_prefix("host ").map(str::to_owned))
        .chain(waiting.keys().cloned())
        .collect();
    for host in hosts {
        let labels = Labels::marks();
        let roles: Vec<String> = waiting
            .get(&host)
            .into_iter()
            .flatten()
            .map(|role| labels.start(role))
            .collect();
        store.note_roles_waiting_on_host(&host, &roles)?;
    }
    for ((role, host, cause), group) in groups {
        let key = format!(
            "role-start:{}",
            serde_json::to_string(&[&role, &host, &cause])?
        );
        if started_on.contains(&(role.clone(), host.clone())) {
            store.end_alerts(&key, "The role started on this machine.")?;
        }
        let check_alert = if let Some(tool) = cause.strip_prefix("check:") {
            let account = config
                .role_mapping(&role, &host)
                .ok()
                .and_then(|m| m.account);
            let mut covered = !group.versions.is_empty();
            for version in &group.versions {
                covered &= match (account.as_deref(), version.as_deref()) {
                    (Some(account), Some(version)) => {
                        store.target_tool_check_alert_open(&host, account, tool, version)?
                    }
                    _ => false,
                };
            }
            covered
        } else {
            false
        };
        if check_alert
            || open.contains(&format!("host {host}"))
            || (cause != "machine" && open.contains(&super::lost_host::key(&host)))
            || store
                .open_card_for(&format!("host {host}"), true)?
                .is_some()
        {
            continue;
        }
        live.insert(key.clone());
        if store.now().0 - group.since <= 300_000 {
            continue;
        }
        let (first, fix) = Store::remote_hold_words(&role, &host, &cause, &Labels::marks());
        let count = group.count;
        let mut evidence = vec![format!(
            "{count} run{} waiting. {fix}",
            if count == 1 { " is" } else { "s are" }
        )];
        if let Some(error) = group.error {
            evidence.push(format!("Last error: {error}"));
        }
        store.raise_alert(Raise {
            kind: AlertKind::Host,
            key,
            ticket: None,
            subject: Some(role),
            away: None,
            card: Card {
                first,
                means: "Role runs are waiting on this machine.".into(),
                act: vec![],
                controls: vec![],
                evidence,
                detail: None,
                key: None,
            },
        })?;
    }
    for key in open
        .into_iter()
        .filter(|key| key.starts_with("role-start:"))
    {
        if !live.contains(&key) {
            store.end_alerts(&key, "The role no longer waits for this fault.")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod producer_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activations::tests::{ROLE, harness};
    use crate::store::{Subject, alerts::AlertKind};
    use std::time::Duration;

    #[test]
    fn many_waiters_share_one_alert_and_host_down_gets_the_roles() {
        use crate::store::PostKind;
        use crate::store::alerts::Raise;
        use crate::store::cards::Card;
        let h = harness("");
        let a = h
            .store
            .start_activation(ROLE, Subject::parse("improve").unwrap(), "owner")
            .unwrap();
        h.post("owner", ROLE, PostKind::Post, None);
        let b = h.rows().into_iter().find(|row| row.id != a.id).unwrap();
        for row in [&a, &b] {
            crate::store::testing::connection(&h.store)
                .execute(
                    "UPDATE activation_placements SET host = 'other' WHERE activation = ?1",
                    [row.id],
                )
                .unwrap();
            h.store
                .hold_activation_cause(row.id, Some(("tool-signin:claude", "not signed in")))
                .unwrap();
        }
        h.clock.advance(Duration::from_secs(301));
        reconcile(&h.store, &h.config, &[]).unwrap();
        let keys = h.store.open_alert_keys(AlertKind::Host).unwrap();
        assert_eq!(keys.len(), 1);
        let alert = h.store.open_alert(&keys[0]).unwrap().unwrap();
        let card = h.store.post(alert.post.or(alert.owner).unwrap()).unwrap();
        assert!(card.body.contains("2 runs are waiting"), "{}", card.body);
        h.store
            .raise_alert(Raise {
                kind: AlertKind::Host,
                key: "host other".into(),
                ticket: None,
                subject: None,
                away: None,
                card: Card {
                    first: "other is down".into(),
                    means: "Work waits.".into(),
                    act: vec![],
                    controls: vec![],
                    evidence: vec![],
                    detail: None,
                    key: None,
                },
            })
            .unwrap();
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert_eq!(
            h.store.open_alert_keys(AlertKind::Host).unwrap(),
            vec!["host other"]
        );
        let alert = h.store.open_alert("host other").unwrap().unwrap();
        let root = alert.post.or(alert.owner).unwrap();
        let topic = h.store.topic(root).unwrap();
        assert!(
            topic
                .replies
                .iter()
                .any(|p| p.body.contains("Waiting roles: Flywheel"))
        );
        let n = topic.replies.len();
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert_eq!(h.store.topic(root).unwrap().replies.len(), n);
    }

    #[test]
    fn activation_check_card_suppresses_a_second_alert_until_it_closes() {
        use crate::store::ToolAlertAudience;
        let mut h = harness("");
        h.config
            .roles
            .as_mut()
            .unwrap()
            .get_mut(ROLE)
            .unwrap()
            .machines
            .insert(
                "other".into(),
                crate::config::RoleMachine {
                    account: "role-account".into(),
                    uid: 1234,
                    runner: "/run/role/runner.sock".into(),
                    policy_digest: "a".repeat(64),
                },
            );
        let row = h
            .store
            .start_activation(ROLE, Subject::parse("improve").unwrap(), "owner")
            .unwrap();
        crate::store::testing::connection(&h.store)
            .execute(
                "UPDATE activation_placements SET host = 'other' WHERE activation = ?1",
                [row.id],
            )
            .unwrap();
        h.store
            .hold_activation_diagnostic(row.id, Some(("check:claude", "checking", Some("1.0"))))
            .unwrap();
        let audience = ToolAlertAudience {
            chief: "owner",
            roles: "Flywheel",
            sign_in: false,
        };
        h.store
            .tool_unset_alert("other/role-account", "claude", "1.0", true, &audience)
            .unwrap();
        h.clock.advance(Duration::from_secs(301));
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert!(h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty());
        h.store
            .resolve_card("tool-check-unset:claude:1.0:other/role-account", "fixed")
            .unwrap();
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert_eq!(h.store.open_alert_keys(AlertKind::Host).unwrap().len(), 1);
    }

    #[test]
    fn startup_hold_waits_five_minutes_quotes_error_and_clears_on_resume() {
        let h = harness("");
        let row = h
            .store
            .start_activation(ROLE, Subject::parse("improve").unwrap(), "owner")
            .unwrap();
        let db = crate::store::testing::connection(&h.store);
        db.execute(
            "UPDATE activation_placements SET host = 'other' WHERE activation = ?1",
            [row.id],
        )
        .unwrap();
        db.execute("INSERT INTO activation_hosts (host, failures, held, held_since, last_error) VALUES ('other', 3, 1, 1, 'runner refused launch')", []).unwrap();
        reconcile(&h.store, &h.config, &[]).unwrap();
        h.clock.advance(Duration::from_secs(300));
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert!(h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty());
        h.clock.advance(Duration::from_secs(1));
        reconcile(&h.store, &h.config, &[]).unwrap();
        let keys = h.store.open_alert_keys(AlertKind::Host).unwrap();
        assert_eq!(keys.len(), 1);
        let alert = h.store.open_alert(&keys[0]).unwrap().unwrap();
        let post = h.store.post(alert.post.or(alert.owner).unwrap()).unwrap();
        let text = format!("{} {}", post.body, post.detail.unwrap_or_default());
        assert!(
            text.contains(
                "Flywheel can't start on other: the runner is held after three startup failures"
            ),
            "{text}"
        );
        assert!(text.contains("runner refused launch"), "{text}");
        assert!(
            text.contains("yard activation resume --host other"),
            "{text}"
        );
        h.store.resume_activations_on("other").unwrap();
        reconcile(&h.store, &h.config, &[]).unwrap();
        assert!(h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty());
    }

    #[test]
    fn every_remote_hold_names_the_remedy_and_resolves() {
        let cases = [
            (
                "mapping",
                "its account mapping is missing",
                "Placing the role there",
            ),
            (
                "enforcement",
                "identity enforcement is off",
                "A new target machine's role account",
            ),
            (
                "mapping-changed",
                "its account mapping changed",
                "section 6",
            ),
            ("link", "the machine is not connected", "A lane host with"),
            (
                "relay",
                "its relay was refused",
                "A new target machine's role account",
            ),
            (
                "runner",
                "its runner isn't answering",
                "A new target machine's role account",
            ),
            (
                "tool-missing:claude",
                "Claude isn't installed there",
                "Placing the role there",
            ),
            (
                "tool-signin:claude",
                "Claude isn't signed in there",
                "Placing the role there",
            ),
            (
                "tool-signin-unread:claude",
                "Claude's sign-in can't be read there",
                "Placing the role there",
            ),
            (
                "tool-version:claude",
                "Claude's version can't be read there",
                "Placing the role there",
            ),
        ];
        for (cause, why, fix) in cases {
            let h = harness("");
            let row = h
                .store
                .start_activation(ROLE, Subject::parse("improve").unwrap(), "owner")
                .unwrap();
            crate::store::testing::connection(&h.store)
                .execute(
                    "UPDATE activation_placements SET host = 'other' WHERE activation = ?1",
                    [row.id],
                )
                .unwrap();
            h.store
                .hold_activation_cause(row.id, Some((cause, "private detail")))
                .unwrap();
            reconcile(&h.store, &h.config, &[]).unwrap();
            assert!(h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty());
            h.clock.advance(Duration::from_secs(301));
            reconcile(&h.store, &h.config, &[]).unwrap();
            let keys = h.store.open_alert_keys(AlertKind::Host).unwrap();
            assert_eq!(keys.len(), 1, "{cause}");
            let alert = h.store.open_alert(&keys[0]).unwrap().unwrap();
            let post = h.store.post(alert.post.or(alert.owner).unwrap()).unwrap();
            let text = format!("{} {}", post.body, post.detail.unwrap_or_default());
            assert!(
                text.contains(&format!("Flywheel can't start on other: {why}")),
                "{text}"
            );
            assert!(text.contains(fix), "{text}");
            assert!(!text.contains("private detail"));
            reconcile(&h.store, &h.config, &[]).unwrap();
            assert_eq!(h.store.open_alert_keys(AlertKind::Host).unwrap(), keys);
            h.store.stop_activation(row.id).unwrap();
            reconcile(&h.store, &h.config, &[]).unwrap();
            assert!(h.store.open_alert_keys(AlertKind::Host).unwrap().is_empty());
        }
    }
}
