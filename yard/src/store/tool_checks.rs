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
    /// The last version that passed.
    pub(crate) passed: Option<String>,
    /// The version that failed a required step since, and how.
    pub(crate) failed: Option<(String, String)>,
    /// The last version a check ran on without passing it, why, and when.
    pub(crate) tried: Option<(String, String, i64)>,
}

fn card_key(tool: &str, version: &str) -> String {
    format!("tool-check:{tool}:{version}")
}

impl Store {
    pub(crate) fn tool_check(&self, host: &str, tool: &str) -> Result<ToolCheck, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT passed, failed, failed_why, tried, tried_why, tried_at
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
                        failed: failed.zip(why),
                        tried: tried.zip(tried_why).zip(at).map(|((v, w), at)| (v, w, at)),
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// `version` passed: the tool's roles start on it, and the alerts about
    /// it and about the version that had failed are over.
    pub(crate) fn tool_passed(
        &self,
        host: &str,
        tool: &str,
        version: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let failed = self
                .tool_check(host, tool)?
                .failed
                .map(|(version, _)| version);
            self.conn.execute(
                "INSERT INTO tool_checks (host, tool, passed) VALUES (?1, ?2, ?3)
                 ON CONFLICT (host, tool) DO UPDATE SET passed = ?3, failed = NULL,
                     failed_why = NULL, tried = NULL, tried_why = NULL, tried_at = NULL",
                [host, tool, version],
            )?;
            for over in failed.iter().map(String::as_str).chain([version]) {
                self.resolve_card(
                    &card_key(tool, over),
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
        self.card_once(
            PostKind::Alert,
            super::posts::OWNER,
            None,
            &card_key(tool, version),
            card,
        )?;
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
