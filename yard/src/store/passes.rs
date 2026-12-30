//! A role's pass on a post it was woken on (roles.md section 3, "How an
//! activation ends"; D-1142-1): `yard topic pass <post> --why <line>`
//! records on the caller's activation that it read the post and has
//! nothing to add. On a post or topic it declares the activation settled;
//! in a shared sweep it handles one role-post member without ending the run.
//! The sweep member stores the pass reason for its recipient; a post or topic
//! pass is a column of the activation, never a row on the topic.
//!
//! Holds: the pass and its refusals.
//!
//! Edit it for: what a pass may settle, or what it records.

use serde::Serialize;

use super::lessons::SubjectKind;
use super::posts::OWNER;
use super::{ActivationState, PostKind, Store, StoreError, SweepItem, Wake};

/// The longest `--why` taken, in bytes after trimming.
pub(crate) const PASS_WHY_MAX_BYTES: usize = 200;

/// A pass: the post read, and why the role has nothing to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Pass {
    pub(crate) post: i64,
    pub(crate) why: String,
    /// A thread the caller may leave, if it is not its own.
    #[serde(skip)]
    pub(crate) unsubscribe: Option<i64>,
}

impl Store {
    /// Record on the caller's activation that it read `post` and has
    /// nothing to add, for `why`. The post is the activation's `post`
    /// subject, or for a `topic` subject a post by another writer since the
    /// role last posted there. Refused when any such post is one the owner
    /// addressed to the role by name, or wrote in the role's standing
    /// topic: those need a reply (D-1142-1, 2). A second pass
    /// replaces the first.
    pub(crate) fn pass_post(&self, post: i64, why: &str) -> Result<Pass, StoreError> {
        let refuse = |text: String| Err(StoreError::Activation(text));
        let why = why.trim();
        if why.is_empty() || why.contains('\n') || why.len() > PASS_WHY_MAX_BYTES {
            return refuse(format!(
                "--why is one line of 1 to {PASS_WHY_MAX_BYTES} bytes: why you have nothing to add"
            ));
        }
        let Some(id) = self.caller_activation() else {
            return refuse("yard topic pass runs from an activation's token".to_string());
        };
        let tx = self.join()?;
        let row = self.activation(id)?;
        if row.state != ActivationState::Running {
            return refuse(format!("activation A-{id} is not running"));
        }
        let subject = row.subject()?;
        if subject.kind == SubjectKind::Due && subject.wake == Some(Wake::Sweep) {
            let batch = subject
                .id
                .ok_or_else(|| StoreError::Activation("sweep has no batch".into()))?;
            let member = self
                .current_sweep_items(batch)?
                .into_iter()
                .any(|item| matches!(item, SweepItem::Post(p) if p == post));
            if !member {
                return refuse(format!(
                    "P-{post} is not an open role post in this sweep; alerts, reminders and stopped tickets have their own commands"
                ));
            }
            let passed = self.post(post)?;
            if passed.sender == OWNER
                || passed.kind != PostKind::Post
                || !self.is_role(&passed.sender)
            {
                return refuse(format!(
                    "post {post} is not a role post: owner posts and alerts need their own handling"
                ));
            }
            self.conn.execute("UPDATE role_batch_members SET pass_why = ?3 WHERE batch = ?1 AND kind = 'post' AND item = ?2", rusqlite::params![batch, post, why])?;
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Ok(Pass {
                post,
                why: why.to_string(),
                unsubscribe: None,
            });
        }
        // The posts that woke it: for a post subject that post; for a topic
        // subject the topic's posts by others since the role last posted
        // there. The pass must be on one of them, and an owner post to the
        // role in the window needs a reply whichever post is passed.
        let window: Vec<super::Post> = match (subject.kind, subject.id) {
            (SubjectKind::Post, Some(subject)) => vec![self.post(subject)?],
            (SubjectKind::Topic, Some(topic)) => {
                let thread = self.topic(topic)?;
                let all: Vec<_> = std::iter::once(thread.root).chain(thread.replies).collect();
                let since = (all.iter())
                    .filter(|each| each.sender == row.role)
                    .map(|each| each.id)
                    .max()
                    .unwrap_or(0);
                (all.into_iter())
                    .filter(|each| each.id > since && each.sender != row.role)
                    .collect()
            }
            _ => {
                return refuse(format!(
                    "a pass settles a post or a topic; A-{id} was woken on {}, which a clean \
                     exit settles",
                    row.subject
                ));
            }
        };
        if !window.iter().any(|each| each.id == post) {
            return refuse(format!(
                "post {post} is not what A-{id} was woken on ({})",
                row.subject
            ));
        }
        let direct = match window.first() {
            Some(post) => self.split_direct_role(post.topic.unwrap_or(post.id))?,
            None => None,
        };
        if let Some(owed) = window.iter().find(|each| {
            each.sender == OWNER
                && (each.addressee == row.role || direct.as_ref() == Some(&row.role))
        }) {
            return refuse(format!(
                "post {} is the owner's to {}: it needs a reply, not a pass",
                owed.id, row.role
            ));
        }
        // An alias of `yard activation end --settled --why`: one store path,
        // so the same refusal while the store holds the subject open.
        if let Some(open) = self.held_open(&row, subject)? {
            return refuse(open);
        }
        let passed = self.post(post)?;
        let root_id = passed.topic.unwrap_or(passed.id);
        let root = self.post(root_id)?;
        let owner_addressed: bool = direct.as_ref() == Some(&row.role)
            || self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts p WHERE (p.id = ?1 OR p.topic = ?1)
                 AND p.sender = 'owner' AND (p.addressee = ?2 OR ?2 IN (SELECT value FROM json_each(p.tags))))",
                rusqlite::params![root_id, row.role],
                |row| row.get(0),
            )?;
        let unsubscribe = (root.sender != row.role && !owner_addressed).then_some(root_id);
        self.write_declaration(id, super::EndReason::Settled, None, why, Some(post))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Pass {
            post,
            why: why.to_string(),
            unsubscribe,
        })
    }
}
