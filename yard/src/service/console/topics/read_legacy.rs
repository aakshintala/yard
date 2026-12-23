//! Full-board reference reads retained only for equivalence tests.

use super::*;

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
    let visit = |thread: Thread| {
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
    };
    visit_threads(store, visit)?;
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
        "marked": dm::marked_messages(store, standing)?,
        "topics": topics,
        "next_before": next_before,
        "activity": activity,
        "unread": unread.json(),
    })))
}
