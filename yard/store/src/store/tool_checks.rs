//! What the activation check found of each tool on each host, and why a
//! queued activation waits for it (`docs/design/harness.md`, "When a tool
//! updates"; t-1821).
//!
//! Edit for: what yard keeps of a tool's checked versions.

use rusqlite::{OptionalExtension, params};

use super::cards::Card;
use super::{PostKind, Store, StoreError};

/// The recipient and roles named in an activation-check alert.
pub struct ToolAlertAudience<'a> {
    pub chief: &'a str,
    pub roles: &'a str,
    pub sign_in: bool,
}

/// What is kept of one tool on one host, or in one role's account on another
/// machine: there `host` is `host/account/policy digest`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCheck {
    /// The version in use when no check was set, which goes on unchecked.
    pub unchecked: Option<String>,
    /// The last version that passed.
    pub passed: Option<String>,
    /// The version that failed a required step since, and how.
    pub failed: Option<(String, String)>,
    /// The last version a check ran on without passing it, why, and when.
    pub tried: Option<(String, String, i64)>,
}

/// `key` of an alert about the tool at `host`. One about a role's account on
/// another machine names both, so that a pass elsewhere never ends it. It
/// leaves the policy digest out: a pass under a newer policy does end it.
fn at(host: &str, key: String) -> String {
    let mut parts = host.split('/');
    match (parts.next(), parts.next()) {
        (Some(host), Some(account)) => format!("{key}:{host}/{account}"),
        _ => key,
    }
}

/// How an alert names the place `host`, or nothing for yardd's own machine.
fn place(host: &str) -> String {
    let mut parts = host.split('/');
    match (parts.next(), parts.next()) {
        (Some(host), Some(account)) => format!(" for account {account} on {host}"),
        _ => String::new(),
    }
}

/// The alert that holds `version`'s roles.
fn card_key(tool: &str, version: &str) -> String {
    format!("tool-check:{tool}:{version}")
}

/// The alert of a version that passed with an optional step failed.
fn optional_key(tool: &str, version: &str) -> String {
    format!("tool-check-optional:{tool}:{version}")
}

/// The alert that no check is set, at `version`.
fn unset_key(tool: &str, version: &str) -> String {
    format!("tool-check-unset:{tool}:{version}")
}

impl Store {
    pub fn tool_check(&self, host: &str, tool: &str) -> Result<ToolCheck, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT passed, failed, failed_why, tried, tried_why, tried_at, unchecked
                 FROM tool_checks WHERE host = ?1 AND tool = ?2",
                [host, tool],
                |row| {
                    let failed: Option<String> = row.get(1)?;
                    let why: Option<String> = row.get(2)?;
                    let tried: Option<String> = row.get(3)?;
                    let tried_why: Option<String> = row.get(4)?;
                    let at: Option<i64> = row.get(5)?;
                    Ok(ToolCheck {
                        passed: row.get(0)?,
                        unchecked: row.get(6)?,
                        failed: failed.zip(why),
                        tried: tried.zip(tried_why).zip(at).map(|((v, w), at)| (v, w, at)),
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Keep the version that goes on with no check set.
    pub fn tool_unchecked(&self, host: &str, tool: &str, version: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO tool_checks (host, tool, unchecked) VALUES (?1, ?2, ?3)
             ON CONFLICT (host, tool) DO UPDATE SET unchecked = ?3",
            [host, tool, version],
        )?;
        Ok(())
    }

    /// `version` passed: the tool's roles start on it, and the alerts about
    /// it and about the versions before it are over.
    pub fn tool_passed(&self, host: &str, tool: &str, version: &str) -> Result<(), StoreError> {
        self.joined(|| {
            let kept = self.tool_check(host, tool)?;
            let failed = kept.failed.map(|(version, _)| version);
            let mut over = vec![card_key(tool, version), unset_key(tool, version)];
            over.extend(failed.map(|failed| card_key(tool, &failed)));
            over.extend(kept.passed.map(|passed| optional_key(tool, &passed)));
            over.extend(kept.unchecked.map(|seen| unset_key(tool, &seen)));
            self.conn.execute(
                "INSERT INTO tool_checks (host, tool, passed) VALUES (?1, ?2, ?3)
                 ON CONFLICT (host, tool) DO UPDATE SET passed = ?3, failed = NULL,
                     failed_why = NULL, tried = NULL, tried_why = NULL, tried_at = NULL",
                [host, tool, version],
            )?;
            for key in over {
                self.resolve_card_for(
                    &at(host, key),
                    &format!(
                        "{tool} {version} passed its activation check{}.",
                        place(host)
                    ),
                    true,
                )?;
            }
            Ok(())
        })
    }

    /// A check of `version` ended without passing it: `failed` says a
    /// required step failed. Any other end keeps the result the tool had.
    pub fn tool_not_passed(
        &self,
        host: &str,
        tool: &str,
        version: &str,
        why: &str,
        failed: bool,
    ) -> Result<(), StoreError> {
        let now = self.now().0;
        self.conn.execute(
            "INSERT INTO tool_checks (host, tool, tried, tried_why, tried_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (host, tool) DO UPDATE SET tried = ?3, tried_why = ?4, tried_at = ?5",
            params![host, tool, version, why, now],
        )?;
        if failed {
            self.conn.execute(
                "UPDATE tool_checks SET failed = ?3, failed_why = ?4
                 WHERE host = ?1 AND tool = ?2",
                [host, tool, version, why],
            )?;
        }
        Ok(())
    }

    /// Alert once per version of the steps it failed.
    #[allow(clippy::too_many_arguments)]
    pub fn tool_alert(
        &self,
        host: &str,
        tool: &str,
        last_passed: Option<&str>,
        version: &str,
        steps: &str,
        holds: bool,
        audience: &ToolAlertAudience<'_>,
    ) -> Result<(), StoreError> {
        let before = last_passed.unwrap_or("none");
        let place = place(host);
        let card = Card {
            first: format!("{tool} {version} failed its activation check{place}."),
            means: match holds {
                true => format!(
                    "The roles {} cannot start on {tool} until a check passes.",
                    audience.roles
                ),
                false => format!(
                    "The roles {} can carry on: only optional steps failed, so their fallbacks apply.",
                    audience.roles
                ),
            },
            act: vec![if audience.sign_in {
                format!("The owner needs to sign in to {tool}{place}.")
            } else {
                format!("The chief fixes {tool}{place} or goes back to a version that passed.")
            }],
            controls: vec![],
            evidence: vec![
                format!("Last version that passed: {before}. New version: {version}."),
                format!("Failed: {steps}"),
            ],
            detail: None,
            key: None,
        };
        let key = match holds {
            true => card_key(tool, version),
            false => optional_key(tool, version),
        };
        let key = at(host, key);
        let to = if audience.sign_in {
            super::posts::OWNER
        } else {
            audience.chief
        };
        self.card_once_for(PostKind::Alert, to, None, &key, card, true)?;
        Ok(())
    }

    /// Tell the chief once per version that no activation check is set.
    pub fn tool_unset_alert(
        &self,
        host: &str,
        tool: &str,
        version: &str,
        holds: bool,
        audience: &ToolAlertAudience<'_>,
    ) -> Result<(), StoreError> {
        let place = place(host);
        let card = Card {
            first: format!("{tool} {version} has no activation check{place}."),
            means: match holds {
                true => format!(
                    "The roles {} cannot start on {tool} until a check passes.",
                    audience.roles
                ),
                false => format!(
                    "The roles {} can carry on for now. When {tool} updates, they stop until a check passes.",
                    audience.roles
                ),
            },
            act: vec![
                match place.is_empty() {
                    true => "The chief sets up the activation check in [jobs] activation_check.",
                    false => "The administrator of that machine sets activation_check under [role.target] in the role's runner config and restarts the runner.",
                }
                .to_string(),
            ],
            controls: vec![],
            evidence: vec![format!("Installed version: {version}.")],
            detail: None,
            key: None,
        };
        let key = at(host, unset_key(tool, version));
        self.card_once_for(PostKind::Alert, audience.chief, None, &key, card, true)?;
        Ok(())
    }

    /// Why queued activation `id` waits, or `None` when nothing holds it.
    pub fn hold_activation(&self, id: i64, why: Option<&str>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET held = ?2 WHERE id = ?1 AND held IS NOT ?2",
            params![id, why],
        )?;
        Ok(())
    }
}
