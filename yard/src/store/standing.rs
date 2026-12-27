//! Which threads are Direct between the owner and one role (roles.md section
//! 10), and what the old `dm` sessions are told. A Direct thread is an
//! ordinary topic in no channel, recorded in `direct_splits`.
//!
//! Edit it for: what makes a thread Direct.

use rusqlite::{OptionalExtension, params};

#[cfg(test)]
use super::commitments::YARDD;
use super::{NewPost, OWNER, Post, PostKind, Store, StoreError};

/// The line `restore` ends with after a compaction of a `dm` session
/// (roles.md section 10).
pub(crate) const STANDING_RESTORE_LINE: &str = "This is your standing topic with the owner. For each \
     matter still open in it, open a topic of its own (with the ticket when there is one) and \
     name that topic here.";

/// Whether an unchannelled thread not recorded as Direct is Direct with `role`, by its subscribers: the owner and that
/// role only, and not a triage note that tags a role (console-api.md, The
/// board). The console's Direct view and the shelf both go by it.
pub(crate) fn direct_by_subscribers(
    no_work: bool,
    subscribers: &[String],
    triage_note: bool,
    tags: &[String],
    role: &str,
) -> bool {
    no_work
        && subscribers.len() == 2
        && subscribers.iter().any(|name| name == OWNER)
        && subscribers.iter().any(|name| name == role)
        && !(triage_note && tags.iter().any(|name| name != OWNER))
}

impl Store {
    /// The role a Direct thread is with, while it is in no channel: one opened
    /// as Direct, or migrated from an old conversation.
    pub(crate) fn split_direct_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT s.role FROM direct_splits s JOIN posts p ON p.id = s.root WHERE s.root = ?1 AND p.work IS NULL",
            [topic], |row| row.get(0),
        ).optional()?)
    }

    /// Run `f` with the Direct rule off: a topic it opens is not recorded as
    /// Direct. For the console's triage note, which goes to the triage role to
    /// be triaged and placed, not to talk with it.
    pub(crate) fn outside_standing<T>(&self, f: impl FnOnce() -> T) -> T {
        let was = self.no_standing.replace(true);
        let out = f();
        self.no_standing.set(was);
        out
    }

    /// Records that the thread of root `post` is Direct, when it is: a note
    /// between the owner and one role or a role's question to the owner, with
    /// no ticket, and any other root that the two alone make Direct in the
    /// console (t-1928, rules 1 and 8). The thread keeps the role whoever is
    /// tagged or subscribed later. The caller has checked that it is in no
    /// channel.
    pub(super) fn record_direct(&self, post: &Post) -> Result<(), StoreError> {
        if post.topic.is_some() || self.no_standing.get() || !self.is_root(post)? {
            return Ok(());
        }
        let sent =
            matches!(post.kind, PostKind::Post | PostKind::Question) && post.ticket.is_none();
        let named = match (post.sender.as_str(), post.addressee.as_str()) {
            (OWNER, role) | (role, OWNER) if sent => Some(role.to_string()),
            _ => None,
        };
        let role = match named {
            Some(role) => Some(role),
            None => self
                .conn
                .query_row(
                    "SELECT direct_role FROM topic_last WHERE root = ?1",
                    [post.id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten(),
        };
        let Some(role) = role.filter(|role| self.is_role(role)) else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO direct_splits (root, role) VALUES (?1, ?2)",
            params![post.id, role],
        )?;
        Ok(())
    }

    /// The role an owner's reply with no tag in a Direct thread is for, to tag
    /// so the post is sent to it, not only reaching it as a subscriber.
    pub(super) fn direct_owed(
        &self,
        new: &NewPost,
        tags: &[String],
    ) -> Result<Option<String>, StoreError> {
        match (new.sender == OWNER, new.kind, new.reply_to, tags.is_empty()) {
            (true, PostKind::Post, Some(id), true) => match self.topic_root(id) {
                Ok(root) => self.split_direct_role(root.id),
                Err(_) => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// What `restore` adds at its end for session `session`: the line of
    /// roles.md section 10 when it is a `dm` session, else nothing.
    pub(crate) fn restore_tail(&self, session: Option<i64>) -> Result<String, StoreError> {
        let Some(session) = session else {
            return Ok(String::new());
        };
        let dm = self.role_session(session)?.kind == "dm";
        Ok(match dm {
            true => format!("\n\n{STANDING_RESTORE_LINE}\n"),
            false => String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::MIGRATIONS;
    use super::super::standing_migration::legacy_standing_topic;
    use super::super::testing::store;
    use super::*;

    const FIX: &str = "202612141600_standing_topic_sender";

    fn note(from: &str, to: &str) -> NewPost {
        NewPost {
            sender: from.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "A note".to_string(),
        }
    }

    #[test]
    fn a_note_between_the_owner_and_a_role_opens_its_own_direct_thread() {
        let (store, _) = store();
        for (new, tags) in [
            (note(OWNER, "flywheel"), vec![]),
            // The CLI also tags a lone `--to` role.
            (note(OWNER, "flywheel"), vec!["flywheel".to_string()]),
            (note(OWNER, "flywheel"), vec!["surveyor".to_string()]),
            (note("flywheel", OWNER), vec![]),
        ] {
            let post = store.new_post_tagged(&new, &tags).unwrap();
            assert_eq!((post.topic, post.reply_to), (None, None), "{tags:?}");
            let role = store.split_direct_role(post.id).unwrap();
            assert_eq!(role.as_deref(), Some("flywheel"), "{tags:?}");
        }
        // One between two roles, and a note to be triaged, are not Direct.
        let roles = store.new_post(&note("flywheel", "surveyor")).unwrap();
        assert_eq!(store.split_direct_role(roles.id).unwrap(), None);
        let triaged = store
            .outside_standing(|| store.new_post(&note(OWNER, "flywheel")))
            .unwrap();
        assert_eq!(store.split_direct_role(triaged.id).unwrap(), None);
    }

    #[test]
    fn a_decision_or_ticket_root_of_the_two_alone_stays_direct_with_a_role_tagged_in() {
        let (store, _) = store();
        let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
        let decision = NewPost {
            kind: PostKind::Decision,
            ..note(OWNER, "flywheel")
        };
        let on_ticket = NewPost {
            ticket: Some(ticket),
            ..note(OWNER, "flywheel")
        };
        for new in [decision, on_ticket] {
            let root = store.new_post(&new).unwrap().id;
            let reply = NewPost {
                addressee: None,
                reply_to: Some(root),
                ..note(OWNER, "flywheel")
            };
            store
                .new_post_tagged(&reply, &["surveyor".to_string()])
                .unwrap();
            let role = store.split_direct_role(root).unwrap();
            assert_eq!(role.as_deref(), Some("flywheel"), "{:?}", new.kind);
            assert_eq!(store.direct_page("flywheel", None, 1).unwrap(), [root]);
        }
    }

    #[test]
    fn a_direct_thread_stays_direct_when_a_role_is_tagged_in_and_moves_by_a_placement() {
        let (store, _) = store();
        let root = store.new_post(&note(OWNER, "flywheel")).unwrap().id;
        let reply = NewPost {
            addressee: None,
            reply_to: Some(root),
            ..note(OWNER, "flywheel")
        };
        store
            .new_post_tagged(&reply, &["surveyor".to_string()])
            .unwrap();
        let role = store.split_direct_role(root).unwrap();
        assert_eq!(role.as_deref(), Some("flywheel"));
        let error = store.place_topic(root, None, OWNER).unwrap_err();
        assert!(error.to_string().contains("in Direct already"), "{error}");
    }

    #[test]
    fn owner_reply_in_a_direct_thread_tags_and_resubscribes_its_role() {
        let (store, _) = store();
        let message = note(OWNER, "flywheel");
        let root = store.new_post(&message).unwrap().id;
        store.unsubscribe_topic(root, "flywheel").unwrap();
        assert!(!store.is_subscribed(root, "flywheel").unwrap());

        let reply = store
            .new_post(&NewPost {
                reply_to: Some(root),
                addressee: None,
                body: "Please continue".to_string(),
                ..message
            })
            .unwrap();
        assert_eq!(reply.addressee, "flywheel");
        assert_eq!(reply.tags, vec!["flywheel"]);
        assert!(
            store
                .subscriptions(root)
                .unwrap()
                .iter()
                .any(|(name, _)| name == "flywheel")
        );
        let recipient: bool = store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM post_recipients WHERE post = ?1 AND name = 'flywheel')",
            [reply.id], |row| row.get(0),
        ).unwrap();
        assert!(
            recipient,
            "the role is recorded as a recipient of the reply"
        );
    }

    #[test]
    fn the_migration_leaves_no_standing_topic_opened_by_the_owner() {
        let (store, _) = store();
        let roots = ["flywheel", "surveyor"].map(|role| legacy_standing_topic(&store, role));
        // As the first build wrote them, beside a note the owner wrote.
        store
            .conn
            .execute("UPDATE posts SET sender = ?1", [OWNER])
            .unwrap();
        let note = store
            .outside_standing(|| {
                store.new_post(&NewPost {
                    sender: OWNER.to_string(),
                    addressee: Some("flywheel".to_string()),
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: None,
                    body: "the owner's own".to_string(),
                })
            })
            .unwrap()
            .id;
        let (_, sql) = MIGRATIONS.iter().find(|(name, _)| *name == FIX).unwrap();
        store.conn.execute_batch(sql).unwrap();
        for root in roots {
            assert_eq!(store.post(root).unwrap().sender, YARDD);
        }
        let opened_by_owner: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM posts p JOIN standing_topics s ON s.topic = p.id
                 WHERE p.sender = ?1",
                [OWNER],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(opened_by_owner, 0);
        assert_eq!(
            store.post(note).unwrap().sender,
            OWNER,
            "the owner's own post stays"
        );
    }
}
