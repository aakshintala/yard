//! `--fyi` and the posts that reached a role without starting it
//! (roles.md section 3, t-1464, t-1465): the names it takes, and each post
//! that `--fyi` or the rule for a role's thread post kept from starting a
//! role, and each reaction's item that starts nothing (t-1794), recorded as
//! the post is written and listed until a run of the role has been shown it.
//! What was shown is the sessions' own `shown_seq` (section 10).
//!
//! Edit it for: who `--fyi` may name, what counts as a post that reached a role without starting
//! it, which of those a brief still has to list, and when a role's reply that names nobody
//! reaches no one.

use rusqlite::params;

use super::{NewPost, Post, Store, StoreError};
use crate::store::commitments::YARDD;
use crate::store::{LANE, OWNER};

impl Store {
    /// The names of `--fyi`, each once: configured roles only, none that
    /// `--ask` or `--to` names too, and none on a note to `lane`.
    pub(super) fn check_fyi(
        &self,
        new: &NewPost,
        tags: &[String],
        fyi: &[String],
    ) -> Result<Vec<String>, StoreError> {
        let mut names: Vec<String> = Vec::new();
        for name in fyi {
            let refused = if name == OWNER {
                Some("--fyi takes configured roles only: write --to owner".to_string())
            } else if !self.routing.roles.contains(name) {
                Some(format!(
                    "{name} is not a configured role: --fyi takes configured roles only"
                ))
            } else if tags.contains(name) || new.addressee.as_ref() == Some(name) {
                Some(format!(
                    "{name} is named by both --ask (or --to) and --fyi: --ask starts it and \
                     --fyi does not, so give one"
                ))
            } else if new.addressee.as_deref() == Some(LANE) {
                Some("a post to lane takes no --fyi".to_string())
            } else {
                None
            };
            if let Some(why) = refused {
                return Err(StoreError::Board(why));
            }
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        Ok(names)
    }

    /// Refuse a role's reply that names nobody in the thread of `root` when
    /// no one would read it: no other role is in the thread and the owner
    /// has not posted there. A thread `yardd` opened takes it: the reply is
    /// the record of what the role did, and marks an alert delivered
    /// (D-1466-1).
    pub(super) fn check_reaches_someone(
        &self,
        sender: &str,
        root: &Post,
    ) -> Result<(), StoreError> {
        if !self.is_role(sender) || root.sender == YARDD || root.sender == OWNER {
            return Ok(());
        }
        let other_role = self
            .subscribers(root.id)?
            .iter()
            .any(|name| name != sender && self.is_role(name));
        if other_role
            || self
                .topic_replies(root.id)?
                .iter()
                .any(|post| post.sender == OWNER)
        {
            return Ok(());
        }
        Err(StoreError::Board(format!(
            "this reply would reach nobody: no other role is in thread P-{} and the owner has \
             not posted there; name who it is for with --ask <role>, --fyi <role> or --to owner",
            root.id
        )))
    }

    /// `post` did not start `role`: its `--fyi` names it, the post does not
    /// concern it, or it is the item for a reaction to a post of the role
    /// that waits for no answer. For the caller's transaction.
    pub(in crate::store) fn record_fyi_unstarted(
        &self,
        post: i64,
        role: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO fyi_unstarted (post, role) VALUES (?1, ?2)",
            params![post, role],
        )?;
        Ok(())
    }

    /// The posts that did not start `role` and that no run of it has been
    /// shown, newest first: written after every prompt its sessions were
    /// given, and given to none while it ran. `read_at` is the `shown_seq`
    /// the prompt that lists them will record: a post written after it, while
    /// that prompt is built, is left to the next one. A status note's and a
    /// self-improvement run's sessions carry no such list, so their cursors
    /// say nothing about it (D-1464-1).
    pub fn unshown_fyi(&self, role: &str, read_at: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT post FROM (
                 SELECT u.post, (SELECT MIN(w.seq) FROM writes w
                                 WHERE w.kind = 'post' AND w.ref = u.post) AS seq
                 FROM fyi_unstarted u WHERE u.role = ?1)
             WHERE seq <= ?2
               AND seq > (SELECT COALESCE(MAX(s.shown_seq), 0) FROM sessions s
                          WHERE s.role = ?1 AND s.kind <> 'improve'
                            AND NOT EXISTS (SELECT 1 FROM activations a
                                            WHERE a.session_id = s.id
                                              AND a.subject_kind = 'status'))
             ORDER BY post DESC",
        )?;
        let ids = statement.query_map(params![role, read_at], |row| row.get::<_, i64>(0))?;
        let mut posts = Vec::new();
        for id in ids {
            let id = id?;
            if !self.post_given_to_role(role, id)? {
                posts.push(self.post(id)?);
            }
        }
        Ok(posts)
    }
}
