//! Channels (console-api.md, The board, "Channels"): a piece of work that
//! ends, or a standing flow of like threads. Any channel may have a keeper
//! role and keyed threads. A root post carries the channel it is placed in.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::commitments::YARDD;
use super::posts::{CLOSES, NewPost, OWNER, Post, PostKind, Topic, check_name};
use super::triage::{MOVED_PREFIX, PLACED_PREFIX};
use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// How long a piece of work with no open thread stays current after a
/// thread was last started in or placed into it.
pub const CURRENT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The name the console gives the channel of threads with no work; no work
/// it names can be hidden.
pub(super) const GENERAL: &str = "general";
/// `POST /api/seen?in=inbox` is the Inbox's, so no channel is opened with this slug. A store
/// may hold one from before it was refused.
const INBOX: &str = "inbox";

/// The most bytes a name or scope may have.
pub const LINE_MAX_BYTES: usize = 140;

/// A row of `works`, with what it holds now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Work {
    pub id: i64,
    pub slug: String,
    pub name: String,
    /// One line saying what belongs in it.
    pub scope: String,
    pub opened_by: String,
    /// The channel's keeper role, if it has one.
    pub keeper: Option<String>,
    pub at: Timestamp,
    /// When a thread was last started in or placed into it; `at` until one
    /// is.
    pub last_at: Timestamp,
    /// Its open threads.
    pub open: i64,
    /// A channel with a keeper always; any other while it holds an open thread or
    /// `last_at` is under 7 days old. Otherwise it is listed as finished.
    pub current: bool,
    /// Its channel is hidden (console-api.md, Amendment 2026-12-06 (10)):
    /// out of the Channels list and every count, every read of it working
    /// as before.
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWork {
    pub slug: String,
    pub name: String,
    pub scope: String,
    /// The channel's keeper role, if it has one.
    pub keeper: Option<String>,
    /// Who opens it.
    pub by: String,
}

const COLUMNS: &str = "w.id, w.slug, w.name, w.scope, w.opened_by, w.keeper, w.at, \
     w.last_at, (SELECT COUNT(*) FROM topic_last l INDEXED BY topic_page_work_open WHERE l.work = w.id \
       AND l.closed_id IS NULL), w.hidden";

fn columns() -> String {
    COLUMNS.replace("{CLOSES}", CLOSES)
}

fn row_work(row: &Row<'_>, now: Timestamp) -> rusqlite::Result<Work> {
    let keeper: Option<String> = row.get(5)?;
    let last_at = Timestamp(row.get(7)?);
    let open: i64 = row.get(8)?;
    Ok(Work {
        id: row.get(0)?,
        slug: row.get(1)?,
        name: row.get(2)?,
        scope: row.get(3)?,
        opened_by: row.get(4)?,
        current: keeper.is_some() || open > 0 || now.0 - last_at.0 < CURRENT_MS,
        keeper,
        at: Timestamp(row.get(6)?),
        last_at,
        open,
        hidden: row.get(9)?,
    })
}

/// A slug is `[a-z][a-z0-9-]*`.
fn check_slug(slug: &str) -> Result<(), StoreError> {
    let mut chars = slug.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    match starts && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        true => Ok(()),
        false => Err(StoreError::Board(format!(
            "slug {slug:?} is not [a-z][a-z0-9-]*"
        ))),
    }
}

/// A name or scope is one line, not blank, of at most 140 bytes.
pub(super) fn check_line(field: &str, text: &str) -> Result<(), StoreError> {
    let why = if text.trim().is_empty() {
        "is blank"
    } else if text.contains(['\n', '\r']) {
        "is more than one line"
    } else if text.len() > LINE_MAX_BYTES {
        "is over 140 bytes"
    } else {
        return Ok(());
    };
    Err(StoreError::Board(format!("--{field} {why}")))
}

impl Store {
    pub fn is_role(&self, name: &str) -> bool {
        self.routing.roles.iter().any(|role| role == name)
    }

    /// Open a channel, with or without a keeper. Any configured role or
    /// the owner opens one; a keeper must be a configured role. Fails,
    /// writing nothing, on a bad slug, name or scope, on a name another
    /// place shows, and on a slug in use.
    pub fn open_work(&self, new: &NewWork) -> Result<Work, StoreError> {
        let by = new.by.as_str();
        if by != OWNER && !self.is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not open a channel: only a configured role or the owner may"
            )));
        }
        if let Some(keeper) = new.keeper.as_ref().filter(|keeper| !self.is_role(keeper)) {
            return Err(StoreError::Board(format!(
                "--keeper {keeper} is not a configured role"
            )));
        }
        check_line("name", &new.name)?;
        check_line("scope", &new.scope)?;
        let tx = self.join()?;
        // Before the slug: a slug made from a shown name may be a bad one, and
        // the refusal names the place that shows it.
        self.check_shown_name(&new.name, None)?;
        check_slug(&new.slug)?;
        if new.slug == GENERAL {
            return Err(StoreError::Board(format!("{GENERAL} is General's name")));
        }
        if new.slug == INBOX {
            return Err(StoreError::Board(format!("{INBOX} is the Inbox's name")));
        }
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM works WHERE slug = ?1)",
            [&new.slug],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::Taken(format!(
                "slug {} is taken: a channel has it",
                new.slug
            )));
        }
        let at = self.now().0;
        self.conn.execute(
            "INSERT INTO works (slug, name, scope, opened_by, keeper, at, last_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                new.slug,
                new.name.trim(),
                new.scope.trim(),
                by,
                new.keeper,
                at
            ],
        )?;
        let work = self.work(&new.slug)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(work)
    }

    /// The channel with `slug`, current or finished.
    pub fn work(&self, slug: &str) -> Result<Work, StoreError> {
        self.find_work(slug)?
            .ok_or_else(|| StoreError::Board(format!("no channel has slug {slug}")))
    }

    /// [`Store::work`], or `None` when no channel has `slug`: an error is
    /// always a failed read.
    pub fn find_work(&self, slug: &str) -> Result<Option<Work>, StoreError> {
        let now = self.now();
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {} FROM works w WHERE w.slug = ?1", columns()),
                [slug],
                |row| row_work(row, now),
            )
            .optional()?)
    }

    fn work_by_id(&self, id: i64) -> Result<Work, StoreError> {
        let now = self.now();
        Ok(self.conn.query_row(
            &format!("SELECT {} FROM works w WHERE w.id = ?1", columns()),
            [id],
            |row| row_work(row, now),
        )?)
    }

    /// Every channel without a keeper, then every one with, each in the
    /// order opened.
    pub fn works(&self) -> Result<Vec<Work>, StoreError> {
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {} FROM works w ORDER BY w.keeper IS NOT NULL, w.id",
            columns()
        ))?;
        let rows = statement.query_map([], |row| row_work(row, now))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Refuse `key` on a root going into `work` (`moving` when an existing
    /// root is placed): a key belongs to a thread in a channel, and a
    /// channel holds one open thread per key.
    pub(super) fn check_key(
        &self,
        work: Option<&Work>,
        key: &str,
        moving: Option<i64>,
    ) -> Result<(), StoreError> {
        let Some(work) = work else {
            return Err(StoreError::Board(
                "--key: a key belongs to a thread in a channel, so --work must name one".into(),
            ));
        };
        if key.trim().is_empty() {
            return Err(StoreError::Board("--key is blank".into()));
        }
        let first: Option<i64> = self
            .conn
            .query_row(
                &format!(
                    "SELECT r.id FROM posts r
                     WHERE r.topic IS NULL AND r.work = ?1 AND r.key = ?2
                       AND (?3 IS NULL OR r.id <> ?3)
                       AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                     ORDER BY r.id LIMIT 1"
                ),
                params![work.id, key, moving],
                |row| row.get(0),
            )
            .optional()?;
        match first {
            Some(first) => Err(StoreError::Board(format!(
                "channel {} holds open thread {first} with key {key:?}: post in that thread",
                work.slug
            ))),
            None => Ok(()),
        }
    }

    /// Set a new root's piece of work and key, and make the work current.
    pub(super) fn start_in(
        &self,
        root: i64,
        work: &Work,
        key: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE posts SET work = ?2, key = ?3 WHERE id = ?1",
            params![root, work.id, key],
        )?;
        self.touch_work(work.id)
    }

    fn touch_work(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE works SET last_at = ?2 WHERE id = ?1",
            params![id, self.now().0],
        )?;
        Ok(())
    }

    /// Hide or show the channel `slug`
    /// (console-api.md, Amendment 2026-12-06 (10)): `yard work hide` and
    /// `show`, and the console's `POST /api/works/{slug}/hidden`. Only the
    /// owner, or admin, the owner over SSH, may. General is no work and
    /// cannot be hidden. Refused, writing nothing, for a slug no work has.
    pub fn set_hidden(&self, slug: &str, hidden: bool, by: &str) -> Result<Work, StoreError> {
        if by != OWNER && by != super::ADMIN {
            return Err(StoreError::Board(format!(
                "{by} may not hide or show a channel: only the owner may"
            )));
        }
        if slug == GENERAL {
            return Err(StoreError::Board("General cannot be hidden".into()));
        }
        let work = self.work(slug)?;
        self.conn.execute(
            "UPDATE works SET hidden = ?2 WHERE id = ?1",
            params![work.id, hidden],
        )?;
        self.work(slug)
    }

    /// Put `ticket` in the piece of work `slug` (console-api.md, Amendment
    /// 13): `yard ticket new --work` and `yard ticket edit --work`. Refused,
    /// writing nothing, for a slug no channel has, for one with a keeper, and
    /// for a ticket the store does not hold.
    pub fn set_ticket_work(&self, ticket: TicketId, slug: &str) -> Result<Work, StoreError> {
        self.ticket(ticket)?;
        let work = self.work_for_ticket(slug)?;
        self.conn.execute(
            "UPDATE tickets SET work = ?1 WHERE id = ?2",
            params![work.id, ticket.0],
        )?;
        Ok(work)
    }

    /// The channel `slug` names, for a ticket to go in; refused for a slug
    /// no channel has and for a channel with a keeper.
    pub fn work_for_ticket(&self, slug: &str) -> Result<Work, StoreError> {
        let work = self
            .work(slug)
            .map_err(|_| StoreError::Board(format!("--work {slug}: no channel has that slug")))?;
        if let Some(keeper) = &work.keeper {
            return Err(StoreError::Board(format!(
                "--work {slug} has a keeper ({keeper}): a ticket goes in a channel with none"
            )));
        }
        Ok(work)
    }

    /// The piece of work `ticket` is in, if any.
    pub fn ticket_work(&self, ticket: TicketId) -> Result<Option<Work>, StoreError> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT work FROM tickets WHERE id = ?1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        id.map(|id| self.work_by_id(id)).transpose()
    }

    /// The channel the topic of root `root` is in.
    pub fn work_of(&self, root: i64) -> Result<Option<Work>, StoreError> {
        let id: Option<i64> =
            self.conn
                .query_row("SELECT work FROM posts WHERE id = ?1", [root], |row| {
                    row.get(0)
                })?;
        id.map(|id| self.work_by_id(id)).transpose()
    }

    /// The channel an alert `yardd` raises to the owner about a ticket goes
    /// in (console-api.md, amendment 2026-12-05, "Alerts"): that of the
    /// newest thread on the ticket, closed ones counted and newest by its
    /// root's time, whose root is in a channel with no keeper. None, so
    /// General, for any other post, for an alert about no ticket, and when
    /// no thread on the ticket is in such a channel: a channel with a
    /// keeper never takes one.
    pub(super) fn alert_work(&self, new: &NewPost) -> Result<Option<Work>, StoreError> {
        let Some(ticket) = new.ticket else {
            return Ok(None);
        };
        if new.sender != YARDD
            || new.kind != PostKind::Alert
            || new.addressee.as_deref() != Some(OWNER)
            || new.reply_to.is_some()
        {
            return Ok(None);
        }
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT r.work FROM posts r JOIN works w ON w.id = r.work
                 WHERE r.topic IS NULL AND r.ticket = ?1 AND w.keeper IS NULL
                 ORDER BY r.at DESC, r.id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| self.work_by_id(id)).transpose()
    }

    /// The key the root `root` was posted with in a channel, if any.
    pub fn key_of(&self, root: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT key FROM posts WHERE id = ?1", [root], |row| {
                row.get(0)
            })?)
    }

    /// Place the topic `id` is in into the channel `work` names, or with none into General, and write an `event` in the
    /// topic naming who placed it; a thread never placed may be placed in
    /// General. The triage role and the owner place any
    /// thread; any configured role places a thread out of a channel with a
    /// keeper. Fails, writing nothing, for anyone else, on a thread
    /// already there, and on a keyed thread whose key the target channel
    /// holds open already. Returns the event.
    pub fn place_topic(&self, id: i64, work: Option<&str>, by: &str) -> Result<Post, StoreError> {
        if by != OWNER && !self.is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not place a thread: only a configured role or the owner may"
            )));
        }
        check_name(by)?;
        if let Some(role) = self.standing_role(id)? {
            return Err(StoreError::Board(format!(
                "this is {role}'s Direct conversation; place one of its messages instead"
            )));
        }
        let tx = self.join()?;
        // A thread inside a Direct conversation leaves it first (D-998-1).
        self.split_dm_thread(id, by)?;
        let root = self.topic_root(id)?;
        let from = self.work_of(root.id)?;
        let to = work.map(|slug| self.work(slug)).transpose()?;
        let triage = self.routing.triage.as_str();
        let out_of_kept = from.as_ref().is_some_and(|from| from.keeper.is_some());
        if by != OWNER && by != triage && !out_of_kept {
            return Err(StoreError::Board(format!(
                "{by} may not place thread {}: only the triage role ({triage}) or the owner \
                 may, or any role for a thread in a channel with a keeper",
                root.id
            )));
        }
        // General has no effect on an already unchannelled Direct split.
        if from.is_none() && to.is_none() && self.split_direct_role(root.id)?.is_some() {
            // One split out of an old conversation answers with its event.
            let event = self
                .topic(root.id)?
                .replies
                .into_iter()
                .find(|post| {
                    post.kind == PostKind::Event
                        && post
                            .body
                            .starts_with("Split out of the Direct conversation by ")
                })
                .ok_or_else(|| {
                    StoreError::Board(format!("thread {} is in Direct already", root.id))
                })?;
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Ok(event);
        }
        // A thread never placed is in no place yet, so `--general` places it
        // (console-api.md ticket 16, D-125-1).
        let placed = from.is_some() || self.is_placed(root.id)?;
        if placed && from.as_ref().map(|work| work.id) == to.as_ref().map(|work| work.id) {
            let place = to.as_ref().map_or("General", |work| work.slug.as_str());
            return Err(StoreError::Board(format!(
                "thread {} is in {place} already",
                root.id
            )));
        }
        let key: Option<String> =
            self.conn
                .query_row("SELECT key FROM posts WHERE id = ?1", [root.id], |row| {
                    row.get(0)
                })?;
        if let (Some(key), Some(to)) = (&key, &to) {
            self.check_key(Some(to), key, Some(root.id))?;
        }
        self.conn.execute(
            "UPDATE posts SET work = ?2 WHERE id = ?1",
            params![root.id, to.as_ref().map(|work| work.id)],
        )?;
        if let Some(to) = &to {
            self.touch_work(to.id)?;
        }
        let direct = self.split_direct_role(root.id)?;
        let name = |work: &Option<Work>| {
            work.as_ref().map_or_else(
                || {
                    direct
                        .as_ref()
                        .map_or("General".to_string(), |role| format!("Direct · {role}"))
                },
                |work| work.name.clone(),
            )
        };
        let body = match placed {
            false => format!("{PLACED_PREFIX}{} by {by}", name(&to)),
            true => format!("{MOVED_PREFIX}{} to {} by {by}", name(&from), name(&to)),
        };
        let event = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: YARDD.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Event,
            ticket: root.ticket,
            reply_to: Some(root.id),
            decision: None,
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            fyi: Vec::new(),
            detail: None,
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })?;
        // The thread's shelf items go with it (console-api.md, The channel's
        // shelf).
        self.move_topic_shelf(root.id)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// Every open topic in the channel `slug` names,
    /// whoever its members are, oldest first. An unknown slug is an error.
    pub fn open_topics_in(&self, slug: &str) -> Result<Vec<Topic>, StoreError> {
        let _snapshot = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        let work = self.work(slug)?;
        let ids: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT r.id FROM posts r
                 WHERE r.topic IS NULL AND r.work = ?1
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
                 ORDER BY r.id"
            ))?
            .query_map([work.id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        ids.into_iter().map(|id| self.topic(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::NewPost;
    use crate::store::testing::store;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn work(slug: &str, by: &str) -> NewWork {
        NewWork {
            slug: slug.to_string(),
            name: format!("The {slug}"),
            scope: format!("What belongs in {slug}"),
            keeper: None,
            by: by.to_string(),
        }
    }

    fn kept(slug: &str, keeper: &str, by: &str) -> NewWork {
        NewWork {
            keeper: Some(keeper.to_string()),
            ..work(slug, by)
        }
    }

    fn note(from: &str, to: &str) -> NewPost {
        NewPost {
            sender: from.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "N".to_string(),
        }
    }

    fn refused<T: std::fmt::Debug>(result: Result<T, StoreError>, has: &str) {
        let error = result.unwrap_err().to_string();
        assert!(error.contains(has), "{error:?} lacks {has:?}");
    }

    fn post_in(
        store: &Store,
        from: &str,
        slug: &str,
        key: Option<&str>,
    ) -> Result<Post, StoreError> {
        store.new_post_placed(&note(from, "owner"), &[], Some(slug), key)
    }

    #[test]
    fn any_role_or_the_owner_opens_a_channel_with_or_without_a_keeper() {
        let (store, _) = store();
        let opened = store.open_work(&work("design", "flywheel")).unwrap();
        assert_eq!(opened.opened_by, "flywheel");
        assert_eq!(opened.keeper, None);
        store.open_work(&work("other", "owner")).unwrap();
        refused(
            store.open_work(&work("lanes", "lane-t-1")),
            "only a configured role",
        );

        refused(
            store.open_work(&kept("flakes", "flywheel", "lane-t-1")),
            "only a configured role",
        );
        refused(
            store.open_work(&kept("flakes", "nobody", "surveyor")),
            "--keeper nobody is not a configured role",
        );
        let flakes = store
            .open_work(&kept("flakes", "flywheel", "flywheel"))
            .unwrap();
        assert_eq!(flakes.keeper.as_deref(), Some("flywheel"));
        assert_eq!(flakes.opened_by, "flywheel");
        store
            .open_work(&kept("findings", "switchyard", "owner"))
            .unwrap();

        refused(
            store.open_work(&work("design", "owner")),
            "The design is already a channel",
        );
        let renamed = NewWork {
            name: "Another".to_string(),
            ..work("design", "owner")
        };
        refused(store.open_work(&renamed), "slug design is taken");
        refused(
            store.open_work(&work("Bad", "owner")),
            "is not [a-z][a-z0-9-]*",
        );
        refused(
            store.open_work(&NewWork {
                name: "two\nlines".into(),
                ..work("x", "owner")
            }),
            "--name is more than one line",
        );
        refused(
            store.open_work(&NewWork {
                scope: "s".repeat(141),
                ..work("x", "owner")
            }),
            "--scope is over 140 bytes",
        );
        let slugs: Vec<String> = store.works().unwrap().into_iter().map(|w| w.slug).collect();
        assert_eq!(slugs, ["design", "other", "flakes", "findings"]);
    }

    #[test]
    fn yardds_alert_about_a_ticket_goes_in_the_channel_of_its_newest_thread_in_one() {
        use crate::store::testing::ticket;
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store.open_work(&work("other", "flywheel")).unwrap();
        store
            .open_work(&kept("flakes", "flywheel", "surveyor"))
            .unwrap();
        let about = |id| NewPost {
            ticket: Some(id),
            ..note("flywheel", "owner")
        };
        let thread_in = |id, slug: &str| {
            store
                .new_post_placed(&about(id), &[], Some(slug), None)
                .unwrap()
        };
        let alert = |id: Option<crate::types::TicketId>| {
            let post = store
                .new_post(&NewPost {
                    sender: YARDD.to_string(),
                    kind: PostKind::Alert,
                    ticket: id,
                    body: "Main is red.".to_string(),
                    ..note("yardd", "owner")
                })
                .unwrap();
            store.work_of(post.id).unwrap().map(|work| work.slug)
        };
        let placed = ticket(&store, "placed", &[]).id;
        let kept_in = ticket(&store, "kept_in", &[]).id;
        let bare = ticket(&store, "bare", &[]).id;

        // The newest thread in a channel decides, closed or not; a newer one
        // in a channel with a keeper does not count.
        thread_in(placed, "design");
        let newest = thread_in(placed, "other");
        store.resolve_topic(newest.id, "yardd", None).unwrap();
        thread_in(placed, "flakes");
        store.new_post(&about(placed)).unwrap();
        assert_eq!(alert(Some(placed)).as_deref(), Some("other"));
        assert!(
            store
                .alert_owner_once(Some(placed), "key-1", "Red head key-1")
                .unwrap()
        );
        let once = store
            .read_posts(&crate::store::PostFilter {
                addressee: OWNER,
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .find(|post| post.body.contains("key-1"))
            .unwrap();
        assert_eq!(store.work_of(once.id).unwrap().unwrap().slug, "other");

        // Only a kept channel's thread, no thread, or no ticket: General.
        thread_in(kept_in, "flakes");
        assert_eq!(alert(Some(kept_in)), None);
        assert_eq!(alert(Some(bare)), None);
        assert_eq!(alert(None), None);

        // A role's alert goes where the role puts it.
        let role = store
            .new_post(&NewPost {
                kind: PostKind::Alert,
                ..about(placed)
            })
            .unwrap();
        assert_eq!(store.work_of(role.id).unwrap(), None);
    }

    #[test]
    fn work_on_a_root_needs_an_existing_row_and_only_a_root() {
        let (store, _) = store();
        refused(
            post_in(&store, "flywheel", "nope", None),
            "no channel has slug nope",
        );
        store.open_work(&work("design", "flywheel")).unwrap();
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        assert_eq!(store.work_of(root.id).unwrap().unwrap().slug, "design");
        let reply = NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root.id),
            body: "R".into(),
        };
        refused(
            store.new_post_placed(&reply, &[], Some("design"), None),
            "--work is valid only on a topic root",
        );
        // Nothing was written by the refusals.
        assert_eq!(store.topic(root.id).unwrap().replies, []);
    }

    #[test]
    fn a_piece_of_work_is_finished_after_7_days_with_no_open_thread_and_current_again_on_a_thread()
    {
        let (store, clock) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        assert!(store.work("design").unwrap().current);
        clock.advance(DAY * 7);
        assert!(
            !store.work("design").unwrap().current,
            "7 days after it opened"
        );

        // Started in while finished: current, and stays so while the thread
        // is open.
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        assert!(store.work("design").unwrap().current);
        clock.advance(DAY * 30);
        let work = store.work("design").unwrap();
        assert!(work.current);
        assert_eq!(work.open, 1);
        store.resolve_topic(root.id, "yardd", None).unwrap();
        assert!(
            !store.work("design").unwrap().current,
            "no open thread, 30 days on"
        );

        // A thread placed into it makes it current.
        let general = store.new_post(&note("surveyor", "owner")).unwrap();
        store
            .place_topic(general.id, Some("design"), "owner")
            .unwrap();
        assert!(store.work("design").unwrap().current);
        store.resolve_topic(general.id, "yardd", None).unwrap();
        clock.advance(DAY * 6);
        assert!(
            store.work("design").unwrap().current,
            "placed under 7 days ago"
        );
        clock.advance(DAY);
        assert!(!store.work("design").unwrap().current);

        // A channel with a keeper never finishes.
        store
            .open_work(&kept("flakes", "flywheel", "surveyor"))
            .unwrap();
        clock.advance(DAY * 100);
        assert!(store.work("flakes").unwrap().current);
    }

    #[test]
    fn starting_a_thread_in_a_finished_work_restarts_its_7_day_clock() {
        let (store, clock) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        clock.advance(DAY * 30);
        assert!(!store.work("design").unwrap().current);
        // Started and closed at once: the start is the last activity.
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        store.resolve_topic(root.id, "yardd", None).unwrap();
        assert!(store.work("design").unwrap().current);
        clock.advance(DAY * 6);
        assert!(store.work("design").unwrap().current, "started 6 days ago");
        clock.advance(DAY);
        assert!(!store.work("design").unwrap().current, "started 7 days ago");
    }

    #[test]
    fn a_stream_migrates_to_a_channel_with_its_keeper_and_its_keyed_threads() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&kept("flakes", "flywheel", "surveyor"))
            .unwrap();
        let keyed = post_in(&store, "flywheel", "flakes", Some("test::a")).unwrap();
        // The `kind` column as it stood before `channel_keepers`.
        store
            .conn
            .execute_batch(
                "ALTER TABLE works ADD COLUMN kind TEXT NOT NULL DEFAULT 'work';
                 UPDATE works SET kind = 'stream' WHERE keeper IS NOT NULL;",
            )
            .unwrap();
        let (_, sql) = crate::store::MIGRATIONS
            .iter()
            .find(|(name, _)| *name == "202612181859_channel_keepers")
            .unwrap();
        store
            .conn
            .execute_batch(&format!("BEGIN; {sql} COMMIT;"))
            .unwrap();
        let works = store.works().unwrap();
        let keepers: Vec<_> = works
            .iter()
            .map(|w| (w.slug.as_str(), w.keeper.as_deref()))
            .collect();
        assert_eq!(keepers, [("design", None), ("flakes", Some("flywheel"))]);
        assert_eq!(store.key_of(keyed.id).unwrap().as_deref(), Some("test::a"));
        assert_eq!(store.work_of(keyed.id).unwrap().unwrap().slug, "flakes");
    }

    #[test]
    fn a_channel_holds_one_open_thread_per_key_and_a_key_needs_a_channel() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&kept("flakes", "flywheel", "surveyor"))
            .unwrap();
        let first = post_in(&store, "flywheel", "flakes", Some("test::a")).unwrap();
        refused(
            post_in(&store, "switchyard", "flakes", Some("test::a")),
            &format!(
                "channel flakes holds open thread {} with key \"test::a\"",
                first.id
            ),
        );
        post_in(&store, "switchyard", "flakes", Some("test::b")).unwrap();
        // A channel with no keeper takes keys as well, each its own.
        let design = post_in(&store, "flywheel", "design", Some("test::a")).unwrap();
        refused(
            post_in(&store, "flywheel", "design", Some("test::a")),
            &format!("channel design holds open thread {}", design.id),
        );
        refused(
            store.new_post_placed(&note("flywheel", "owner"), &[], None, Some("k")),
            "a key belongs to a thread in a channel",
        );
        // Closed, the key is free again.
        store.resolve_topic(first.id, "yardd", None).unwrap();
        post_in(&store, "switchyard", "flakes", Some("test::a")).unwrap();
    }

    #[test]
    fn only_triage_or_the_owner_places_and_the_event_names_who() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        let root = store.new_post(&note("owner", "surveyor")).unwrap();
        refused(
            store.place_topic(root.id, Some("design"), "flywheel"),
            "only the triage role (surveyor) or the owner",
        );
        let event = store
            .place_topic(root.id, Some("design"), "surveyor")
            .unwrap();
        assert_eq!(event.kind, PostKind::Event);
        assert_eq!(event.sender, "yardd");
        assert_eq!(event.topic, Some(root.id));
        assert_eq!(event.body, "Placed in The design by surveyor");
        refused(
            store.place_topic(root.id, Some("design"), "owner"),
            "is in design already",
        );
        let back = store.place_topic(root.id, None, "owner").unwrap();
        assert_eq!(
            back.body,
            "Moved from The design to Direct · surveyor by owner"
        );
        assert_eq!(store.work_of(root.id).unwrap(), None);
        // The event waits on no one: the note still waits on surveyor.
        let topic = store.topic(root.id).unwrap();
        assert!(topic.waiting_on("surveyor").is_some());
        assert!(topic.waiting_on("owner").is_none());
        // A thread is never closed: a settled one is placed as well.
        store.resolve_topic(root.id, "yardd", None).unwrap();
        store.place_topic(root.id, Some("design"), "owner").unwrap();
        assert_eq!(store.work_of(root.id).unwrap().unwrap().slug, "design");
    }

    #[test]
    fn any_role_places_a_thread_out_of_a_kept_channel_and_a_lane_does_not() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&kept("flakes", "flywheel", "surveyor"))
            .unwrap();
        let root = post_in(&store, "flywheel", "flakes", Some("test::a")).unwrap();
        refused(
            store.place_topic(root.id, Some("design"), "lane:t-1"),
            "only a configured role or the owner",
        );
        // Switchyard is neither the keeper nor the triage role.
        let event = store
            .place_topic(root.id, Some("design"), "switchyard")
            .unwrap();
        assert_eq!(
            event.body,
            "Moved from The flakes to The design by switchyard"
        );
        // Out of the kept channel, it is no longer the keeper's to move.
        refused(
            store.place_topic(root.id, None, "switchyard"),
            "only the triage role (surveyor) or the owner",
        );
        // Back into the kept channel while it holds the key open is refused.
        post_in(&store, "flywheel", "flakes", Some("test::a")).unwrap();
        refused(
            store.place_topic(root.id, Some("flakes"), "owner"),
            "with key \"test::a\"",
        );
    }

    #[test]
    fn open_topics_in_a_work_are_every_open_one_whoever_its_members() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        let one = post_in(&store, "flywheel", "design", None).unwrap();
        let two = store
            .new_post_placed(&note("switchyard", "surveyor"), &[], Some("design"), None)
            .unwrap();
        let closed = post_in(&store, "flywheel", "design", None).unwrap();
        store.resolve_topic(closed.id, "yardd", None).unwrap();
        store.new_post(&note("flywheel", "owner")).unwrap();
        let ids: Vec<i64> = store
            .open_topics_in("design")
            .unwrap()
            .iter()
            .map(|topic| topic.root.id)
            .collect();
        assert_eq!(ids, [one.id, two.id]);
        refused(store.open_topics_in("nope"), "no channel has slug nope");
    }
    #[test]
    fn the_owner_hides_and_shows_a_channel_and_nobody_else_and_not_general() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&kept("flakes", "flywheel", "owner"))
            .unwrap();
        assert!(!store.work("design").unwrap().hidden);
        assert!(store.set_hidden("design", true, "owner").unwrap().hidden);
        assert!(store.work("design").unwrap().hidden, "stored on the work");
        assert!(
            store.set_hidden("flakes", true, "admin").unwrap().hidden,
            "a channel with a keeper too"
        );
        assert!(!store.set_hidden("design", false, "owner").unwrap().hidden);
        refused(
            store.set_hidden("flakes", false, "flywheel"),
            "only the owner",
        );
        assert!(
            store.work("flakes").unwrap().hidden,
            "a refusal writes nothing"
        );
        refused(
            store.set_hidden("general", true, "owner"),
            "General cannot be hidden",
        );
        refused(
            store.set_hidden("nope", true, "owner"),
            "no channel has slug nope",
        );
    }

    #[test]
    fn opening_a_channel_with_the_slug_general_is_refused() {
        let (store, _clock) = store();
        refused(
            store.open_work(&work("general", "flywheel")),
            "general is General's name",
        );
        refused(
            store.open_work(&kept("general", "switchyard", "owner")),
            "general is General's name",
        );
        assert!(store.work("general").is_err(), "nothing was written");
    }

    #[test]
    fn opening_a_channel_with_the_slug_inbox_is_refused() {
        let (store, _clock) = store();
        refused(
            store.open_work(&work("inbox", "flywheel")),
            "inbox is the Inbox's name",
        );
        assert!(store.work("inbox").is_err(), "nothing was written");
    }

    #[test]
    fn general_is_refused_even_when_a_work_has_that_slug_and_a_role_is_no_channel() {
        let (store, _clock) = store();
        // `open_work` refuses the slug, so the fixture is a direct insert.
        store
            .conn
            .execute(
                "INSERT INTO works (slug, name, scope, opened_by, keeper, at, last_at)
                 VALUES ('general', 'The general', 'Scope', 'flywheel', NULL, 0, 0)",
                [],
            )
            .unwrap();
        for hide in [true, false] {
            refused(
                store.set_hidden("general", hide, "owner"),
                "General cannot be hidden",
            );
        }
        assert!(!store.work("general").unwrap().hidden);
        refused(
            store.set_hidden("flywheel", true, "owner"),
            "no channel has slug flywheel",
        );
    }

    #[test]
    fn a_finished_piece_of_work_is_not_hidden_by_finishing_and_a_new_post_does_not_show_it() {
        let (store, clock) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        clock.advance(DAY * 8);
        assert!(
            !store.work("design").unwrap().hidden,
            "finished hides nothing"
        );
        store.set_hidden("design", true, "owner").unwrap();
        post_in(&store, "flywheel", "design", None).unwrap();
        assert!(store.work("design").unwrap().hidden);
    }
}
