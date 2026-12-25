//! What a role session's model is picked from (`docs/design/roles.md`,
//! section 10, "The model of a session"): the session's stored wake key,
//! whether an owner's words caused a run, and what a post a wake is on asks
//! of its role.
//!
//! Holds: The store's side of models by wake reason.
//!
//! Edit it for: What is kept or read to pick a session's model. The rules
//! that pick it are in `activations/wake_model.rs`.

use rusqlite::{OptionalExtension, params};

use super::posts::OWNER;
use super::{ActivationState, Post, PostKind, Store, StoreError};

impl Store {
    /// The wake key session `id` holds: `None` before its first run.
    pub fn session_wake_key(&self, id: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT wake_key FROM sessions WHERE id = ?1", [id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten())
    }

    pub fn set_session_wake_key(&self, id: i64, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET wake_key = ?2 WHERE id = ?1",
            params![id, key],
        )?;
        Ok(())
    }

    /// Whether `post` is the owner's own words: a post, reply, answer or
    /// decision of theirs, and no lane's.
    pub(crate) fn owners_own(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.sender == OWNER
            && !matches!(post.kind, PostKind::Park | PostKind::Due | PostKind::Event)
            && !self.post_by_lane(post.id)?)
    }

    /// Run `queueing` for `post`: each activation it queues is caused by the
    /// owner when the post is the owner's own.
    pub(super) fn caused_by<T>(
        &self,
        post: &Post,
        queueing: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let before = self
            .owner_wake
            .replace(self.owner_wake.get() || self.owners_own(post)?);
        let out = queueing();
        self.owner_wake.set(before);
        out
    }

    /// An owner's words caused activation `id`: this run when it is queued,
    /// the one that follows it when it runs already.
    pub(super) fn mark_owner_caused(&self, id: i64) -> Result<(), StoreError> {
        let column = match self.activation(id)?.state {
            ActivationState::Running => "owner_again",
            _ => "owner_caused",
        };
        self.conn.execute(
            &format!("UPDATE activations SET {column} = 1 WHERE id = ?1"),
            [id],
        )?;
        Ok(())
    }

    /// Carry to `next`, the run that follows `ended`, what the owner caused:
    /// what arrived while `ended` ran, and for a restart its own cause too.
    pub(super) fn carry_owner_cause(
        &self,
        ended: i64,
        next: i64,
        restart: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET owner_caused =
                 (SELECT owner_again OR (?3 AND owner_caused) FROM activations WHERE id = ?1)
             WHERE id = ?2",
            params![ended, next, restart],
        )?;
        Ok(())
    }

    pub fn activation_owner_caused(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT owner_caused FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Whether this post is a second-review alert or reminder.
    pub fn post_is_second_review(&self, id: i64) -> Result<bool, StoreError> {
        let post = self.post(id)?;
        let root = match post.topic {
            Some(id) => self.post(id)?,
            None => post.clone(),
        };
        Ok([&post, &root].iter().any(|post| {
            post.detail
                .as_deref()
                .and_then(|detail| detail.lines().last())
                .is_some_and(|line| {
                    ["second-review ", "second-review-late "]
                        .iter()
                        .any(|key| line.starts_with(&super::cards::key_line(key)))
                })
        }))
    }

    /// Whether the post with `id` asks more of `role` than a cheap model is
    /// for: its thread holds a major decision `role` has yet to ratify, or
    /// is a second-review alert or its reminder.
    pub fn post_needs_normal_model(&self, id: i64, role: &str) -> Result<bool, StoreError> {
        let post = self.post(id)?;
        let root = match post.topic {
            Some(root) => self.post(root)?,
            None => post,
        };
        let second_review = [Some(&root), Some(&self.post(id)?)]
            .into_iter()
            .flatten()
            .any(|post| {
                // The card's last detail line is its key.
                post.detail
                    .as_deref()
                    .and_then(|detail| detail.lines().last())
                    .is_some_and(|line| {
                        ["second-review ", "second-review-late "]
                            .iter()
                            .any(|key| line.starts_with(&super::cards::key_line(key)))
                    })
            });
        if second_review {
            return Ok(true);
        }
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM posts p
                  WHERE (p.id = ?1 OR p.topic = ?1) AND p.addressee = ?2
                    AND p.major = 1 AND {} AND NOT {})",
                super::major::unratified("p"),
                super::major::replaced("p")
            ),
            params![root.id, role],
            |row| row.get(0),
        )?)
    }

    /// Whether no session of `role` was given post `id`, or the run that
    /// had it did not take it.
    pub fn post_new_to_role(&self, role: &str, id: i64) -> Result<bool, StoreError> {
        Ok(!self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_posts p JOIN sessions s ON s.id = p.session
                           WHERE p.post = ?2 AND s.role = ?1 AND p.unread = 0)
                 OR (EXISTS(SELECT 1 FROM sends d JOIN activations a ON a.id = d.activation
                            WHERE d.item = 'P-' || ?2 AND a.role = ?1
                              AND (d.state = 'sent' OR (d.state = 'held'
                                   AND (a.end_reason IS NULL
                                        OR a.end_reason IN ('settled', 'waiting', 'unsettled')))))
                     AND NOT EXISTS(SELECT 1 FROM session_posts p
                                    JOIN sessions s ON s.id = p.session
                                    WHERE p.post = ?2 AND s.role = ?1 AND p.unread = 1))",
            params![role, id],
            |row| row.get::<_, bool>(0),
        )?)
    }

    /// Record that activation `id` starts on `model` after all, before its
    /// job is launched.
    pub fn set_activation_model(
        &self,
        id: i64,
        model: &str,
        family: &str,
        prompt_cache: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET model = ?2, family = ?3, prompt_cache = ?4 WHERE id = ?1",
            params![id, model, family, prompt_cache],
        )?;
        Ok(())
    }
}
