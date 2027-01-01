//! Which subscribers of a thread a post there starts
//! (`docs/design/roles.md` section 3, t-1465 and t-3019), and what
//! `yard post` tells a role that sent one.
//!
//! Holds: the rule a role's thread post is held to and the roles the owner's
//! reply goes to, read by the queuing of activations (`wake.rs`), the sends
//! to running ones, `Store::post_activations` and the console's thread read.
//!
//! Edit it for: which subscribers a post in a thread starts, or what its
//! sender is told.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};

use crate::store::commitments::YARDD;
use crate::store::{OWNER, Post, PostActivation, PostKind, Store, StoreError};

/// Whom a reply the owner sends now would go to with no tag and no quote,
/// and who starts with them for waiting on the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyGoesTo {
    pub lead: Vec<String>,
    pub waiting: Vec<String>,
}

/// What a role's post does about the other roles of its thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostReach {
    /// The roles it starts, whatever they are doing now.
    pub starts: Vec<String>,
    /// The thread's other subscribed roles, which read it on a later run.
    pub reads_later: Vec<String>,
}

impl Store {
    /// The roles the owner's reply `post` goes to: the one rule for queuing,
    /// mid-run delivery and the tick. `None` for a post it does not decide:
    /// any but a plain `post` by the owner after a thread's root, one in a
    /// parked ticket's thread. A role named may have no activations. Who the
    /// post's `--fyi` names is left out.
    ///
    /// The first of these that names a role: the tags,
    /// the writer of the quoted post, then the thread's lead
    /// ([`Store::reply_lead`]; the chair in a stand-up). Outside a stand-up
    /// each subscriber waiting on the owner is added.
    pub fn owner_reply_goes_to(&self, post: &Post) -> Result<Option<Vec<String>>, StoreError> {
        let Some(root) = post.topic else {
            return Ok(None);
        };
        // A typed answer's reply and a note that closes a question are not
        // routed by it: they are sent as any post is.
        if post.sender != OWNER
            || post.kind != PostKind::Post
            || self.answer_follows.borrow().is_some()
            || self.closing_note.borrow().is_some()
        {
            return Ok(None);
        }
        let root = self.post(root)?;
        if root.kind == PostKind::Park {
            return Ok(None);
        }
        let standup = self.standup_of_topic(root.id)?.is_some();
        let mut to = self.tagged_roles(post);
        if to.is_empty() {
            let quoted: Option<i64> =
                self.conn
                    .query_row("SELECT quote FROM posts WHERE id = ?1", [post.id], |row| {
                        row.get(0)
                    })?;
            if let Some(quoted) = quoted {
                to.extend(self.role_who_wrote(quoted)?);
            }
        }
        if to.is_empty() {
            to = match standup {
                true => vec![self.standup_chair().to_string()],
                false => self.reply_lead(&root, post.id)?,
            };
        }
        if !standup {
            for role in self.waiting_on_owner(root.id)? {
                if !to.contains(&role) {
                    to.push(role);
                }
            }
        }
        to.retain(|role| !post.fyi.contains(role));
        Ok(Some(to))
    }

    /// Keep of `names` those the owner's `post` went to, as written: what
    /// its tick waits for. A stand-up's thread records no row, so the rule
    /// is read again there; elsewhere the roles left out have a "For your
    /// information" row.
    pub fn keep_gone_to(&self, post: &Post, names: &mut Vec<String>) -> Result<(), StoreError> {
        let Some(root) = post.topic else {
            return Ok(());
        };
        if self.standup_of_topic(root)?.is_some() {
            if let Some(to) = self.owner_reply_goes_to(post)? {
                names.retain(|name| to.contains(name));
            }
            return Ok(());
        }
        let mut statement = self
            .conn
            .prepare_cached("SELECT role FROM fyi_unstarted WHERE post = ?1")?;
        let left_out = statement
            .query_map([post.id], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        names.retain(|name| !left_out.contains(name));
        Ok(())
    }

    /// What the thread rooted at `root` would do with a reply sent now.
    pub fn reply_goes_to(&self, root: &Post) -> Result<ReplyGoesTo, StoreError> {
        if root.kind == PostKind::Park {
            let open = self.topic(root.id)?.open;
            return Ok(ReplyGoesTo {
                lead: Some(root.addressee.clone())
                    .filter(|taker| open && self.is_role(taker))
                    .into_iter()
                    .collect(),
                waiting: Vec::new(),
            });
        }
        if self.standup_of_topic(root.id)?.is_some() {
            return Ok(ReplyGoesTo {
                lead: vec![self.standup_chair().to_string()],
                waiting: Vec::new(),
            });
        }
        Ok(ReplyGoesTo {
            lead: self.reply_lead(root, i64::MAX)?,
            waiting: self.waiting_on_owner(root.id)?,
        })
    }

    /// The writer of post `id`, when it is a configured role.
    pub(in crate::store) fn role_who_wrote(&self, id: i64) -> Result<Option<String>, StoreError> {
        let sender: Option<String> = self
            .conn
            .query_row("SELECT sender FROM posts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(sender.filter(|name| self.is_role(name)))
    }

    /// The roles `post` tags. The owner's `all` is already every role's
    /// name in them.
    fn tagged_roles(&self, post: &Post) -> Vec<String> {
        let tags = post.tags.iter();
        tags.filter(|name| self.is_role(name)).cloned().collect()
    }

    /// The role the owner is talking to in the thread rooted at `root`,
    /// before post `before`: what [`Store::reply_pointed`] finds, else the
    /// role that reads `yardd`'s threads.
    fn reply_lead(&self, root: &Post, before: i64) -> Result<Vec<String>, StoreError> {
        if let Some(to) = self.reply_pointed(root, before)? {
            return Ok(to);
        }
        let reader = self.yardd_reader(root)?;
        Ok(Some(reader)
            .filter(|name| self.is_role(name))
            .into_iter()
            .collect())
    }

    /// The roles the thread itself points at: a Direct thread's role; else
    /// the newest qualifying post before `before`, including the root.
    /// Read the thread once, tracking roles the owner named before each post.
    pub(in crate::store) fn reply_pointed(
        &self,
        root: &Post,
        before: i64,
    ) -> Result<Option<Vec<String>>, StoreError> {
        if let Some(role) = self.split_direct_role(root.id)? {
            return Ok(Some(vec![role]));
        }
        let mut named = HashSet::new();
        let mut pointed = None;
        if self.is_role(&root.sender) {
            pointed = Some(vec![root.sender.clone()]);
        } else if root.sender == OWNER {
            let mut to = self.tagged_roles(root);
            named.extend(to.iter().cloned());
            if root.addressee == "all" {
                to = self.routing.roles.clone();
            } else if self.is_role(&root.addressee) && !to.contains(&root.addressee) {
                to.insert(0, root.addressee.clone());
            }
            if !to.is_empty() {
                pointed = Some(to);
            }
        }
        let mut statement = self.conn.prepare_cached(
            "SELECT p.sender, p.tags, q.sender, r.sender FROM posts p
             LEFT JOIN posts q ON q.id = p.quote
             LEFT JOIN posts r ON r.id = p.reply_to
             WHERE p.topic = ?1 AND p.id < ?2 AND p.sender <> ?3 AND p.kind <> 'closed'
             ORDER BY p.id ASC",
        )?;
        let mut rows = statement.query(params![root.id, before, YARDD])?;
        while let Some(row) = rows.next()? {
            let sender: String = row.get(0)?;
            let quoted: Option<String> = row.get(2)?;
            if sender == OWNER {
                let tags: String = row.get(1)?;
                let mut to: Vec<String> = serde_json::from_str::<Vec<String>>(&tags)?
                    .into_iter()
                    .filter(|name| self.is_role(name))
                    .collect();
                named.extend(to.iter().cloned());
                if let Some(role) = quoted.filter(|name| self.is_role(name)) {
                    named.insert(role.clone());
                    if to.is_empty() {
                        to.push(role);
                    }
                }
                if !to.is_empty() {
                    pointed = Some(to);
                }
            } else if self.is_role(&sender) {
                let replied_to: Option<String> = row.get(3)?;
                if replied_to.as_deref() == Some(OWNER)
                    || sender == root.sender
                    || sender == root.addressee
                    || named.contains(&sender)
                {
                    pointed = Some(vec![sender]);
                }
            }
        }
        Ok(pointed)
    }

    /// The thread's subscribers whose declared wait is on the owner.
    fn waiting_on_owner(&self, thread: i64) -> Result<Vec<String>, StoreError> {
        let mut waiting = Vec::new();
        for role in self.subscribers(thread)? {
            if self.is_role(&role) && self.waits_on(&role, thread, OWNER)? {
                waiting.push(role);
            }
        }
        Ok(waiting)
    }

    /// Whether `post`, in the thread rooted at `thread`, may start `role`,
    /// which did not write it. A post from anyone but a configured role
    /// may, save the owner's answer to a role's question inside the thread,
    /// which concerns that role alone. A role's post may when it names `role` (the addressee, a `--to`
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
        if post.sender == OWNER
            && post.kind == PostKind::Answer
            && let Some(id) = post.reply_to
        {
            let asked = self.post(id)?;
            if asked.kind == PostKind::Question
                && asked.topic.is_some()
                && self.is_role(&asked.sender)
            {
                return Ok(asked.sender == role);
            }
        }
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

    /// Record a role's `post`, or the owner's reply, for each subscriber of
    /// its thread that it does not start: its `--fyi` names it, it does not
    /// go to it, or the thread is a park's, which starts its taker only,
    /// and nobody once settled. A role's post that concerns a role which
    /// only its budget or an attached session keeps from starting is not
    /// recorded (D-1464-1). A role with no activations is recorded only for
    /// the owner's reply, so that its tick is not waited for. Not for a
    /// stand-up's thread. For the caller's transaction.
    pub(super) fn record_unconcerned(&self, post: &Post) -> Result<(), StoreError> {
        let owner = self.owner_reply_goes_to(post)?;
        if owner.is_none()
            && (!self.is_role(&post.sender) || post.topic.is_none() && !self.is_root(post)?)
        {
            return Ok(());
        }
        let topic = self.topic(post.id)?;
        let park = topic.root.kind == PostKind::Park;
        for role in &topic.subscribers {
            if *role == post.sender {
                continue;
            }
            let left_out = match &owner {
                Some(to) => self.is_role(role) && !to.contains(role),
                None if self.activating(role).is_none() => false,
                None => {
                    post.fyi.contains(role)
                        || park && (!topic.open || *role != topic.root.addressee)
                        || !self.post_concerns(post, topic.root.id, role)?
                }
            };
            if left_out || owner.is_some() && post.fyi.contains(role) {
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
    pub fn post_reach(&self, post: &Post) -> Result<Option<PostReach>, StoreError> {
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
