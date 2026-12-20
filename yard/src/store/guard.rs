//! The decision guard (`docs/design/roles.md`, section 5; ticket R7,
//! D-172-1): an activation that records a decision is refused while another
//! session recorded one it has not read. `seen_at` is set when its brief is
//! built and moved by `yard read --decisions` ([`Store::read_new_decisions`]).
//!
//! A `ticket` decision (a decision post, `yard answer`, `yard settle`) is
//! refused when the same role recorded a decision on the same ticket after
//! `seen_at`; a `repo` decision when any role recorded a `repo` decision in
//! that repo after `seen_at`. A decision this activation recorded itself
//! never counts: "own" is by activation id, so two activations of one role
//! still guard each other. The id minted for a decision post (t-1231) is
//! not listed beside the post.
//!
//! A decision delivered to the activation while it ran (a `sends` row
//! answered `sent` or `held`, `docs/design/harness.md` section 2) counts as
//! read, whatever `seen_at` says; delivery never moves `seen_at`.
//!
//! Times are milliseconds, so a decision and a `seen_at` can share one. A
//! decision is therefore stamped after every `seen_at` ([`Store::decision_at`])
//! and a `seen_at` is never earlier than a decision it covers
//! ([`Store::horizon`]): `at > seen_at` then means "recorded after the read".

use rusqlite::{OptionalExtension, params};

use super::commitments::format_at;
use super::posts::COLUMNS;
use super::posts::row_post;
use super::reach::RepoDecision;
use super::{Post, Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// The first bytes of a decision's text a refusal lists.
const LISTED_MAX: usize = 200;

fn listed(name: &str, by: &str, at: i64, text: &str) -> String {
    let text = text.trim().replace('\n', " ");
    let text = match text.char_indices().nth(LISTED_MAX) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    };
    format!("- {name} by {by}, {}: {text}", format_at(Timestamp(at)))
}

impl Store {
    /// The activation this store writes for, when it is `role`'s, and its
    /// `seen_at`.
    fn deciding(&self, role: &str) -> Result<Option<(i64, i64)>, StoreError> {
        let Some((id, _)) = self.activation.as_ref().filter(|(_, own)| own == role) else {
            return Ok(None);
        };
        let seen: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT seen_at FROM activations WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(seen.flatten().map(|seen| (*id, seen)))
    }

    /// Refuse a decision `role` records from an activation on `ticket`, or,
    /// for a `repo` decision, in `repo`, when another session recorded one
    /// the activation has not read (section 5). The error lists them and
    /// the read that clears it. For the caller's transaction.
    pub(super) fn guard_decision(
        &self,
        role: &str,
        ticket: Option<TicketId>,
        repo: Option<&str>,
    ) -> Result<(), StoreError> {
        let Some((activation, seen)) = self.deciding(role)? else {
            return Ok(());
        };
        let mut lines = Vec::new();
        let mut reads = Vec::new();
        // A decision delivered to this session while it ran was shown to it
        // (`docs/design/harness.md` section 2).
        let delivered = self.delivered_to_activation(activation)?;
        let shown = |name: &str| delivered.iter().any(|item| item == name);
        if let Some(ticket) = ticket {
            let mut statement = self.conn.prepare(
                "SELECT 'P-' || id, sender, at, body FROM posts
                 WHERE kind = 'decision' AND ticket = ?1 AND sender = ?2 AND at > ?3
                   AND activation IS NOT ?4
                 UNION ALL
                 SELECT 'D-' || ticket_id || '-' || n, decided_by, at, text FROM decisions
                 WHERE ticket_id = ?1 AND decided_by = ?2 AND at > ?3 AND activation IS NOT ?4
                   AND retracted_at IS NULL AND (kind != 'team' OR ratified_by IS NOT NULL)
                   AND post IS NULL
                 ORDER BY 3, 1",
            )?;
            let found = statement
                .query_map(params![ticket.0, role, seen, activation], |row| {
                    let name = row.get::<_, String>(0)?;
                    Ok((
                        listed(
                            &name,
                            &row.get::<_, String>(1)?,
                            row.get(2)?,
                            &row.get::<_, String>(3)?,
                        ),
                        name,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|(_, name)| !shown(name))
                .map(|(line, _)| line)
                .collect::<Vec<_>>();
            if !found.is_empty() {
                lines.extend(found);
                reads.push(format!("`yard read --decisions --ticket {ticket}`"));
            }
        }
        if let Some(repo) = repo {
            let found: Vec<String> = self
                .repo_decisions_since(Some(repo), seen)?
                .iter()
                .filter(|(post, by)| *by != Some(activation) && !shown(&format!("P-{}", post.id)))
                .map(|(post, _)| {
                    listed(
                        &format!("P-{}", post.id),
                        &post.sender,
                        post.at.0,
                        &post.body,
                    )
                })
                .collect();
            if !found.is_empty() {
                lines.extend(found);
                reads.push(format!("`yard read --decisions --repo {repo}`"));
            }
        }
        if lines.is_empty() {
            return Ok(());
        }
        Err(StoreError::UnreadDecisions(format!(
            "decisions recorded since you last read them ({}):\n{}\nread them with {}, then decide again",
            format_at(Timestamp(seen)),
            lines.join("\n"),
            reads.join(" and ")
        )))
    }

    /// The `repo` decision posts recorded after `seen`, in `repo` when
    /// given, oldest first, with the activation that wrote each.
    fn repo_decisions_since(
        &self,
        repo: Option<&str>,
        seen: i64,
    ) -> Result<Vec<(Post, Option<i64>)>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS}, activation FROM posts
             WHERE kind = 'decision' AND reach = 'repo' AND at > ?1 AND (?2 IS NULL OR repo = ?2)
             ORDER BY id"
        ))?;
        let rows = statement.query_map(params![seen, repo], |row| {
            Ok((row_post(row)?, row.get(super::posts::COLUMN_COUNT)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The stamp of a decision written now: the clock, or one millisecond
    /// past the latest `seen_at` of any activation when the clock has not
    /// moved on, so no decision shares a stamp with a read it follows.
    pub(super) fn decision_at(&self) -> Result<Timestamp, StoreError> {
        let latest: Option<i64> =
            self.conn
                .query_row("SELECT MAX(seen_at) FROM activations", [], |row| row.get(0))?;
        Ok(Timestamp(
            self.now().0.max(latest.map_or(i64::MIN, |at| at + 1)),
        ))
    }

    /// What a read made now covers: the clock, or the stamp of the latest
    /// decision when that is later (see [`Store::decision_at`]).
    fn horizon(&self) -> Result<i64, StoreError> {
        let latest: Option<i64> = self.conn.query_row(
            "SELECT MAX(at) FROM (
                 SELECT at FROM posts WHERE kind = 'decision'
                 UNION ALL SELECT at FROM decisions)",
            [],
            |row| row.get(0),
        )?;
        Ok(self.now().0.max(latest.unwrap_or(i64::MIN)))
    }

    /// Set activation `id`'s `seen_at` to what a read made now covers. The
    /// engine calls it before it builds the brief, so a decision recorded
    /// while the brief is built is stamped after `seen_at` and is guarded.
    pub fn mark_seen(&self, id: i64) -> Result<(), StoreError> {
        let tx = self.join()?;
        self.conn.execute(
            "UPDATE activations SET seen_at = ?2 WHERE id = ?1",
            params![id, self.horizon()?],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Activation `id`'s `seen_at`, for tests.
    #[cfg(test)]
    pub(crate) fn seen_at_of(&self, id: i64) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT seen_at FROM activations WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Give activation `id` the decision horizon of activation `from`, the
    /// one whose session it resumes with a one-line prompt: that prompt
    /// shows no decision, so the session has read only what `from` had
    /// (t-1074). Decisions recorded since stay guarded until read. Returns
    /// the horizon `id` had, for [`Store::restore_seen`] when the resume
    /// does not launch. Call it before the resumed job can run a command.
    pub fn carry_seen(&self, id: i64, from: i64) -> Result<Option<i64>, StoreError> {
        let tx = self.join()?;
        let prior = self.conn.query_row(
            "SELECT seen_at FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "UPDATE activations
                SET seen_at = COALESCE((SELECT seen_at FROM activations WHERE id = ?2), seen_at)
              WHERE id = ?1",
            params![id, from],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(prior)
    }

    /// Put activation `id`'s `seen_at` back to `at`, the value
    /// [`Store::carry_seen`] returned, when the resume it was for failed.
    pub fn restore_seen(&self, id: i64, at: Option<i64>) -> Result<(), StoreError> {
        let tx = self.join()?;
        self.conn.execute(
            "UPDATE activations SET seen_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// What `yard read --decisions` does for an activation, in any form:
    /// the `repo` decisions recorded in any repo after its `seen_at`, its
    /// own included, oldest first, which the read prints marked new, and
    /// `seen_at` moved to what the read covers. Nothing, and no change, for
    /// a caller that is not an activation.
    pub fn read_new_decisions(&self) -> Result<Vec<RepoDecision>, StoreError> {
        let Some((id, role)) = self.activation.clone() else {
            return Ok(Vec::new());
        };
        let Some((_, seen)) = self.deciding(&role)? else {
            return Ok(Vec::new());
        };
        let tx = self.join()?;
        let new: Vec<i64> = self
            .repo_decisions_since(None, seen)?
            .iter()
            .map(|(post, _)| post.id)
            .collect();
        let decisions = self
            .repo_decisions(None, None)?
            .into_iter()
            .filter(|decision| new.contains(&decision.post.id))
            .collect();
        self.conn.execute(
            "UPDATE activations SET seen_at = ?2 WHERE id = ?1",
            params![id, self.horizon()?],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(decisions)
    }
}
