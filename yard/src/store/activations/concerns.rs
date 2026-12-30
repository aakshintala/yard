//! Which subscribers of a thread a role's post there starts
//! (`docs/design/roles.md` section 3, t-1465), and what `yard post` tells
//! the sender of it.
//!
//! Holds: the rule a role's thread post is held to, read by the queuing of
//! activations (`wake.rs`) and by `Store::post_activations`.
//!
//! Edit it for: which subscribers a role's post starts, or what its sender
//! is told.

use rusqlite::{OptionalExtension, params};

use crate::store::{Post, PostActivation, PostKind, Store, StoreError};

/// What a role's post does about the other roles of its thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostReach {
    /// The roles it starts, whatever they are doing now.
    pub(crate) starts: Vec<String>,
    /// The thread's other subscribed roles, which read it on a later run.
    pub(crate) reads_later: Vec<String>,
}

impl Store {
    /// Whether `post`, in the thread rooted at `thread`, may start `role`,
    /// which did not write it. A post from anyone but a configured role
    /// may. A role's post may when it names `role` (the addressee, a `--to`
    /// name, or a root to `all`); replies with `--reply-to` to a question
    /// or decision of `role`, or to a post of `role` naming the writer; or
    /// `role`'s last run on the thread declared it was waiting on the
    /// writer (D-1462-1). `--fyi` is the caller's to check.
    pub(in crate::store) fn post_concerns(
        &self,
        post: &Post,
        thread: i64,
        role: &str,
    ) -> Result<bool, StoreError> {
        let names = |post: &Post, name: &str| {
            post.addressee == name || post.tags.iter().any(|tag| tag == name)
        };
        if !self.is_role(&post.sender)
            || names(post, role)
            || post.id == thread && post.addressee == "all"
        {
            return Ok(true);
        }
        if let Some(id) = post.reply_to {
            let replied = self.post(id)?;
            if replied.sender == role
                && (matches!(replied.kind, PostKind::Question | PostKind::Decision)
                    || names(&replied, &post.sender))
            {
                return Ok(true);
            }
        }
        self.waits_on(role, thread, &post.sender)
    }

    /// Record a role's `post` for each activating subscriber of its thread
    /// that the rule does not start: its `--fyi` names it, it does not
    /// concern it, or the thread is a park's, which starts its taker only,
    /// and nobody once settled. A post that concerns a role which only its
    /// budget or an attached session keeps from starting is not recorded
    /// (D-1464-1). Not for a stand-up's thread. For the caller's transaction.
    pub(super) fn record_unconcerned(&self, post: &Post) -> Result<(), StoreError> {
        if !self.is_role(&post.sender) || post.topic.is_none() && !self.is_root(post)? {
            return Ok(());
        }
        let topic = self.topic(post.id)?;
        let park = topic.root.kind == PostKind::Park;
        for role in &topic.subscribers {
            if *role == post.sender || self.activating(role).is_none() {
                continue;
            }
            if post.fyi.contains(role)
                || park && (!topic.open || *role != topic.root.addressee)
                || !self.post_concerns(post, topic.root.id, role)?
            {
                self.record_fyi_unstarted(post.id, role)?;
            }
        }
        Ok(())
    }

    /// Whether the newest ended run of `role` that had `thread` as its
    /// subject, or posted in it, ended with a declared wait on `on`.
    fn waits_on(&self, role: &str, thread: i64, on: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "WITH thread_posts AS MATERIALIZED (
                     SELECT id, activation FROM posts
                     WHERE (id = ?2 AND topic IS NULL) OR topic = ?2
                 ), candidates AS (
                     SELECT a.id FROM activations a INDEXED BY activations_subject
                     WHERE a.role = ?1 AND a.subject_kind IN ('topic', 'post')
                       AND a.subject_id = ?4
                     UNION
                     SELECT a.id FROM thread_posts s CROSS JOIN activations a INDEXED BY activations_subject
                     WHERE a.role = ?1 AND a.subject_kind IN ('topic', 'post')
                       AND a.subject_id = CAST(s.id AS TEXT)
                     UNION
                     SELECT activation FROM thread_posts WHERE activation IS NOT NULL
                 )
                 SELECT a.end_reason = 'waiting' AND a.declared_on IS ?3
                 FROM candidates c CROSS JOIN activations a ON a.id = c.id
                 WHERE a.role = ?1 AND a.ended_at IS NOT NULL
                 ORDER BY a.ended_at DESC, a.id DESC LIMIT 1",
                params![role, thread, on, thread.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Who `post` starts and which other roles of its thread read it later;
    /// None unless a configured role wrote it. A role that is running,
    /// queued, at its limit or attached to the thread is still one the post
    /// starts; a role with no daily budget is not. A stand-up's thread and
    /// a settled park's start nothing from a role's post.
    pub(crate) fn post_reach(&self, post: &Post) -> Result<Option<PostReach>, StoreError> {
        if !self.is_role(&post.sender) {
            return Ok(None);
        }
        let mut starts: Vec<String> = self
            .post_activations(post)?
            .into_iter()
            .filter_map(|activation| match activation {
                PostActivation::Starts(role) => Some(role),
                PostActivation::Unbudgeted(_) => None,
            })
            .collect();
        let thread = match post.topic {
            Some(root) => Some(root),
            None => self.is_root(post)?.then_some(post.id),
        };
        let mut reads_later = Vec::new();
        if let Some(root) = thread {
            let topic = self.topic(root)?;
            if self.standup_of_topic(root)?.is_some() {
                starts.clear();
            } else if topic.root.kind == PostKind::Park {
                starts.retain(|role| topic.open && *role == topic.root.addressee);
            }
            reads_later = topic.subscribers;
            reads_later.retain(|name| {
                *name != post.sender && self.is_role(name) && !starts.contains(name)
            });
        }
        Ok(Some(PostReach {
            starts,
            reads_later,
        }))
    }
}
