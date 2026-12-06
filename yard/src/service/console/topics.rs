//! The topic reads of the console API: `GET /api/needs-you`,
//! `GET /api/topics` and `GET /api/topics/{id}`
//! (`docs/design/console-api.md`). The console shows only topics the owner
//! takes part in, as the board counts taking part.

use std::cmp::Reverse;
use std::collections::BTreeMap;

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
    let title = topic.title();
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
    let all = store.open_topics(OWNER)?;
    // The sender of the oldest post the owner still owes for: the one that
    // has waited longest; `yardd` for its own alert. Read before the events
    // are left out, as the last reopen is an event and settles what it
    // follows.
    let asked_by: BTreeMap<i64, Option<String>> = all
        .iter()
        .filter(|topic| topic.owed_by(OWNER))
        .map(|topic| {
            (
                topic.root.id,
                topic.owed_since(OWNER).map(|post| post.sender.clone()),
            )
        })
        .collect();
    let open = shown(all);
    let mut owed: Vec<&Topic> = open.iter().filter(|topic| topic.owed_by(OWNER)).collect();
    owed.sort_by_key(|topic| (last_at(topic), topic.root.id));
    let topics = owed
        .into_iter()
        .map(|topic| {
            let mut value = summary(store, topic)?;
            value["asked_by"] = json!(asked_by.get(&topic.root.id));
            Ok(value)
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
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

/// Threads to a page in started order: `order=started`, and Direct.
pub const STARTED_PAGE: usize = 30;

/// The bytes of a root's text a row carries.
const ROOT_TEXT_MAX: usize = 600;

/// The roles a row names as having replied.
const REPLIERS_MAX: usize = 3;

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
    /// `order=started`: by when each thread started, paged by the root's id.
    pub started: bool,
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
            started: false,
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
                "order" => match value {
                    "started" => parsed.started = true,
                    _ => return None,
                },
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
    /// The newest post the owner has seen in it, `None` when never.
    read: Option<i64>,
}

impl Thread {
    fn read(store: &Store, topic: Topic) -> Result<Thread, StoreError> {
        let root = topic.root.id;
        Ok(Thread {
            work: store.work_of(root)?,
            key: store.key_of(root)?,
            muted: store.muted(root, OWNER)?,
            read: store.read_of(root)?,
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

    /// Unread: open, not muted, the owner a member, and holding a post
    /// newer than the owner's last look that the owner did not write. A
    /// thread the owner never looked at is unread by any such post.
    fn unread(&self) -> bool {
        self.topic.open
            && !self.muted
            && self.member(OWNER)
            && std::iter::once(&self.topic.root)
                .chain(&self.topic.replies)
                .any(|post| post.sender != OWNER && self.read.is_none_or(|read| post.id > read))
    }
}

/// `text` cut to at most `max` bytes at a character boundary, and whether
/// it was cut.
fn cut(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// Threads in started order: a page of [`STARTED_PAGE`] below `before` by
/// the root's id, oldest first within the page; and the next page's
/// cursor, the page's smallest root id, when there is one.
fn started_page(mut listed: Vec<Thread>, before: Option<i64>) -> (Vec<Thread>, Option<i64>) {
    if let Some(before) = before {
        listed.retain(|thread| thread.topic.root.id < before);
    }
    listed.sort_by_key(|thread| Reverse(thread.topic.root.id));
    let more = listed.len() > STARTED_PAGE;
    listed.truncate(STARTED_PAGE);
    listed.reverse();
    let next = match more {
        true => listed.first().map(|thread| thread.topic.root.id),
        false => None,
    };
    (listed, next)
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

/// The thread summary: the shape of `GET /api/topics`.
fn thread_summary(store: &Store, roles: &[&str], thread: &Thread) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    let mut value = summary(store, topic)?;
    let last = thread.last();
    let closing = closing(topic);
    let owes: Vec<&str> = topic
        .owes
        .as_deref()
        .map_or_else(Vec::new, |owes| owes.split(',').collect());
    let since = store.now().0 - SIGHTINGS_MS;
    // A sighting is the root or a reply from a configured role, in the last
    // 7 days. A reply carries no key; the owner's posts and yardd's events
    // are not sightings, the root's included.
    let sightings = (thread.in_stream() && thread.key.is_some()).then(|| {
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .filter(|post| roles.contains(&post.sender.as_str()) && post.at.0 >= since)
            .count()
    });
    let full = text_of(&topic.root);
    let (root_text, root_more) = cut(&full, ROOT_TEXT_MAX);
    let mut repliers: Vec<&str> = Vec::new();
    for post in topic.replies.iter().rev() {
        let sender = post.sender.as_str();
        if roles.contains(&sender) && !repliers.contains(&sender) {
            repliers.push(sender);
        }
    }
    repliers.truncate(REPLIERS_MAX);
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
        "root_text": root_text,
        "root_more": root_more,
        "repliers": repliers,
        "unread": thread.unread(),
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
        _ if query.started => {
            let (page, next) = started_page(listed, query.before);
            listed = page;
            next
        }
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
        .map(|thread| thread_summary(store, roles, thread))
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
    Ok(json!({ "id": topic.root.id, "title": topic.title() }))
}

/// `GET /api/topics/{id}`; `None` for a post in no topic. Any topic is
/// readable, the owner a member or not.
pub fn one(store: &Store, roles: &[&str], id: i64) -> Result<Option<Value>, StoreError> {
    let topic = match store.topic(id) {
        Ok(topic) => topic,
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let thread = Thread::read(store, topic.clone())?;
    let mut value = thread_summary(store, roles, &thread)?;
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

/// `GET /api/direct/{role}`: every Direct thread with `role`, open or
/// closed, as thread rows in started order, 30 to a page below `before`;
/// `None` for a name that is no configured role.
pub fn direct(
    store: &Store,
    roles: &[&str],
    role: &str,
    before: Option<i64>,
) -> Result<Option<Value>, StoreError> {
    if !roles.contains(&role) {
        return Ok(None);
    }
    let listed: Vec<Thread> = threads(store)?
        .into_iter()
        .filter(|thread| thread.direct_with(role))
        .collect();
    let (page, next_before) = started_page(listed, before);
    let topics = page
        .iter()
        .map(|thread| thread_summary(store, roles, thread))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(
        json!({ "role": role, "topics": topics, "next_before": next_before }),
    ))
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
            let unread = held.iter().filter(|thread| thread.unread()).count();
            let last_at = all
                .iter()
                .filter(|thread| in_work(thread, work))
                .map(|thread| thread.last().at.0)
                .max();
            json!({
                "slug": work.slug,
                "name": work.name,
                "kind": match work.kind { WorkKind::Work => "work", WorkKind::Stream => "stream" },
                "scope": work.scope,
                "keeper": work.keeper,
                "open": held.iter().filter(|thread| thread.counted()).count(),
                "needs_you": held.iter().filter(|thread| thread.owed()).count(),
                "waiting": waiting,
                "unread": unread,
                "last_at": last_at,
            })
        })
        .collect();
    let is_general =
        |thread: &Thread| thread.mine() && thread.work.is_none() && !thread.direct(roles);
    let general: Vec<&&Thread> = open.iter().filter(|thread| is_general(thread)).collect();
    let general_last = all
        .iter()
        .filter(|thread| is_general(thread))
        .map(|thread| thread.last().at.0)
        .max();
    let marks = store.marks(roles)?;
    let direct: Vec<Value> = roles
        .iter()
        .map(|role| {
            let owed = open
                .iter()
                .filter(|thread| thread.direct_with(role) && thread.owed())
                .count();
            let unread = open
                .iter()
                .filter(|thread| thread.direct_with(role) && thread.unread())
                .count();
            // Until activations and live sessions are recorded, nobody
            // reads; `activity` waits on the pick-ups of ticket 23.
            json!({
                "role": role,
                "needs_you": owed,
                "reading": false,
                "unread": unread,
                "mark": marks[*role].mark,
                "activity": null,
            })
        })
        .collect();
    let role_marks: serde_json::Map<String, Value> = marks
        .iter()
        .map(|(role, mark)| (role.clone(), json!({ "mark": mark.mark })))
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
            "unread": general.iter().filter(|thread| thread.unread()).count(),
            "last_at": general_last,
        },
        "direct": direct,
        "roles": role_marks,
        "system": { "state": state },
    }))
}
