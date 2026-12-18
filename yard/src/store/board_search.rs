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

use rusqlite::{OptionalExtension, params};

use super::posts::thread_tops;
use super::{PostKind, Store, StoreError};

/// A standing topic's posts and the threads they are in.
struct Standing {
    tops: HashMap<i64, i64>,
    replies: Vec<super::Post>,
}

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
    /// The threads whose title and posts that are not `event`s hold every
    /// one of `words`, each word in the title or in any post. With `from`,
    /// only the posts `from` wrote are searched, and not the title. Every
    /// thread is searched: hidden channels', and those the owner is not
    /// subscribed to. Unordered; none for no words.
    pub fn search_topics(
        &self,
        words: &[String],
        from: Option<&str>,
    ) -> Result<Vec<TopicHit>, StoreError> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        // Per word: the threads it is in, and each post holding it.
        let mut threads: Option<HashSet<i64>> = None;
        let mut posts: HashMap<i64, HashMap<i64, usize>> = HashMap::new();
        let mut titled: Option<HashSet<i64>> = None;
        let mut standings: HashMap<i64, Option<Standing>> = HashMap::new();
        for i in 0..words.len() {
            let mut found = HashSet::new();
            let mut statement = self.conn.prepare(
                "SELECT p.id, coalesce(p.topic, p.id), p.sender, p.topic
                 FROM board_text JOIN posts p ON p.id = board_text.rowid / 2
                 WHERE board_text MATCH ?1 AND board_text.rowid % 2 = 0",
            )?;
            let rows = statement.query_map([format!("text : {}", phrase(words, i))], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })?;
            let rows: Vec<_> = rows.collect::<Result<_, _>>()?;
            for (post, thread, sender, stored) in rows {
                // A post of a standing topic is in the message thread its
                // `reply_to` reaches, as the Direct read has it.
                let thread = match stored {
                    Some(standing) => self.standing_thread(&mut standings, standing, post)?,
                    None => thread,
                };
                if from.is_some_and(|from| from != sender) {
                    continue;
                }
                found.insert(thread);
                *posts.entry(thread).or_default().entry(post).or_default() += 1;
            }
            // A title belongs to the root's row; a reply's title column is
            // never its thread's title, and is dropped with the non-roots.
            let mut statement = self.conn.prepare(
                "SELECT rowid / 2 FROM board_text WHERE board_text MATCH ?1 AND rowid % 2 = 0",
            )?;
            let in_titles: HashSet<i64> = statement
                .query_map([format!("title : {}", phrase(words, i))], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let in_titles = if from.is_none() {
                found.extend(&in_titles);
                in_titles
            } else {
                HashSet::new()
            };
            titled = Some(match titled {
                None => in_titles,
                Some(before) => before.intersection(&in_titles).copied().collect(),
            });
            threads = Some(match threads {
                None => found,
                Some(before) => before.intersection(&found).copied().collect(),
            });
        }
        let titled = titled.unwrap_or_default();
        let mut hits = Vec::new();
        let mut roots: Vec<i64> = threads.unwrap_or_default().into_iter().collect();
        roots.sort_unstable();
        for root in roots {
            let last_at = self.thread_last_at(&mut standings, root)?;
            let Some(last_at) = last_at else { continue };
            let held = posts.remove(&root).unwrap_or_default();
            let best = held
                .iter()
                .max_by_key(|(post, count)| (**count, **post))
                .map(|(post, _)| *post);
            let posts: BTreeSet<i64> = held.into_keys().collect();
            hits.push(TopicHit {
                root,
                in_title: titled.contains(&root),
                last_at,
                posts: posts.into_iter().collect(),
                best,
            });
        }
        Ok(hits)
    }

    /// The thread of post `post`, which is in the stored topic `standing`:
    /// the top-level message it is in when `standing` is a standing topic,
    /// else `standing`.
    fn standing_thread(
        &self,
        standings: &mut HashMap<i64, Option<Standing>>,
        standing: i64,
        post: i64,
    ) -> Result<i64, StoreError> {
        Ok(match self.standing_of(standings, standing)? {
            Some(held) => held.tops.get(&post).copied().unwrap_or(post),
            None => standing,
        })
    }

    fn standing_of<'a>(
        &self,
        standings: &'a mut HashMap<i64, Option<Standing>>,
        standing: i64,
    ) -> Result<Option<&'a Standing>, StoreError> {
        if let std::collections::hash_map::Entry::Vacant(slot) = standings.entry(standing) {
            let held = match self.is_standing_topic(standing)? {
                true => {
                    let replies = self.topic_replies(standing)?;
                    Some(Standing {
                        tops: thread_tops(standing, &replies),
                        replies,
                    })
                }
                false => None,
            };
            slot.insert(held);
        }
        Ok(standings[&standing].as_ref())
    }

    /// The time of the latest post that is not an `event` of thread `root`
    /// (a topic's root, or a top-level message of a standing topic); none
    /// when `root` is neither.
    fn thread_last_at(
        &self,
        standings: &mut HashMap<i64, Option<Standing>>,
        root: i64,
    ) -> Result<Option<i64>, StoreError> {
        let last_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT (SELECT max(at) FROM posts
                         WHERE (id = r.id OR topic = r.id) AND kind NOT IN ('event', 'closed'))
                 FROM posts r
                 WHERE r.id = ?1 AND r.topic IS NULL
                   AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = r.id)",
                [root],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if last_at.is_some() {
            return Ok(last_at);
        }
        let stored: Option<i64> = self
            .conn
            .query_row("SELECT topic FROM posts WHERE id = ?1", [root], |row| {
                row.get(0)
            })
            .optional()?
            .flatten();
        let Some(standing) = stored else {
            return Ok(None);
        };
        let Some(held) = self.standing_of(standings, standing)? else {
            return Ok(None);
        };
        if held.tops.contains_key(&root) {
            return Ok(None);
        }
        Ok(held
            .replies
            .iter()
            .filter(|post| {
                (post.id == root || held.tops.get(&post.id) == Some(&root))
                    && post.kind != PostKind::Event
            })
            .map(|post| post.at.0)
            .max())
    }

    /// The tickets whose id, title and body hold every one of `words`,
    /// open or closed. Unordered; none for no words.
    pub fn search_tickets(&self, words: &[String]) -> Result<Vec<TicketHit>, StoreError> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.title, t.state,
                    coalesce((SELECT max(at) FROM events WHERE ticket_id = t.id), t.created_at),
                    snippet(board_text, 1, char(1), char(2), '…', ?2)
             FROM board_text JOIN tickets t ON t.id = board_text.rowid / 2
             WHERE board_text MATCH ?1 AND board_text.rowid % 2 = 1",
        )?;
        let rows = statement.query_map(params![all_of(words, None), SNIPPET_TOKENS], |row| {
            Ok(TicketHit {
                id: row.get(0)?,
                title: row.get(1)?,
                state: row.get(2)?,
                in_title: false,
                last_at: row.get(3)?,
                line: row.get::<_, Option<String>>(4)?.map(|line| window(&line)),
            })
        })?;
        let mut hits: Vec<TicketHit> = rows.collect::<Result<_, _>>()?;
        let in_title = all_of(words, Some("title"));
        for hit in &mut hits {
            hit.in_title = self
                .conn
                .query_row(
                    "SELECT 1 FROM board_text WHERE board_text MATCH ?1 AND rowid = ?2",
                    params![in_title, hit.id * 2 + 1],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if hit.in_title
                || hit
                    .line
                    .as_deref()
                    .is_some_and(|line| line.trim().is_empty())
            {
                hit.line = None;
            }
        }
        Ok(hits)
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
