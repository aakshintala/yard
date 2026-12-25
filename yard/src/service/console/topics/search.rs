//! `GET /api/search` and the `q` of `GET /api/topics/{id}` (console-api.md,
//! Search): the query's parameters, the `topic` and `ticket` results, their
//! order and the `before` cursor. The index and its matching are the
//! store's (`store/board_search.rs`). Edit for what a search answer holds
//! or how it is narrowed and paged.

use std::cmp::Reverse;

use serde_json::{Value, json};

use super::{Thread, cut, standup};
use crate::service::console::files::percent_decode;
use crate::store::{
    BoardHit, BoardKey, BoardPlace, BoardQuery, OWNER, Store, StoreError, TicketHit, TopicHit,
    board_words,
};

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

/// A result's place in the order as the cursor writes it
/// ([`BoardQuery`] has the order).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    untitled: bool,
    last_at: Reverse<i64>,
    ticket: bool,
    id: Reverse<i64>,
}

impl Key {
    fn of(hit: &BoardHit) -> Key {
        let (in_title, last_at, ticket, id) = match hit {
            BoardHit::Topic(hit) => (hit.in_title, hit.last_at, false, hit.root),
            BoardHit::Ticket(hit) => (hit.in_title, hit.last_at, true, hit.id),
        };
        Key {
            untitled: !in_title,
            last_at: Reverse(last_at),
            ticket,
            id: Reverse(id),
        }
    }

    fn after(self) -> BoardKey {
        BoardKey {
            in_title: !self.untitled,
            last_at: self.last_at.0,
            ticket: self.ticket,
            id: self.id.0,
        }
    }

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
    let mut hits = store.search_page(&BoardQuery {
        words: &search.words,
        topics: search.topics,
        tickets: search.tickets,
        place: search.place.as_ref().map(|place| match place {
            In::Work(slug) => BoardPlace::Work(slug),
            In::General => BoardPlace::General(roles),
            In::Role(role) => BoardPlace::Role(role),
        }),
        from: search.from.as_deref(),
        before: search.before.map(Key::after),
        // One more than the page says whether another follows.
        limit: PAGE as i64 + 1,
    })?;
    let next_before = (hits.len() > PAGE).then(|| Key::of(&hits[PAGE - 1]).cursor());
    // Only the page's threads are loaded.
    hits.truncate(PAGE);
    let results = hits
        .into_iter()
        .map(|hit| match hit {
            BoardHit::Topic(hit) => {
                let thread = Thread::read(store, super::dm::thread_of(store, hit.root)?)?;
                topic_json(store, roles, &thread, &hit, &search.words)
            }
            BoardHit::Ticket(hit) => Ok(ticket_json(&hit)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Ok(
        json!({ "results": results, "next_before": next_before }),
    ))
}

fn topic_json(
    store: &Store,
    roles: &[&str],
    thread: &Thread,
    hit: &TopicHit,
    words: &[String],
) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    // A role's Direct conversation itself is titled with the role's id, which
    // the app shows by its display name; `line` holds a title a rename
    // stored (t-1947).
    let conversation = thread.standing.as_ref().filter(|_| !thread.inside);
    let title = conversation.cloned().unwrap_or_else(|| topic.shown_title());
    // A standing topic is Direct with its role whatever else it is (t-1257).
    let place = match (thread.standing.as_ref(), &thread.work) {
        _ if conversation.is_some() => {
            json!({"kind": "direct", "name": "Direct", "slug": null, "hidden": false})
        }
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
        .unwrap_or(topic.shown_root());
    // A standing topic's root is `yardd`'s note: it reads as the title,
    // matched or not (t-1257).
    let text = match hit.best {
        _ if thread.hides(best) => topic.shown_title(),
        Some(id) if id == best.id => store
            .match_line(id, words)?
            .unwrap_or_else(|| thread.line_of(best)),
        _ => thread.line_of(best),
    };
    // A stand-up reads here as its entry does everywhere (D-1512-1).
    let (best, text) = match thread.standup {
        Some(state) => {
            let (shown, line) = standup::line(state, topic);
            (shown.unwrap_or(topic.shown_root()), line)
        }
        None => (best, text),
    };
    let (text, _) = cut(&text, LINE_MAX);
    Ok(json!({
        "kind": "topic",
        "id": topic.root.id,
        "title": title,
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
