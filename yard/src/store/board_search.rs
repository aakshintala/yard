//! The console's search by words (console-api.md, Search): the threads
//! and tickets whose words hold every word of a query, read from
//! `board_text`, the full-text index migration `202612181300_board_search`
//! keeps in the transaction of each post, title, file and ticket write.
//!
//! A post's row is at rowid `id * 2`, a ticket's at `id * 2 + 1`. A query
//! is cut into words at every character that is not a letter or a digit,
//! and each word is quoted, so nothing in it is an operator; the last word
//! matches the start of a word.
//!
//! Edit it for: What the console's search matches and how a hit is ranked.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{OptionalExtension, named_params, params};
use serde_json::json;

use super::{Store, StoreError};

/// One search: what it matches, where it looks and the part of the ordered
/// results it wants. A result's place in the order: title matches first,
/// then latest activity, newest first; a thread before a ticket, then the
/// larger id first.
pub struct BoardQuery<'a> {
    pub words: &'a [String],
    pub topics: bool,
    pub tickets: bool,
    pub place: Option<BoardPlace<'a>>,
    /// Search only the posts this name wrote, and not the titles.
    pub from: Option<&'a str>,
    /// Only the results after this place in the order.
    pub before: Option<BoardKey>,
    /// The most results; negative for all.
    pub limit: i64,
}

/// Where a search narrows threads to.
pub enum BoardPlace<'a> {
    /// The channel with this slug.
    Work(&'a str),
    /// No channel, and Direct with no one; the roles one can be Direct with.
    General(&'a [&'a str]),
    /// Direct with this role.
    Role(&'a str),
}

/// A result's place in the order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardKey {
    pub in_title: bool,
    pub last_at: i64,
    pub ticket: bool,
    pub id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardHit {
    Topic(TopicHit),
    Ticket(TicketHit),
}

/// The one statement that matches, places, orders and pages a search.
///
/// `hit` is each post holding a word, but no standing topic's root: it is
/// `yardd`'s note, never shown (t-1947). A post of a standing topic is in the
/// message thread its `reply_to` reaches, as the Direct read has it: `up`
/// walks there from each hit, and `down` walks a thread's replies for its
/// latest time, so no other post of the standing topic is read; D-1324-2
/// records that walk as an exception (console-api.md). The latest time of
/// any other thread is its root's or one seek in `posts_topic_at`, and a
/// ticket's one seek in `events_ticket_at`, so neither's history is read to
/// rank it. It is the greatest time, not that of the last one written, which
/// a clock set back makes earlier. `id > 0` and `seq > 0` are always true:
/// the two indexes ask for them, so that no other read picks them up.
const PAGE_SQL: &str = "
WITH RECURSIVE
w(i, text_q, title_q) AS (
    SELECT key, value ->> 0, value ->> 1 FROM json_each(:words)),
hit(i, post, sender, topic) AS MATERIALIZED (
    SELECT w.i, p.id, p.sender, p.topic
    FROM w CROSS JOIN board_text CROSS JOIN posts p ON p.id = board_text.rowid / 2
    WHERE :topics AND board_text MATCH w.text_q AND board_text.rowid % 2 = 0
      AND p.turn = 0
      AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = p.id)),
up(post, at_id) AS (
    SELECT DISTINCT h.post, h.post
    FROM hit h JOIN standing_topics s ON s.topic = h.topic
    UNION ALL
    SELECT u.post, q.id
    FROM up u CROSS JOIN posts c ON c.id = u.at_id CROSS JOIN posts q ON q.id = c.reply_to
    WHERE q.topic = c.topic AND q.kind <> 'closed' AND c.kind <> 'closed'),
top(post, thread) AS (SELECT post, min(at_id) FROM up GROUP BY post),
mine(i, post, thread) AS MATERIALIZED (
    SELECT h.i, h.post, coalesce(t.thread, h.topic, h.post)
    FROM hit h LEFT JOIN top t ON t.post = h.post
    WHERE :from IS NULL OR h.sender = :from),
-- A title belongs to the root's row; a reply's title column is never its
-- thread's title, and is dropped with the non-roots. The first line of a turn
-- message or of a standing topic's root titles nothing; the title a rename
-- stored does.
title(i, post) AS (
    SELECT w.i, p.id
    FROM w CROSS JOIN board_text CROSS JOIN posts p ON p.id = board_text.rowid / 2
    WHERE :topics AND :from IS NULL
      AND board_text MATCH w.title_q AND board_text.rowid % 2 = 0
      AND (p.title IS NOT NULL
           OR (p.turn = 0
               AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = p.id)))),
matched(thread, in_title) AS MATERIALIZED (
    SELECT thread, count(DISTINCT CASE WHEN titled THEN i END) = json_array_length(:words)
    FROM (SELECT i, thread, 0 AS titled FROM mine UNION ALL SELECT i, post, 1 FROM title)
    GROUP BY thread
    HAVING count(DISTINCT i) = json_array_length(:words)),
-- The matched top-level messages of standing topics, and their replies.
down(top, topic, id) AS (
    SELECT r.id, r.topic, r.id
    FROM matched m CROSS JOIN posts r ON r.id = m.thread
    CROSS JOIN standing_topics s ON s.topic = r.topic
    WHERE r.kind <> 'closed' AND NOT EXISTS (
        SELECT 1 FROM posts q
        WHERE q.id = r.reply_to AND q.topic = r.topic AND q.kind <> 'closed')
    UNION ALL
    SELECT d.top, d.topic, c.id
    FROM down d CROSS JOIN posts c ON c.reply_to = d.id
    WHERE +c.topic = d.topic AND c.kind <> 'closed'),
dated(thread, in_title, last_at) AS (
    SELECT m.thread, m.in_title,
           (SELECT max(at) FROM (
                SELECT r.at AS at WHERE r.kind NOT IN ('event', 'closed') AND r.turn = 0
                UNION ALL
                SELECT (SELECT max(p.at) FROM posts p INDEXED BY posts_topic_at
                        WHERE p.topic = r.id AND p.kind NOT IN ('event', 'closed')
                          AND p.turn = 0 AND p.id > 0)))
    FROM matched m CROSS JOIN posts r ON r.id = m.thread
    WHERE r.topic IS NULL AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)
    UNION ALL
    SELECT d.top, m.in_title, max(p.at)
    FROM down d CROSS JOIN posts p ON p.id = d.id JOIN matched m ON m.thread = d.top
    WHERE p.kind <> 'event' AND p.turn = 0
    GROUP BY d.top),
found(ticket, id, in_title, last_at) AS (
    SELECT 0, d.thread, d.in_title, d.last_at
    FROM dated d
    CROSS JOIN posts r ON r.id = d.thread
    LEFT JOIN standing_topics s ON s.topic = coalesce(r.topic, r.id)
    LEFT JOIN topic_last tl ON tl.root = r.id
    WHERE d.last_at IS NOT NULL
      AND CASE :place
            WHEN 'work' THEN r.work = (SELECT id FROM works WHERE slug = :place_of)
            WHEN 'general' THEN r.work IS NULL AND s.role IS NULL
                 AND (tl.direct_role IS NULL
                      OR tl.direct_role NOT IN (SELECT value FROM json_each(:roles)))
            WHEN 'role' THEN coalesce(s.role, tl.direct_role) IS :place_of
            ELSE 1
          END
    UNION ALL
    SELECT 1, t.id,
           board_text.rowid IN (SELECT rowid FROM board_text WHERE board_text MATCH :title),
           coalesce((SELECT max(e.at) FROM events e INDEXED BY events_ticket_at
                     WHERE e.ticket_id = t.id AND e.seq > 0),
                    t.created_at)
    FROM board_text JOIN tickets t ON t.id = board_text.rowid / 2
    WHERE :tickets AND board_text MATCH :all AND board_text.rowid % 2 = 1),
page AS MATERIALIZED (
    SELECT * FROM found
    WHERE :before_id IS NULL
       OR in_title < :before_title
       OR (in_title = :before_title AND (last_at < :before_at
           OR (last_at = :before_at AND (ticket > :before_ticket
               OR (ticket = :before_ticket AND id < :before_id)))))
    ORDER BY in_title DESC, last_at DESC, ticket, id DESC
    LIMIT :limit)
SELECT ticket, id, in_title, last_at,
       CASE WHEN NOT ticket THEN
           (SELECT json_group_array(post) FROM
               (SELECT DISTINCT post FROM mine WHERE thread = page.id ORDER BY post)) END,
       -- The post that holds the most of the words, the newest of a tie.
       CASE WHEN NOT ticket THEN
           (SELECT post FROM mine WHERE thread = page.id
            GROUP BY post ORDER BY count(*) DESC, post DESC LIMIT 1) END
FROM page
ORDER BY in_title DESC, last_at DESC, ticket, id DESC";

/// A thread whose title and posts hold every word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicHit {
    /// Its root post.
    pub root: i64,
    /// Its title holds every word.
    pub in_title: bool,
    /// The time of its latest post that is not an `event`.
    pub last_at: i64,
    /// Its posts that hold a word, oldest first.
    pub posts: Vec<i64>,
    /// The post that holds the most of the words, the newest of those
    /// that tie; none when only the title holds them.
    pub best: Option<i64>,
}

/// A ticket whose id, title and body hold every word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketHit {
    pub id: i64,
    pub title: String,
    pub state: String,
    /// Its title (with its id) holds every word.
    pub in_title: bool,
    /// The time of its last event, else when it was filed.
    pub last_at: i64,
    /// The words of its body around the first match, when its title does
    /// not hold every word.
    pub line: Option<String>,
}

/// A combining mark, which the index's tokenizer keeps inside its word
/// and folds away.
fn combining(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// The words of a query: its runs of letters and digits, with the
/// combining marks of a decomposed accent kept in their word.
pub fn board_words(query: &str) -> Vec<String> {
    query
        .split(|c: char| !(c.is_alphanumeric() || combining(c)))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Word `i` of `words` as an FTS5 string: quoted, and a prefix when last.
fn phrase(words: &[String], i: usize) -> String {
    let star = if i + 1 == words.len() { "*" } else { "" };
    format!("\"{}\"{star}", words[i].replace('"', "\"\""))
}

/// Any of `words` in column `column`.
fn any_of(words: &[String], column: &str) -> String {
    let phrases: Vec<String> = (0..words.len()).map(|i| phrase(words, i)).collect();
    format!("{column} : ({})", phrases.join(" OR "))
}

/// Every one of `words`, in column `column` when given.
fn all_of(words: &[String], column: Option<&str>) -> String {
    let phrases: Vec<String> = (0..words.len()).map(|i| phrase(words, i)).collect();
    match column {
        Some(column) => format!("{column} : ({})", phrases.join(" AND ")),
        None => phrases.join(" AND "),
    }
}

/// The most tokens a line's snippet holds; the console cuts it to 140
/// bytes.
const SNIPPET_TOKENS: i64 = 24;

/// The most bytes of a line, ellipses included.
const LINE_BYTES: usize = 140;

/// A snippet's first match is wrapped in these.
const OPEN: char = '\u{1}';
const CLOSE: char = '\u{2}';

/// `marked` without its marks, cut to `LINE_BYTES` around the first
/// marked word.
fn window(marked: &str) -> String {
    let at = marked.find(OPEN).unwrap_or(0);
    let plain: String = marked
        .chars()
        .filter(|c| *c != OPEN && *c != CLOSE)
        .collect();
    if plain.len() <= LINE_BYTES {
        return plain;
    }
    let room = LINE_BYTES - 6;
    let mut start = at.saturating_sub(room / 4).min(plain.len());
    while !plain.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + room).min(plain.len());
    while !plain.is_char_boundary(end) {
        end -= 1;
    }
    let head = if start > 0 { "…" } else { "" };
    let tail = if end < plain.len() { "…" } else { "" };
    format!("{head}{}{tail}", &plain[start..end])
}

impl Store {
    /// The threads and tickets that hold every word of `query`, in order.
    ///
    /// A thread matches when its title and posts that are not `event`s hold
    /// every word, each in the title or in any post; every thread is
    /// searched: hidden channels', and those the owner is not subscribed to.
    /// A ticket, open or closed, matches on its id, title and body. None for
    /// no words.
    pub fn search_page(&self, query: &BoardQuery) -> Result<Vec<BoardHit>, StoreError> {
        let words = query.words;
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let per_word: Vec<[String; 2]> = (0..words.len())
            .map(|i| {
                let phrase = phrase(words, i);
                [format!("text : {phrase}"), format!("title : {phrase}")]
            })
            .collect();
        let (place, place_of, roles): (_, _, &[&str]) = match &query.place {
            None => (None, None, &[]),
            Some(BoardPlace::Work(slug)) => (Some("work"), Some(*slug), &[]),
            Some(BoardPlace::General(roles)) => (Some("general"), None, roles),
            Some(BoardPlace::Role(role)) => (Some("role"), Some(*role), &[]),
        };
        let before = query.before;
        let mut statement = self.conn.prepare(PAGE_SQL)?;
        let mut rows = statement.query(named_params! {
            ":words": json!(per_word).to_string(),
            ":topics": query.topics,
            ":tickets": query.tickets,
            ":from": query.from,
            ":place": place,
            ":place_of": place_of,
            ":roles": json!(roles).to_string(),
            ":title": all_of(words, Some("title")),
            ":all": all_of(words, None),
            ":before_title": before.map(|key| key.in_title),
            ":before_at": before.map(|key| key.last_at),
            ":before_ticket": before.map(|key| key.ticket),
            ":before_id": before.map(|key| key.id),
            ":limit": query.limit,
        })?;
        let mut hits = Vec::new();
        let mut tickets = Vec::new();
        while let Some(row) = rows.next()? {
            let (id, in_title, last_at) = (row.get(1)?, row.get(2)?, row.get(3)?);
            if row.get(0)? {
                tickets.push(id);
                hits.push(BoardHit::Ticket(TicketHit {
                    id,
                    title: String::new(),
                    state: String::new(),
                    in_title,
                    last_at,
                    line: None,
                }));
            } else {
                let posts: String = row.get(4)?;
                hits.push(BoardHit::Topic(TopicHit {
                    root: id,
                    in_title,
                    last_at,
                    posts: serde_json::from_str(&posts)?,
                    best: row.get(5)?,
                }));
            }
        }
        if !tickets.is_empty() {
            self.fill_tickets(&mut hits, &tickets, words)?;
        }
        Ok(hits)
    }

    /// Give the ticket hits, whose ids are `ids`, their titles, states and
    /// lines.
    fn fill_tickets(
        &self,
        hits: &mut [BoardHit],
        ids: &[i64],
        words: &[String],
    ) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.title, t.state,
                    snippet(board_text, 1, char(1), char(2), '…', ?2)
             FROM board_text JOIN tickets t ON t.id = board_text.rowid / 2
             WHERE board_text MATCH ?1
               AND board_text.rowid IN (SELECT value * 2 + 1 FROM json_each(?3))",
        )?;
        let rows = statement.query_map(
            params![all_of(words, None), SNIPPET_TOKENS, json!(ids).to_string()],
            |row| {
                let line: Option<String> = row.get(3)?;
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?, line)))
            },
        )?;
        let mut rows: HashMap<i64, (String, String, Option<String>)> =
            rows.collect::<Result<_, _>>()?;
        for hit in hits {
            let BoardHit::Ticket(hit) = hit else {
                continue;
            };
            let Some((title, state, line)) = rows.remove(&hit.id) else {
                continue;
            };
            (hit.title, hit.state) = (title, state);
            hit.line = line
                .map(|line| window(&line))
                .filter(|line| !hit.in_title && !line.trim().is_empty());
        }
        Ok(())
    }

    /// Every thread [`Store::search_page`] matches.
    #[cfg(test)]
    fn search_topics(
        &self,
        words: &[String],
        from: Option<&str>,
    ) -> Result<Vec<TopicHit>, StoreError> {
        let hits = self.search_page(&BoardQuery {
            words,
            topics: true,
            tickets: false,
            place: None,
            from,
            before: None,
            limit: -1,
        })?;
        Ok(hits
            .into_iter()
            .filter_map(|hit| match hit {
                BoardHit::Topic(hit) => Some(hit),
                BoardHit::Ticket(_) => None,
            })
            .collect())
    }

    /// Every ticket [`Store::search_page`] matches.
    #[cfg(test)]
    fn search_tickets(&self, words: &[String]) -> Result<Vec<TicketHit>, StoreError> {
        let hits = self.search_page(&BoardQuery {
            words,
            topics: false,
            tickets: true,
            place: None,
            from: None,
            before: None,
            limit: -1,
        })?;
        Ok(hits
            .into_iter()
            .filter_map(|hit| match hit {
                BoardHit::Ticket(hit) => Some(hit),
                BoardHit::Topic(_) => None,
            })
            .collect())
    }

    /// The words of post `post` around the first of `words` it holds;
    /// none when it holds none.
    pub fn match_line(&self, post: i64, words: &[String]) -> Result<Option<String>, StoreError> {
        if words.is_empty() {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT snippet(board_text, 1, char(1), char(2), '…', ?3) FROM board_text
                 WHERE board_text MATCH ?1 AND rowid = ?2",
                params![any_of(words, "text"), post * 2, SNIPPET_TOKENS],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|line| window(&line)))
    }

    /// Of `posts`, those that hold any of `words`, oldest first.
    pub fn matching_posts(&self, posts: &[i64], words: &[String]) -> Result<Vec<i64>, StoreError> {
        if words.is_empty() || posts.is_empty() {
            return Ok(Vec::new());
        }
        let wanted: HashSet<i64> = posts.iter().copied().collect();
        let mut statement = self.conn.prepare(
            "SELECT rowid / 2 FROM board_text WHERE board_text MATCH ?1 AND rowid % 2 = 0",
        )?;
        let found: BTreeSet<i64> = statement
            .query_map([any_of(words, "text")], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?
            .into_iter()
            .filter(|post| wanted.contains(post))
            .collect();
        Ok(found.into_iter().collect())
    }
}

#[cfg(test)]
#[path = "board_search/tests.rs"]
mod tests;
