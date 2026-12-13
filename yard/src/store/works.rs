//! Pieces of work and streams (console-api.md, amendment 2 of 2026-12-03,
//! "Pieces of work and streams"). A piece of work is something that ends; a
//! stream is a standing flow of like threads with a keeper role. A root post
//! carries the one it is placed in.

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
const GENERAL: &str = "general";

/// The most bytes a name or scope may have.
pub const LINE_MAX_BYTES: usize = 140;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Work,
    Stream,
}

impl WorkKind {
    fn word(self) -> &'static str {
        match self {
            WorkKind::Work => "work",
            WorkKind::Stream => "stream",
        }
    }
}

/// A row of `works`, with what it holds now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Work {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub kind: WorkKind,
    /// One line saying what belongs in it.
    pub scope: String,
    pub opened_by: String,
    /// A stream's keeper role; none for a piece of work.
    pub keeper: Option<String>,
    pub at: Timestamp,
    /// When a thread was last started in or placed into it; `at` until one
    /// is.
    pub last_at: Timestamp,
    /// Its open threads.
    pub open: i64,
    /// A stream always; a piece of work while it holds an open thread or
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
    /// A stream's keeper, which makes it a stream; none for a piece of work.
    pub keeper: Option<String>,
    /// Who opens it.
    pub by: String,
}

const COLUMNS: &str = "w.id, w.slug, w.name, w.kind, w.scope, w.opened_by, w.keeper, w.at, \
     w.last_at, (SELECT COUNT(*) FROM posts r WHERE r.work = w.id AND r.topic IS NULL \
       AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})), w.hidden";

fn columns() -> String {
    COLUMNS.replace("{CLOSES}", CLOSES)
}

fn row_work(row: &Row<'_>, now: Timestamp) -> rusqlite::Result<Work> {
    let kind = match row.get::<_, String>(3)?.as_str() {
        "stream" => WorkKind::Stream,
        _ => WorkKind::Work,
    };
    let last_at = Timestamp(row.get(8)?);
    let open: i64 = row.get(9)?;
    Ok(Work {
        id: row.get(0)?,
        slug: row.get(1)?,
        name: row.get(2)?,
        kind,
        scope: row.get(4)?,
        opened_by: row.get(5)?,
        keeper: row.get(6)?,
        at: Timestamp(row.get(7)?),
        last_at,
        open,
        current: kind == WorkKind::Stream || open > 0 || now.0 - last_at.0 < CURRENT_MS,
        hidden: row.get(10)?,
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
fn check_line(field: &str, text: &str) -> Result<(), StoreError> {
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
    pub(super) fn is_role(&self, name: &str) -> bool {
        self.routing.roles.iter().any(|role| role == name)
    }

    /// Open a piece of work, or with a keeper a stream. Any configured role
    /// or the owner opens a piece of work; only the triage role and the
    /// owner open a stream, whose keeper must be a configured role. Fails,
    /// writing nothing, on a bad slug, name or scope, and on a slug in use.
    pub fn open_work(&self, new: &NewWork) -> Result<Work, StoreError> {
        let by = new.by.as_str();
        let triage = self.routing.triage.as_str();
        match &new.keeper {
            None if by != OWNER && !self.is_role(by) => {
                return Err(StoreError::Board(format!(
                    "{by} may not open a piece of work: only a configured role or the owner may"
                )));
            }
            Some(_) if by != OWNER && by != triage => {
                return Err(StoreError::Board(format!(
                    "{by} may not open a stream: only the triage role ({triage}) or the owner may"
                )));
            }
            Some(keeper) if !self.is_role(keeper) => {
                return Err(StoreError::Board(format!(
                    "--keeper {keeper} is not a configured role"
                )));
            }
            _ => {}
        }
        check_slug(&new.slug)?;
        check_line("name", &new.name)?;
        check_line("scope", &new.scope)?;
        let tx = self.join()?;
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM works WHERE slug = ?1)",
            [&new.slug],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::Board(format!(
                "slug {} is taken: a piece of work or stream has it",
                new.slug
            )));
        }
        let kind = match new.keeper {
            Some(_) => WorkKind::Stream,
            None => WorkKind::Work,
        };
        let at = self.now().0;
        self.conn.execute(
            "INSERT INTO works (slug, name, kind, scope, opened_by, keeper, at, last_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                new.slug,
                new.name.trim(),
                kind.word(),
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

    /// The piece of work or stream with `slug`, current or finished.
    pub fn work(&self, slug: &str) -> Result<Work, StoreError> {
        let now = self.now();
        self.conn
            .query_row(
                &format!("SELECT {} FROM works w WHERE w.slug = ?1", columns()),
                [slug],
                |row| row_work(row, now),
            )
            .optional()?
            .ok_or_else(|| StoreError::Board(format!("no piece of work or stream has slug {slug}")))
    }

    fn work_by_id(&self, id: i64) -> Result<Work, StoreError> {
        let now = self.now();
        Ok(self.conn.query_row(
            &format!("SELECT {} FROM works w WHERE w.id = ?1", columns()),
            [id],
            |row| row_work(row, now),
        )?)
    }

    /// Every piece of work, then every stream, each in the order opened.
    pub fn works(&self) -> Result<Vec<Work>, StoreError> {
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {} FROM works w ORDER BY w.kind = 'stream', w.id",
            columns()
        ))?;
        let rows = statement.query_map([], |row| row_work(row, now))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Refuse `key` on a root going into `work` (`moving` when an existing
    /// root is placed): a key belongs to a stream's thread, and a stream
    /// holds one open thread per key.
    pub(super) fn check_key(
        &self,
        work: Option<&Work>,
        key: &str,
        moving: Option<i64>,
    ) -> Result<(), StoreError> {
        let Some(work) = work.filter(|work| work.kind == WorkKind::Stream) else {
            return Err(StoreError::Board(
                "--key: a key belongs to a stream's thread, so --work must name a stream".into(),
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
                "stream {} holds open thread {first} with key {key:?}: post in that thread",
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

    /// Hide or show the channel of the piece of work or stream `slug`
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
        let work = match self.work(slug) {
            Err(_) if slug == GENERAL => {
                return Err(StoreError::Board("General cannot be hidden".into()));
            }
            work => work?,
        };
        self.conn.execute(
            "UPDATE works SET hidden = ?2 WHERE id = ?1",
            params![work.id, hidden],
        )?;
        self.work(slug)
    }

    /// Hide the channel of each piece of work that has finished since
    /// `yardd` last hid it (console-api.md, Amendment 2026-12-06 (10), "A
    /// finished piece of work"). Once per finish: a work the owner shows
    /// again stays shown until a thread starts in it and it finishes again.
    /// Returns the slugs it hid.
    pub fn hide_finished(&self) -> Result<Vec<String>, StoreError> {
        let tx = self.join()?;
        let mut hid = Vec::new();
        for work in self.works()? {
            if work.kind != WorkKind::Work || work.current {
                continue;
            }
            let changed = self.conn.execute(
                "UPDATE works SET hidden = 1, finish_hidden = last_at
                 WHERE id = ?1 AND finish_hidden IS NOT last_at",
                [work.id],
            )?;
            if changed > 0 && !work.hidden {
                hid.push(work.slug);
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(hid)
    }

    /// Put `ticket` in the piece of work `slug` (console-api.md, Amendment
    /// 13): `yard ticket new --work` and `yard ticket edit --work`. Refused,
    /// writing nothing, for a slug no piece of work has, for a stream, and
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

    /// The piece of work `slug` names, for a ticket to go in; refused for
    /// a slug no piece of work has and for a stream.
    pub fn work_for_ticket(&self, slug: &str) -> Result<Work, StoreError> {
        let work = self.work(slug).map_err(|_| {
            StoreError::Board(format!("--work {slug}: no piece of work has that slug"))
        })?;
        if work.kind == WorkKind::Stream {
            return Err(StoreError::Board(format!(
                "--work {slug} is a stream: a ticket goes in a piece of work"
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

    /// The piece of work or stream the topic of root `root` is in.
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
    /// root's time, whose root is in a piece of work of kind `work`. None,
    /// so General, for any other post, for an alert about no ticket, and
    /// when no thread on the ticket is in such a channel: a stream never
    /// takes one.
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
                 WHERE r.topic IS NULL AND r.ticket = ?1 AND w.kind = 'work'
                 ORDER BY r.at DESC, r.id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| self.work_by_id(id)).transpose()
    }

    /// The key the root `root` was posted with in a stream, if any.
    pub fn key_of(&self, root: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT key FROM posts WHERE id = ?1", [root], |row| {
                row.get(0)
            })?)
    }

    /// Place the open topic `id` is in into the piece of work or stream
    /// `work` names, or with none into General, and write an `event` in the
    /// topic naming who placed it; a thread never placed may be placed in
    /// General. The triage role and the owner place any
    /// thread; any configured role places a thread out of a stream. Fails,
    /// writing nothing, for anyone else, on a closed topic, on a thread
    /// already there, and on a keyed thread whose key the target stream
    /// holds open already. Returns the event.
    pub fn place_topic(&self, id: i64, work: Option<&str>, by: &str) -> Result<Post, StoreError> {
        if by != OWNER && !self.is_role(by) {
            return Err(StoreError::Board(format!(
                "{by} may not place a thread: only a configured role or the owner may"
            )));
        }
        check_name(by)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.refuse_closed(root.id)?;
        let from = self.work_of(root.id)?;
        let to = work.map(|slug| self.work(slug)).transpose()?;
        let triage = self.routing.triage.as_str();
        let out_of_stream = from
            .as_ref()
            .is_some_and(|from| from.kind == WorkKind::Stream);
        if by != OWNER && by != triage && !out_of_stream {
            return Err(StoreError::Board(format!(
                "{by} may not place thread {}: only the triage role ({triage}) or the owner \
                 may, or any role for a thread in a stream",
                root.id
            )));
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
        if let (Some(key), Some(stream)) =
            (&key, to.as_ref().filter(|to| to.kind == WorkKind::Stream))
        {
            self.check_key(Some(stream), key, Some(root.id))?;
        }
        self.conn.execute(
            "UPDATE posts SET work = ?2 WHERE id = ?1",
            params![root.id, to.as_ref().map(|work| work.id)],
        )?;
        if let Some(to) = &to {
            self.touch_work(to.id)?;
        }
        let name = |work: &Option<Work>| {
            work.as_ref()
                .map_or("General".to_string(), |work| work.name.clone())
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
            headline: Some(super::posts::fit_headline(&body)),
            body,
            topic: Some(root.id),
            tags: Vec::new(),
            cc: Vec::new(),
            quiet: false,
            detail: None,
        })?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(event)
    }

    /// Every open topic in the piece of work or stream `slug` names,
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

    fn stream(slug: &str, keeper: &str, by: &str) -> NewWork {
        NewWork {
            keeper: Some(keeper.to_string()),
            ..work(slug, by)
        }
    }

    fn note(from: &str, to: &str) -> NewPost {
        NewPost {
            sender: from.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Note,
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
        store.new_post_placed(&note(from, "owner"), &[], &[], Some(slug), key)
    }

    #[test]
    fn any_role_opens_a_piece_of_work_and_only_triage_or_the_owner_a_stream() {
        let (store, _) = store();
        let opened = store.open_work(&work("design", "flywheel")).unwrap();
        assert_eq!(opened.kind, WorkKind::Work);
        assert_eq!(opened.opened_by, "flywheel");
        assert_eq!(opened.keeper, None);
        store.open_work(&work("other", "owner")).unwrap();
        refused(
            store.open_work(&work("lanes", "lane-t-1")),
            "only a configured role",
        );

        refused(
            store.open_work(&stream("flakes", "flywheel", "flywheel")),
            "only the triage role (surveyor)",
        );
        refused(
            store.open_work(&stream("flakes", "nobody", "surveyor")),
            "--keeper nobody is not a configured role",
        );
        let flakes = store
            .open_work(&stream("flakes", "flywheel", "surveyor"))
            .unwrap();
        assert_eq!(flakes.kind, WorkKind::Stream);
        assert_eq!(flakes.keeper.as_deref(), Some("flywheel"));
        store
            .open_work(&stream("findings", "switchyard", "owner"))
            .unwrap();

        refused(
            store.open_work(&work("design", "owner")),
            "slug design is taken",
        );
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
            .open_work(&stream("flakes", "flywheel", "surveyor"))
            .unwrap();
        let about = |id| NewPost {
            ticket: Some(id),
            ..note("flywheel", "owner")
        };
        let thread_in = |id, slug: &str| {
            store
                .new_post_placed(&about(id), &[], &[], Some(slug), None)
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
        let streamed = ticket(&store, "streamed", &[]).id;
        let bare = ticket(&store, "bare", &[]).id;

        // The newest thread in a channel decides, closed or not; a newer one
        // in a stream does not count.
        thread_in(placed, "design");
        let newest = thread_in(placed, "other");
        store.close_topic(newest.id, "owner", None).unwrap();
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

        // Only a stream's thread, no thread, or no ticket: General.
        thread_in(streamed, "flakes");
        assert_eq!(alert(Some(streamed)), None);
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
            "no piece of work or stream has slug nope",
        );
        store.open_work(&work("design", "flywheel")).unwrap();
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        assert_eq!(store.work_of(root.id).unwrap().unwrap().slug, "design");
        let reply = NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Reply,
            ticket: None,
            reply_to: Some(root.id),
            body: "R".into(),
        };
        refused(
            store.new_post_placed(&reply, &[], &[], Some("design"), None),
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
        store.close_topic(root.id, "flywheel", None).unwrap();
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
        store.close_topic(general.id, "surveyor", None).unwrap();
        clock.advance(DAY * 6);
        assert!(
            store.work("design").unwrap().current,
            "placed under 7 days ago"
        );
        clock.advance(DAY);
        assert!(!store.work("design").unwrap().current);

        // A stream never finishes.
        store
            .open_work(&stream("flakes", "flywheel", "surveyor"))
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
        store.close_topic(root.id, "flywheel", None).unwrap();
        assert!(store.work("design").unwrap().current);
        clock.advance(DAY * 6);
        assert!(store.work("design").unwrap().current, "started 6 days ago");
        clock.advance(DAY);
        assert!(!store.work("design").unwrap().current, "started 7 days ago");
    }

    #[test]
    fn a_stream_holds_one_open_thread_per_key_and_a_key_needs_a_stream() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&stream("flakes", "flywheel", "surveyor"))
            .unwrap();
        let first = post_in(&store, "flywheel", "flakes", Some("test::a")).unwrap();
        refused(
            post_in(&store, "switchyard", "flakes", Some("test::a")),
            &format!(
                "stream flakes holds open thread {} with key \"test::a\"",
                first.id
            ),
        );
        post_in(&store, "switchyard", "flakes", Some("test::b")).unwrap();
        refused(
            post_in(&store, "flywheel", "design", Some("test::a")),
            "a key belongs to a stream's thread",
        );
        refused(
            store.new_post_placed(&note("flywheel", "owner"), &[], &[], None, Some("k")),
            "a key belongs to a stream's thread",
        );
        // Closed, the key is free again.
        store.close_topic(first.id, "flywheel", None).unwrap();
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
        assert_eq!(back.body, "Moved from The design to General by owner");
        assert_eq!(store.work_of(root.id).unwrap(), None);
        // The event makes no one owe: the note still waits on surveyor.
        assert_eq!(
            store.topic(root.id).unwrap().owes.as_deref(),
            Some("surveyor")
        );
        // A closed thread is not placed.
        store.close_topic(root.id, "owner", None).unwrap();
        refused(
            store.place_topic(root.id, Some("design"), "owner"),
            "closed",
        );
    }

    #[test]
    fn any_role_places_a_thread_out_of_a_stream_and_a_lane_does_not() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&stream("flakes", "flywheel", "surveyor"))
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
        // Out of the stream, it is no longer the keeper's to move.
        refused(
            store.place_topic(root.id, None, "switchyard"),
            "only the triage role (surveyor) or the owner",
        );
        // Back into the stream while it holds the key open is refused.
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
            .new_post_placed(
                &note("switchyard", "surveyor"),
                &[],
                &[],
                Some("design"),
                None,
            )
            .unwrap();
        let closed = post_in(&store, "flywheel", "design", None).unwrap();
        store.close_topic(closed.id, "flywheel", None).unwrap();
        store.new_post(&note("flywheel", "owner")).unwrap();
        let ids: Vec<i64> = store
            .open_topics_in("design")
            .unwrap()
            .iter()
            .map(|topic| topic.root.id)
            .collect();
        assert_eq!(ids, [one.id, two.id]);
        refused(
            store.open_topics_in("nope"),
            "no piece of work or stream has slug nope",
        );
    }
    #[test]
    fn the_owner_hides_and_shows_a_channel_and_nobody_else_and_not_general() {
        let (store, _) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&stream("flakes", "flywheel", "owner"))
            .unwrap();
        assert!(!store.work("design").unwrap().hidden);
        assert!(store.set_hidden("design", true, "owner").unwrap().hidden);
        assert!(store.work("design").unwrap().hidden, "stored on the work");
        assert!(
            store.set_hidden("flakes", true, "admin").unwrap().hidden,
            "a stream too"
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
            "no piece of work or stream has slug nope",
        );
    }

    #[test]
    fn a_finished_piece_of_work_is_hidden_once_per_finish_and_a_new_thread_does_not_show_it() {
        let (store, clock) = store();
        store.open_work(&work("design", "flywheel")).unwrap();
        store
            .open_work(&stream("flakes", "flywheel", "owner"))
            .unwrap();
        assert!(
            store.hide_finished().unwrap().is_empty(),
            "current: nothing to hide"
        );
        clock.advance(DAY * 8);
        assert_eq!(store.hide_finished().unwrap(), ["design"]);
        assert!(store.work("design").unwrap().hidden);
        assert!(
            !store.work("flakes").unwrap().hidden,
            "a stream never finishes"
        );
        // A new thread in it does not bring it back.
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        assert!(store.work("design").unwrap().hidden);
        // Shown by the owner while finished: it stays shown.
        store.close_topic(root.id, "flywheel", None).unwrap();
        clock.advance(DAY * 8);
        store.hide_finished().unwrap();
        store.set_hidden("design", false, "owner").unwrap();
        assert!(store.hide_finished().unwrap().is_empty());
        assert!(!store.work("design").unwrap().hidden, "shown stays shown");
        // It finishes again after a new thread: hidden again.
        let root = post_in(&store, "flywheel", "design", None).unwrap();
        store.close_topic(root.id, "flywheel", None).unwrap();
        clock.advance(DAY * 8);
        assert_eq!(store.hide_finished().unwrap(), ["design"]);
    }
}
