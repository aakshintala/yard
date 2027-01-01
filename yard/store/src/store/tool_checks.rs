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
    /// Public wording for a stable remote-start hold; never includes its internal diagnostic.
    pub fn remote_hold_words(
        role: &str,
        host: &str,
        cause: &str,
        labels: &super::Labels,
    ) -> (String, String) {
        let (kind, tool) = cause.split_once(':').unwrap_or((cause, "tool"));
        let tool = match tool {
            "claude" => "Claude",
            "codex" => "Codex",
            "grok" => "Grok",
            "fiber" => "Fiber",
            _ => "The tool",
        };
        let (why, fix) = match kind {
            "mapping" => ("its account mapping is missing".to_string(), "See INSTALL.md, Placing the role there, to configure its mapping.".to_string()),
            "enforcement" => ("identity enforcement is off".to_string(), "See INSTALL.md, A new target machine's role account, to enable enforcement.".to_string()),
            "mapping-changed" => ("its account mapping changed".to_string(), "See role-machines.md section 6 to move the thread safely.".to_string()),
            "link" => ("the machine is not connected".to_string(), "See INSTALL.md, A lane host with `yardd` elsewhere, to restore the connection.".to_string()),
            "relay" => ("its relay was refused".to_string(), "See INSTALL.md, A new target machine's role account, to check the runner and mapping.".to_string()),
            "runner" => ("its runner isn't answering".to_string(), "See INSTALL.md, A new target machine's role account, to restore the runner.".to_string()),
            "tool-missing" => (format!("{tool} isn't installed there"), "See INSTALL.md, Placing the role there, to install the tool.".to_string()),
            "tool-signin" => (format!("{tool} isn't signed in there"), "See INSTALL.md, Placing the role there, to sign in.".to_string()),
            "tool-signin-unread" => (format!("{tool}'s sign-in can't be read there"), "See INSTALL.md, Placing the role there, to check sign-in.".to_string()),
            "tool-version" => (format!("{tool}'s version can't be read there"), "See INSTALL.md, Placing the role there, to check the tool.".to_string()),
            "check" => (format!("{tool} is waiting for its activation check"), "See INSTALL.md, A new target machine's role account, for the activation check.".to_string()),
            "startup" => ("the runner is held after three startup failures".to_string(), format!("Run `yard activation resume --host {host}` after repairing the runner.")),
            _ => ("its remote route isn't ready".to_string(), "See role-machines.md section 2 to check the route.".to_string()),
        };
        (
            format!(
                "{} can't start on {}: {why}",
                labels.start(role),
                crate::values::host_names::shown_host(host)
            ),
            fix,
        )
    }

    /// Add the current waiting roles to an existing host-down alert, once per change.
    pub fn note_roles_waiting_on_host(
        &self,
        host: &str,
        roles: &[String],
    ) -> Result<(), StoreError> {
        let key = format!("host {host}");
        let Some(root) = self.open_card_for(&key, true)? else {
            return Ok(());
        };
        let roles = roles.join(", ");
        let previous: Option<String> = self
            .conn
            .query_row(
                "SELECT roles FROM role_host_alert_notes WHERE root = ?1",
                [root],
                |r| r.get(0),
            )
            .optional()?;
        if previous.as_deref() == Some(&roles) || (previous.is_none() && roles.is_empty()) {
            return Ok(());
        }
        let text = if roles.is_empty() {
            "No roles now wait on this machine.".to_string()
        } else {
            format!("Waiting roles: {roles}.")
        };
        self.joined(|| {
            let post = self.post(root)?;
            let text = self.worded_for(root, &text)?;
            self.topic_event(&post, Some(root), text)?;
            self.conn.execute("INSERT INTO role_host_alert_notes (root, roles) VALUES (?1, ?2) ON CONFLICT(root) DO UPDATE SET roles = ?2", params![root, roles])?;
            Ok(())
        })
    }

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
        self.hold_activation_cause(id, why.map(|text| (text, text)))
    }

    /// Record a stable cause separately from its changing diagnostic text.
    /// Repeated observations of the same cause retain its first time; a new
    /// cause, or an older hold without a time, begins a new interval.
    pub fn hold_activation_cause(
        &self,
        id: i64,
        hold: Option<(&str, &str)>,
    ) -> Result<(), StoreError> {
        self.hold_activation_diagnostic(id, hold.map(|(cause, why)| (cause, why, None)))
    }

    /// Also keep the checked version, without exposing it or the account in public wording.
    pub fn hold_activation_diagnostic(
        &self,
        id: i64,
        hold: Option<(&str, &str, Option<&str>)>,
    ) -> Result<(), StoreError> {
        let (cause, why, version) = hold.map_or((None, None, None), |(cause, why, version)| {
            (Some(cause), Some(why), version)
        });
        self.conn.execute(
            "UPDATE activations SET held_since = CASE
                 WHEN ?2 IS NULL THEN NULL
                 WHEN held_cause IS ?2 AND held_since IS NOT NULL THEN held_since
                 ELSE ?4 END, held_cause = ?2, held = ?3, held_check_version = ?5
             WHERE id = ?1 AND (held_cause IS NOT ?2 OR held IS NOT ?3
                                OR held_check_version IS NOT ?5
                                OR (?2 IS NOT NULL AND held_since IS NULL))",
            params![id, cause, why, self.now().0, version],
        )?;
        Ok(())
    }

    /// Clear observations on this remote role and host when any of its runs starts.
    /// Other waiting runs are re-observed before a new fault can be reported.
    pub fn clear_remote_activation_holds(&self, role: &str, host: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET held = NULL, held_cause = NULL, held_since = NULL, held_check_version = NULL
             WHERE role = ?1 AND state = 'queued' AND id IN
               (SELECT activation FROM activation_placements WHERE host = ?2)",
            params![role, host],
        )?;
        Ok(())
    }

    /// An unattempted run shares a reason only when its role and host have
    /// exactly one currently observed cause; reads never expose diagnostics.
    pub fn shared_remote_activation_hold(
        &self,
        role: &str,
        host: &str,
    ) -> Result<Option<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT a.held_cause FROM activations a
             JOIN activation_placements p ON p.activation = a.id
             WHERE a.role = ?1 AND a.state = 'queued' AND p.host = ?2 AND a.held_cause IS NOT NULL
             LIMIT 2",
        )?;
        let found = statement
            .query_map(params![role, host], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match found.as_slice() {
            [cause] => Some(cause.clone()),
            _ => None,
        })
    }

    /// The stable cause and first observation of a queued activation's hold.
    /// `None` means it has no timed hold (including rows predating the migration).
    pub fn activation_hold(&self, id: i64) -> Result<Option<(String, i64)>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT held_cause, held_since FROM activations WHERE id = ?1",
            [id],
            |row| {
                let cause: Option<String> = row.get(0)?;
                let since: Option<i64> = row.get(1)?;
                Ok(cause.zip(since))
            },
        )?)
    }

    /// The version whose activation check holds this run, when known.
    pub fn activation_hold_check_version(&self, id: i64) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT held_check_version FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Whether the target's own missing or failed check already has a card.
    pub fn target_tool_check_alert_open(
        &self,
        host: &str,
        account: &str,
        tool: &str,
        version: &str,
    ) -> Result<bool, StoreError> {
        let place = format!("{host}/{account}");
        for key in [
            at(&place, card_key(tool, version)),
            at(&place, unset_key(tool, version)),
        ] {
            if self.open_card_for(&key, true)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// When the current recorded hold was first observed, if any.
    pub fn activation_held_since(&self, id: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.activation_hold(id)?.map(|(_, since)| since))
    }
}
