//! `GET /api/search` and the `q` of `GET /api/topics/{id}` (console-api.md,
//! Search): the query's parameters, the `topic` and `ticket` results, their
//! order and the `before` cursor. The index and its matching are the
//! store's (`store/board_search.rs`). Edit for what a search answer holds
//! or how it is narrowed and paged.

use std::cmp::Reverse;

use serde_json::{Value, json};

use super::{Thread, cut};
use crate::service::console::files::percent_decode;
use crate::store::{OWNER, PostKind, Store, StoreError, TicketHit, TopicHit, board_words};

/// Results to a page.
const PAGE: usize = 20;

/// The fewest and most bytes of a query, after trimming.
const QUERY_MIN: usize = 2;
const QUERY_MAX: usize = 200;

/// A result line's most bytes.
const LINE_MAX: usize = 140;

/// Where `in` narrows threads to.
enum In {
    Work(String),
    General,
    Role(String),
}

/// A search's parameters, read from the query string.
struct Search {
    words: Vec<String>,
    topics: bool,
    tickets: bool,
    place: Option<In>,
    from: Option<String>,
    before: Option<Key>,
}

/// A result's place in the order: title matches first, then latest
/// activity, newest first; a thread before a ticket, then the larger id
/// first. Results sort by it ascending.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    untitled: bool,
    last_at: Reverse<i64>,
    ticket: bool,
    id: Reverse<i64>,
}

impl Key {
    fn cursor(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            u8::from(self.untitled),
            self.last_at.0,
            u8::from(self.ticket),
            self.id.0
        )
    }

    fn parse(text: &str) -> Option<Key> {
        let mut parts = text.split(':');
        let flag = |part: Option<&str>| match part? {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        let untitled = flag(parts.next())?;
        let last_at = parts.next()?.parse().ok()?;
        let ticket = flag(parts.next())?;
        let id = parts.next()?.parse().ok()?;
        match parts.next() {
            Some(_) => None,
            None => Some(Key {
                untitled,
                last_at: Reverse(last_at),
                ticket,
                id: Reverse(id),
            }),
        }
    }
}

/// A query string's value, `+` a space and `%XX` a byte; `None` when it is
/// not UTF-8.
fn decoded(value: &str) -> Option<String> {
    percent_decode(&value.replace('+', " "))
}

/// The words of `q`, fewer than [`QUERY_MIN`] bytes being none; `Err` past
/// [`QUERY_MAX`] bytes.
fn words_of(q: &str) -> Result<Vec<String>, ()> {
    let q = q.trim();
    if q.len() > QUERY_MAX {
        return Err(());
    }
    match q.len() < QUERY_MIN {
        true => Ok(Vec::new()),
        false => Ok(board_words(q)),
    }
}

/// The words of a read's `q` parameter; none without one or past the
/// bounds.
pub fn words_in(query: &str) -> Vec<String> {
    query
        .split('&')
        .filter_map(|pair| pair.strip_prefix("q="))
        .next()
        .and_then(decoded)
        .and_then(|q| words_of(&q).ok())
        .unwrap_or_default()
}

/// Read the query string; `Err` names the parameter it does not know.
fn parse(
    store: &Store,
    roles: &[&str],
    query: &str,
) -> Result<Result<Search, &'static str>, StoreError> {
    let mut search = Search {
        words: Vec::new(),
        topics: true,
        tickets: true,
        place: None,
        from: None,
        before: None,
    };
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let Some(value) = decoded(value) else {
            return Ok(Err(name_of(name)));
        };
        match name {
            "q" => match words_of(&value) {
                Ok(words) => search.words = words,
                Err(()) => return Ok(Err("q")),
            },
            "kind" => match value.as_str() {
                "topic" => search.tickets = false,
                "ticket" => search.topics = false,
                _ => return Ok(Err("kind")),
            },
            "in" => {
                search.place = Some(if value == "general" {
                    In::General
                } else if let Some(role) = value.strip_prefix("role:") {
                    if !roles.contains(&role) {
                        return Ok(Err("in"));
                    }
                    In::Role(role.to_string())
                } else {
                    match store.work(&value) {
                        Ok(work) => In::Work(work.slug),
                        Err(StoreError::Board(_)) => return Ok(Err("in")),
                        Err(error) => return Err(error),
                    }
                })
            }
            "from" => {
                if value != OWNER && !roles.contains(&value.as_str()) {
                    return Ok(Err("from"));
                }
                search.from = Some(value);
            }
            "before" => match Key::parse(&value) {
                Some(key) => search.before = Some(key),
                None => return Ok(Err("before")),
            },
            _ => {}
        }
    }
    // In and From describe posts: with either, tickets are left out.
    if search.place.is_some() || search.from.is_some() {
        search.tickets = false;
    }
    Ok(Ok(search))
}

/// A parameter's name as a 400 gives it.
fn name_of(name: &str) -> &'static str {
    match name {
        "q" => "q",
        "kind" => "kind",
        "in" => "in",
        "from" => "from",
        "before" => "before",
        _ => "query",
    }
}

/// `GET /api/search`; `Err` names a parameter whose value it does not know.
pub fn answer(
    store: &Store,
    roles: &[&str],
    query: &str,
) -> Result<Result<Value, &'static str>, StoreError> {
    let search = match parse(store, roles, query)? {
        Ok(search) => search,
        Err(name) => return Ok(Err(name)),
    };
    let mut found: Vec<(Key, Found)> = Vec::new();
    if search.topics {
        for hit in store.search_topics(&search.words, search.from.as_deref())? {
            let thread = Thread::read(store, super::dm::thread_of(store, hit.root)?)?;
            // A permission request's thread is shown nowhere (D-1184-1).
            if thread.topic.root.kind == PostKind::Permission {
                continue;
            }
            if search
                .place
                .as_ref()
                .is_some_and(|place| !placed(&thread, roles, place))
            {
                continue;
            }
            let key = Key {
                untitled: !hit.in_title,
                last_at: Reverse(hit.last_at),
                ticket: false,
                id: Reverse(hit.root),
            };
            found.push((key, Found::Topic(Box::new(thread), hit)));
        }
    }
    if search.tickets {
        for hit in store.search_tickets(&search.words)? {
            let key = Key {
                untitled: !hit.in_title,
                last_at: Reverse(hit.last_at),
                ticket: true,
                id: Reverse(hit.id),
            };
            found.push((key, Found::Ticket(hit)));
        }
    }
    found.sort_by_key(|(key, _)| *key);
    if let Some(before) = search.before {
        found.retain(|(key, _)| *key > before);
    }
    let next_before = (found.len() > PAGE).then(|| found[PAGE - 1].0.cursor());
    found.truncate(PAGE);
    let results = found
        .into_iter()
        .map(|(_, found)| match found {
            Found::Topic(thread, hit) => topic_json(store, roles, &thread, &hit, &search.words),
            Found::Ticket(hit) => Ok(ticket_json(&hit)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Ok(
        json!({ "results": results, "next_before": next_before }),
    ))
}

enum Found {
    Topic(Box<Thread>, TopicHit),
    Ticket(TicketHit),
}

/// The thread is where `place` says.
fn placed(thread: &Thread, roles: &[&str], place: &In) -> bool {
    match place {
        In::Work(slug) => thread.work.as_ref().is_some_and(|work| &work.slug == slug),
        In::General => thread.work.is_none() && thread.direct_role(roles).is_none(),
        In::Role(role) => thread.direct_with(role),
    }
}

fn topic_json(
    store: &Store,
    roles: &[&str],
    thread: &Thread,
    hit: &TopicHit,
    words: &[String],
) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    // A standing topic is Direct with its role whatever else it is (t-1257).
    let place = match (thread.standing.as_ref(), &thread.work) {
        (None, Some(work)) => json!({
            "kind": "work", "name": work.name, "slug": work.slug, "hidden": work.hidden,
        }),
        _ => match thread.direct_role(roles) {
            Some(role) => json!({"kind": "role", "name": role, "slug": null, "hidden": false}),
            None => json!({"kind": "general", "name": "General", "slug": null, "hidden": false}),
        },
    };
    // The best matching post, or the root when only the title matched.
    let best = hit
        .best
        .and_then(|id| topic.replies.iter().find(|post| post.id == id))
        .unwrap_or(&topic.root);
    // A standing topic's root is `yardd`'s note: it reads as the title,
    // matched or not (t-1257).
    let text = match hit.best {
        _ if thread.hides(best) => topic.title(),
        Some(id) if id == best.id => store
            .match_line(id, words)?
            .unwrap_or_else(|| thread.line_of(best)),
        _ => thread.line_of(best),
    };
    let (text, _) = cut(&text, LINE_MAX);
    Ok(json!({
        "kind": "topic",
        "id": topic.root.id,
        "title": topic.title(),
        "place": place,
        "matches": hit.posts.len(),
        "line": {"post": best.id, "sender": best.sender, "text": text, "at": best.at.0},
        "last_at": hit.last_at,
        "in_title": hit.in_title,
    }))
}

fn ticket_json(hit: &TicketHit) -> Value {
    json!({
        "kind": "ticket",
        "id": format!("t-{}", hit.id),
        "title": hit.title,
        "state": hit.state,
        "line": hit.line,
        "last_at": hit.last_at,
        "in_title": hit.in_title,
    })
}

/// `GET /api/topics/{id}?q=`: `value`, the thread's read, with
/// `"matches"`: its posts holding a word of the query, oldest first; none
/// for a query under 2 bytes.
pub fn with_matches(
    store: &Store,
    mut value: Value,
    words: &[String],
) -> Result<Value, StoreError> {
    let ids: Vec<i64> = value["posts"]
        .as_array()
        .map(|posts| {
            posts
                .iter()
                .filter_map(|post| post["id"].as_i64())
                .collect()
        })
        .unwrap_or_default();
    let matches = match words.is_empty() {
        true => Vec::new(),
        false => store.matching_posts(&ids, words)?,
    };
    value["matches"] = json!(matches);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_reads_back() {
        let key = Key {
            untitled: true,
            last_at: Reverse(1_796_205_600_000),
            ticket: false,
            id: Reverse(30),
        };
        assert!(Key::parse(&key.cursor()) == Some(key));
        assert!(Key::parse("1:2:3").is_none());
        assert!(Key::parse("2:1:0:4").is_none());
        assert!(Key::parse("0:x:0:4").is_none());
    }

    #[test]
    fn a_query_is_decoded_and_bounded() {
        assert_eq!(words_in("q=merge+qu%C3%A9ue"), vec!["merge", "quéue"]);
        assert!(words_in("q=a").is_empty());
        assert!(words_in("q=%22%2A%28%29").is_empty());
        assert!(words_of(&"x".repeat(201)).is_err());
    }
}
