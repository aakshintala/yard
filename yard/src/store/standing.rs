//! Each role's standing topic with the owner (roles.md section 10, "The
//! standing topic with the owner"; ticket R17): one topic of kind `dm` per
//! configured role, opened by `yardd`, never closed, and one session.

use rusqlite::{OptionalExtension, params};

use super::{NewPost, OWNER, Post, PostKind, Store, StoreError};

/// The line `restore` ends with after a compaction of a `dm` session
/// (roles.md section 10).
pub const STANDING_RESTORE_LINE: &str = "This is your standing topic with the owner. For each \
     matter still open in it, open a topic of its own (with the ticket when there is one) and \
     name that topic here.";

/// The standing topic's root: a quiet note from the owner to the role, so
/// it asks nothing and starts nothing.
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

    /// Open `role`'s standing topic: its root is a quiet note from the owner
    /// to the role, whose members are the two of them. Starts no
    /// activation. Refused when the role has one already.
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
            sender: OWNER.to_string(),
            addressee: role.to_string(),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: root_body(role),
            topic: None,
            tags: Vec::new(),
            cc: Vec::new(),
            decision: None,
            headline: None,
            quiet: true,
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
        })?;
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

    /// Refused for a standing topic: it is never closed.
    pub(super) fn refuse_standing_close(&self, root: i64) -> Result<(), StoreError> {
        match self.standing_role(root)? {
            Some(role) => Err(StoreError::Board(format!(
                "topic {root} is {role}'s standing topic with the owner: it is never closed"
            ))),
            None => Ok(()),
        }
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
    /// `reply_to`, no piece of work, no tag and no copy. Any other post
    /// opens its own topic.
    pub(super) fn standing_for(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        work: Option<&str>,
        quiet: bool,
    ) -> Result<Option<i64>, StoreError> {
        let plain = new.sender == OWNER
            && new.kind == PostKind::Note
            && new.ticket.is_none()
            && new.reply_to.is_none()
            && work.is_none()
            && tags.is_empty()
            && cc.is_empty()
            && !quiet
            && !self.no_standing.get();
        match (plain, new.addressee.as_deref()) {
            (true, Some(role)) if role != "all" && role != OWNER => self.standing_topic(role),
            _ => Ok(None),
        }
    }

    /// [`Store::standing_for`]'s post as the reply it is written as, when it
    /// lands in a standing topic: its addressee is derived there.
    pub(super) fn standing_post(
        &self,
        new: &NewPost,
        tags: &[String],
        cc: &[String],
        work: Option<&str>,
        quiet: bool,
    ) -> Result<Option<NewPost>, StoreError> {
        Ok(self
            .standing_for(new, tags, cc, work, quiet)?
            .map(|root| NewPost {
                addressee: None,
                kind: PostKind::Reply,
                reply_to: Some(root),
                ..new.clone()
            }))
    }

    /// The role a standing topic's owner post is for, to tag so it owes the
    /// post once a third member makes an untagged reply go to `all`: the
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
            (true, PostKind::Reply, Some(id), true) => match self.topic_root(id) {
                Ok(root) => self.standing_role(root.id),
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
