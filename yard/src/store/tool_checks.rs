//! What the activation check found of each tool on each host, and why a
//! queued activation waits for it (`docs/design/harness.md`, "When a tool
//! updates"; t-1821).
//!
//! Edit for: what yard keeps of a tool's checked versions.

use rusqlite::{OptionalExtension, params};

use super::cards::Card;
use super::{PostKind, Store, StoreError};

/// What is kept of one tool on one host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ToolCheck {
    /// The version in use when no check was set, which goes on unchecked.
    pub(crate) unchecked: Option<String>,
    /// The last version that passed.
    pub(crate) passed: Option<String>,
    /// The version that failed a required step since, and how.
    pub(crate) failed: Option<(String, String)>,
    /// The last version a check ran on without passing it, why, and when.
    pub(crate) tried: Option<(String, String, i64)>,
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
    pub(crate) fn tool_check(&self, host: &str, tool: &str) -> Result<ToolCheck, StoreError> {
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
    pub(crate) fn tool_unchecked(
        &self,
        host: &str,
        tool: &str,
        version: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO tool_checks (host, tool, unchecked) VALUES (?1, ?2, ?3)
             ON CONFLICT (host, tool) DO UPDATE SET unchecked = ?3",
            [host, tool, version],
        )?;
        Ok(())
    }

    /// `version` passed: the tool's roles start on it, and the alerts about
    /// it and about the versions before it are over.
    pub(crate) fn tool_passed(
        &self,
        host: &str,
        tool: &str,
        version: &str,
    ) -> Result<(), StoreError> {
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
                self.resolve_card(
                    &key,
                    &format!("{tool} {version} passed its activation check."),
                )?;
            }
            Ok(())
        })
    }

    /// A check of `version` ended without passing it: `failed` says a
    /// required step failed. Any other end keeps the result the tool had.
    pub(crate) fn tool_not_passed(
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

    /// Alert the owner of the steps `version` failed, once for that version.
    pub(crate) fn tool_alert(
        &self,
        tool: &str,
        last_passed: Option<&str>,
        version: &str,
        steps: &str,
        holds: bool,
    ) -> Result<(), StoreError> {
        let before = last_passed.unwrap_or("none");
        let card = Card {
            first: format!("{tool} {version} failed its activation check."),
            means: match holds {
                true => format!("Roles on {tool} do not start until a check passes."),
                false => {
                    "Only optional steps failed: their fallbacks apply and roles go on.".to_string()
                }
            },
            act: vec![format!(
                "The operator fixes {tool} or goes back to a version that passed."
            )],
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
        self.card_once(PostKind::Alert, super::posts::OWNER, None, &key, card)?;
        Ok(())
    }

    /// Tell the owner once per version that no activation check is set.
    pub(crate) fn tool_unset_alert(
        &self,
        tool: &str,
        version: &str,
        holds: bool,
    ) -> Result<(), StoreError> {
        let card = Card {
            first: format!("{tool} {version} has no activation check."),
            means: match holds {
                true => format!("Roles on {tool} do not start on this version until it passes."),
                false => {
                    format!("Roles go on with this version. They stop when {tool} next updates.")
                }
            },
            act: vec!["The operator sets [jobs] activation_check.".to_string()],
            controls: vec![],
            evidence: vec![format!("Installed version: {version}.")],
            detail: None,
            key: None,
        };
        let key = unset_key(tool, version);
        self.card_once(PostKind::Alert, super::posts::OWNER, None, &key, card)?;
        Ok(())
    }

    /// Why queued activation `id` waits, or `None` when nothing holds it.
    pub(crate) fn hold_activation(&self, id: i64, why: Option<&str>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET held = ?2 WHERE id = ?1 AND held IS NOT ?2",
            params![id, why],
        )?;
        Ok(())
    }
}
