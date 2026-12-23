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
    /// Open the standing topic of each role of `roles` that has none yet,
    /// as `yardd` does at start and on each reload. Returns the roots opened.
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

    /// The role of an unchannelled topic split from a standing conversation.
    pub fn split_direct_role(&self, topic: i64) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT s.role FROM direct_splits s JOIN posts p ON p.id = s.root WHERE s.root = ?1 AND p.work IS NULL",
            [topic], |row| row.get(0),
        ).optional()?)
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

    /// Run `f` with the standing-topic rule off: a post it writes opens its
    /// own topic. For the console's triage note, which goes to the triage
    /// role to be triaged, not to its standing topic.
    pub fn outside_standing<T>(&self, f: impl FnOnce() -> T) -> T {
        let was = self.no_standing.replace(true);
        let out = f();
        self.no_standing.set(was);
        out
    }

    /// The standing topic `new` lands in as a reply (D-208-1): a note from
    /// the owner to a role with a standing topic, with no ticket, no
    /// `reply_to`, no piece of work and no tag beyond the addressee. Any
    /// other post opens its own topic.
    pub(super) fn standing_for(
        &self,
        new: &NewPost,
        tags: &[String],
        work: Option<&str>,
    ) -> Result<Option<i64>, StoreError> {
        let plain = new.sender == OWNER
            && new.kind == PostKind::Post
            && new.ticket.is_none()
            && new.reply_to.is_none()
            && work.is_none()
            // The CLI also tags a lone --to role; that names no extra recipient.
            && tags.iter().all(|tag| Some(tag) == new.addressee.as_ref())
            && !self.no_standing.get();
        match (plain, new.addressee.as_deref()) {
            (true, Some(role)) if role != "all" && role != OWNER => self.standing_topic(role),
            _ => Ok(None),
        }
    }

    /// [`Store::standing_for`]'s post as the reply it is written as, when it
    /// lands in a standing topic: it goes to the topic's subscribers.
    pub(super) fn standing_post(
        &self,
        new: &NewPost,
        tags: &[String],
        work: Option<&str>,
    ) -> Result<Option<NewPost>, StoreError> {
        Ok(self.standing_for(new, tags, work)?.map(|root| NewPost {
            addressee: None,
            kind: PostKind::Post,
            reply_to: Some(root),
            ..new.clone()
        }))
    }

    /// The role a standing topic's or unchannelled Direct split's owner post
    /// is for, to tag so the post is
    /// sent to it, not only reaching it as a subscriber: the
    /// addressee of a note `rewritten` into the topic, or the topic's role
    /// for an owner reply (the Direct composer) to a post in it with no tag.
    pub(super) fn standing_owed(
        &self,
        new: &NewPost,
        tags: &[String],
        rewritten: bool,
    ) -> Result<Option<String>, StoreError> {
        if rewritten {
            return Ok(new.addressee.clone());
        }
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

    #[test]
    fn owner_post_with_addressee_tag_lands_in_standing_topic() {
        let (store, _) = store();
        let root = store.open_standing_topic("flywheel").unwrap();
        let post = NewPost {
            sender: OWNER.to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "A note".to_string(),
        };
        // The CLI supplies the addressee as a tag for a single --to role.
        let tags = vec!["flywheel".to_string()];
        assert_eq!(store.standing_for(&post, &tags, None).unwrap(), Some(root));
    }

    #[test]
    fn owner_tagged_posts_route_by_extra_recipient() {
        let (store, _) = store();
        let root = store.open_standing_topic("flywheel").unwrap();
        let post = NewPost {
            sender: OWNER.to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "A note".to_string(),
        };
        let single = store
            .new_post_tagged(&post, &["flywheel".to_string()])
            .unwrap();
        assert_eq!(single.reply_to, Some(root));
        assert_eq!(single.topic, Some(root));
        assert_eq!(single.addressee, "flywheel");

        let multiple = store
            .new_post_tagged(&post, &["flywheel".to_string(), "surveyor".to_string()])
            .unwrap();
        assert_eq!(multiple.reply_to, None);
        assert_ne!(multiple.topic, Some(root));
        assert_eq!(store.topic_root(multiple.id).unwrap().id, multiple.id);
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
