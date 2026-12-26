//! Each role's standing topic with the owner (roles.md section 10, "The
//! standing topic with the owner"; ticket R17): one topic of kind `dm` per
//! configured role, opened by `yardd`, never closed, and one session.

use rusqlite::{OptionalExtension, params};

use super::commitments::YARDD;
use super::{NewPost, OWNER, Post, PostKind, Store, StoreError};

/// The line `restore` ends with after a compaction of a `dm` session
/// (roles.md section 10).
pub const STANDING_RESTORE_LINE: &str = "This is your standing topic with the owner. For each \
     matter still open in it, open a topic of its own (with the ticket when there is one) and \
     name that topic here.";

/// Whether an unchannelled thread that is in no standing topic and was split
/// from none is Direct with `role`, by its subscribers: the owner and that
/// role only, and not a triage note that tags a role (console-api.md, The
/// board). The console's Direct view and the shelf both go by it.
pub fn direct_by_subscribers(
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

/// The standing topic's root: a quiet note from `yardd` to the role, so it
/// asks nothing and starts nothing. It is `yardd`'s: a post sent as the
/// owner is only one the owner wrote, and roles read those as instructions.
fn root_body(role: &str) -> String {
    format!(
        "The standing topic between the owner and {role} (roles.md section 10): the owner's \
         notes to {role} with no ticket land here, and a matter that grows gets a topic of its own."
    )
}

impl Store {
    /// Open the standing topic of each role of `roles` that has none yet.
    /// `yardd` opens none (t-1928): only tests of an old store call it.
    /// Returns the roots opened.
    pub fn open_standing_topics(&self, roles: &[&str]) -> Result<Vec<i64>, StoreError> {
        let mut opened = Vec::new();
        for role in roles {
            if self.standing_topic(role)?.is_none() {
                opened.push(self.open_standing_topic(role)?);
            }
        }
        Ok(opened)
    }

    /// Open `role`'s standing topic: its root is a quiet note from `yardd`
    /// to the role, and its members are the owner and the role, the two of
    /// them. Starts no activation. Refused when the role has one already.
    pub fn open_standing_topic(&self, role: &str) -> Result<i64, StoreError> {
        super::posts::check_name(role)?;
        let tx = self.join()?;
        if let Some(topic) = self.standing_topic(role)? {
            return Err(StoreError::Board(format!(
                "{role} has a standing topic with the owner already: topic {topic}"
            )));
        }
        let root = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: role.to_string(),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: root_body(role),
            topic: None,
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })?;
        // The topic is between the owner and the role: `yardd` only opened
        // it, and is never subscribed.
        self.subscribe(root.id, OWNER)?;
        self.conn.execute(
            "INSERT INTO standing_topics (role, topic, at) VALUES (?1, ?2, ?3)",
            params![role, root.id, root.at.0],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(root.id)
    }

    /// The root of `role`'s standing topic, if it has one.
    pub fn standing_topic(&self, role: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT topic FROM standing_topics WHERE role = ?1",
                [role],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The role a Direct thread is with, while it is in no channel: one opened
    /// as Direct, or moved out of an old standing topic.
    pub fn split_direct_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT s.role FROM direct_splits s JOIN posts p ON p.id = s.root WHERE s.root = ?1 AND p.work IS NULL",
            [topic], |row| row.get(0),
        ).optional()?)
    }

    /// The role thread `topic` is Direct with: an old standing topic's, or
    /// that of a Direct thread in no channel.
    pub(super) fn direct_thread_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        match self.standing_role(topic)? {
            Some(role) => Ok(Some(role)),
            None => self.split_direct_role(topic),
        }
    }

    /// The role whose standing topic has root `topic`, if it is one.
    pub fn standing_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT role FROM standing_topics WHERE topic = ?1",
                [topic],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn is_standing_topic(&self, topic: i64) -> Result<bool, StoreError> {
        Ok(self.standing_role(topic)?.is_some())
    }

    /// Run `f` with the Direct rule off: a topic it opens is not recorded as
    /// Direct. For the console's triage note, which goes to the triage role to
    /// be triaged and placed, not to talk with it.
    pub fn outside_standing<T>(&self, f: impl FnOnce() -> T) -> T {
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
    pub(super) fn standing_owed(
        &self,
        new: &NewPost,
        tags: &[String],
    ) -> Result<Option<String>, StoreError> {
        match (new.sender == OWNER, new.kind, new.reply_to, tags.is_empty()) {
            (true, PostKind::Post, Some(id), true) => match self.topic_root(id) {
                Ok(root) => match self.standing_role(root.id)? {
                    Some(role) => Ok(Some(role)),
                    None => self.split_direct_role(root.id),
                },
                Err(_) => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// What `restore` adds at its end for session `session`: the line of
    /// roles.md section 10 when it is a `dm` session, else nothing.
    pub fn restore_tail(&self, session: Option<i64>) -> Result<String, StoreError> {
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
    use super::super::testing::store;
    use super::*;

    const FIX: &str = "202612141600_standing_topic_sender";

    fn sent_as_owner(store: &Store) -> i64 {
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM posts WHERE sender = ?1",
                [OWNER],
                |row| row.get(0),
            )
            .unwrap()
    }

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
        let old = store.open_standing_topic("flywheel").unwrap();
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
        assert!(store.topic(old).unwrap().replies.is_empty());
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
    fn owner_reply_in_a_direct_split_tags_and_resubscribes_its_role() {
        let (store, _) = store();
        let standing = store.open_standing_topic("flywheel").unwrap();
        let message = NewPost {
            sender: OWNER.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(standing),
            body: "A matter to split".to_string(),
        };
        let top = store.new_post(&message).unwrap();
        store.unsubscribe_topic(standing, "flywheel").unwrap();
        let split = store.split_dm_thread(top.id, OWNER).unwrap().unwrap();
        assert_eq!(
            store.split_direct_role(split).unwrap().as_deref(),
            Some("flywheel")
        );
        assert!(
            !store
                .subscriptions(split)
                .unwrap()
                .iter()
                .any(|(name, _)| name == "flywheel")
        );

        let reply = store
            .new_post(&NewPost {
                reply_to: Some(split),
                body: "Please continue".to_string(),
                ..message
            })
            .unwrap();
        assert_eq!(reply.addressee, "flywheel");
        assert_eq!(reply.tags, vec!["flywheel"]);
        assert!(
            store
                .subscriptions(split)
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
    fn opening_standing_topics_writes_no_post_sent_as_the_owner() {
        let (store, _) = store();
        let opened = store
            .open_standing_topics(&["flywheel", "surveyor"])
            .unwrap();
        assert_eq!(opened.len(), 2);
        assert_eq!(sent_as_owner(&store), 0);
        for root in opened {
            assert_eq!(store.post(root).unwrap().sender, YARDD);
        }
    }

    #[test]
    fn the_migration_leaves_no_standing_topic_opened_by_the_owner() {
        let (store, _) = store();
        let roots = store
            .open_standing_topics(&["flywheel", "surveyor"])
            .unwrap();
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
