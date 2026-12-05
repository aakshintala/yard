//! The topic reads of the console API: `GET /api/needs-you`,
//! `GET /api/topics` and `GET /api/topics/{id}`
//! (`docs/design/console-api.md`). The console shows only topics the owner
//! takes part in, as the board counts taking part.

use std::cmp::Reverse;

use serde_json::{Value, json};

use super::tickets::repo_name;
use crate::conductor::{Event, Facts, STOP_AT, Shape, place};
use crate::store::{
    Post, PostFilter, PostKind, QuestionBody, Store, StoreError, TicketState, Topic, Work, WorkKind,
};
use crate::types::{TicketId, Timestamp};

pub(super) const OWNER: &str = "owner";

/// Closed topics to a page of `GET /api/topics`.
pub const PAGE: usize = 20;

/// How far back `needs-you` reads alert posts.
const ALERT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// How long a role may owe a reply to a note before needs-you raises it.
const NOTE_WAIT_MS: i64 = 60 * 60 * 1000;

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

/// The owner's topics as needs-you shows them: each without its `event`
/// posts, which count in no reply, `last` or `last_at` there.
fn shown(topics: Vec<Topic>) -> Vec<Topic> {
    topics.into_iter().map(without_events).collect()
}

fn without_events(mut topic: Topic) -> Topic {
    topic.replies.retain(|post| post.kind != PostKind::Event);
    topic
}

/// The post that closed a closed topic: its last `closed` post or answer,
/// as nothing but an `event` follows a close.
fn closing(topic: &Topic) -> Option<&Post> {
    match topic.open {
        true => None,
        false => topic
            .replies
            .iter()
            .rev()
            .find(|post| matches!(post.kind, PostKind::Closed | PostKind::Answer)),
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
    alerts.extend(note_alerts(store, &open)?);
    alerts.sort_by_key(|alert| Reverse(alert["at"].as_i64()));
    Ok(json!({ "topics": topics, "alerts": alerts }))
}

/// Alert posts to the owner or `all` from the last 24 hours, but those that
/// are topic roots: those show as threads, so `nav.needs_you` counts each
/// once. An alert post has no state yet, so each is `open`.
fn alert_posts(store: &Store) -> Result<Vec<Value>, StoreError> {
    let since = Timestamp(store.now().0 - ALERT_WINDOW_MS);
    let posts = store.read_posts(&PostFilter {
        addressee: OWNER,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    })?;
    let mut alerts = Vec::new();
    for post in posts.iter().filter(|post| post.at >= since) {
        if !store.members(post.id)?.is_empty() {
            continue;
        }
        alerts.push(post);
    }
    Ok(alerts
        .into_iter()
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
        let rounds = place(Shape::from(&ticket), &Facts::fold(&events), None).rounds;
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

/// Note topics in which a role has owed the owner a reply for over an hour,
/// but those the owner muted: the owner owes in none of them.
fn note_alerts(store: &Store, open: &[Topic]) -> Result<Vec<Value>, StoreError> {
    let now = store.now();
    let mut alerts = Vec::new();
    for topic in open
        .iter()
        .filter(|topic| topic.root.kind == PostKind::Note)
    {
        let Some(owes) = topic.owes.as_deref() else {
            continue;
        };
        let since = last_at(topic);
        let waited = now.0 - since.0;
        // A topic for `all` owes no one a reply.
        if topic.owed_by(OWNER)
            || owes == "all"
            || waited <= NOTE_WAIT_MS
            || store.muted(topic.root.id, OWNER)?
        {
            continue;
        }
        alerts.push(json!({
            "at": since.0,
            "kind": "note",
            "state": "open",
            "text": format!("{owes} has not replied to your note for {} min.", waited / 60_000),
            "ticket": topic.root.ticket.map(|ticket| ticket.to_string()),
            "topic": topic.root.id,
        }));
    }
    Ok(alerts)
}

/// Posts to a page of `GET /api/direct/{role}`.
pub const DIRECT_PAGE: usize = 50;

/// How far back `sightings_7d` counts.
const SIGHTINGS_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Which topics a list holds by their state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Any,
}

/// A list query of `GET /api/topics`: `state`, `role`, `ticket`, `before`,
/// `work`, `general`, `needs` and `all`.
pub struct Query {
    pub state: State,
    pub role: Option<String>,
    /// `None` when given and not a ticket id: the list is empty.
    pub ticket: Option<Option<TicketId>>,
    pub before: Option<i64>,
    /// Every thread in that piece of work or stream, the owner a member or
    /// not.
    pub work: Option<String>,
    /// Threads with no piece of work that are not Direct.
    pub general: bool,
    /// Threads in which the owner owes.
    pub needs: bool,
    /// Every topic, the owner a member or not.
    pub all: bool,
}

impl Query {
    /// Read the query string; `None` for a bad `state` or `before`.
    pub fn parse(query: &str) -> Option<Query> {
        let mut parsed = Query {
            state: State::Open,
            role: None,
            ticket: None,
            before: None,
            work: None,
            general: false,
            needs: false,
            all: false,
        };
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            match name {
                "state" => {
                    parsed.state = match value {
                        "open" => State::Open,
                        "closed" => State::Closed,
                        "any" => State::Any,
                        _ => return None,
                    }
                }
                "role" => parsed.role = Some(value.to_string()),
                "ticket" => parsed.ticket = Some(value.parse().ok()),
                "before" => parsed.before = Some(value.parse().ok()?),
                "work" => parsed.work = Some(value.to_string()),
                "general" => parsed.general = value == "1",
                "needs" => parsed.needs = value == "1",
                "all" => parsed.all = value == "1",
                _ => {}
            }
        }
        Some(parsed)
    }
}

/// A topic as the thread reads see it: where it is placed, its key in a
/// stream, and whether the owner muted it. Its `topic` leaves out the
/// `event` posts, so no summary counts one; `one` and `direct` read the
/// whole topic for the posts they show.
struct Thread {
    topic: Topic,
    work: Option<Work>,
    key: Option<String>,
    muted: bool,
}

impl Thread {
    fn read(store: &Store, topic: Topic) -> Result<Thread, StoreError> {
        let root = topic.root.id;
        Ok(Thread {
            work: store.work_of(root)?,
            key: store.key_of(root)?,
            muted: store.muted(root, OWNER)?,
            topic: without_events(topic),
        })
    }

    fn member(&self, name: &str) -> bool {
        self.topic.members.iter().any(|member| member == name)
    }

    fn owed(&self) -> bool {
        self.topic.open && self.topic.owed_by(OWNER)
    }

    fn in_stream(&self) -> bool {
        self.work
            .as_ref()
            .is_some_and(|work| work.kind == WorkKind::Stream)
    }

    /// The owner's default lists: a topic the owner is a member of, and a
    /// stream's thread only while the owner owes in it.
    fn mine(&self) -> bool {
        self.member(OWNER) && (!self.in_stream() || self.owed())
    }

    /// Direct with `role`: no piece of work, and its members are the owner
    /// and that role only.
    fn direct_with(&self, role: &str) -> bool {
        self.work.is_none()
            && self.topic.members.len() == 2
            && self.member(OWNER)
            && self.member(role)
    }

    /// Direct with any of `roles`.
    fn direct(&self, roles: &[&str]) -> bool {
        roles.iter().any(|role| self.direct_with(role))
    }

    /// Counts in `nav` leave out a muted thread unless the owner owes in it.
    fn counted(&self) -> bool {
        !self.muted || self.owed()
    }

    fn last(&self) -> &Post {
        self.topic.replies.last().unwrap_or(&self.topic.root)
    }

    /// In a `nav` row's `unseen[]`: an open thread the owner is a member of
    /// and has not muted, whose newest post, `event` posts aside, is not the
    /// owner's. Whether the owner has read it is the page's to say.
    fn unseen(&self) -> bool {
        self.topic.open && self.member(OWNER) && !self.muted && self.last().sender != OWNER
    }
}

/// A `nav` row's `unseen[]`: `topic` and `last_id` of each of `held` that
/// [`Thread::unseen`] keeps, newest first and uncapped, so the page can mark
/// the row while any of them is unread on its device.
fn unseen<'a>(held: impl IntoIterator<Item = &'a Thread>) -> Vec<Value> {
    let mut kept: Vec<&Thread> = held.into_iter().filter(|thread| thread.unseen()).collect();
    kept.sort_by_key(|thread| Reverse(thread.last().id));
    kept.iter()
        .map(|thread| json!({ "topic": thread.topic.root.id, "last_id": thread.last().id }))
        .collect()
}

fn threads(store: &Store) -> Result<Vec<Thread>, StoreError> {
    store
        .all_topics()?
        .into_iter()
        .map(|topic| Thread::read(store, topic))
        .collect()
}

/// A post's question body, when it is a question.
fn question_of(post: &Post) -> Option<QuestionBody> {
    (post.kind == PostKind::Question).then(|| {
        QuestionBody::parse(&post.body).unwrap_or_else(|_| QuestionBody {
            topic: String::new(),
            keep_list: false,
            title: first_line(&post.body).to_string(),
            context: Vec::new(),
            options: Vec::new(),
            recommendation: String::new(),
        })
    })
}

fn question_json(question: &QuestionBody) -> Value {
    json!({
        "context": question.context,
        "options": question.options.iter().map(|option| json!({
            "key": option.key,
            "label": option.label,
            "recommended": option.recommended,
            "for": option.for_,
            "against": option.against,
        })).collect::<Vec<_>>(),
        "recommendation": question.recommendation,
    })
}

/// A post's text: a question's title, else its body.
fn text_of(post: &Post) -> String {
    match question_of(post) {
        Some(question) => question.title,
        None => post.body.clone(),
    }
}

/// A topic's title: its root question's title, or its root's first line.
fn title_of(topic: &Topic) -> String {
    match question_of(&topic.root) {
        Some(question) => question.title,
        None => first_line(&topic.root.body).to_string(),
    }
}

/// The thread summary: the shape of `GET /api/topics`.
fn thread_summary(store: &Store, thread: &Thread) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    let mut value = summary(store, topic)?;
    let last = thread.last();
    let closing = closing(topic);
    let owes: Vec<&str> = topic
        .owes
        .as_deref()
        .map_or_else(Vec::new, |owes| owes.split(',').collect());
    let since = store.now().0 - SIGHTINGS_MS;
    let sightings = match (thread.in_stream(), &thread.key) {
        (true, Some(_)) => {
            // Only a post written with the key is a sighting: a reply in the
            // thread is not.
            let posts = std::iter::once(&topic.root).chain(&topic.replies);
            let mut seen = 0;
            for post in posts.filter(|post| post.at.0 >= since) {
                if store.key_of(post.id)? == thread.key {
                    seen += 1;
                }
            }
            Some(seen)
        }
        _ => None,
    };
    let fields = json!({
        "last_at": last.at.0,
        "owes": owes,
        "replies": topic.replies.len(),
        "last": first_line(&text_of(last)),
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
        "muted": thread.muted,
        "work": thread.work.as_ref().map(|work| work.slug.clone()),
        "headline": last.headline,
        "members": topic.members,
        "sightings_7d": sightings,
        "last_id": last.id,
        "last_from": last.sender,
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(value)
}

/// `GET /api/topics`.
pub fn list(store: &Store, roles: &[&str], query: &Query) -> Result<Value, StoreError> {
    let keep = |thread: &Thread| {
        let topic = &thread.topic;
        // `work` and `all` combine: `all` widens which topics of the owner's
        // may show, and a stream's threads show in full under its own slug.
        let listed = match &query.work {
            Some(slug) => thread.work.as_ref().is_some_and(|work| {
                work.slug == *slug
                    && (query.all || work.kind == WorkKind::Stream || thread.member(OWNER))
            }),
            None => query.all || thread.mine(),
        };
        let state = match query.state {
            State::Open => topic.open,
            State::Closed => !topic.open,
            State::Any => true,
        };
        listed
            && state
            && (!query.general || (thread.work.is_none() && !thread.direct(roles)))
            && (!query.needs || thread.owed())
            && query.role.as_ref().is_none_or(|role| thread.member(role))
            && query
                .ticket
                .is_none_or(|ticket| ticket.is_some() && topic.root.ticket == ticket)
    };
    let mut listed: Vec<Thread> = threads(store)?.into_iter().filter(keep).collect();
    // The cursor of a page: the id of the post that closed a closed topic,
    // or of the newest post in a list of any state.
    let cursor = |thread: &Thread| match query.state {
        State::Closed => closing(&thread.topic).map_or(0, |post| post.id),
        _ => thread.last().id,
    };
    let next_before = match query.state {
        State::Open => {
            listed.sort_by_key(|thread| (thread.last().at, thread.topic.root.id));
            None
        }
        State::Closed | State::Any => {
            if let Some(before) = query.before {
                listed.retain(|thread| cursor(thread) < before);
            }
            listed.sort_by_key(|thread| Reverse(cursor(thread)));
            let more = listed.len() > PAGE;
            listed.truncate(PAGE);
            match more {
                true => listed.last().map(cursor),
                false => None,
            }
        }
    };
    let topics = listed
        .iter()
        .map(|thread| thread_summary(store, thread))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "topics": topics, "next_before": next_before }))
}

/// A post as a thread shows it. `answers` are the topic's answers, each
/// with the question it answers.
fn post_json(post: &Post, answers: &[(i64, i64)]) -> Value {
    let question = question_of(post);
    let answered = question.as_ref().and_then(|_| {
        answers
            .iter()
            .find(|(question, _)| *question == post.id)
            .map(|(_, answer)| *answer)
    });
    json!({
        "id": post.id,
        "at": post.at.0,
        "sender": post.sender,
        "kind": post.kind.word(),
        "text": text_of(post),
        "headline": post.headline,
        "tags": post.tags,
        "cc": post.cc,
        "reply_to": post.reply_to,
        "question": question.as_ref().map(question_json),
        "answered": answered,
        "to": question.as_ref().map(|_| post.addressee.clone()),
    })
}

/// Each answer in `topic` with the question it answers: the question inside
/// the topic its `reply_to` names, else the root.
fn answers(topic: &Topic) -> Vec<(i64, i64)> {
    topic
        .replies
        .iter()
        .filter(|post| post.kind == PostKind::Answer)
        .map(|answer| {
            let inner = topic
                .replies
                .iter()
                .find(|post| Some(post.id) == answer.reply_to && post.kind == PostKind::Question);
            (
                inner.map_or(topic.root.id, |question| question.id),
                answer.id,
            )
        })
        .collect()
}

/// `{id, title}` of the topic of root `root`.
fn pointer(store: &Store, root: i64) -> Result<Value, StoreError> {
    let topic = store.topic(root)?;
    Ok(json!({ "id": topic.root.id, "title": title_of(&topic) }))
}

/// `GET /api/topics/{id}`; `None` for a post in no topic. Any topic is
/// readable, the owner a member or not.
pub fn one(store: &Store, id: i64) -> Result<Option<Value>, StoreError> {
    let topic = match store.topic(id) {
        Ok(topic) => topic,
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let thread = Thread::read(store, topic.clone())?;
    let mut value = thread_summary(store, &thread)?;
    let answers = answers(&topic);
    let posts: Vec<Value> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .map(|post| post_json(post, &answers))
        .collect();
    let continues = match topic.root.reply_to.map(|id| store.topic(id)) {
        Some(Ok(from)) => Some(pointer(store, from.root.id)?),
        Some(Err(StoreError::NoPost(_) | StoreError::NotInTopic(_))) | None => None,
        Some(Err(error)) => return Err(error),
    };
    let continued_in = store
        .continued_in(topic.root.id)?
        .into_iter()
        .map(|root| pointer(store, root))
        .collect::<Result<Vec<_>, _>>()?;
    let fields = json!({
        "question": question_of(&topic.root).as_ref().map(question_json),
        "posts": posts,
        // Built by ticket 17; until then no summary is stored.
        "summary": null,
        "continues": continues,
        "continued_in": continued_in,
        // Until activations and live sessions are recorded, nobody reads.
        "reading": [],
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(Some(value))
}

/// `GET /api/direct/{role}`: the posts of every Direct thread with `role`,
/// oldest first, the newest page of 50 below `before`; `None` for a name
/// that is no configured role.
pub fn direct(
    store: &Store,
    roles: &[&str],
    role: &str,
    before: Option<i64>,
) -> Result<Option<Value>, StoreError> {
    if !roles.contains(&role) {
        return Ok(None);
    }
    let mut posts: Vec<Value> = Vec::new();
    let mut ids: Vec<i64> = Vec::new();
    for thread in threads(store)? {
        if !thread.direct_with(role) {
            continue;
        }
        let topic = &store.topic(thread.topic.root.id)?;
        let answers = answers(topic);
        let state = if topic.open { "open" } else { "closed" };
        for post in std::iter::once(&topic.root).chain(&topic.replies) {
            if before.is_some_and(|before| post.id >= before) {
                continue;
            }
            let mut value = post_json(post, &answers);
            value["topic"] = json!(topic.root.id);
            value["state"] = json!(state);
            ids.push(post.id);
            posts.push(value);
        }
    }
    let mut both: Vec<(i64, Value)> = ids.into_iter().zip(posts).collect();
    both.sort_by_key(|(id, _)| *id);
    let more = both.len() > DIRECT_PAGE;
    let page: Vec<(i64, Value)> = both.split_off(both.len().saturating_sub(DIRECT_PAGE));
    let next_before = match more {
        true => page.first().map(|(id, _)| *id),
        false => None,
    };
    let posts: Vec<Value> = page.into_iter().map(|(_, post)| post).collect();
    // roles.md R17 opens each role's standing topic with the owner; until
    // it lands no role has one, and the page keeps the old composer rule.
    Ok(Some(json!({
        "role": role,
        "standing": null,
        "posts": posts,
        "next_before": next_before,
    })))
}

/// Whether `works` holds the piece of work or stream of `thread`.
fn in_work(thread: &Thread, work: &Work) -> bool {
    thread.work.as_ref().is_some_and(|its| its.id == work.id)
}

/// `GET /api/nav`. `paused` is whether launching is paused.
pub fn nav(store: &Store, roles: &[&str], paused: bool) -> Result<Value, StoreError> {
    let all = threads(store)?;
    let open: Vec<&Thread> = all.iter().filter(|thread| thread.topic.open).collect();
    let needs_you = open.iter().filter(|thread| thread.owed()).count();
    let today = super::tickets::start_of_day(store.now());
    let merged_today = store
        .events_since(today)?
        .iter()
        .filter(|row| row.name == "merge.done")
        .count();
    let works: Vec<Value> = store
        .works()?
        .iter()
        .filter(|work| work.current)
        .map(|work| {
            let held: Vec<&&Thread> = open.iter().filter(|thread| in_work(thread, work)).collect();
            // Waiting: it holds open threads and each waits on the owner or
            // on nobody.
            let waiting = !held.is_empty()
                && held.iter().all(|thread| {
                    thread
                        .topic
                        .owes
                        .as_deref()
                        .is_none_or(|owes| owes.split(',').all(|name| name == OWNER))
                });
            json!({
                "slug": work.slug,
                "name": work.name,
                "kind": match work.kind { WorkKind::Work => "work", WorkKind::Stream => "stream" },
                "scope": work.scope,
                "keeper": work.keeper,
                "open": held.iter().filter(|thread| thread.counted()).count(),
                "needs_you": held.iter().filter(|thread| thread.owed()).count(),
                "waiting": waiting,
                "unseen": unseen(held.iter().map(|thread| **thread)),
            })
        })
        .collect();
    let general: Vec<&&Thread> = open
        .iter()
        .filter(|thread| thread.mine() && thread.work.is_none() && !thread.direct(roles))
        .collect();
    let direct: Vec<Value> = roles
        .iter()
        .map(|role| {
            let held: Vec<&Thread> = open
                .iter()
                .copied()
                .filter(|thread| thread.direct_with(role))
                .collect();
            let owed = held.iter().filter(|thread| thread.owed()).count();
            // Until activations and live sessions are recorded, nobody reads.
            json!({
                "role": role,
                "needs_you": owed,
                "reading": false,
                "unseen": unseen(held),
            })
        })
        .collect();
    let alert = open.iter().any(|thread| {
        thread.topic.root.kind == PostKind::Alert && thread.topic.root.sender == "yardd"
    });
    let state = if alert || !store.open_conditions()?.is_empty() {
        "trouble"
    } else if paused {
        "paused"
    } else {
        "running"
    };
    Ok(json!({
        "needs_you": needs_you,
        "merged_today": merged_today,
        "works": works,
        "general": {
            "open": general.iter().filter(|thread| thread.counted()).count(),
            "needs_you": general.iter().filter(|thread| thread.owed()).count(),
            "unseen": unseen(general.iter().map(|thread| **thread)),
        },
        "direct": direct,
        "system": { "state": state },
    }))
}
