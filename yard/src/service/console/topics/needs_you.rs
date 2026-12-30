//! The Needs you list, `GET /api/needs-you`, and its count
//! (console-api.md, Read endpoints): the threads and parks that wait on the
//! owner, the alerts and the answers to confirm. Edit it to change what the
//! list holds, its order or what it counts; how a thread's summary is drawn
//! is not decided here.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{Thread, inbox, last_at, shown, summary_with};
use crate::conductor::STOP_AT;
use crate::store::{OWNER, PostFilter, PostKind, Store, StoreError, Topic};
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
    let jobs = store.running_activations()?;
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
    let thread_of = |root: i64| live.iter().find(|thread| thread.topic.root.id == root);
    let mut owed: Vec<&Topic> = open
        .iter()
        .filter(|topic| topic.needs(OWNER).is_some())
        .collect();
    owed.sort_by_key(|topic| (last_at(topic), topic.root.id));
    let topics_open = owed
        .into_iter()
        .map(|topic| {
            let mut value = summary_with(store, topic, Some(jobs))?;
            value["asked_by"] = json!(asked_by.get(&topic.root.id));
            value["work"] = json!(store.work_of(topic.root.id)?.map(|work| work.slug));
            if let Some(thread) = thread_of(topic.root.id) {
                value["unread"] = json!(thread.unread());
                value["last_from"] = json!(thread.last().sender);
                value["place"] = json!(thread.place());
                inbox::direct(&mut value);
            }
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
    // Each record that waits to be confirmed is its confirm card in Needs
    // you, the longest waiting first (app.md, Needs you).
    let waiting: Vec<Value> = store
        .pending_answers()?
        .iter()
        .map(super::super::recorded_row)
        .collect();
    Ok(json!({ "topics": topics, "alerts": alerts, "recorded_answers": waiting }))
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
    let owed = store.owner_needs_roots(false)?.len();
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
