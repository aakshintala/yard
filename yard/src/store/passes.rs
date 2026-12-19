//! A role's pass on a post it was woken on (roles.md section 3, "How an
//! activation ends"; D-1142-1): `yard topic pass <post> --why <line>`
//! records on the caller's activation that it read the post and has
//! nothing to add, so a clean exit ends it `settled` with no post. The
//! pass is a column of the activation, never a row on the topic.
//!
//! Holds: the pass and its refusals.
//!
//! Edit it for: what a pass may settle, or what it records.

use rusqlite::params;
use serde::Serialize;

use super::lessons::SubjectKind;
use super::posts::OWNER;
use super::{ActivationState, Store, StoreError};

/// The longest `--why` taken, in bytes after trimming.
pub const PASS_WHY_MAX_BYTES: usize = 200;

/// A pass: the post read, and why the role has nothing to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pass {
    pub post: i64,
    pub why: String,
}

impl Store {
    /// Record on the caller's activation that it read `post` and has
    /// nothing to add, for `why`. The post is the activation's `post`
    /// subject, or a post in its `topic` subject. Refused on a post the
    /// owner addressed to the role by name, or wrote in the role's
    /// standing topic: those need a reply (D-1142-1, 2). A second pass
    /// replaces the first.
    pub fn pass_post(&self, post: i64, why: &str) -> Result<Pass, StoreError> {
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
        let read = self.post(post)?;
        let root = read.topic.unwrap_or(read.id);
        let subject = row.subject()?;
        let woken = match (subject.kind, subject.id) {
            (SubjectKind::Post, Some(subject)) => subject == post,
            (SubjectKind::Topic, Some(topic)) => topic == root,
            _ => {
                return refuse(format!(
                    "a pass settles a post or a topic; A-{id} was woken on {}, which a clean \
                     exit settles",
                    row.subject
                ));
            }
        };
        if !woken {
            return refuse(format!(
                "post {post} is not what A-{id} was woken on ({})",
                row.subject
            ));
        }
        if read.sender == OWNER
            && (read.addressee == row.role || self.standing_topic(&row.role)? == Some(root))
        {
            return refuse(format!(
                "post {post} is the owner's to {}: it needs a reply, not a pass",
                row.role
            ));
        }
        self.conn.execute(
            "UPDATE activations SET pass_post = ?2, pass_why = ?3 WHERE id = ?1",
            params![id, post, why],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Pass {
            post,
            why: why.to_string(),
        })
    }
}
