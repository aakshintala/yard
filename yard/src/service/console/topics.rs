//! The topic reads of the console API: `GET /api/needs-you`,
//! `GET /api/topics` and `GET /api/topics/{id}`
//! (`docs/design/console-api.md`). The console shows only topics the owner
//! takes part in, as the board counts taking part.

use std::cmp::Reverse;

use serde_json::{Value, json};

use super::tickets::repo_name;
use crate::conductor::{Event, Facts, STOP_AT, place};
use crate::store::{PostFilter, PostKind, QuestionBody, Store, StoreError, TicketState, Topic};
use crate::types::{TicketId, Timestamp};

pub(super) const OWNER: &str = "owner";

/// Closed topics to a page of `GET /api/topics`.
pub const PAGE: usize = 20;

/// How far back `needs-you` reads alert posts.
const ALERT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// How long a role may owe a reply to a note before needs-you raises it.
const NOTE_WAIT_MS: i64 = 60 * 60 * 1000;

/// A list query: `state`, `role`, `ticket` and `before`.
pub struct Query {
    pub open: bool,
    pub role: Option<String>,
    /// `None` when given and not a ticket id: the list is empty.
    pub ticket: Option<Option<TicketId>>,
    pub before: Option<i64>,
}

impl Query {
    /// Read the query string; `None` for a bad `state` or `before`.
    pub fn parse(query: &str) -> Option<Query> {
        let mut parsed = Query {
            open: true,
            role: None,
            ticket: None,
            before: None,
        };
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            match name {
                "state" => {
                    parsed.open = match value {
                        "open" => true,
                        "closed" => false,
                        _ => return None,
                    }
                }
                "role" => parsed.role = Some(value.to_string()),
                "ticket" => parsed.ticket = Some(value.parse().ok()),
                "before" => parsed.before = Some(value.parse().ok()?),
                _ => {}
            }
        }
        Some(parsed)
    }
}

/// A question's body, or, for one written before bodies were checked, its
/// first line as the title and nothing else.
fn question(topic: &Topic) -> Option<QuestionBody> {
    let root = &topic.root;
    if root.kind != PostKind::Question {
        return None;
    }
    Some(
        QuestionBody::parse(&root.body).unwrap_or_else(|_| QuestionBody {
            topic: String::new(),
            keep_list: false,
            title: first_line(&root.body).to_string(),
            context: Vec::new(),
            options: Vec::new(),
            recommendation: String::new(),
        }),
    )
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// The owner wrote the root, is its addressee, or wrote in a topic for
/// `all`.
/// The owner's topics as the reads before ticket 15 show them: alert roots
/// left out (they show in `alerts[]`), and each topic without its `event`
/// posts, which count in no reply, `last` or `last_at`.
fn shown(topics: Vec<Topic>) -> Vec<Topic> {
    topics
        .into_iter()
        .filter(|topic| topic.root.kind != PostKind::Alert)
        .map(without_events)
        .collect()
}

fn without_events(mut topic: Topic) -> Topic {
    topic.replies.retain(|post| post.kind != PostKind::Event);
    topic
}

fn with_owner(topic: &Topic) -> bool {
    topic.members.iter().any(|member| member == OWNER)
}

/// The post that closed a closed topic: the last one, as nothing follows a
/// close.
fn closing(topic: &Topic) -> Option<&crate::store::Post> {
    match topic.open {
        true => None,
        false => topic.replies.last(),
    }
}

fn last_at(topic: &Topic) -> Timestamp {
    topic.replies.last().unwrap_or(&topic.root).at
}

/// The topic summary: the shape needs-you and the lists share.
fn summary(store: &Store, topic: &Topic) -> Result<Value, StoreError> {
    let root = &topic.root;
    let question = question(topic);
    let label = match (&question, root.ticket) {
        (Some(question), _) if !question.topic.is_empty() => question.topic.clone(),
        (_, Some(ticket)) => repo_name(&store.ticket(ticket)?.repo).to_string(),
        (Some(_), None) => "question".to_string(),
        (None, None) => "note".to_string(),
    };
    let title = match &question {
        Some(question) => question.title.clone(),
        None => first_line(&root.body).to_string(),
    };
    let last = match topic.replies.last() {
        Some(post) => first_line(&post.body).to_string(),
        None => title.clone(),
    };
    let closing = closing(topic);
    Ok(json!({
        "id": root.id,
        "kind": root.kind.word(),
        "at": root.at.0,
        "last_at": last_at(topic).0,
        "from": root.sender,
        "to": root.addressee,
        "ticket": root.ticket.map(|ticket| ticket.to_string()),
        "label": label,
        "keep_list": question.as_ref().is_some_and(|question| question.keep_list),
        "title": title,
        "state": if topic.open { "open" } else { "closed" },
        "owes": topic.owes,
        "replies": topic.replies.len(),
        "last": last,
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
    }))
}

/// `GET /api/needs-you`.
pub fn needs_you(store: &Store) -> Result<Value, StoreError> {
    let open = shown(store.open_topics(OWNER)?);
    let mut owed: Vec<&Topic> = open.iter().filter(|topic| topic.owed_by(OWNER)).collect();
    owed.sort_by_key(|topic| (last_at(topic), topic.root.id));
    let topics = owed
        .into_iter()
        .map(|topic| summary(store, topic))
        .collect::<Result<Vec<_>, _>>()?;
    let mut alerts = alert_posts(store)?;
    alerts.extend(round_alerts(store)?);
    alerts.extend(note_alerts(store, &open));
    alerts.sort_by_key(|alert| Reverse(alert["at"].as_i64()));
    Ok(json!({ "topics": topics, "alerts": alerts }))
}

/// Alert posts to the owner or `all` from the last 24 hours. An alert post
/// has no state yet, so each is `open`.
fn alert_posts(store: &Store) -> Result<Vec<Value>, StoreError> {
    let since = Timestamp(store.now().0 - ALERT_WINDOW_MS);
    let posts = store.read_posts(&PostFilter {
        addressee: OWNER,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    })?;
    Ok(posts
        .iter()
        .filter(|post| post.at >= since)
        .map(|post| {
            json!({
                "at": post.at.0,
                "kind": "alert",
                "state": "open",
                "text": first_line(&post.body),
                "ticket": post.ticket.map(|ticket| ticket.to_string()),
                "topic": null,
            })
        })
        .collect())
}

/// An open ticket whose next round is round 4 or later: the round `place`
/// says is starting, as the conductor counts it, so a ticket stopped before
/// its round shows too.
fn round_alerts(store: &Store) -> Result<Vec<Value>, StoreError> {
    let mut alerts = Vec::new();
    for ticket in store.list_tickets()? {
        if ticket.state == TicketState::Closed {
            continue;
        }
        let rows = store.events(ticket.id)?;
        let events: Vec<Event> = rows
            .iter()
            .map(|row| {
                Event::from_row(row).unwrap_or_else(|_| Event::Other {
                    name: row.name.clone(),
                    payload: row.payload.clone(),
                })
            })
            .collect();
        let rounds = place(ticket.kind, &Facts::fold(&events), None).rounds;
        let Some(last) = rows.last() else { continue };
        if !rounds.alert {
            continue;
        }
        let round = rounds.round;
        let text = match rounds.stop {
            true => format!(
                "{} is stopped before review round {round} until a role acknowledges.",
                ticket.id
            ),
            false if round < STOP_AT => format!(
                "{} is starting review round {round}; round {STOP_AT} waits for a role to acknowledge.",
                ticket.id
            ),
            false => format!("{} is starting review round {round}.", ticket.id),
        };
        alerts.push(json!({
            "at": last.at.0,
            "kind": "alert",
            "state": "open",
            "text": text,
            "ticket": ticket.id.to_string(),
            "topic": null,
        }));
    }
    Ok(alerts)
}

/// Note topics in which a role has owed the owner a reply for over an hour.
fn note_alerts(store: &Store, open: &[Topic]) -> Vec<Value> {
    let now = store.now();
    open.iter()
        .filter(|topic| topic.root.kind == PostKind::Note)
        .filter_map(|topic| {
            let owes = topic.owes.as_deref()?;
            let since = last_at(topic);
            let waited = now.0 - since.0;
            // A topic for `all` owes no one a reply.
            if topic.owed_by(OWNER) || owes == "all" || waited <= NOTE_WAIT_MS {
                return None;
            }
            Some(json!({
                "at": since.0,
                "kind": "note",
                "state": "open",
                "text": format!("{owes} has not replied to your note for {} min.", waited / 60_000),
                "ticket": topic.root.ticket.map(|ticket| ticket.to_string()),
                "topic": topic.root.id,
            }))
        })
        .collect()
}

/// `GET /api/topics`.
pub fn list(store: &Store, query: &Query) -> Result<Value, StoreError> {
    let keep = |topic: &Topic| {
        with_owner(topic)
            && query.role.as_ref().is_none_or(|role| {
                topic
                    .others(OWNER)
                    .split(',')
                    .any(|name| name == role.as_str())
            })
            && query
                .ticket
                .is_none_or(|ticket| ticket.is_some() && topic.root.ticket == ticket)
    };
    let (topics, next_before) = match query.open {
        true => {
            let mut topics: Vec<Topic> = shown(store.open_topics(OWNER)?);
            topics.retain(keep);
            topics.sort_by_key(|topic| (last_at(topic), topic.root.id));
            (topics, None)
        }
        false => {
            // debt: every closed topic is read to page the archive; read a
            // page in SQL once the board holds thousands of topics.
            let mut topics: Vec<Topic> = shown(store.closed_topics(OWNER)?);
            topics.retain(|topic| {
                keep(topic)
                    && query
                        .before
                        .is_none_or(|before| closing(topic).is_some_and(|post| post.id < before))
            });
            topics.sort_by_key(|topic| Reverse(closing(topic).map(|post| post.id)));
            let more = topics.len() > PAGE;
            topics.truncate(PAGE);
            let next = match more {
                true => topics.last().and_then(closing).map(|post| post.id),
                false => None,
            };
            (topics, next)
        }
    };
    let topics = topics
        .iter()
        .map(|topic| summary(store, topic))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "topics": topics, "next_before": next_before }))
}

/// `GET /api/topics/{id}`; `None` for a post in no topic, or a topic the
/// owner takes no part in.
pub fn one(store: &Store, id: i64) -> Result<Option<Value>, StoreError> {
    let topic = match store.topic(id) {
        Ok(topic) => without_events(topic),
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !with_owner(&topic) {
        return Ok(None);
    }
    let mut value = summary(store, &topic)?;
    let question = question(&topic);
    let posts: Vec<Value> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .map(|post| {
            let text = match (&question, post.id == topic.root.id) {
                (Some(question), true) => question.title.clone(),
                _ => post.body.clone(),
            };
            json!({
                "id": post.id,
                "at": post.at.0,
                "sender": post.sender,
                "kind": post.kind.word(),
                "text": text,
            })
        })
        .collect();
    let fields = json!({
        "live_session": false,
        "question": question.map(|question| json!({
            "context": question.context,
            "options": question.options.iter().map(|option| json!({
                "key": option.key,
                "label": option.label,
                "recommended": option.recommended,
                "for": option.for_,
                "against": option.against,
            })).collect::<Vec<_>>(),
            "recommendation": question.recommendation,
        })),
        "posts": posts,
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(Some(value))
}
