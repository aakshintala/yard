//! The topic reads of the console API: `GET /api/needs-you`,
//! `GET /api/inbox` (in `inbox`), `GET /api/topics` and `GET /api/topics/{id}`
//! (`docs/design/console-api.md`). The console shows only topics the owner
//! takes part in, as the board counts taking part.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::tickets::repo_name;
use crate::store::{
    DmMarks, OWNER, Post, PostKind, QuestionBody, StandupState, Store, StoreError, Topic, Work,
    direct_by_subscribers, resolves,
};
use crate::types::{TicketId, Timestamp};

pub mod between;
pub mod channel;
#[cfg(test)]
mod cost_tests;
mod direct;
pub mod dm;
#[cfg(test)]
mod equivalence_tests;
#[cfg(test)]
mod history_cost_tests;
pub mod inbox;
mod list;
mod nav;
mod needs_you;
#[cfg(test)]
mod read_legacy;
pub mod search;
mod show;
mod standup;
#[cfg(test)]
mod standup_tests;
pub use nav::nav;
pub use needs_you::{needs_you, needs_you_count};
use needs_you::{needs_you_with, owner_parks};
pub use show::summary_json;
use show::{
    answers, ci_failed, pointer, post_json, question_json, thread_summary, thread_summary_with,
};

/// Closed topics to a page of `GET /api/topics`.
pub const PAGE: usize = 20;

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

/// The title and place (see `Thread::place`) of the topic of root `root`,
/// reading its replies only when its root is a turn message.
pub(super) fn title_and_place(store: &Store, root: i64) -> Result<(String, String), StoreError> {
    let mut topic = store.topic_head(root)?;
    if topic.root.turn {
        topic = store.topic(root)?;
    }
    // `Thread::read` also reads its marks and reactions, which cost its
    // replies and place nothing.
    let thread = Thread {
        standing: store.standing_role(root)?,
        split_role: store.split_direct_role(root)?,
        inside: false,
        work: store.work_of(root)?,
        key: None,
        read: None,
        reacted: None,
        triage_note: store.is_triage_note(root)?,
        standup: None,
        topic,
        dm: None,
        marks: BTreeMap::new(),
    };
    Ok((thread.topic.shown_title(), thread.place()))
}

/// The topic's replies as the owner's lists count them: no `event` and no
/// turn message.
fn without_events(mut topic: Topic) -> Topic {
    topic
        .replies
        .retain(|post| post.kind != PostKind::Event && !post.turn);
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

/// How many posts follow the one it is shown as starting with.
fn replies_shown(topic: &Topic) -> usize {
    topic.replies.len() - usize::from(topic.shown_root().id != topic.root.id)
}

/// The topic summary: the shape needs-you and the lists share.
fn summary(store: &Store, topic: &Topic) -> Result<Value, StoreError> {
    summary_with(store, topic, None)
}

fn summary_with(
    store: &Store,
    topic: &Topic,
    jobs: Option<&[crate::store::Activation]>,
) -> Result<Value, StoreError> {
    let root = &topic.root;
    let question = question(topic);
    let label = match (&question, root.ticket) {
        (Some(question), _) if !question.topic.is_empty() => question.topic.clone(),
        (_, Some(ticket)) => repo_name(&store.ticket(ticket)?.repo).to_string(),
        (Some(_), None) => "question".to_string(),
        (None, None) => "note".to_string(),
    };
    // `id`, `ticket` and `label` are the thread's own; the rest is read off
    // the post it is shown as starting with (Turn messages).
    let first = topic.shown_root();
    let title = topic.shown_title();
    let last = match topic.replies.last() {
        Some(post) => post.headline(),
        None => title.clone(),
    };
    let closing = closing(topic);
    Ok(json!({
        "id": root.id,
        "kind": first.kind.word(),
        "at": first.at.0,
        "last_at": last_at(topic).0,
        "from": first.sender,
        "to": first.addressee,
        "ticket": root.ticket.map(|ticket| ticket.to_string()),
        "ticket_title": topic.ticket_title,
        "label": label,
        "keep_list": question.as_ref().is_some_and(|question| question.keep_list),
        "title": title,
        "state": if topic.open { "open" } else { "closed" },
        "owes": topic.needs(OWNER).map(|_| OWNER),
        "replies": replies_shown(topic),
        "last": last,
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
        "activity": match jobs {
            Some(jobs) => json!(activity_entries_with(store, topic, jobs)?.iter().map(entry_json).collect::<Vec<_>>()),
            None => activity(store, topic)?,
        },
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
                // A thread with nothing to show reads as none.
                Ok(topic) => Some(topic).filter(|topic| !topic.shown_root().turn),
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
                "title": topic.as_ref().map(Topic::shown_title),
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
    let jobs = store.running_activations()?;
    activity_entries_with(store, topic, &jobs)
}

/// Request-wide running jobs, shared by every Direct activity candidate.
fn activity_entries_with(
    store: &Store,
    topic: &Topic,
    jobs: &[crate::store::Activation],
) -> Result<Vec<(u8, i64, String)>, StoreError> {
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let mut held: Vec<(u8, i64, String)> = Vec::new();
    for job in jobs {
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
            None => held.push((0, since, job.role.clone())),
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
    /// The threads of it the owner marked unread, by root, with each mark's
    /// number (console-api.md, Unread).
    marks: BTreeMap<i64, i64>,
    /// The role it is Direct with by what it is, not by who subscribes
    /// (t-1257): the role of the standing topic it is, or a thread inside.
    standing: Option<String>,
    /// Role recorded for an unchannelled split, which is not itself a conversation.
    split_role: Option<String>,
    /// It is a thread inside a standing topic (D-998-1), not the topic.
    inside: bool,
    /// The stand-up whose thread it is, if any.
    standup: Option<StandupState>,
}

impl Thread {
    fn read(store: &Store, topic: Topic) -> Result<Thread, StoreError> {
        let root = topic.root.id;
        let read = dm::read_of(store, &topic)?;
        let dm = store.dm_marks(root, &topic.replies)?;
        let inside = dm::standing_of(store, &topic)?;
        let standing = store.standing_role(inside.unwrap_or(root))?;
        let split_role = store.split_direct_role(root)?;
        let topic = without_events(topic);
        Ok(Thread {
            marks: store.unread_marks_in(root)?,
            standing,
            split_role,
            inside: inside.is_some(),
            work: store.work_of(root)?,
            key: store.key_of(root)?,
            read,
            reacted: store.reacted_to_owner_at(root)?,
            triage_note: store.is_triage_note(root)?,
            standup: store.standup_state(root)?,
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
        if let Some(role) = &self.split_role {
            return role.clone();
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
        if let Some(split) = &self.split_role {
            return split == role;
        }
        direct_by_subscribers(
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
        self.standing
            .clone()
            .or_else(|| self.split_role.clone())
            .or_else(|| {
                roles
                    .iter()
                    .find(|role| self.direct_with(role))
                    .map(|role| role.to_string())
            })
    }

    /// Whether `post` is one never shown: a turn message, or a standing
    /// topic's root, `yardd`'s note (t-1257).
    fn hides(&self, post: &Post) -> bool {
        post.turn || self.standing.is_some() && !self.inside && post.id == self.topic.root.id
    }

    /// Every post of it is hidden: it is in no list and reads as none.
    fn empty(&self) -> bool {
        self.topic.root.turn && self.topic.replies.is_empty()
    }

    /// `post`'s first line as a list shows it: a standing topic's root reads
    /// as the topic's title, its role.
    fn line_of(&self, post: &Post) -> String {
        match self.hides(post) {
            true => self.topic.shown_title(),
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
    /// mark (D-998-1), and its root, which is never shown, never counts.
    fn unread(&self) -> bool {
        !self.unread_roots().is_empty()
    }

    /// The threads inside a standing topic that have a mark of their own to
    /// move with it: those with replies, and those marked unread.
    fn threads_inside(&self) -> std::collections::BTreeSet<i64> {
        let tops = self.dm.iter().flat_map(|dm| dm.tops.values());
        tops.chain(self.marks.keys())
            .copied()
            .filter(|top| *top != self.topic.root.id)
            .collect()
    }

    /// Whether the owner marked it, or a thread inside it, unread.
    fn marked(&self) -> bool {
        !self.marks.is_empty()
    }

    /// The roots of what is unread in it, by [`Thread::unread`]'s rule: its own root, or for a
    /// standing topic each thread inside it with an unread post, by its top-level message, and
    /// the conversation itself (its root) when a message outside any thread is unread (D-998-1).
    fn unread_roots(&self) -> Vec<i64> {
        // A marked thread is unread whether the owner follows it or not.
        let mut roots = self.unread_through(i64::MAX);
        roots.extend(self.marks.keys());
        roots.into_iter().collect()
    }

    /// How many threads a role's count and a Mark all read take it as: each marked thread in it,
    /// and one more when anything else in it is unread (console-api.md, Unread; D-1522-1).
    fn unread_count(&self) -> usize {
        let unread = self.unread_through(i64::MAX);
        let beside = unread.iter().any(|root| !self.marks.contains_key(root));
        self.marks.len() + usize::from(beside)
    }

    /// The roots of [`Thread::unread_roots`] whatever is marked: those with an unread post at or
    /// before `through`, and its own root for an unread reaction. None when the owner is not
    /// subscribed.
    fn unread_through(&self, through: i64) -> std::collections::BTreeSet<i64> {
        let mut roots = std::collections::BTreeSet::new();
        if !self.subscribed(OWNER) {
            return roots;
        }
        let read = self.read.map_or(0, |(post, _)| post);
        // Nothing before a settling counts: only what came after it.
        let after = self.unread_after();
        for post in std::iter::once(&self.topic.root).chain(&self.topic.replies) {
            if !self.hides(post)
                && self.tells_owner(post)
                && post.id > self.seen(post.id, read)
                && post.id > after
                && post.id <= through
            {
                let thread = self.dm.as_ref().and_then(|dm| dm.tops.get(&post.id));
                let own = self.marks.contains_key(&post.id).then_some(post.id);
                roots.insert(thread.copied().or(own).unwrap_or(self.topic.root.id));
            }
        }
        if self.reaction_unread() {
            roots.insert(self.topic.root.id);
        }
        roots
    }

    /// The owner's seen mark where post `id` is, `read` the thread's own.
    /// Whether a reaction to the owner's post, after the owner's last look and any settling,
    /// makes it unread (D-448-1). Whether the owner is subscribed is the caller's to check.
    fn reaction_unread(&self) -> bool {
        let looked = self.read.map(|(_, at)| at);
        let settled_at = self.topic.settled_by.as_ref().map_or(0, |event| event.at.0);
        self.reacted
            .is_some_and(|at| looked.is_none_or(|looked| at > looked) && at > settled_at)
    }

    /// The newest post the owner has not seen, by [`Thread::unread_roots`]'s rule for a post: not
    /// the owner's, after its thread's mark and after any settling. None when only a reaction
    /// made it unread, or it is read.
    fn newest_unread(&self) -> Option<&Post> {
        if !self.subscribed(OWNER) {
            return None;
        }
        let read = self.read.map_or(0, |(post, _)| post);
        let after = self.unread_after();
        std::iter::once(&self.topic.root)
            .chain(&self.topic.replies)
            .filter(|post| {
                !self.hides(post)
                    && self.tells_owner(post)
                    && post.id > self.seen(post.id, read)
                    && post.id > after
            })
            .max_by_key(|post| post.id)
    }

    /// The latest post among the threads marked unread inside it, and that
    /// thread's top-level message.
    fn newest_marked(&self) -> Option<(i64, &Post)> {
        std::iter::once(&self.topic.root)
            .chain(&self.topic.replies)
            .filter(|post| !self.hides(post))
            .filter_map(|post| {
                let tops = self.dm.as_ref().map(|dm| &dm.tops);
                let top = tops.and_then(|tops| tops.get(&post.id)).copied();
                let top = top.unwrap_or(post.id);
                self.marks.contains_key(&top).then_some((top, post))
            })
            .max_by_key(|(_, post)| post.id)
    }

    /// A post that can be unread: not the owner's, and in a stand-up one
    /// for the owner.
    fn tells_owner(&self, post: &Post) -> bool {
        post.sender != OWNER
            && self
                .standup
                .is_none_or(|state| state.for_owner(&self.topic, post))
    }

    /// The post up to which nothing is unread because the thread settled
    /// after it. A stand-up's chair closes right after the summary, so its
    /// close hides nothing.
    fn unread_after(&self) -> i64 {
        let settled = self.topic.settled_by.as_ref();
        match self.standup {
            Some(_) => 0,
            None => settled.map_or(0, |event| event.id),
        }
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

/// Visit threads without retaining the board's reply vectors.
#[cfg(test)]
fn visit_threads(
    store: &Store,
    mut visit: impl FnMut(Thread) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    store.visit_topics(|topic| visit(Thread::read(store, topic)?))
}

/// The threads the badge reads (nav, needs-you, inbox) can show, from
/// [`Store::live_topics`]: the open ones, the closed ones still unread,
/// expired permissions not yet seen, and the standing topics. Each read
/// builds it once and applies its own rule to it (t-1189).
fn live_threads(store: &Store) -> Result<Vec<Thread>, StoreError> {
    let mut threads = store
        .live_topics()?
        .into_iter()
        .map(|topic| Thread::read(store, topic))
        .collect::<Result<Vec<_>, _>>()?;
    threads.retain(|thread| !thread.empty());
    Ok(threads)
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

pub use list::list;
/// `GET /api/topics/{id}`; `None` for a post in no topic. Any topic is
/// readable, the owner a member or not.
pub fn one(store: &Store, roles: &[&str], id: i64) -> Result<Option<Value>, StoreError> {
    let topic = match dm::thread_of(store, id) {
        Ok(topic) => topic,
        Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let thread = Thread::read(store, topic.clone())?;
    if thread.empty() {
        return Ok(None);
    }
    let mut value = thread_summary(store, roles, &thread)?;
    // Events stay in the posts; turn messages do not.
    let mut topic = topic;
    topic.replies.retain(|post| !post.turn);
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
    let named: Vec<i64> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter_map(|post| post.ticket.map(|ticket| ticket.0))
        .collect();
    let ticket_titles = store.ticket_titles(&named)?;
    let posts: Vec<Value> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| !post.turn)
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
            // The ticket the post itself names: a message of a Direct conversation shows it.
            value["ticket"] = json!(post.ticket.map(|ticket| ticket.to_string()));
            value["ticket_title"] = json!(post.ticket.and_then(|t| ticket_titles.get(&t.0)));
            value["folded"] = json!(thread.standup.is_some_and(|state| {
                post.kind != PostKind::Event && standup::folded(state, &topic, post)
            }));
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
    let mut ready = super::tickets::ReadyList::default();
    let fields = json!({
        // The number of its newest mark, for the view's `/seen`; 0 unmarked.
        "mark": thread.marks.values().max().copied().unwrap_or(0),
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
        "direct_role": thread.standing.clone().or_else(|| thread.split_role.clone()),
        "direct_split": thread.split_role.is_some(),
        // Until activations and live sessions are recorded, nobody reads.
        "reading": [],
        "refs": super::refs::of(store, &topic, &mut ready)?,
        // Its part of its channel's shelf (console-api.md, The channel's shelf).
        "shelf": super::shelf::of_topic(store, topic.root.id, &mut ready)?,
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

pub use direct::direct;
#[cfg(test)]
#[path = "topics/nav_legacy.rs"]
mod nav_legacy;
#[cfg(test)]
#[path = "topics/nav_retired_tests.rs"]
mod nav_retired_tests;
#[cfg(test)]
#[path = "topics/nav_state_tests.rs"]
mod nav_state_tests;
#[cfg(test)]
mod tests;
