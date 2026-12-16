//! Permission requests: a tool call a role's session asked for, put to the
//! owner (`docs/design/harness.md`, Amendment 2026-12-05, ticket H12).
//!
//! A request waits until the owner answers it once, `allow` or `deny`, or
//! until its session can no longer take the answer, when it is `expired`.
//! Each step writes one record to `audit`: `permission.asked`,
//! `permission.answered` and `permission.expired`.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::json;

use super::posts::{OWNER, Post, PostKind};
use super::{Store, StoreError};
use crate::types::Timestamp;

/// Why a waiting request expired (D-283-1, 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpiredWhy {
    /// No answer in `[owner] permission_wait_secs`.
    Timeout,
    /// The activation ended: its timeout, a stop, or it finished.
    SessionEnded,
    /// The worker carrying the session disconnected.
    WorkerGone,
    /// `yardd` started again: no session from before can take an answer.
    Restart,
}

impl ExpiredWhy {
    pub fn word(self) -> &'static str {
        match self {
            ExpiredWhy::Timeout => "timeout",
            ExpiredWhy::SessionEnded => "session_ended",
            ExpiredWhy::WorkerGone => "worker_gone",
            ExpiredWhy::Restart => "restart",
        }
    }
}

/// What a session asked: the harness tool, its input as the owner is shown
/// it (secret removal done), how many values removal took out, and the
/// model's last words before the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionAsk {
    pub activation: i64,
    pub tool: String,
    pub input: String,
    pub removed: i64,
    pub reason: String,
    pub session: Option<String>,
    /// A hash of the input as asked, for `permission.asked`.
    pub input_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PermissionRequest {
    pub id: i64,
    pub activation: i64,
    pub role: String,
    pub tool: String,
    pub input: String,
    pub removed: i64,
    pub reason: String,
    pub post: Option<i64>,
    pub asked_at: Timestamp,
    pub expires_at: Timestamp,
    /// `waiting`, `allowed`, `denied` or `expired`.
    pub state: String,
    pub note: Option<String>,
    pub why: Option<String>,
    pub answered_at: Option<Timestamp>,
}

/// The outcome of an ask: a stored request, or none because
/// `[owner] permission_open` requests already wait (D-283-1, 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Waiting(Box<PermissionRequest>),
    OverLimit,
}

const COLUMNS: &str = "id, activation, role, tool, input, removed, reason, post, asked_at, \
     expires_at, state, note, why, answered_at";

fn row_request(row: &Row<'_>) -> rusqlite::Result<PermissionRequest> {
    Ok(PermissionRequest {
        id: row.get(0)?,
        activation: row.get(1)?,
        role: row.get(2)?,
        tool: row.get(3)?,
        input: row.get(4)?,
        removed: row.get(5)?,
        reason: row.get(6)?,
        post: row.get(7)?,
        asked_at: Timestamp(row.get(8)?),
        expires_at: Timestamp(row.get(9)?),
        state: row.get(10)?,
        note: row.get(11)?,
        why: row.get(12)?,
        answered_at: row.get::<_, Option<i64>>(13)?.map(Timestamp),
    })
}

impl Store {
    /// Store a request from a running activation, with its `permission`
    /// post from the role to the owner, which the owner owes, and
    /// `permission.asked`, in one transaction. With `open` requests already
    /// waiting across every session nothing is stored or posted: the
    /// activation's refusal count goes up and the ask is `OverLimit`.
    pub fn ask_permission(
        &self,
        ask: &PermissionAsk,
        wait_ms: i64,
        open: i64,
    ) -> Result<Asked, StoreError> {
        let tx = self.join()?;
        let activation = self.activation(ask.activation)?;
        if activation.state != super::ActivationState::Running {
            return Err(StoreError::Activation(format!(
                "A-{} is not running, so it asks the owner nothing",
                ask.activation
            )));
        }
        let waiting: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM permission_requests WHERE state = 'waiting'",
            [],
            |row| row.get(0),
        )?;
        if waiting >= open {
            self.conn.execute(
                "UPDATE activations SET permissions_refused = permissions_refused + 1
                 WHERE id = ?1",
                [ask.activation],
            )?;
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Ok(Asked::OverLimit);
        }
        let now = self.now();
        let post = self.insert_post(Post {
            id: 0,
            at: now,
            sender: activation.role.clone(),
            addressee: OWNER.to_string(),
            kind: PostKind::Permission,
            ticket: activation.ticket,
            reply_to: None,
            body: permission_body(&activation.role, ask),
            topic: None,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: None,
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO permission_requests
                 (activation, role, tool, input, removed, reason, session, post, asked_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) RETURNING id",
            params![
                ask.activation,
                activation.role,
                ask.tool,
                ask.input,
                ask.removed,
                ask.reason,
                ask.session,
                post.id,
                now.0,
                now.0 + wait_ms,
            ],
            |row| row.get(0),
        )?;
        self.permission_audit(
            &activation.role,
            "permission.asked",
            json!({
                "request": id,
                "activation": ask.activation,
                "role": activation.role,
                "tool": ask.tool,
                "input_hash": ask.input_hash,
            }),
        )?;
        let request = self.permission_request(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Asked::Waiting(Box::new(request)))
    }

    pub fn permission_request(&self, id: i64) -> Result<PermissionRequest, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM permission_requests WHERE id = ?1"),
                [id],
                row_request,
            )
            .optional()?
            .ok_or(StoreError::NoPermission(id))
    }

    /// The request each of `posts` carries, by post id: a thread's
    /// `permission` posts, for the read that draws their cards.
    pub fn permissions_of(
        &self,
        posts: &[i64],
    ) -> Result<std::collections::HashMap<i64, PermissionRequest>, StoreError> {
        let mut found = std::collections::HashMap::new();
        let mut query = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM permission_requests WHERE post = ?1 ORDER BY id DESC LIMIT 1"
        ))?;
        for post in posts {
            if let Some(request) = query.query_row([post], row_request).optional()? {
                found.insert(*post, request);
            }
        }
        Ok(found)
    }

    /// How many requests for the same tool and input were asked before
    /// `request` in the 7 days up to it.
    pub fn asked_before(&self, request: &PermissionRequest) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM permission_requests
             WHERE tool = ?1 AND input = ?2 AND id < ?3 AND asked_at >= ?4",
            params![
                request.tool,
                request.input,
                request.id,
                request.asked_at.0 - 7 * 24 * 60 * 60 * 1000
            ],
            |row| row.get(0),
        )?)
    }

    /// The owner's answer to a waiting request, once: `allow`, or `deny`
    /// with an optional note. A request answered or expired already is
    /// refused with [`StoreError::PermissionAnswered`]. The request's topic
    /// is closed by the owner, so the owner owes no more, and
    /// `permission.answered` is written.
    pub fn answer_permission(
        &self,
        id: i64,
        allow: bool,
        note: Option<&str>,
        by: &str,
    ) -> Result<PermissionRequest, StoreError> {
        let tx = self.join()?;
        let request = self.permission_request(id)?;
        if request.state != "waiting" {
            return Err(StoreError::PermissionAnswered(id));
        }
        let now = self.now();
        // The deadline is checked here, with the answer, and not left to
        // whoever polls: past it the request is `expired` and the answer
        // is refused, and the expiry is kept.
        if request.expires_at <= now {
            self.expire_permission(id, ExpiredWhy::Timeout)?;
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Err(StoreError::PermissionAnswered(id));
        }
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        let (state, answer) = match allow {
            true => ("allowed", "allow"),
            false => ("denied", "deny"),
        };
        let note = note.filter(|_| !allow);
        self.conn.execute(
            "UPDATE permission_requests SET state = ?2, note = ?3, answered_at = ?4 WHERE id = ?1",
            params![id, state, note, now.0],
        )?;
        let line = match (allow, note) {
            (true, _) => "Allowed".to_string(),
            (false, None) => "Denied".to_string(),
            (false, Some(note)) => format!("Denied: {note}"),
        };
        self.close_permission_topic(&request, OWNER, &line)?;
        self.permission_audit(
            by,
            "permission.answered",
            json!({
                "request": id,
                "answer": answer,
                "by": by,
                "waited_ms": now.0 - request.asked_at.0,
            }),
        )?;
        let request = self.permission_request(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(request)
    }

    /// Expire request `id` when it still waits, closing its topic and
    /// writing `permission.expired`. `None` when it was answered or expired
    /// already.
    pub fn expire_permission(
        &self,
        id: i64,
        why: ExpiredWhy,
    ) -> Result<Option<PermissionRequest>, StoreError> {
        let tx = self.join()?;
        let request = self.permission_request(id)?;
        if request.state != "waiting" {
            return Ok(None);
        }
        self.conn.execute(
            "UPDATE permission_requests SET state = 'expired', why = ?2, answered_at = ?3
             WHERE id = ?1",
            params![id, why.word(), self.now().0],
        )?;
        self.close_permission_topic(&request, super::commitments::YARDD, "Not answered")?;
        self.permission_audit(
            super::commitments::YARDD,
            "permission.expired",
            json!({"request": id, "why": why.word()}),
        )?;
        let request = self.permission_request(id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(request))
    }

    /// Expire every waiting request whose wait is over, `timeout`: the ids
    /// expired. `yardd` runs it each tick, so a request is not left open for
    /// the owner when its session's client has stopped asking.
    pub fn expire_due_permissions(&self) -> Result<Vec<i64>, StoreError> {
        let tx = self.join()?;
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM permission_requests
                 WHERE state = 'waiting' AND expires_at <= ?1 ORDER BY id",
            )?
            .query_map([self.now().0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for id in &ids {
            self.expire_permission(*id, ExpiredWhy::Timeout)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ids)
    }

    /// Expire every waiting request of `activation`, or of every activation
    /// when it is `None`: the ids expired.
    pub fn expire_permissions(
        &self,
        activation: Option<i64>,
        why: ExpiredWhy,
    ) -> Result<Vec<i64>, StoreError> {
        let tx = self.join()?;
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM permission_requests
                 WHERE state = 'waiting' AND (?1 IS NULL OR activation = ?1) ORDER BY id",
            )?
            .query_map([activation], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for id in &ids {
            self.expire_permission(*id, why)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(ids)
    }

    /// A close in the request's topic: the owner's answer, or `yardd`'s
    /// "Not answered", written directly, since neither is a party a close
    /// rule knows for a post the role wrote to the owner.
    fn close_permission_topic(
        &self,
        request: &PermissionRequest,
        by: &str,
        line: &str,
    ) -> Result<(), StoreError> {
        let Some(root) = request.post else {
            return Ok(());
        };
        if self.refuse_closed(root).is_err() {
            return Ok(());
        }
        let root = self.post(root)?;
        let addressee = match by == root.sender {
            true => root.addressee.clone(),
            false => root.sender.clone(),
        };
        self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee,
            kind: PostKind::Closed,
            ticket: root.ticket,
            reply_to: Some(root.id),
            body: line.to_string(),
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: Some(super::posts::closed_headline(by, Some(line))),
            quiet: false,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
        Ok(())
    }

    fn permission_audit(
        &self,
        actor: &str,
        action: &str,
        subject: serde_json::Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![actor, action, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// The `permission.*` records in `audit`, oldest first: action and
    /// subject.
    pub fn permission_events(&self) -> Result<Vec<(String, serde_json::Value)>, StoreError> {
        let rows: Vec<(String, String)> = self
            .conn
            .prepare(
                "SELECT action, subject FROM audit WHERE action LIKE 'permission.%' ORDER BY seq",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(action, subject)| Ok((action, serde_json::from_str(&subject)?)))
            .collect()
    }
}

/// The post's body: who asks for what, the role's words, and the input as
/// shown. The card draws the request from its row; this is what a reader
/// of the board sees.
fn permission_body(role: &str, ask: &PermissionAsk) -> String {
    let mut body = format!("{role} wants to run {}", ask.tool);
    if !ask.reason.is_empty() {
        body.push_str(&format!("\n\n{role} says: {}", ask.reason));
    }
    body.push_str(&format!("\n\n{}", ask.input));
    if ask.removed > 0 {
        body.push_str(&format!(
            "\n\n{} values hidden: Allow runs the full command",
            ask.removed
        ));
    }
    body
}

#[cfg(test)]
mod tests;
