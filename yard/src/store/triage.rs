//! Triage of the owner's new threads (console-api.md, ticket 16; D-125-1).
//! A note the owner starts from `POST /api/topics` with no role named goes
//! to the triage role, and `yardd` records that origin, so only such a note
//! gets the triage brief. A thread is placed once its root has a piece of
//! work or a placement `event` is in it, so `--general` counts. One still
//! unplaced and untagged an hour after it opened is trouble on System.

use rusqlite::{OptionalExtension, params};

use super::posts::{CLOSES, COLUMNS, OWNER, Topic, row_post};
use super::works::{CURRENT_MS, Work};
use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// How long a triage note may stay unplaced and untagged before System
/// shows it.
pub(crate) const UNTRIAGED_AFTER_MS: i64 = 60 * 60 * 1000;

/// How far back a finished piece of work is listed in the triage brief.
pub(crate) const FINISHED_LISTED_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Only recently active owner threads are listed in the triage brief.
const THREAD_LISTED_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// Headlines listed per piece of work in the triage brief.
const HEADLINES: i64 = 3;

/// The two bodies [`Store::place_topic`] writes on its `event`.
pub(super) const PLACED_PREFIX: &str = "Placed in ";
pub(super) const MOVED_PREFIX: &str = "Moved from ";

/// SQL: a placement `event` in the topic of root `r`.
fn placement_sql() -> String {
    format!(
        "EXISTS (SELECT 1 FROM posts e WHERE e.topic = r.id AND e.kind = 'event'
                   AND e.sender = 'yardd'
                   AND (substr(e.body, 1, {placed}) = '{PLACED_PREFIX}'
                        OR substr(e.body, 1, {moved}) = '{MOVED_PREFIX}'))",
        placed = PLACED_PREFIX.len(),
        moved = MOVED_PREFIX.len(),
    )
}

/// A triage note's thread still unplaced and untagged an hour after it
/// opened: one `trouble[]` entry on `GET /api/system`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Untriaged {
    pub(crate) topic: i64,
    /// When the note was written.
    pub(crate) since: Timestamp,
}

/// A current piece of work, as the triage brief lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkFacts {
    pub(crate) work: Work,
    /// The newest headlines in its threads, newest first, events left out.
    pub(crate) headlines: Vec<String>,
    /// The tickets its threads name, by number.
    pub(crate) tickets: Vec<TicketId>,
}

/// What the triage brief lists beside the note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TriageFacts {
    /// Current pieces of work, in the order opened.
    pub(crate) works: Vec<WorkFacts>,
    /// Streams, in the order opened.
    pub(crate) streams: Vec<Work>,
    /// Pieces of work finished within the last 30 days, the latest finished
    /// first.
    pub(crate) finished: Vec<Work>,
    /// The owner's other recently active open threads, quietest first.
    pub(crate) threads: Vec<Topic>,
    /// Older open threads omitted from the brief.
    pub(crate) older_threads: usize,
}

impl Store {
    /// Record that the note `post` came from the console with no role named,
    /// so its activation triages it. For the note's transaction.
    pub(crate) fn mark_triage(&self, post: i64) -> Result<(), StoreError> {
        self.conn
            .execute("INSERT INTO triage_notes (post) VALUES (?1)", [post])?;
        Ok(())
    }

    /// Whether `post` is a note the owner started with no role named.
    pub(crate) fn is_triage_note(&self, post: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM triage_notes WHERE post = ?1", [post], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }

    /// Whether the topic of root `root` is placed: it has a piece of work,
    /// or a placement `event` says it was put in General.
    pub(crate) fn is_placed(&self, root: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT r.work IS NOT NULL OR {} FROM posts r WHERE r.id = ?1",
                placement_sql()
            ),
            [root],
            |row| row.get(0),
        )?)
    }

    /// Each open triage note's thread that is unplaced, in which no post tags
    /// a role, and that opened an hour or more ago, oldest first.
    pub(crate) fn untriaged(&self) -> Result<Vec<Untriaged>, StoreError> {
        let before = self.now().0 - UNTRIAGED_AFTER_MS;
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id, r.at FROM triage_notes t JOIN posts r ON r.id = t.post
             WHERE r.at <= ?1 AND r.work IS NULL AND NOT {placed}
               AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
               AND NOT EXISTS (SELECT 1 FROM posts p, json_each(p.tags) j
                               WHERE (p.id = r.id OR p.topic = r.id) AND j.value <> ?2)
             ORDER BY r.id",
            placed = placement_sql()
        ))?;
        let rows = statement.query_map(params![before, OWNER], |row| {
            Ok(Untriaged {
                topic: row.get(0)?,
                since: Timestamp(row.get(1)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the piece of work `work`, which is not current, became finished:
    /// the latest of its current period running out, 7 days after `last_at`,
    /// the closing of a thread in it, and a thread moved out of it.
    fn finished_at(&self, work: &Work) -> Result<Timestamp, StoreError> {
        let closed: Option<i64> = self.conn.query_row(
            &format!(
                "SELECT max(c.at) FROM posts c JOIN posts r ON c.topic = r.id
                 WHERE r.work = ?1 AND {CLOSES}"
            ),
            [work.id],
            |row| row.get(0),
        )?;
        // The move's `event` names the work it left, not its slug.
        let left = format!("{MOVED_PREFIX}{} to ", work.name);
        let moved: Option<i64> = self.conn.query_row(
            "SELECT max(e.at) FROM posts e
             WHERE e.kind = 'event' AND e.sender = 'yardd'
               AND substr(e.body, 1, length(?1)) = ?1",
            [left],
            |row| row.get(0),
        )?;
        Ok(Timestamp(
            closed
                .unwrap_or_default()
                .max(moved.unwrap_or_default())
                .max(work.last_at.0 + CURRENT_MS),
        ))
    }

    /// What the triage brief for the note `root` lists: the pieces of work,
    /// streams and recently finished work, and the owner's other open
    /// threads.
    pub(crate) fn triage_facts(&self, root: i64) -> Result<TriageFacts, StoreError> {
        let now = self.now().0;
        let mut facts = TriageFacts {
            works: Vec::new(),
            streams: Vec::new(),
            finished: Vec::new(),
            threads: Vec::new(),
            older_threads: 0,
        };
        let mut finished = Vec::new();
        for work in self.works()? {
            match (work.keeper.is_some(), work.current) {
                (true, _) => facts.streams.push(work),
                (false, true) => {
                    let headlines = self
                        .conn
                        .prepare(&format!(
                            "SELECT {COLUMNS} FROM posts WHERE id IN
                               (SELECT p.id FROM posts p JOIN posts r
                                  ON r.id = coalesce(p.topic, p.id) AND r.topic IS NULL
                                WHERE r.work = ?1 AND p.kind NOT IN ('event', 'closed'))
                             ORDER BY id DESC LIMIT ?2"
                        ))?
                        .query_map(params![work.id, HEADLINES], row_post)?
                        .map(|post| post.map(|post| post.headline()))
                        .collect::<Result<_, _>>()?;
                    let tickets = self
                        .conn
                        .prepare(
                            "SELECT DISTINCT p.ticket FROM posts p JOIN posts r
                               ON r.id = coalesce(p.topic, p.id) AND r.topic IS NULL
                             WHERE r.work = ?1 AND p.ticket IS NOT NULL
                             ORDER BY p.ticket",
                        )?
                        .query_map([work.id], |row| Ok(TicketId(row.get(0)?)))?
                        .collect::<Result<_, _>>()?;
                    facts.works.push(WorkFacts {
                        work,
                        headlines,
                        tickets,
                    });
                }
                (false, false) => {
                    let at = self.finished_at(&work)?;
                    if now - at.0 <= FINISHED_LISTED_MS {
                        finished.push((at, work));
                    }
                }
            }
        }
        finished.sort_by_key(|(at, _)| std::cmp::Reverse(at.0));
        facts.finished = finished.into_iter().map(|(_, work)| work).collect();
        let newest = |topic: &Topic| {
            topic
                .replies
                .iter()
                .map(|post| post.at.0)
                .chain(std::iter::once(topic.root.at.0))
                .max()
                .unwrap_or(now)
        };
        let mut threads: Vec<_> = self
            .open_topics(OWNER)?
            .into_iter()
            .filter(|topic| topic.root.id != root)
            .collect();
        threads.sort_by_key(|topic| (newest(topic), topic.root.id));
        facts.older_threads = threads
            .iter()
            .filter(|topic| now - newest(topic) > THREAD_LISTED_MS)
            .count();
        facts.threads = threads.into_iter().skip(facts.older_threads).collect();
        Ok(facts)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::store;
    use crate::store::{NewPost, NewWork, PostKind};

    const MINUTE: Duration = Duration::from_secs(60);

    fn note(body: &str) -> NewPost {
        NewPost {
            sender: OWNER.to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn reply(sender: &str, root: i64) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "Brought in flywheel".to_string(),
        }
    }

    fn work(store: &Store, slug: &str) {
        store
            .open_work(&NewWork {
                slug: slug.to_string(),
                name: format!("The {slug}"),
                scope: format!("What belongs in {slug}"),
                keeper: None,
                by: OWNER.to_string(),
            })
            .unwrap();
    }

    fn triaged(store: &Store, body: &str) -> i64 {
        let write = || store.new_post(&note(body));
        let id = store.outside_standing(write).unwrap().id;
        store.mark_triage(id).unwrap();
        id
    }

    fn untriaged(store: &Store) -> Vec<i64> {
        store
            .untriaged()
            .unwrap()
            .into_iter()
            .map(|entry| entry.topic)
            .collect()
    }

    #[test]
    fn a_triage_note_is_trouble_after_an_hour_until_placed_or_a_role_is_tagged() {
        let (store, clock) = store();
        work(&store, "design");
        let placed = triaged(&store, "placed in a piece of work");
        let general = triaged(&store, "placed in general");
        let tagged = triaged(&store, "a role tagged");
        let owner_tagged = triaged(&store, "only the owner tagged");
        let closed = triaged(&store, "closed");
        let waiting = triaged(&store, "nothing done");
        // A Direct note is never triaged.
        let direct = store.new_post(&note("direct")).unwrap().id;
        assert!(!store.is_triage_note(direct).unwrap());
        assert!(store.is_triage_note(waiting).unwrap());

        clock.advance(59 * MINUTE);
        assert!(untriaged(&store).is_empty());
        clock.advance(MINUTE);
        assert_eq!(
            untriaged(&store),
            [placed, general, tagged, owner_tagged, closed, waiting]
        );
        let first = store.untriaged().unwrap()[0].clone();
        assert_eq!(first.since, store.post(placed).unwrap().at);

        store
            .place_topic(placed, Some("design"), "surveyor")
            .unwrap();
        assert!(store.is_placed(placed).unwrap());
        // `--general` on a thread never placed is a placement.
        assert!(!store.is_placed(general).unwrap());
        store.place_topic(general, None, "surveyor").unwrap();
        assert!(store.is_placed(general).unwrap());
        store
            .new_post_tagged(&reply("surveyor", tagged), &["flywheel".to_string()])
            .unwrap();
        // A tag of the owner brings in no role.
        store
            .new_post_tagged(&reply("surveyor", owner_tagged), &[OWNER.to_string()])
            .unwrap();
        store.resolve_topic(closed, "yardd", None).unwrap();
        assert_eq!(untriaged(&store), [owner_tagged, waiting]);
    }

    #[test]
    fn general_twice_is_refused_and_a_move_out_of_general_says_so() {
        let (store, _) = store();
        work(&store, "design");
        let root = triaged(&store, "n");
        store.place_topic(root, None, "surveyor").unwrap();
        let again = store.place_topic(root, None, "surveyor").unwrap_err();
        assert!(again.to_string().contains("in General already"), "{again}");
        let moved = store.place_topic(root, Some("design"), "surveyor").unwrap();
        assert_eq!(moved.body, "Moved from General to The design by surveyor");
    }

    #[test]
    fn the_facts_list_current_work_with_headlines_and_tickets_streams_finished_and_other_threads() {
        let (store, clock) = store();
        let ticket = crate::store::testing::ticket(&store, "A ticket", &[]).id;
        work(&store, "old");
        work(&store, "gone");
        work(&store, "design");
        store
            .open_work(&NewWork {
                slug: "flakes".to_string(),
                name: "Flaky tests".to_string(),
                scope: "One thread per flaky test".to_string(),
                keeper: Some("flywheel".to_string()),
                by: OWNER.to_string(),
            })
            .unwrap();
        // `gone` finished over 30 days ago, `old` within them.
        clock.advance(Duration::from_secs(31 * 24 * 60 * 60));
        let old = store
            .new_post_placed(&note("old work"), &[], Some("old"), None)
            .unwrap();
        store.resolve_topic(old.id, "yardd", None).unwrap();
        clock.advance(Duration::from_secs(8 * 24 * 60 * 60));
        let mut first = note("design thread");
        first.ticket = Some(ticket);
        let root = store
            .new_post_placed(&first, &[], Some("design"), None)
            .unwrap()
            .id;
        for n in 1..=4 {
            let mut post = reply("surveyor", root);
            post.body = format!("Headline {n}");
            store.new_post(&post).unwrap();
        }
        let note = triaged(&store, "the new one");
        let facts = store.triage_facts(note).unwrap();
        assert_eq!(facts.works.len(), 1);
        assert_eq!(facts.works[0].work.slug, "design");
        assert_eq!(
            facts.works[0].headlines,
            ["Headline 4", "Headline 3", "Headline 2"]
        );
        assert_eq!(facts.works[0].tickets, [ticket]);
        assert_eq!(facts.streams[0].slug, "flakes");
        let finished: Vec<&str> = facts.finished.iter().map(|w| w.slug.as_str()).collect();
        assert_eq!(finished, ["old"]);
        let threads: Vec<i64> = facts.threads.iter().map(|t| t.root.id).collect();
        assert_eq!(threads, [root]);
    }

    #[test]
    fn work_closed_today_is_finished_today_whatever_its_last_thread_start() {
        let (store, clock) = store();
        work(&store, "long");
        work(&store, "stale");
        let day = Duration::from_secs(24 * 60 * 60);
        clock.advance(day);
        let long = store
            .new_post_placed(&note("a long thread"), &[], Some("long"), None)
            .unwrap();
        let stale = store
            .new_post_placed(&note("another"), &[], Some("stale"), None)
            .unwrap();
        // `long` stays open for 60 days, `stale` closes after one.
        clock.advance(day);
        store.resolve_topic(stale.id, "yardd", None).unwrap();
        clock.advance(60 * day);
        store.resolve_topic(long.id, "yardd", None).unwrap();
        let root = triaged(&store, "the new one");
        let facts = store.triage_facts(root).unwrap();
        let finished: Vec<&str> = facts.finished.iter().map(|w| w.slug.as_str()).collect();
        // `long` finished a moment ago; `stale` finished 7 days after its
        // last start, over 30 days back.
        assert_eq!(finished, ["long"]);
        clock.advance(31 * day);
        let facts = store.triage_facts(root).unwrap();
        assert!(facts.finished.is_empty());
    }

    #[test]
    fn a_reply_from_the_triage_role_alone_leaves_a_thread_on_the_list() {
        let (store, clock) = store();
        let acknowledged = triaged(&store, "acknowledged");
        let tagged = triaged(&store, "tagged");
        clock.advance(60 * MINUTE);
        store.new_post(&reply("surveyor", acknowledged)).unwrap();
        store
            .new_post_tagged(&reply("surveyor", tagged), &["flywheel".to_string()])
            .unwrap();
        assert_eq!(untriaged(&store), [acknowledged]);
    }

    #[test]
    fn work_whose_last_thread_moved_out_is_finished_at_the_move() {
        let (store, clock) = store();
        work(&store, "long");
        work(&store, "other");
        let day = Duration::from_secs(24 * 60 * 60);
        let thread = store
            .new_post_placed(&note("a long thread"), &[], Some("long"), None)
            .unwrap();
        clock.advance(60 * day);
        store
            .place_topic(thread.id, Some("other"), "owner")
            .unwrap();
        let root = triaged(&store, "the new one");
        let facts = store.triage_facts(root).unwrap();
        let finished: Vec<&str> = facts.finished.iter().map(|w| w.slug.as_str()).collect();
        assert_eq!(finished, ["long"]);
        clock.advance(31 * day);
        assert!(store.triage_facts(root).unwrap().finished.is_empty());
    }
}
