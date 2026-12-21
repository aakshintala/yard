//! The topic reads of the console API: `GET /api/needs-you`,
//! `GET /api/inbox` (in `inbox`), `GET /api/topics` and `GET /api/topics/{id}`
//! (`docs/design/console-api.md`). The console shows only topics the owner
//! takes part in, as the board counts taking part.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::tickets::repo_name;
use crate::conductor::{Event, Facts, STOP_AT, Shape, place};
use crate::store::{
    DmMarks, OWNER, Pickup, Post, PostFilter, PostKind, QuestionBody, Store, StoreError, Topic,
    Work, resolves,
};
use crate::types::{TicketId, Timestamp};

pub mod between;
pub mod channel;
#[cfg(test)]
mod cost_tests;
pub mod dm;
pub mod inbox;
mod nav;
pub mod search;
pub use nav::nav;

/// Closed topics to a page of `GET /api/topics`.
pub const PAGE: usize = 20;

/// How far back `needs-you` reads alert posts.
const ALERT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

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
            title: root.headline(),
            context: Vec::new(),
            options: Vec::new(),
            recommendation: String::new(),
            diffs: Vec::new(),
        }),
    )
}

/// The owner's topics as needs-you shows them: each without its `event`
/// posts, which count in no reply, `last` or `last_at` there.
fn shown(topics: Vec<Topic>) -> Vec<Topic> {
    topics.into_iter().map(without_events).collect()
}

/// Where the topic of root `root` is placed (see `Thread::place`).
pub(super) fn place_of(store: &Store, root: i64) -> Result<String, StoreError> {
    Ok(Thread::read(store, store.topic(root)?)?.place())
}

fn without_events(mut topic: Topic) -> Topic {
    topic.replies.retain(|post| post.kind != PostKind::Event);
    topic
}

/// The post that settled a settled topic: its last answer to the root, or
/// `yardd`'s event resolving it, which a reader without events still has.
fn closing(topic: &Topic) -> Option<&Post> {
    topic.settled_by.as_ref()
}

/// The clearing line of a thread yardd or a role resolved without an answer
/// ("Withdrawn: t-9 closed", "Dismissed by the owner"); null when an answer
/// settled it or it is open. The card shows it, so it needs no later post.
fn resolution(topic: &Topic) -> Option<&str> {
    closing(topic)
        .filter(|post| resolves(post))
        .map(|post| post.body.as_str())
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
        Some(post) => post.headline(),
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
        "owes": topic.needs(OWNER).map(|_| OWNER),
        "replies": topic.replies.len(),
        "last": last,
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
        "activity": activity(store, topic)?,
    }))
}

/// Where `name` stands among the names `post` addresses and tags, in that
/// order; after all of them when it names none.
fn named_at(post: &Post, name: &str) -> usize {
    std::iter::once(&post.addressee)
        .chain(&post.tags)
        .position(|named| named == name)
        .unwrap_or(usize::MAX)
}

/// The root of the park topic a job with subject `park:<seq>` works in, when
/// the event `seq` is a stop that has one.
pub(super) fn park_root(store: &Store, seq: i64) -> Result<Option<i64>, StoreError> {
    let Some(ticket) = store.event_ticket(seq)? else {
        return Ok(None);
    };
    let event = store
        .events(TicketId(ticket))?
        .into_iter()
        .find(|event| event.seq == seq && crate::store::is_stop_event(&event.name));
    match event {
        Some(event) => store.park_topic(&event),
        None => Ok(None),
    }
}

/// `roles_running[]` on `GET /api/system` (console-api.md, Amendment 13):
/// one entry per running activation, oldest first, with the thread it works
/// in: its subject's topic, the topic of its subject post, or the park
/// thread of its subject park; `topic` and `title` are null for an
/// activation started by no thread (a commitment, an `improve` run).
pub fn roles_running(store: &Store) -> Result<Vec<Value>, StoreError> {
    let mut rows = Vec::new();
    for job in store.running_activations()? {
        let root = match job.subject.split_once(':') {
            Some(("topic" | "post", id)) => id.parse::<i64>().ok(),
            Some(("park", seq)) => match seq.parse::<i64>() {
                Ok(seq) => park_root(store, seq)?,
                Err(_) => None,
            },
            _ => None,
        };
        let topic = match root {
            Some(id) => match store.topic(id) {
                Ok(topic) => Some(topic),
                Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        let since = job.started_at.unwrap_or(job.queued_at).0;
        rows.push((
            since,
            job.id,
            json!({
                "role": job.role,
                "topic": topic.as_ref().map(|topic| topic.root.id),
                "title": topic.as_ref().map(Topic::title),
                "since": since,
            }),
        ));
    }
    rows.sort_by_key(|(since, id, _)| (*since, *id));
    Ok(rows.into_iter().map(|(.., row)| row).collect())
}

/// A thread's `activity` entries (console-api.md, Whether anything is being
/// done; D-271-1, P-809), as `(state, since, role)`, 0 for `working` and 1
/// for `has_it`: one per role. A role is `working` while a job of it started
/// by this thread runs (a topic or post subject, or a park subject whose
/// topic this is), since the job started; else `has_it` while it has picked
/// up the owner's newest post in the open thread and posted nothing after
/// it, since the pick-up. Ordered `working` first, then the earliest state,
/// so the row does not flip between roles; a tie goes to the role the
/// owner's newest post names first. Empty when no role is in either state.
fn activity_entries(store: &Store, topic: &Topic) -> Result<Vec<(u8, i64, String)>, StoreError> {
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let mut held: Vec<(u8, i64, String)> = Vec::new();
    for job in store.running_activations()? {
        let started_here = match job.subject.split_once(':') {
            Some(("topic", id)) => id.parse() == Ok(topic.root.id),
            Some(("post", id)) => id
                .parse::<i64>()
                .is_ok_and(|id| posts.iter().any(|post| post.id == id)),
            Some(("park", seq)) if topic.root.kind == PostKind::Park => seq
                .parse::<i64>()
                .map(|seq| park_root(store, seq))
                .is_ok_and(|root| root.ok().flatten() == Some(topic.root.id)),
            _ => false,
        };
        if !started_here {
            continue;
        }
        let since = job.started_at.unwrap_or(job.queued_at).0;
        match held.iter_mut().find(|(_, _, role)| *role == job.role) {
            Some(entry) => entry.1 = entry.1.min(since),
            None => held.push((0, since, job.role)),
        }
    }
    let asked = posts.iter().rev().find(|post| post.sender == OWNER);
    if topic.open
        && let Some(asked) = asked
    {
        // A thread inside a Direct conversation keeps its pick-ups with the conversation.
        let held_in = dm::standing_of(store, topic)?.unwrap_or(topic.root.id);
        let pickups = store.pickups_in(held_in)?;
        for pickup in pickups.get(&asked.id).into_iter().flatten() {
            let posted = posts
                .iter()
                .any(|post| post.id > asked.id && post.sender == pickup.role);
            if !posted && !held.iter().any(|(_, _, role)| *role == pickup.role) {
                held.push((1, pickup.at.0, pickup.role.clone()));
            }
        }
    }
    let named = |role: &str| asked.map_or(usize::MAX, |post| named_at(post, role));
    held.sort_by(|a, b| (a.0, a.1, named(&a.2), &a.2).cmp(&(b.0, b.1, named(&b.2), &b.2)));
    Ok(held)
}

fn entry_json((state, since, role): &(u8, i64, String)) -> Value {
    json!({
        "role": role,
        "state": if *state == 0 { "working" } else { "has_it" },
        "since": since,
    })
}

/// A thread's `activity`: [`activity_entries`] as a list.
fn activity(store: &Store, topic: &Topic) -> Result<Value, StoreError> {
    let entries = activity_entries(store, topic)?;
    Ok(json!(entries.iter().map(entry_json).collect::<Vec<_>>()))
}

/// `GET /api/needs-you`.
pub fn needs_you(store: &Store) -> Result<Value, StoreError> {
<<<<<<< HEAD
    needs_you_with(store, &live_threads(store)?)
}

/// [`needs_you`] over `live`, the request's [`live_threads`].
fn needs_you_with(store: &Store, live: &[Thread]) -> Result<Value, StoreError> {
    let all = store.open_topics(OWNER)?;
=======
    let all = store
        .owner_needs_roots(true)?
        .into_iter()
        .map(|root| store.topic(root))
        .collect::<Result<Vec<_>, _>>()?;
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97
    // The sender of the oldest post that waits on the owner: the one that
    // has waited longest; `yardd` for its own alert.
    let asked_by: BTreeMap<i64, Option<String>> = all
        .iter()
        .filter_map(|topic| {
            let post = topic.needs(OWNER)?;
            Some((topic.root.id, Some(post.sender.clone())))
        })
        .collect();
    let open = shown(all);
<<<<<<< HEAD
    let thread_of = |root: i64| live.iter().find(|thread| thread.topic.root.id == root);
=======
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97
    let mut owed: Vec<&Topic> = open
        .iter()
        .filter(|topic| topic.needs(OWNER).is_some())
        .collect();
    owed.sort_by_key(|topic| (last_at(topic), topic.root.id));
    let topics_open = owed
        .into_iter()
        .map(|topic| {
            let mut value = summary(store, topic)?;
            value["asked_by"] = json!(asked_by.get(&topic.root.id));
            value["work"] = json!(store.work_of(topic.root.id)?.map(|work| work.slug));
            let thread = Thread::read(store, topic.clone())?;
            inbox::direct(store, &thread, false, &mut value)?;
            Ok(value)
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    // A park the owner takes opens no thread: its entry opens the ticket's
    // page (console-api.md, Read endpoints), the longest parked first.
    let mut topics: Vec<Value> = owner_parks(store)?
        .iter()
        .map(|park| {
            let title = store.ticket(park.ticket).map(|ticket| ticket.title)?;
            Ok(json!({
                "kind": "park",
                "ticket": park.ticket.to_string(),
                "title": title,
                "reason": park.reason,
                "since": park.since.0,
            }))
        })
        .collect::<Result<_, StoreError>>()?;
    topics.extend(topics_open);
    let mut alerts = alert_posts(store)?;
    alerts.extend(round_alerts(store)?);
    alerts.sort_by_key(|alert| Reverse(alert["at"].as_i64()));
    Ok(json!({ "topics": topics, "alerts": alerts }))
}

/// The parks the owner takes, the longest parked first. A park thread of
/// old the owner takes is one too: it is listed here, not as a thread.
fn owner_parks(store: &Store) -> Result<Vec<crate::store::Park>, StoreError> {
    let mut parks: Vec<_> = store
        .parks()?
        .into_iter()
        .filter(|park| park.taker == OWNER)
        .collect();
    parks.sort_by_key(|park| (park.since, park.ticket));
    Ok(parks)
}

/// Alert posts to the owner or `all` from the last 24 hours, but those that
/// are topic roots: those show as threads, so `nav.needs_you` counts each
/// once. An alert post has no state yet, so each is `open`.
fn alert_posts(store: &Store) -> Result<Vec<Value>, StoreError> {
    let since = Timestamp(store.now().0 - ALERT_WINDOW_MS);
<<<<<<< HEAD
    let posts = store.read_posts(&PostFilter {
        addressee: OWNER,
        after: store.post_id_before(since)?,
        kind: Some(PostKind::Alert),
        open_questions: false,
    })?;
=======
    let posts = store.read_posts_since(
        &PostFilter {
            addressee: OWNER,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        },
        Some(since),
    )?;
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97
    let mut alerts = Vec::new();
    for post in &posts {
        if store.is_root(post)? {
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
                "text": post.headline(),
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
<<<<<<< HEAD
    for ticket in store.open_tickets()? {
        if ticket.state == TicketState::Closed {
            continue;
        }
=======
    for id in store.round_alert_tickets()? {
        let ticket = store.ticket(id)?;
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97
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
    /// Every thread in that channel, the owner subscribed or not.
    pub work: Option<String>,
    /// Threads with no piece of work that are not Direct.
    pub general: bool,
    /// Threads in Needs you.
    pub needs: bool,
    /// Every topic, the owner subscribed or not.
    pub all: bool,
    /// `order=started`: by when each thread started, paged by the root's id.
    pub started: bool,
    /// `between=roles`: the threads between roles ([`between`]); it takes
    /// `before` alone.
    pub between: bool,
}

impl Query {
    /// Read the query string; `None` for a bad `state`, `before`, `order` or
    /// `between`.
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
            between: false,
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
                "between" => match value {
                    "roles" => parsed.between = true,
                    _ => return None,
                },
                _ => {}
            }
        }
        Some(parsed)
    }
}

/// A topic as the thread reads see it: where it is placed and its key in
/// its channel. Its `topic` leaves out the
/// `event` posts, so no summary counts one; `one` and `direct` read the
/// whole topic for the posts they show.
struct Thread {
    topic: Topic,
    work: Option<Work>,
    key: Option<String>,
    /// The newest post the owner has seen in it and when the owner last
    /// looked, `None` when never.
    read: Option<(i64, i64)>,
    /// When anyone but the owner last reacted to a post the owner wrote in
    /// it, `None` when nobody has (console-api.md Amendment 22, D-448-1).
    reacted: Option<i64>,
    /// Its root was sent with no role named, so it went to the triage role.
    triage_note: bool,
    /// The owner's seen marks of a standing topic's threads (D-998-1).
    dm: Option<DmMarks>,
    /// The role it is Direct with by what it is, not by who subscribes
    /// (t-1257): the role of the standing topic it is, or a thread inside.
    standing: Option<String>,
    /// It is a thread inside a standing topic (D-998-1), not the topic.
    inside: bool,
}

impl Thread {
    fn read(store: &Store, topic: Topic) -> Result<Thread, StoreError> {
        let root = topic.root.id;
        let read = dm::read_of(store, &topic)?;
        let dm = store.dm_marks(root, &topic.replies)?;
        let inside = dm::standing_of(store, &topic)?;
        let standing = store.standing_role(inside.unwrap_or(root))?;
        let topic = without_events(topic);
        Ok(Thread {
            standing,
            inside: inside.is_some(),
            work: store.work_of(root)?,
            key: store.key_of(root)?,
            read,
            reacted: store.reacted_to_owner_at(root)?,
            triage_note: store.is_triage_note(root)?,
            topic,
            dm,
        })
    }

    /// Where the thread is placed: `Direct` for a standing topic and
    /// `Direct · <role>` for a thread inside one (t-1257), `#<slug>` for a
    /// channel, the role's name when it is Direct with one by its
    /// subscribers, else `General`.
    fn place(&self) -> String {
        if let Some(role) = &self.standing {
            return match self.inside {
                true => format!("Direct · {role}"),
                false => "Direct".to_string(),
            };
        }
        if let Some(work) = &self.work {
            return format!("#{}", work.slug);
        }
        self.topic
            .subscribers
            .iter()
            .find(|role| *role != OWNER && self.direct_with(role))
            .cloned()
            .unwrap_or_else(|| "General".to_string())
    }

    fn subscribed(&self, name: &str) -> bool {
        self.topic.is_subscribed(name)
    }

    /// In Needs you (console-api.md, The board, Needs you).
    fn owed(&self) -> bool {
        self.topic.needs(OWNER).is_some()
    }

    /// The owner's default lists: a topic the owner is subscribed to.
    fn mine(&self) -> bool {
        self.subscribed(OWNER)
    }

    /// Direct with `role`. A standing topic, and a thread inside one, is
    /// Direct with its role because of what it is, recorded in
    /// `standing_topics`, whoever else subscribes or is tagged (t-1257).
    ///
    /// Any other thread has no recorded kind, and is Direct by its
    /// subscribers: no piece of work, and the owner and that role only.
    /// The guess stays for the owner-to-role threads opened outside a
    /// standing topic: an owner note with a ticket, a tag or a piece of work
    /// opens its own topic (`Store::standing_for`), as does a role's post to
    /// the owner, and nothing records those as Direct. A General thread that
    /// tags the triage role, its addressee, has the same two subscribers, and
    /// the tag keeps it in General (D-408-1, t-439); a thread sent `to` a
    /// role is Direct whatever it tags, since only a triage note is General.
    fn direct_with(&self, role: &str) -> bool {
        if let Some(standing) = &self.standing {
            return standing == role;
        }
        direct_with(
            self.work.is_none(),
            &self.topic.subscribers,
            self.triage_note,
            &self.topic.root.tags,
            role,
        )
    }

    /// In General: no piece of work, not Direct, and not a yardd notice
    /// that needs nothing (console-api.md, The board, "General").
    fn general(&self, roles: &[&str]) -> bool {
        self.work.is_none() && self.direct_role(roles).is_none() && !self.ended_notice()
    }

    /// The role it is Direct with: its standing topic's, else the first of
    /// `roles` its subscribers make it Direct with.
    fn direct_role(&self, roles: &[&str]) -> Option<String> {
        self.standing.clone().or_else(|| {
            roles
                .iter()
                .find(|role| self.direct_with(role))
                .map(|role| role.to_string())
        })
    }

    /// Whether `post` is a standing topic's root: `yardd`'s note, never
    /// shown (t-1257).
    fn hides(&self, post: &Post) -> bool {
        self.standing.is_some() && !self.inside && post.id == self.topic.root.id
    }

    /// `post`'s first line as a list shows it: a standing topic's root reads
    /// as the topic's title, its role.
    fn line_of(&self, post: &Post) -> String {
        match self.hides(post) {
            true => self.topic.title(),
            false => post.headline(),
        }
    }

    /// A thread General leaves out (t-1194, D-1194-1): rooted by `yardd`,
    /// holding no post by anyone else (its `event` posts are not in
    /// `topic.replies`, so a dismissal does not count), and neither an
    /// open alert nor an unanswered question, nor anything else in Needs
    /// you. A later post by the owner or a role brings it back.
    fn ended_notice(&self) -> bool {
        let topic = &self.topic;
        let only_yardd = std::iter::once(&topic.root)
            .chain(&topic.replies)
            .all(|post| post.sender == "yardd");
        let open_alert = topic.root.kind == PostKind::Alert && !topic.resolved && !topic.dismissed;
        let waiting = topic.open && matches!(topic.root.kind, PostKind::Question | PostKind::Park);
        only_yardd && !open_alert && !waiting && !self.owed()
    }

    fn last(&self) -> &Post {
        self.topic.replies.last().unwrap_or(&self.topic.root)
    }

    /// Unread: the owner subscribed, and a post newer than the
    /// owner's last look (none when there is no `reads` row) that the owner
    /// did not write. A settled thread takes replies still, so it is unread
    /// by what came after its settling, not by its history. `event` posts are not in `topic.replies`. A new thread
    /// holding only the owner's own post is read (D-214-4). It is unread
    /// too when anyone but the owner reacted to the owner's post after the
    /// owner's last look, or ever when there is no `reads` row (D-448-1).
    /// In a standing topic, a thread's post counts against its thread's
    /// mark (D-998-1).
    fn unread(&self) -> bool {
        !self.unread_roots().is_empty()
    }

    /// The roots of what is unread in it, by [`Thread::unread`]'s rule: its own root, or for a
    /// standing topic each thread inside it with an unread post, by its top-level message, and
    /// the conversation itself (its root) when a message outside any thread is unread (D-998-1).
    fn unread_roots(&self) -> Vec<i64> {
        if !self.subscribed(OWNER) {
            return Vec::new();
        }
        let (read, looked) = self.read.map_or((0, None), |(post, at)| (post, Some(at)));
        // Nothing before a settling counts: only what came after it.
        let (after, settled_at) = self
            .topic
            .settled_by
            .as_ref()
            .map_or((0, 0), |event| (event.id, event.at.0));
        let mut roots = std::collections::BTreeSet::new();
        for post in std::iter::once(&self.topic.root).chain(&self.topic.replies) {
            if post.sender != OWNER && post.id > self.seen(post.id, read) && post.id > after {
                let thread = self.dm.as_ref().and_then(|dm| dm.tops.get(&post.id));
                roots.insert(thread.copied().unwrap_or(self.topic.root.id));
            }
        }
        let new_reaction = self
            .reacted
            .is_some_and(|at| looked.is_none_or(|looked| at > looked) && at > settled_at);
        if new_reaction {
            roots.insert(self.topic.root.id);
        }
        roots.into_iter().collect()
    }

    /// The owner's seen mark where post `id` is, `read` the thread's own.
    /// The newest post the owner has not seen, by [`Thread::unread_roots`]'s rule for a post: not
    /// the owner's, after its thread's mark and after any settling. None when only a reaction
    /// made it unread, or it is read.
    fn newest_unread(&self) -> Option<&Post> {
        if !self.subscribed(OWNER) {
            return None;
        }
        let read = self.read.map_or(0, |(post, _)| post);
        let after = self.topic.settled_by.as_ref().map_or(0, |event| event.id);
        std::iter::once(&self.topic.root)
            .chain(&self.topic.replies)
            .filter(|post| {
                post.sender != OWNER && post.id > self.seen(post.id, read) && post.id > after
            })
            .max_by_key(|post| post.id)
    }

    fn seen(&self, id: i64, read: i64) -> i64 {
        self.dm.as_ref().map_or(read, |dm| dm.seen_for(id, read))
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

<<<<<<< HEAD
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

/// [`Thread::direct_with`]'s rule over a thread's parts: no piece of work,
/// subscribers the owner and `role` only, and not a triage note that tags
/// a role.
fn direct_with(
    no_work: bool,
    subscribers: &[String],
    triage_note: bool,
    tags: &[String],
    role: &str,
) -> bool {
    no_work
        && subscribers.len() == 2
        && subscribers.iter().any(|name| name == OWNER)
        && subscribers.iter().any(|name| name == role)
        && !(triage_note && tags.iter().any(|name| name != OWNER))
}

/// Every thread, closed ones included: for the reads that list closed
/// threads.
fn threads(store: &Store) -> Result<Vec<Thread>, StoreError> {
    store
        .all_topics()?
        .into_iter()
        .map(|topic| Thread::read(store, topic))
        .collect()
=======
/// Visit threads without retaining the board's reply vectors.
fn visit_threads(
    store: &Store,
    mut visit: impl FnMut(Thread) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    store.visit_topics(|topic| visit(Thread::read(store, topic)?))
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97
}

/// The threads the badge reads (nav, needs-you, inbox) can show, from
/// [`Store::live_topics`]: the open ones, the closed ones still unread,
/// expired permissions not yet seen, and the standing topics. Each read
/// builds it once and applies its own rule to it (t-1189).
fn live_threads(store: &Store) -> Result<Vec<Thread>, StoreError> {
    store
        .live_topics()?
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
            title: post.headline(),
            context: Vec::new(),
            options: Vec::new(),
            recommendation: String::new(),
            diffs: Vec::new(),
        })
    })
}

fn question_json(question: &QuestionBody) -> Value {
    let mut value = json!({
        "context": question.context,
        "options": question.options.iter().map(|option| {
            let mut value = json!({
                "key": option.key,
                "label": option.label,
                "recommended": option.recommended,
                "for": option.for_.clone().unwrap_or_default(),
                "against": option.against.clone().unwrap_or_default(),
            });
            // An option written in prose (console-api.md Amendment 20).
            if !option.body.is_empty() {
                value["body"] = json!(option.body);
            }
            value
        }).collect::<Vec<_>>(),
        "recommendation": question.recommendation,
    });
    // Only a workflow-permissions question carries its diffs
    // (console-api.md Amendment 14, "The whole change").
    if !question.diffs.is_empty() {
        value["diffs"] = json!(
            question
                .diffs
                .iter()
                .map(|diff| json!({
                    "path": diff.path,
                    "text": diff.text,
                    "shown": diff.shown,
                }))
                .collect::<Vec<_>>()
        );
    }
    value
}

/// A post's text: a question's title, else its body.
fn text_of(post: &Post) -> String {
    match question_of(post) {
        Some(question) => question.title,
        None => post.body.clone(),
    }
}

/// Post `post`'s reactions as a read draws them: `{emoji, by}` in the order
/// each emoji was first used (console-api.md Amendment 22).
fn reactions_of(store: &Store, post: i64) -> Result<Value, StoreError> {
    let mut on = store.reactions_on(&[post])?;
    Ok(json!(on.remove(&post).unwrap_or_default()))
}

/// The thread summary: the shape of `GET /api/topics`.
fn thread_summary(store: &Store, roles: &[&str], thread: &Thread) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    let mut value = summary(store, topic)?;
    let last = thread.last();
    let closing = closing(topic);
    let owes: Vec<&str> = match thread.owed() {
        true => vec![OWNER],
        false => Vec::new(),
    };
    let since = store.now().0 - SIGHTINGS_MS;
    // A sighting is the root or a reply from a configured role, in the last
    // 7 days. A reply carries no key; the owner's posts and yardd's events
    // are not sightings, the root's included.
    let sightings = thread.key.is_some().then(|| {
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .filter(|post| roles.contains(&post.sender.as_str()) && post.at.0 >= since)
            .count()
    });
    // A standing topic's root is `yardd`'s note, never shown (t-1257).
    let full = match thread.hides(&topic.root) {
        true => String::new(),
        false => text_of(&topic.root),
    };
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
        "last": thread.line_of(last),
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
        "resolution": resolution(topic),
        "work": thread.work.as_ref().map(|work| work.slug.clone()),
        "headline": thread.line_of(last),
        "subscribers": topic.subscribers,
        "root_tags": topic.root.tags,
        "triage_note": thread.triage_note,
        "sightings_7d": sightings,
        "last_id": last.id,
        "last_from": last.sender,
        "root_text": root_text,
        "root_more": root_more,
        "repliers": repliers,
        "unread": thread.unread(),
        "reactions": reactions_of(store, topic.root.id)?,
        "root_files": store.post_files(&[topic.root.id])?.remove(&topic.root.id).unwrap_or_default(),
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(value)
}

/// `GET /api/topics`.
pub fn list(store: &Store, roles: &[&str], query: &Query) -> Result<Value, StoreError> {
    if query.between {
        return between::list(store, roles, query);
    }
    let keep = |thread: &Thread| {
        let topic = &thread.topic;
        // A channel lists every thread placed in it, the owner subscribed
        // or not (console-api.md, The board, "Channels").
        let listed = match &query.work {
            Some(slug) => thread.work.as_ref().is_some_and(|work| work.slug == *slug),
            None => query.all || thread.mine(),
        };
        let state = match query.state {
            State::Open => thread.topic.open,
            State::Closed => !topic.open,
            State::Any => true,
        };
        listed
            && state
            && (!query.general || thread.general(roles))
            && (!query.needs || thread.owed())
            && query
                .role
                .as_ref()
                .is_none_or(|role| thread.subscribed(role))
            && query
                .ticket
                .is_none_or(|ticket| ticket.is_some() && topic.root.ticket == ticket)
    };
    let mut listed: Vec<Thread> = Vec::new();
    let limit = if query.started { STARTED_PAGE } else { PAGE };
    let mut more = false;
    let channel = match (&query.work, query.general) {
        (Some(slug), _) => Some(channel::Channel::Work(slug.clone())),
        (None, true) => Some(channel::Channel::General),
        (None, false) => None,
    };
    let mut unread = channel::Unread::new(store, roles, channel)?;
    let has_unread = query.work.is_some() || query.general;
    // The cursor of a page: the id of the post that closed a closed topic,
    // or of the newest post in a list of any state.
    let cursor = |thread: &Thread| match query.state {
        State::Closed => closing(&thread.topic).map_or(0, |post| post.id),
        _ => thread.last().id,
    };
    let mut open_rows = Vec::new();
    visit_threads(store, |thread| {
        unread.add(&thread);
        if !keep(&thread) {
            return Ok(());
        }
        let key = if query.started {
            thread.topic.root.id
        } else {
            cursor(&thread)
        };
        if (query.started || query.state != State::Open)
            && query.before.is_some_and(|before| key >= before)
        {
            return Ok(());
        }
        if query.state == State::Open && !query.started {
            // This view returns every open row. Serialize it now rather
            // than retaining every topic's replies until the end.
            open_rows.push((
                thread.last().at,
                thread.topic.root.id,
                thread_summary(store, roles, &thread)?,
            ));
        } else {
            listed.push(thread);
            listed.sort_by_key(|thread| {
                Reverse(if query.started {
                    thread.topic.root.id
                } else {
                    cursor(thread)
                })
            });
            if listed.len() > limit {
                listed.truncate(limit);
                more = true;
            }
        }
        Ok(())
    })?;
    let next_before = match query.state {
        _ if query.started => {
            let next = listed
                .last()
                .filter(|_| more)
                .map(|thread| thread.topic.root.id);
            listed.reverse();
            next
        }
        State::Open => None,
        State::Closed | State::Any => listed.last().filter(|_| more).map(cursor),
    };
    open_rows.sort_by_key(|(at, root, _)| (*at, *root));
    let topics = if query.state == State::Open && !query.started {
        open_rows.into_iter().map(|(_, _, row)| row).collect()
    } else {
        listed
            .iter()
            .map(|thread| thread_summary(store, roles, thread))
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut value = json!({ "topics": topics, "next_before": next_before });
    if has_unread {
        value["unread"] = unread.json();
    }
    Ok(value)
}

/// On the owner's post, who picked it up and whether every role whose
/// pick-up counts has: each role subscribed when it was written
/// (`Topic::subscribed_at_post`). `[]` and `false` on every other post.
fn picked_up(post: &Post, topic: &Topic, pickups: &HashMap<i64, Vec<Pickup>>) -> (Value, bool) {
    if post.sender != OWNER {
        return (json!([]), false);
    }
    let picked = pickups.get(&post.id).map_or(&[][..], Vec::as_slice);
    let counted = topic.subscribed_at_post(post.id);
    let all = !counted.is_empty()
        && counted
            .iter()
            .all(|name| picked.iter().any(|pickup| pickup.role == *name));
    let list: Vec<Value> = picked
        .iter()
        .map(|pickup| json!({ "role": pickup.role, "at": pickup.at.0 }))
        .collect();
    (json!(list), all)
}

/// The most a quote line holds of the quoted post's headline or first line.
const QUOTE_LINE_MAX: usize = 140;

/// What `post` quotes, as a thread shows it: `{id, sender, line}`, the
/// quoted post's sender and its headline or first line cut at 140 bytes;
/// null when it quotes none (console-cards.md, A quoted post).
fn quote_json(post: &Post, topic: &Topic, quotes: &HashMap<i64, i64>) -> Value {
    let Some(quoted) = quotes.get(&post.id).and_then(|id| {
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .find(|post| post.id == *id)
    }) else {
        return Value::Null;
    };
    json!({
        "id": quoted.id,
        "sender": quoted.sender,
        "line": cut(&quoted.headline(), QUOTE_LINE_MAX).0,
    })
}

/// A post as a thread shows it. `answers` are the topic's answers, each
/// with the question it answers; `pickups` the topic's pick-ups by post;
/// `quotes` what each of its posts that quotes one quotes.
fn post_json(
    post: &Post,
    answers: &[(i64, i64)],
    topic: &Topic,
    pickups: &HashMap<i64, Vec<Pickup>>,
    files: &[crate::store::FileRow],
    quotes: &HashMap<i64, i64>,
) -> Value {
    let (picked, by_all) = picked_up(post, topic, pickups);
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
        "repo": post.decision.as_ref().and_then(|reach| reach.repo.clone()),
        "headline": post.headline(),
        "tags": post.tags,
        "reply_to": post.reply_to,
        "quote": quote_json(post, topic, quotes),
        "question": question.as_ref().map(question_json),
        "answered": answered,
        "to": question.as_ref().map(|_| post.addressee.clone()),
        "picked_up": picked,
        "picked_up_by_all": by_all,
        "files": files,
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
    let topic = match dm::thread_of(store, id) {
        Ok(topic) => topic,
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let thread = Thread::read(store, topic.clone())?;
    let mut value = thread_summary(store, roles, &thread)?;
    // In a standing topic, each post's thread (D-998-1).
    let tops = thread.dm.as_ref().map(|dm| &dm.tops);
    let answers = answers(&topic);
    // A thread inside a Direct conversation has the posts of the conversation's topic, so its
    // pick-ups and quotes are read there, and each post of the thread finds its own.
    let direct_in = dm::standing_of(store, &topic)?;
    let held_in = direct_in.unwrap_or(topic.root.id);
    let pickups = store.pickups_in(held_in)?;
    let quotes = store.quotes_in(held_in)?;
    let ids: Vec<i64> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .map(|post| post.id)
        .collect();
    let files = store.post_files(&ids)?;
    let reactions = store.reactions_on(&ids)?;
    let posts: Vec<Value> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .map(|post| {
            let on = files.get(&post.id).map_or(&[][..], Vec::as_slice);
            let mut value = post_json(post, &answers, &topic, &pickups, on, &quotes);
            if thread.hides(post) {
                value["text"] = json!("");
                value["headline"] = json!(thread.line_of(post));
            }
            // A card from `yardd` stores a detail, empty when it has none:
            // that, and not the detail, says it is a card.
            value["detail"] = json!(post.detail.as_ref().filter(|detail| !detail.is_empty()));
            value["card_rule"] = json!(post.detail.is_some());
            // A role's card on a question, and the owner's answer by its
            // button (console-cards.md, Reads).
            value["card"] = json!(post.card);
            value["card_text"] = json!(post.card_text);
            value["card_answer"] = json!(post.card_answer);
            value["reactions"] = json!(reactions.get(&post.id).map_or(&[][..], Vec::as_slice));
            value["thread"] = json!(tops.and_then(|tops| tops.get(&post.id)));
            Ok(value)
        })
        .collect::<Result<_, StoreError>>()?;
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
        // The summary is the conversation's, not a message thread's: a thread has none.
        "summary": match direct_in {
            Some(_) => summary_json(&crate::store::SummaryView::none()),
            None => summary_json(&store.topic_summary(topic.root.id)?),
        },
        "continues": continues,
        "continued_in": continued_in,
        // The standing topic a thread inside a Direct conversation is in.
        "direct_in": direct_in,
        // Where it is placed, as the inbox gives it (t-1257).
        "place": thread.place(),
        // The role of the standing topic it is, or is in: whom a reply in it is to (t-1147).
        "direct_role": store.standing_role(direct_in.unwrap_or(topic.root.id))?,
        // Until activations and live sessions are recorded, nobody reads.
        "reading": [],
        "refs": super::refs::of(store, &topic)?,
        // Its part of its channel's shelf (console-api.md, The channel's shelf).
        "shelf": super::shelf::of_topic(store, topic.root.id)?,
        "ci_failed": ci_failed(store, &topic)?,
        "ticket_repo": match topic.root.ticket {
            Some(ticket) => json!(store.ticket(ticket)?.repo),
            None => Value::Null,
        },
        // What the owner's park bar offers (t-618): null off a park thread.
        "park_offer": match topic.root.ticket.filter(|_| topic.root.kind == PostKind::Park) {
            Some(ticket) => json!(store.park_offer(ticket)?.word()),
            None => Value::Null,
        },
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(Some(value))
}

/// A thread's `summary`: the stored row's `text`, `upto` and `at` (each
/// null with none), `pending` while a job is queued or running, and the
/// newest job's `error` when it failed.
pub fn summary_json(view: &crate::store::SummaryView) -> Value {
    json!({
        "text": view.text,
        "upto": view.upto,
        "at": view.at.map(|at| at.0),
        "pending": view.pending.is_some(),
        "error": view.error,
    })
}

/// `{pr, pr_url}` of the topic's ticket while its last record is a
/// `ci_failed` park, else null. The console adds its line on merging past
/// a failing check under a question to the owner in such a thread
/// (console-api.md, the cards table): the words are the console's.
fn ci_failed(store: &Store, topic: &Topic) -> Result<Value, StoreError> {
    let Some(id) = topic.root.ticket else {
        return Ok(Value::Null);
    };
    let rows = store.events(id)?;
    let parked = crate::store::last_record(&rows)
        .is_some_and(|row| row.name == "parked" && row.payload["reason"] == "ci_failed");
    if !parked {
        return Ok(Value::Null);
    }
    let events: Vec<Event> = rows
        .iter()
        .map(|row| {
            Event::from_row(row).unwrap_or_else(|_| Event::Other {
                name: row.name.clone(),
                payload: row.payload.clone(),
            })
        })
        .collect();
    let pr = Facts::fold(&events).pr.map(|pr| pr.0);
    let repo = store.ticket(id)?.repo;
    Ok(json!({
        "pr": pr,
        "pr_url": pr.map(|n| format!("https://github.com/{repo}/pull/{n}")),
    }))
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
    // The standing topic is Direct with its role by what it is, so it stays
    // in this stream whoever is tagged into it (roles.md section 10; t-1257).
    let standing = store.standing_topic(role)?;
    let mut unread = channel::Unread::new(store, roles, Some(channel::Channel::Role(role.into())))?;
    let mut listed: Vec<Thread> = Vec::new();
    // The activity over all its Direct threads, one entry per role as in a
    // thread: `working` first, then the newest `since`, as the conversation
    // should show the latest (D-278-1).
    let mut activity: Vec<(u8, i64, String)> = Vec::new();
    let mut more = false;
    visit_threads(store, |thread| {
        unread.add(&thread);
        if !thread.direct_with(role) && Some(thread.topic.root.id) != standing {
            return Ok(());
        }
        for entry in activity_entries(store, &thread.topic)? {
            match activity.iter_mut().find(|(_, _, role)| *role == entry.2) {
                Some(held) if (entry.0, Reverse(entry.1)) < (held.0, Reverse(held.1)) => {
                    *held = entry;
                }
                Some(_) => {}
                None => activity.push(entry),
            }
        }
        if before.is_none_or(|before| thread.topic.root.id < before) {
            listed.push(thread);
            listed.sort_by_key(|thread| Reverse(thread.topic.root.id));
            if listed.len() > STARTED_PAGE {
                listed.truncate(STARTED_PAGE);
                more = true;
            }
        }
        Ok(())
    })?;
    activity.sort_by(|a, b| (a.0, Reverse(a.1), &a.2).cmp(&(b.0, Reverse(b.1), &b.2)));
    let activity: Vec<Value> = activity.iter().map(entry_json).collect();
    let next_before = listed
        .last()
        .filter(|_| more)
        .map(|thread| thread.topic.root.id);
    listed.reverse();
    let topics = listed
        .iter()
        .map(|thread| thread_summary(store, roles, thread))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(json!({
        "role": role,
        // The role's standing topic with the owner (roles.md section 10).
        "standing": standing,
        // Each of its top-level messages that has a thread (D-998-1).
        "threads": dm::standing_threads(store, standing)?,
        "topics": topics,
        "next_before": next_before,
        "activity": activity,
        "unread": unread.json(),
    })))
}

/// The Needs you count, as `nav.needs_you` gives it: the app's badge.
pub fn needs_you_count(store: &Store) -> Result<usize, StoreError> {
<<<<<<< HEAD
    let all = live_threads(store)?;
    let owed = all.iter().filter(|t| t.topic.open && t.owed()).count();
    Ok(owed + owner_parks(store)?.len() + store.pending_answers()?.len())
}

/// `GET /api/nav`. `paused` is whether launching is paused.
pub fn nav(store: &Store, roles: &[&str], paused: bool) -> Result<Value, StoreError> {
    let live = live_threads(store)?;
    let open: Vec<&Thread> = live.iter().filter(|thread| thread.topic.open).collect();
    // Use topic_last for closed-thread activity without reading closed threads.
    // A record of the owner's words that waits to be confirmed needs the
    // owner too (identities.md section 4a).
    let pending_answers = store.pending_answers()?.len();
    let needs_you = open.iter().filter(|thread| thread.owed()).count()
        + owner_parks(store)?.len()
        + pending_answers;
    let today = super::tickets::start_of_day(store);
    let merged_today = store
        .events_since(today)?
        .iter()
        .filter(|row| row.name == "merge.done")
        .count();
    let works = store
        .works()?
        .iter()
        .map(|work| {
            let held: Vec<&&Thread> = open.iter().filter(|thread| in_work(thread, work)).collect();
            // Waiting: it holds open threads and no role is sent a post in
            // any of them that it has not written after.
            let waiting = !held.is_empty()
                && held.iter().all(|thread| {
                    thread
                        .topic
                        .subscribers
                        .iter()
                        .all(|name| name == OWNER || thread.topic.waiting_on(name).is_none())
                });
            let unread = held.iter().filter(|thread| thread.unread()).count();
            let last_at = store.work_last(work.id)?;
            Ok(json!({
                "slug": work.slug,
                "name": work.name,
                // Not in the contract: the app still sorts its channels by it
                // until t-786. A channel with a keeper reads `stream`.
                "kind": if work.keeper.is_some() { "stream" } else { "work" },
                "scope": work.scope,
                "keeper": work.keeper,
                "open": held.len(),
                "needs_you": held.iter().filter(|thread| thread.owed()).count(),
                "waiting": waiting,
                // A hidden channel's row is here, with no unread, for "Hidden channels", the box's
                // # panel and a slug to resolve against (Amendment 2026-12-06 (10)).
                "unread": if work.hidden { 0 } else { unread },
                "hidden": work.hidden,
                "last_at": last_at,
            }))
        })
        .collect::<Result<Vec<Value>, StoreError>>()?;
    let is_general = |thread: &Thread| thread.mine() && thread.general(roles);
    let general: Vec<&&Thread> = open.iter().filter(|thread| is_general(thread)).collect();
    let general_last = store.general_last(roles)?;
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
            // The role's own state over those threads: `working` before
            // `has_it`, then the newest `since` (D-278-1).
            let mut activity: Option<(u8, i64)> = None;
            for thread in open.iter().filter(|thread| thread.direct_with(role)) {
                for (state, since, who) in activity_entries(store, &thread.topic)? {
                    if who == *role
                        && activity.is_none_or(|(held, at)| (state, Reverse(since)) < (held, Reverse(at)))
                    {
                        activity = Some((state, since));
                    }
                }
            }
            // The newest post in any Direct thread with the role, open or
            // closed: none, and the role has no thread with the owner.
            let last_at = store.direct_last(role)?;
            // Until live sessions are recorded, nobody reads.
            Ok(json!({
                "role": role,
                "needs_you": owed,
                "last_at": last_at,
                "reading": false,
                "unread": unread,
                "mark": marks[*role].mark,
                "activity": activity.map(|(state, _)| if state == 0 { "working" } else { "has_it" }),
            }))
        })
        .collect::<Result<Vec<Value>, StoreError>>()?;
    let pictures = store.picture_hashes()?;
    let role_marks: serde_json::Map<String, Value> = marks
        .iter()
        .map(|(role, mark)| {
            (
                role.clone(),
                json!({ "mark": mark.mark, "picture": pictures.get(role) }),
            )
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
        "pending_answers": pending_answers,
        "merged_today": merged_today,
        "open_tickets": store.open_ticket_count()?,
        "works": works,
        "general": {
            "open": general.len(),
            "needs_you": general.iter().filter(|thread| thread.owed()).count(),
            "unread": general.iter().filter(|thread| thread.unread()).count(),
            "last_at": general_last,
        },
        "direct": direct,
        "roles": role_marks,
        "owner": { "picture": pictures.get(OWNER) },
        "system": { "state": state },
    }))
}
=======
    Ok(store.owner_needs_roots(false)?.len()
        + owner_parks(store)?.len()
        + store.pending_answers()?.len())
}

#[cfg(test)]
#[path = "topics/nav_legacy.rs"]
mod nav_legacy;
>>>>>>> 651fe59b24ab2444843429b45d7b29e58671da97

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::ports::clock::Clock;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::{Activating, Ended, Exit, NewPost, Started, Subject};

    const ROLES: [&str; 2] = ["flywheel", "switchyard"];

    fn store() -> (Store, Arc<FakeClock>) {
        let (store, clock) = crate::store::testing::store();
        let mut routing = crate::store::testing::routing();
        for role in ROLES {
            routing.activating.insert(
                role.to_string(),
                Activating {
                    wake_on: Vec::new(),
                    max_parallel: 4,
                    max_minutes: 60,
                    max_tokens_per_day: None,
                    improve_every_hours: 0,
                    always_max_bytes: 8000,
                },
            );
        }
        (store.with_routing(routing), clock)
    }

    fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>, tags: &[&str]) -> Post {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: "Text.".to_string(),
        };
        let tags: Vec<String> = tags.iter().map(ToString::to_string).collect();
        store.new_post_tagged(&new, &tags).unwrap()
    }

    /// Run a job of `role` started by the post `subject`: the one queued
    /// for it, or one started by hand. Its id.
    fn run(store: &Store, role: &str, subject: i64) -> i64 {
        let queued = store
            .activations(Some(role), None)
            .unwrap()
            .into_iter()
            .find(|row| {
                row.state == crate::store::ActivationState::Queued
                    && row.subject.ends_with(&format!(":{subject}"))
            });
        let id = match queued {
            Some(row) => row.id,
            None => {
                let subject = Subject::parse(&format!("post:{subject}")).unwrap();
                store.start_activation(role, subject, "owner").unwrap().id
            }
        };
        let started = Started {
            key: format!("A-{id}"),
            ..Started::default()
        };
        store.mark_running(id, &started).unwrap();
        id
    }

    fn stop(store: &Store, id: i64) {
        store
            .end_activation(id, Exit::Stopped, &Ended::default())
            .unwrap();
    }

    fn activity_of(store: &Store, root: i64) -> Value {
        activity(store, &store.topic(root).unwrap()).unwrap()
    }

    fn later(clock: &FakeClock) -> i64 {
        clock.advance(Duration::from_secs(60));
        clock.now().0
    }

    fn entry(role: &str, state: &str, since: i64) -> Value {
        json!({"role": role, "state": state, "since": since})
    }

    #[test]
    fn roles_running_names_each_running_activation_and_the_thread_it_works_in() {
        let (store, clock) = store();
        assert_eq!(roles_running(&store).unwrap(), Vec::<Value>::new());
        let root = post(&store, OWNER, "flywheel", None, &[]).id;
        let reply = post(&store, "flywheel", "all", Some(root), &[]).id;
        let title = store.topic(root).unwrap().title();
        // Started by a post inside the thread: the thread is the root's.
        let first = later(&clock);
        run(&store, "flywheel", reply);
        // An `improve` run: no thread started it.
        let second = later(&clock);
        let improve = store
            .start_activation("switchyard", Subject::parse("improve").unwrap(), "yardd")
            .unwrap()
            .id;
        let started = Started {
            key: format!("A-{improve}"),
            ..Started::default()
        };
        store.mark_running(improve, &started).unwrap();
        assert_eq!(
            roles_running(&store).unwrap(),
            vec![
                json!({"role": "flywheel", "topic": root, "title": title, "since": first}),
                json!({"role": "switchyard", "topic": null, "title": null, "since": second}),
            ]
        );
        stop(&store, improve);
        assert_eq!(
            roles_running(&store).unwrap().len(),
            1,
            "an ended one is gone"
        );
    }

    #[test]
    fn a_role_has_it_once_it_picks_up_and_works_while_its_job_runs_and_its_post_clears_it() {
        let (store, clock) = store();
        let root = post(&store, OWNER, "flywheel", None, &[]).id;
        assert_eq!(activity_of(&store, root), json!([]));
        let picked = later(&clock);
        store.pick_up("flywheel", &[root]).unwrap();
        assert_eq!(
            activity_of(&store, root),
            json!([entry("flywheel", "has_it", picked)])
        );
        let started = later(&clock);
        let job = run(&store, "flywheel", root);
        assert_eq!(
            activity_of(&store, root),
            json!([entry("flywheel", "working", started)]),
            "a role working that has also picked up is working, once"
        );
        stop(&store, job);
        assert_eq!(activity_of(&store, root)[0]["state"], "has_it");
        post(&store, "flywheel", "all", Some(root), &[]);
        assert_eq!(activity_of(&store, root), json!([]), "its post clears it");
        // The owner's next post, picked up again, is held again.
        let next = post(&store, OWNER, "all", Some(root), &[]).id;
        assert_eq!(activity_of(&store, root), json!([]));
        store.pick_up("flywheel", &[next]).unwrap();
        assert_eq!(activity_of(&store, root)[0]["state"], "has_it");
    }

    #[test]
    fn two_roles_working_are_listed_by_the_earlier_start_and_the_first_hands_over_when_it_stops() {
        let (store, clock) = store();
        let root = post(&store, OWNER, "all", None, &["switchyard", "flywheel"]).id;
        let first = later(&clock);
        let job = run(&store, "flywheel", root);
        let second = later(&clock);
        run(&store, "switchyard", root);
        assert_eq!(
            activity_of(&store, root),
            json!([
                entry("flywheel", "working", first),
                entry("switchyard", "working", second)
            ])
        );
        stop(&store, job);
        assert_eq!(
            activity_of(&store, root),
            json!([entry("switchyard", "working", second)])
        );
    }

    #[test]
    fn a_tie_on_time_goes_to_the_role_the_owners_post_names_first() {
        let (store, _clock) = store();
        let root = post(&store, OWNER, "all", None, &["switchyard", "flywheel"]).id;
        store.pick_up("flywheel", &[root]).unwrap();
        store.pick_up("switchyard", &[root]).unwrap();
        let listed = activity_of(&store, root);
        let roles: Vec<&str> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["switchyard", "flywheel"]);
    }

    #[test]
    fn a_role_working_is_listed_before_one_that_has_held_it_longer() {
        let (store, clock) = store();
        let root = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
        store.pick_up("flywheel", &[root]).unwrap();
        let started = later(&clock);
        let job = run(&store, "switchyard", root);
        assert_eq!(
            activity_of(&store, root),
            json!([
                entry("switchyard", "working", started),
                entry("flywheel", "has_it", 1_000)
            ])
        );
        stop(&store, job);
        assert_eq!(
            activity_of(&store, root),
            json!([entry("flywheel", "has_it", 1_000)])
        );
    }

    #[test]
    fn a_job_a_post_in_a_park_thread_started_shows_its_role_working_there() {
        let (store, clock) = store();
        let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
        let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
        store.append_event(ticket, "parked", &payload).unwrap();
        // A park thread of old (t-697): a park opens none now.
        let root = store.old_park_root(ticket).unwrap();
        let taker = store.post(root).unwrap().addressee;
        let seq = store
            .events(ticket)
            .unwrap()
            .iter()
            .rev()
            .find(|event| event.name == "parked")
            .unwrap()
            .seq;
        let reply = NewPost {
            sender: OWNER.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: Some(root),
            body: "Go on.".to_string(),
        };
        store.new_post(&reply).unwrap();
        assert_eq!(activity_of(&store, root), json!([]));
        let started = later(&clock);
        let queued = store
            .activations(Some(&taker), None)
            .unwrap()
            .into_iter()
            .find(|row| row.subject == format!("park:{seq}"))
            .unwrap();
        let key = Started {
            key: "A-park".to_string(),
            ..Started::default()
        };
        store.mark_running(queued.id, &key).unwrap();
        assert_eq!(
            activity_of(&store, root),
            json!([entry(&taker, "working", started)])
        );
    }

    #[test]
    fn a_repo_decision_with_no_ticket_carries_its_repo_for_the_apps_pr_links() {
        let (store, _) = store();
        let asked = crate::store::NewReach {
            reach: Some(crate::store::ReachKind::Repo),
            repo: Some("example/yard".to_string()),
            doc: Some("docs/design/worker.md".to_string()),
            doc_ticket: None,
            replaces: None,
            major: false,
            repos: vec!["example/yard".to_string()],
        };
        let new = NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Decision,
            ticket: None,
            reply_to: None,
            body: "Merged in PR #1589".to_string(),
        };
        let root = store.new_post_reaching(&new, Some(&asked)).unwrap();
        let thread = one(&store, &ROLES, root.id).unwrap().unwrap();
        assert_eq!(thread["ticket_repo"], json!(null));
        assert_eq!(thread["posts"][0]["repo"], json!("example/yard"));
        // A post with no reach has none.
        let plain = store.new_post(&NewPost {
            kind: PostKind::Post,
            addressee: None,
            reply_to: Some(root.id),
            body: "ok".to_string(),
            ..new
        });
        let plain = plain.unwrap();
        let thread = one(&store, &ROLES, root.id).unwrap().unwrap();
        let reply = thread["posts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|post| post["id"] == json!(plain.id))
            .unwrap();
        assert_eq!(reply["repo"], json!(null));
    }

    #[test]
    fn a_thread_names_the_pull_request_while_its_ticket_is_parked_on_a_failing_check() {
        let (store, _) = store();
        let ticket = crate::store::testing::ticket(&store, "one", &[]);
        let id = ticket.id;
        store
            .append_event(id, "open_pr.done", &json!({"pr": 42}))
            .unwrap();
        let ask = |body: &str| NewPost {
            sender: "flywheel".to_string(),
            addressee: Some(OWNER.to_string()),
            kind: PostKind::Question,
            ticket: Some(id),
            reply_to: None,
            body: body.to_string(),
        };
        // Before the park: nothing to add.
        let before = store.new_post(&ask("Merge past it?")).unwrap().id;
        assert_eq!(
            one(&store, &ROLES, before).unwrap().unwrap()["ci_failed"],
            Value::Null
        );

        let payload = json!({"step": "wait_ci", "reason": "ci_failed", "seen": "red", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        let root = store
            .new_post(&ask("Merge past the failing check?"))
            .unwrap()
            .id;
        let url = format!("https://github.com/{}/pull/42", ticket.repo);
        assert_eq!(
            one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
            json!({"pr": 42, "pr_url": url})
        );
        // The ticket's repo rides along for the app's `PR #<n>` links.
        assert_eq!(
            one(&store, &ROLES, root).unwrap().unwrap()["ticket_repo"],
            json!(ticket.repo)
        );
        // An annotation after the park leaves it the last record.
        store
            .append_event(id, "ticket.marked", &json!({"by": "flywheel"}))
            .unwrap();
        assert_eq!(
            one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"]["pr"],
            42
        );

        // The park ends: the line goes.
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        assert_eq!(
            one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
            Value::Null
        );

        // Another reason does not count.
        let payload = json!({"step": "build", "reason": "round_limit", "seen": "", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        assert_eq!(
            one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
            Value::Null
        );
    }

    #[test]
    fn the_owners_post_lists_who_picked_it_up_and_whether_all_it_names_did() {
        let (store, clock) = store();
        let both = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
        let none = post(&store, OWNER, "flywheel", None, &[]).id;
        let read = |id: i64| {
            let thread = one(&store, &ROLES, id).unwrap().unwrap();
            thread["posts"][0].clone()
        };
        assert_eq!(
            (&read(none)["picked_up"], &read(none)["picked_up_by_all"]),
            (&json!([]), &json!(false))
        );
        store.pick_up("flywheel", &[both]).unwrap();
        assert_eq!(
            (&read(both)["picked_up"], &read(both)["picked_up_by_all"]),
            (&json!([{"role": "flywheel", "at": 1_000}]), &json!(false))
        );
        let at = later(&clock);
        store.pick_up("switchyard", &[both]).unwrap();
        assert_eq!(
            read(both)["picked_up"][1],
            json!({"role": "switchyard", "at": at})
        );
        assert_eq!(read(both)["picked_up_by_all"], true);
        // A role's post lists none.
        let reply = post(&store, "flywheel", "all", Some(both), &[]).id;
        let thread = one(&store, &ROLES, both).unwrap().unwrap();
        let reply = thread["posts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|post| post["id"] == reply)
            .unwrap();
        assert_eq!(reply["picked_up"], json!([]));
    }

    #[test]
    fn an_admin_wait_for_a_role_turns_the_owners_post_picked_up_by_that_role() {
        let (store, clock) = store();
        let note = post(&store, OWNER, "flywheel", None, &[]).id;
        let store = store.with_caller("admin");
        let pace = crate::cli::Pace {
            clock: clock.as_ref(),
            sleep: &|_| {},
        };
        let waited =
            crate::cli::wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
        assert_eq!(waited.value["posts"][0]["id"], note);
        let thread = one(&store, &ROLES, note).unwrap().unwrap();
        assert_eq!(
            (
                &thread["posts"][0]["picked_up"],
                &thread["posts"][0]["picked_up_by_all"]
            ),
            (&json!([{"role": "flywheel", "at": 1_000}]), &json!(true))
        );
    }

    #[test]
    fn direct_shows_the_roles_working_thread_and_among_equals_the_newest() {
        let (store, clock) = store();
        let one = post(&store, OWNER, "flywheel", None, &[]).id;
        let two = post(&store, OWNER, "flywheel", None, &[]).id;
        store.pick_up("flywheel", &[one]).unwrap();
        let newer = later(&clock);
        store.pick_up("flywheel", &[two]).unwrap();
        let direct = |store: &Store| direct(store, &ROLES, "flywheel", None).unwrap().unwrap();
        assert_eq!(
            direct(&store)["activity"],
            json!([entry("flywheel", "has_it", newer)])
        );
        let started = later(&clock);
        run(&store, "flywheel", one);
        assert_eq!(
            direct(&store)["activity"],
            json!([entry("flywheel", "working", started)])
        );
    }

    #[test]
    fn nav_gives_a_role_working_before_has_it_over_its_open_direct_threads() {
        let (store, clock) = store();
        let row = |store: &Store| {
            nav(store, &ROLES, false).unwrap()["direct"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["role"] == "flywheel")
                .unwrap()["activity"]
                .clone()
        };
        assert_eq!(row(&store), Value::Null);
        let one = post(&store, OWNER, "flywheel", None, &[]).id;
        let two = post(&store, OWNER, "flywheel", None, &[]).id;
        store.pick_up("flywheel", &[one]).unwrap();
        later(&clock);
        store.pick_up("flywheel", &[two]).unwrap();
        assert_eq!(row(&store), json!("has_it"));
        // A job on the older thread outranks the newer pick-up.
        later(&clock);
        run(&store, "flywheel", one);
        assert_eq!(row(&store), json!("working"));
        // Another role's work in the thread is not the role's own.
        let other = post(&store, OWNER, "switchyard", None, &[]).id;
        store.pick_up("switchyard", &[other]).unwrap();
        let direct = nav(&store, &ROLES, false).unwrap()["direct"].clone();
        let of = |role: &str| {
            direct
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["role"] == role)
                .unwrap()["activity"]
                .clone()
        };
        assert_eq!(
            (of("flywheel"), of("switchyard")),
            (json!("working"), json!("has_it"))
        );
        // A closed thread has none.
        store.resolve_topic(other, "yardd", None).unwrap();
        let after = nav(&store, &ROLES, false).unwrap()["direct"].clone();
        assert_eq!(
            after
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["role"] == "switchyard")
                .unwrap()["activity"],
            Value::Null
        );
    }

    /// Each owner post of `root`'s thread with its `picked_up_by_all`.
    fn by_all(store: &Store, root: i64) -> Vec<(i64, bool)> {
        let thread = one(store, &ROLES, root).unwrap().unwrap();
        thread["posts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|post| post["from"] == OWNER || post["sender"] == OWNER)
            .map(|post| {
                (
                    post["id"].as_i64().unwrap(),
                    post["picked_up_by_all"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_reply_counts_the_roles_still_owing_from_an_earlier_post() {
        let (store, _clock) = store();
        // A thread to flywheel, then the owner's reply to all that tags
        // switchyard: both owe, so both must pick it up.
        let root = store
            .new_post(&NewPost {
                sender: "switchyard".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Which?".to_string(),
            })
            .unwrap()
            .id;
        let reply = post(&store, OWNER, "all", Some(root), &["switchyard"]).id;
        store.pick_up("switchyard", &[reply]).unwrap();
        assert_eq!(by_all(&store, root), [(reply, false)]);
        store.pick_up("flywheel", &[reply]).unwrap();
        assert_eq!(by_all(&store, root), [(reply, true)]);
    }

    #[test]
    fn an_owner_reply_to_all_with_no_tags_counts_the_roles_an_earlier_post_tagged() {
        let (store, _clock) = store();
        let root = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
        let reply = post(&store, OWNER, "all", Some(root), &[]).id;
        store.pick_up("flywheel", &[root, reply]).unwrap();
        assert_eq!(by_all(&store, root), [(root, false), (reply, false)]);
        store.pick_up("switchyard", &[root, reply]).unwrap();
        assert_eq!(by_all(&store, root), [(root, true), (reply, true)]);
    }
    #[test]
    fn nav_keeps_tagged_standing_topic_in_direct_not_general() {
        let (store, clock) = store();
        let root = store.open_standing_topic("flywheel").unwrap();
        clock.advance(Duration::from_secs(1));
        let reply = post(&store, OWNER, "all", Some(root), &["switchyard"]);
        let nav = nav(&store, &ROLES, false).unwrap();
        let direct = nav["direct"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["role"] == "flywheel")
            .unwrap();
        assert_eq!(direct["last_at"], reply.at.0);
        assert!(nav["general"]["last_at"].is_null());
    }
    #[test]
    fn nav_general_last_excludes_standing_topic_of_removed_role() {
        let (store, clock) = store();
        let root = store.open_standing_topic("flywheel").unwrap();
        clock.advance(Duration::from_secs(1));
        post(&store, OWNER, "all", Some(root), &[]);
        assert!(nav(&store, &["switchyard"], false).unwrap()["general"]["last_at"].is_null());
    }
    #[test]
    fn nav_general_last_excludes_resolved_yardd_notice() {
        let (store, clock) = store();
        let alert = store
            .new_post(&NewPost {
                sender: "yardd".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "Alert".into(),
            })
            .unwrap();
        assert_eq!(
            nav(&store, &ROLES, false).unwrap()["general"]["last_at"],
            alert.at.0
        );
        clock.advance(Duration::from_secs(1));
        store.resolve_topic(alert.id, "yardd", None).unwrap();
        assert!(nav(&store, &ROLES, false).unwrap()["general"]["last_at"].is_null());
    }
}
