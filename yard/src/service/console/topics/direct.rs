//! The Direct page: keyed rows, live unread counts and running activity.

use super::*;

/// `GET /api/direct/{role}`: 30 rows in started order and whole-page facts.
pub fn direct(
    store: &Store,
    roles: &[&str],
    role: &str,
    before: Option<i64>,
) -> Result<Option<Value>, StoreError> {
    if !roles.contains(&role) {
        return Ok(None);
    }
    store.reading(|| direct_snapshot(store, roles, role, before))
}

fn direct_snapshot(
    store: &Store,
    roles: &[&str],
    role: &str,
    before: Option<i64>,
) -> Result<Option<Value>, StoreError> {
    let standing = store.standing_topic(role)?;
    let mut unread = channel::Unread::new(store, roles, Some(channel::Channel::Role(role.into())))?;
    let is_direct =
        |thread: &Thread| thread.direct_with(role) || Some(thread.topic.root.id) == standing;
    let mut activity_threads = BTreeMap::new();
    for thread in live_threads(store)? {
        unread.add(&thread);
        if is_direct(&thread) {
            activity_threads.insert(thread.topic.root.id, thread);
        }
    }
    let jobs = store.running_activations()?;
    // A job can still be working inside a settled thread. Resolve only
    // running subjects, not every settled Direct thread's activity.
    for job in &jobs {
        let root = match job.subject.split_once(':') {
            Some(("topic", id)) => id.parse().ok(),
            Some(("post", id)) => match id.parse::<i64>() {
                Ok(id) => match store.post(id) {
                    Ok(post) => Some(post.topic.unwrap_or(post.id)),
                    Err(StoreError::NoPost(_)) => None,
                    Err(error) => return Err(error),
                },
                Err(_) => None,
            },
            Some(("park", seq)) => match seq.parse() {
                Ok(seq) => park_root(store, seq)?,
                Err(_) => None,
            },
            _ => None,
        };
        if let Some(root) = root {
            if activity_threads.contains_key(&root) {
                continue;
            }
            let topic = match store.topic(root) {
                Ok(topic) => topic,
                Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => continue,
                Err(error) => return Err(error),
            };
            let thread = Thread::read(store, topic)?;
            if is_direct(&thread) {
                activity_threads.insert(root, thread);
            }
        }
    }
    let mut activity: Vec<(u8, i64, String)> = Vec::new();
    for thread in activity_threads.values() {
        for entry in activity_entries_with(store, &thread.topic, &jobs)? {
            match activity.iter_mut().find(|(_, _, role)| *role == entry.2) {
                Some(held) if (entry.0, Reverse(entry.1)) < (held.0, Reverse(held.1)) => {
                    *held = entry
                }
                Some(_) => {}
                None => activity.push(entry),
            }
        }
    }
    activity.sort_by(|a, b| (a.0, Reverse(a.1), &a.2).cmp(&(b.0, Reverse(b.1), &b.2)));
    let activity: Vec<Value> = activity.iter().map(entry_json).collect();
    let mut roots = store.direct_page(role, before, STARTED_PAGE + 1)?;
    let more = roots.len() > STARTED_PAGE;
    roots.truncate(STARTED_PAGE);
    let next_before = roots.last().filter(|_| more).copied();
    roots.reverse();
    let ordinary: Vec<_> = roots
        .iter()
        .copied()
        .filter(|root| Some(*root) != standing)
        .collect();
    let mut threads: BTreeMap<_, _> = store
        .direct_topics(&ordinary)?
        .into_iter()
        .map(|row| {
            let root = row.topic.root.id;
            Ok((
                root,
                Thread {
                    split_role: store.split_direct_role(root)?,
                    topic: without_events(row.topic),
                    work: None,
                    key: row.key,
                    read: row.read,
                    reacted: row.reacted,
                    triage_note: row.triage_note,
                    standup: store.standup_state(root)?,
                    dm: None,
                    marks: store.unread_marks_in(root)?,
                    standing: None,
                    inside: false,
                },
            ))
        })
        .collect::<Result<_, StoreError>>()?;
    let topics = roots
        .into_iter()
        .map(|root| {
            let thread = match threads.remove(&root) {
                Some(thread) => thread,
                None => Thread::read(store, store.topic(root)?)?,
            };
            thread_summary_with(store, roles, &thread, Some(&jobs))
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(Some(json!({
        "role": role, "standing": standing,
        "threads": dm::standing_threads(store, standing)?,
        "marked": dm::marked_messages(store, standing)?,
        "topics": topics, "next_before": next_before,
        "activity": activity, "unread": unread.json(),
    })))
}
