//! A ratified post authorizing an exact change. Shared by repo settings and
//! repo check commands; verdicts are those already parsed by `major`.

use crate::store::{DecisionStanding, PostKind, Store, StoreError};
use crate::values::ids::Timestamp;

impl Store {
    /// Check an author's major decision for an exact whole line, ratified
    /// strictly after the previous change (including a clear). The caller
    /// runs this inside the transaction that applies the change.
    pub(crate) fn check_setting_decision(
        &self,
        decision: i64,
        by: &str,
        required_line: &str,
        changed_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        let refuse = |why: &str| StoreError::SettingRefused(format!("P-{decision}: {why}"));
        let post = self.post(decision)?;
        if post.kind != PostKind::Decision || post.sender != by {
            return Err(refuse("the decision must be the caller's own post"));
        }
        // Promoting a minor post later is not posting it as major.
        let posted_major: bool = self.conn.query_row(
            "SELECT major AND NOT promoted FROM posts WHERE id = ?1",
            [decision],
            |row| row.get(0),
        )?;
        if !posted_major {
            return Err(refuse("the decision must be posted as major"));
        }
        if matches!(self.decision_standing(&post)?, DecisionStanding::Replaced) {
            return Err(refuse("the decision is replaced"));
        }
        let objected: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE topic = ?1 AND verdict = 'objection')",
            [decision],
            |row| row.get(0),
        )?;
        if objected {
            return Err(refuse("the decision has a standing objection"));
        }
        let Some(ratifier) = self.ratifier_of(decision)? else {
            return Err(refuse("the decision is not ratified"));
        };
        if ratifier == by || ratifier != post.addressee || !self.is_role(&ratifier) {
            return Err(refuse(
                "the ratifier must be the addressed role, never the caller",
            ));
        }
        let trim = |line: &str| {
            line.trim_matches(|c: char| c.is_whitespace() || c == '`')
                .to_string()
        };
        if !post.body.lines().any(|line| trim(line) == required_line) {
            return Err(refuse(
                "the decision must hold the dry run's new line as a whole line",
            ));
        }
        let ratified_at = self.decision_in_force_at(&post)?;
        if changed_at.is_some_and(|at| ratified_at <= at) {
            return Err(refuse(
                "the decision must be ratified after the key's last change, a clear included",
            ));
        }
        Ok(())
    }
}
