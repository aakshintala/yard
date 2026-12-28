//! Topic list filtering, keyed pagination and whole-channel unread facts.

use super::*;
use crate::store::TopicPage;

/// The role whose every thread with the owner the query lists, which is when
/// the read gives their `total`: any other filter would make it a different
/// count.
fn whole_role(query: &Query) -> Option<&str> {
    let whole = query.state == State::Any
        && query.work.is_none()
        && query.ticket.is_none()
        && !(query.general || query.needs || query.all);
    query
        .role
        .as_deref()
        .filter(|role| whole && !role.is_empty())
}

/// `GET /api/topics`.
pub fn list(store: &Store, roles: &[&str], query: &Query) -> Result<Value, StoreError> {
    if query.between {
        return between::list(store, roles, query);
    }
    store.reading(|| list_snapshot(store, roles, query))
}

fn list_snapshot(store: &Store, roles: &[&str], query: &Query) -> Result<Value, StoreError> {
    let keep = |thread: &Thread| {
        let topic = &thread.topic;
        let listed = match &query.work {
            Some(slug) => thread.work.as_ref().is_some_and(|work| work.slug == *slug),
            // General lists a thread marked unread, followed or not.
            None => query.all || thread.mine() || query.general && thread.marked(),
        };
        let state = match query.state {
            State::Open => topic.open,
            State::Closed => !topic.open,
            State::Any => true,
        };
        listed
            && state
            && !thread.empty()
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
    let limit = if query.started { STARTED_PAGE } else { PAGE };
    let channel = match (&query.work, query.general) {
        (Some(slug), _) => Some(channel::Channel::Work(slug.clone())),
        (None, true) => Some(channel::Channel::General),
        (None, false) => None,
    };
    let mut unread = channel::Unread::new(store, roles, channel)?;
    let has_unread = query.work.is_some() || query.general;
    let live = live_threads(store)?;
    for thread in &live {
        unread.add(thread);
    }
    let cursor = |thread: &Thread| {
        if query.started {
            thread.topic.root.id
        } else if query.state == State::Closed {
            closing(&thread.topic).map_or(0, |post| post.id)
        } else {
            thread.last().id
        }
    };
    let mut listed = Vec::new();
    if query.state == State::Open || query.needs {
        listed = live
            .into_iter()
            .filter(&keep)
            .filter(|thread| {
                !(query.started || query.state != State::Open)
                    || query.before.is_none_or(|before| cursor(thread) < before)
            })
            .collect();
    } else {
        let mut page = TopicPage {
            mine: !query.all,
            work: query.work.as_deref(),
            role: query.role.as_deref(),
            ticket: query.ticket,
            general: query.general,
            roles,
            closed: query.state == State::Closed,
            started: query.started,
            before: query.before,
            limit: limit + 1,
        };
        // SQL excludes historical roots by metadata; exact predicates stay
        // here. Continue after a rejected candidate rather than cutting the
        // page before filtering it.
        loop {
            let roots = store.topic_page(&page)?;
            if roots.is_empty() {
                break;
            }
            page.before = roots.last().map(|(_, key)| *key);
            for (root, _) in roots.iter() {
                let thread = Thread::read(store, store.topic(*root)?)?;
                if keep(&thread) {
                    listed.push(thread);
                }
                if listed.len() > limit {
                    break;
                }
            }
            if listed.len() > limit || roots.len() < page.limit {
                break;
            }
        }
        // The page's SQL holds only followed threads; a marked one is live.
        if query.general && !query.all {
            listed.extend(live.into_iter().filter(|thread| {
                !thread.mine()
                    && thread.marked()
                    && keep(thread)
                    && query.before.is_none_or(|before| cursor(thread) < before)
            }));
        }
    }
    let paged = query.started || query.state != State::Open;
    let next_before = if paged {
        listed.sort_by_key(|thread| Reverse(cursor(thread)));
        let more = listed.len() > limit;
        listed.truncate(limit);
        let next = listed.last().filter(|_| more).map(cursor);
        if query.started {
            listed.reverse();
        }
        next
    } else {
        listed.sort_by_key(|thread| (thread.last().at, thread.topic.root.id));
        None
    };
    let jobs = store.running_activations()?;
    let topics = listed
        .iter()
        .map(|thread| thread_summary_with(store, roles, thread, Some(&jobs)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut value = json!({"topics": topics, "next_before": next_before});
    if has_unread {
        value["unread"] = unread.json();
    }
    if let Some(role) = whole_role(query) {
        value["total"] = json!(store.role_thread_total(role)?);
    }
    Ok(value)
}
