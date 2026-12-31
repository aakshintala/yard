//! The Needs you list, `GET /api/needs-you`, and its count
//! (console-api.md, Read endpoints): the threads and parks that wait on the
//! owner, the alerts and the answers to confirm. Edit it to change what the
//! list holds, its order or what it counts; how a thread's summary is drawn
//! is not decided here.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{Thread, inbox, label, last_at, question, shown, summary_with};
use crate::conductor::STOP_AT;
use crate::store::{OWNER, Post, PostFilter, PostKind, Store, StoreError, Topic};
use crate::types::Timestamp;

/// How far back `needs-you` reads alert posts.
const ALERT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// `GET /api/needs-you`.
pub(crate) fn needs_you(store: &Store) -> Result<Value, StoreError> {
    let live = store
        .owner_needs_roots(true)?
        .into_iter()
        .map(|root| Thread::read(store, store.topic(root)?))
        .collect::<Result<Vec<_>, StoreError>>()?;
    let jobs = store.active_activations()?;
    needs_you_with(store, &live, &jobs)
}

/// [`needs_you`] over `live`, the request's [`live_threads`].
pub(super) fn needs_you_with(
    store: &Store,
    live: &[Thread],
    jobs: &[crate::store::Activation],
) -> Result<Value, StoreError> {
    let all: Vec<Topic> = live
        .iter()
        .filter(|thread| thread.mine() && thread.topic.open)
        .map(|thread| thread.topic.clone())
        .collect();
    // What waits on the owner in each, the longest wait first: each open
    // question, and an alert at the root.
    let waits: BTreeMap<i64, Vec<Post>> = all
        .iter()
        .map(|topic| (topic.root.id, topic.owed(OWNER).cloned().collect()))
        .collect();
    let open = shown(all);
    let thread_of = |root: i64| live.iter().find(|thread| thread.topic.root.id == root);
    let mut owed: Vec<&Topic> = open
        .iter()
        .filter(|topic| !waits[&topic.root.id].is_empty())
        .collect();
    owed.sort_by_key(|topic| (last_at(topic), topic.root.id));
    let mut topics_open = Vec::new();
    for topic in owed {
        let mut value = summary_with(store, topic, Some(jobs))?;
        value["work"] = json!(store.work_of(topic.root.id)?.map(|work| work.slug));
        if let Some(thread) = thread_of(topic.root.id) {
            value["unread"] = json!(thread.unread());
            value["last_from"] = json!(thread.last().sender);
            value["place"] = json!(thread.place());
            inbox::direct(&mut value);
        }
        for post in &waits[&topic.root.id] {
            topics_open.push(entry(store, topic, &value, post)?);
        }
    }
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
    // Each record that waits to be confirmed is its confirm card in Needs
    // you, the longest waiting first (app.md, Needs you).
    let waiting: Vec<Value> = store
        .pending_answers()?
        .iter()
        .map(super::super::recorded_row)
        .collect();
    Ok(json!({ "topics": topics, "alerts": alerts, "recorded_answers": waiting }))
}

/// The Needs you entry for `post`, which waits on the owner in `topic`, over
/// `summary`, the thread's. The root's is the thread's summary as it is. A
/// question inside the thread is its own: `question` holds its id, while `id`
/// stays the thread's, which an app from before `question` opens. Its `kind`
/// is a word such an app offers no Dismiss for, since it would send `id` and
/// dismiss the root.
fn entry(store: &Store, topic: &Topic, summary: &Value, post: &Post) -> Result<Value, StoreError> {
    let mut value = summary.clone();
    value["asked_by"] = json!(post.sender);
    value["question"] = Value::Null;
    value["thread_title"] = Value::Null;
    if post.id == topic.root.id {
        return Ok(value);
    }
    let body = question(post);
    value["question"] = json!(post.id);
    value["thread_title"] = summary["title"].clone();
    value["kind"] = json!("reply_question");
    value["title"] = json!(post.headline());
    value["from"] = json!(post.sender);
    value["to"] = json!(post.addressee);
    value["at"] = json!(post.at.0);
    value["label"] = json!(label(
        store,
        body.as_ref(),
        post.ticket.or(topic.root.ticket)
    )?);
    value["keep_list"] = json!(body.is_some_and(|body| body.keep_list));
    Ok(value)
}

/// The parks the owner takes, the longest parked first. A park thread of
/// old the owner takes is one too: it is listed here, not as a thread.
pub(super) fn owner_parks(store: &Store) -> Result<Vec<crate::store::Park>, StoreError> {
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
    let posts = store.read_posts_since(
        &PostFilter {
            addressee: OWNER,
            after: store.post_id_before(since)?,
            kind: Some(PostKind::Alert),
            open_questions: false,
        },
        Some(since),
    )?;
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
    let alerts = store.round_alerts()?.into_iter().map(|alert| {
        let (ticket, round) = (alert.ticket, alert.round);
        let text = match alert.stop {
            true => format!(
                "{ticket} is stopped before review round {round} until a role acknowledges."
            ),
            false if round < STOP_AT => format!(
                "{ticket} is starting review round {round}; round {STOP_AT} waits for a role to acknowledge."
            ),
            false => format!("{ticket} is starting review round {round}."),
        };
        json!({
            "at": alert.at.0,
            "kind": "alert",
            "state": "open",
            "text": text,
            "ticket": ticket.to_string(),
            "topic": null,
        })
    });
    Ok(alerts.collect())
}

/// The Needs you count, as `nav.needs_you` gives it: the app's badge.
pub(crate) fn needs_you_count(store: &Store) -> Result<usize, StoreError> {
    let owed = store.owner_owed_count()?;
    Ok(owed + owner_parks(store)?.len() + store.pending_answers()?.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewPost;

    #[test]
    fn needs_you_reports_unread_and_the_latest_sender() {
        let (store, _) = crate::store::testing::store();
        let post = |sender: &str, kind, reply_to: Option<i64>| {
            store
                .new_post(&NewPost {
                    sender: sender.to_string(),
                    addressee: reply_to.is_none().then(|| OWNER.to_string()),
                    kind,
                    ticket: None,
                    reply_to,
                    body: "A message".to_string(),
                })
                .unwrap()
                .id
        };
        let root = post("flywheel", PostKind::Question, None);
        let reply = post("switchyard", PostKind::Post, Some(root));
        let read = needs_you(&store).unwrap();
        assert_eq!(read["topics"][0]["unread"], true);
        assert_eq!(read["topics"][0]["last_from"], "switchyard");
        store.mark_read(root, reply).unwrap();
        let read = needs_you(&store).unwrap();
        assert_eq!(read["topics"][0]["unread"], false);
        assert_eq!(read["topics"][0]["last_from"], "switchyard");
    }
}
