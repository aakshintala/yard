//! Threads inside a Direct conversation (D-998-1; console-api.md, Direct):
//! the thread a read or a seen mark of a post means, and each top-level
//! message's thread as the Direct read and the standing topic's read give it.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::store::{DmMarks, OWNER, Post, PostKind, Store, StoreError, Topic};

/// The thread `GET /api/topics/{id}` reads for post `id`: its thread inside
/// a standing topic when it is a post of one other than the root, else the
/// topic it is in.
pub fn thread_of(store: &Store, id: i64) -> Result<Topic, StoreError> {
    match store.dm_thread(id)? {
        Some(thread) => Ok(thread),
        None => store.topic(id),
    }
}

/// The standing topic a thread of [`thread_of`] sits in, `None` for a
/// topic of its own.
pub fn standing_of(store: &Store, topic: &Topic) -> Result<Option<i64>, StoreError> {
    match topic.root.topic {
        Some(standing) if store.is_standing_topic(standing)? => Ok(Some(standing)),
        _ => Ok(None),
    }
}

/// Each top-level message of a standing topic that has a thread, by its
/// id: `{root, replies, last_at, last_from, repliers, unread}`, `repliers`
/// up to three senders other than the owner, the latest first, `unread` the thread's
/// posts not the owner's newer than its seen mark. `replies` are the
/// standing topic's, `read` its own seen mark. `event` posts are left out.
pub fn threads_json(replies: &[Post], marks: &DmMarks, read: i64) -> BTreeMap<i64, Value> {
    let mut held: BTreeMap<i64, Vec<&Post>> = BTreeMap::new();
    for post in replies
        .iter()
        .filter(|post| post.kind != PostKind::Event && !post.turn)
    {
        if let Some(top) = marks.tops.get(&post.id) {
            held.entry(*top).or_default().push(post);
        }
    }
    held.into_iter()
        .filter_map(|(top, posts)| {
            let last = posts.last()?;
            let unread = posts
                .iter()
                .filter(|post| post.sender != OWNER && post.id > marks.seen_for(post.id, read))
                .count();
            let mut repliers: Vec<&str> = Vec::new();
            for post in posts.iter().rev() {
                if post.sender != OWNER && !repliers.contains(&post.sender.as_str()) {
                    repliers.push(&post.sender);
                }
            }
            repliers.truncate(super::REPLIERS_MAX);
            Some((
                top,
                json!({
                    "root": top,
                    "replies": posts.len(),
                    "last_at": last.at.0,
                    "last_from": last.sender,
                    "repliers": repliers,
                    "unread": unread,
                }),
            ))
        })
        .collect()
}

/// The owner's seen mark of `topic`: its own, or for a thread inside a
/// Direct conversation never marked apart from it, the conversation's.
pub fn read_of(store: &Store, topic: &Topic) -> Result<Option<(i64, i64)>, StoreError> {
    match (store.read_of(topic.root.id)?, standing_of(store, topic)?) {
        (None, Some(standing)) => store.read_of(standing),
        (read, _) => Ok(read),
    }
}

/// `threads_json` for the standing topic of root `standing`, read whole;
/// none when there is no standing topic.
pub fn standing_threads(store: &Store, standing: Option<i64>) -> Result<Vec<Value>, StoreError> {
    let Some(standing) = standing else {
        return Ok(Vec::new());
    };
    let replies = store.topic(standing)?.replies;
    let Some(marks) = store.dm_marks(standing, &replies)? else {
        return Ok(Vec::new());
    };
    let read = store.read_of(standing)?.map_or(0, |(post, _)| post);
    let marked = store.unread_marks_in(standing)?;
    Ok(threads_json(&replies, &marks, read)
        .into_iter()
        .map(|(top, mut thread)| {
            thread["marked"] = json!(marked.contains_key(&top));
            thread
        })
        .collect())
}

/// The messages of the standing topic of root `standing` whose thread the
/// owner marked unread, those with no reply too.
pub fn marked_messages(store: &Store, standing: Option<i64>) -> Result<Vec<i64>, StoreError> {
    let Some(standing) = standing else {
        return Ok(Vec::new());
    };
    Ok(store.unread_marks_in(standing)?.into_keys().collect())
}
