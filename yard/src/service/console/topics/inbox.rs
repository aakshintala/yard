//! Inbox's read, `GET /api/inbox` (console-api.md, Read endpoints,
//! `GET /api/inbox`; Screens, Inbox): what waits on the owner, then every
//! other unread thread, and the Inbox's Mark all read.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};

use super::{Thread, live_threads, needs_you_with, thread_summary_with};
use crate::store::{OWNER, Store, StoreError};

/// `GET /api/inbox`: `{needs, unread, mark}`, `mark` the newest unread mark
/// made before the read, which its Mark all read sends back. `needs` is Needs you in the order
/// `GET /api/needs-you` fills its `topics`, each thread as the thread list
/// gives it with `place`, `asked_by` and, for a question inside it, that question's own fields; an entry that is no thread (a park)
/// is passed on as that fill gives it. `unread` is every other thread that
/// is unread (followed with an unread post, or marked), the latest post first, each with
/// `place` and `last: {by, line}`.
pub(crate) fn inbox(store: &Store, roles: &[&str]) -> Result<Value, StoreError> {
    // Before the threads: a mark made while they are read is left unseen.
    let mark = store.last_unread_mark()?;
    // Build each live thread once for both parts of the inbox.
    let all = live_threads(store)?;
    let by_root: HashMap<i64, &Thread> = all.iter().map(|t| (t.topic.root.id, t)).collect();
    let jobs = store.active_activations()?;
    let fill = needs_you_with(store, &all, &jobs)?;
    let mut owed = BTreeSet::new();
    let mut needs = Vec::new();
    for entry in fill["topics"].as_array().into_iter().flatten() {
        let Some(root) = entry["id"].as_i64() else {
            needs.push(entry.clone());
            continue;
        };
        let Some(thread) = by_root.get(&root).copied() else {
            continue;
        };
        owed.insert(root);
        let mut value = thread_summary_with(store, roles, thread, Some(&jobs))?;
        value["place"] = json!(thread.place());
        // A question inside the thread is a row of its own over the thread's.
        if !entry["question"].is_null() {
            for field in ["kind", "title", "from", "to", "at", "label", "keep_list"] {
                value[field] = entry[field].clone();
            }
        }
        for field in ["question", "thread_title", "asked_by"] {
            value[field] = entry[field].clone();
        }
        direct(&mut value);
        needs.push(value);
    }
    let mut unread = Vec::new();
    for thread in &all {
        if listed(thread, &owed) {
            let last = thread.last();
            let value = unread_row(store, roles, thread, &jobs)?;
            unread.push((last.at, last.id, value));
        }
    }
    unread.sort_by_key(|(at, id, _)| Reverse((*at, *id)));
    let unread: Vec<Value> = unread.into_iter().map(|(_, _, row)| row).collect();
    Ok(json!({ "needs": needs, "unread": unread, "mark": mark }))
}

/// The row shared by Inbox's unread section and Recent.
pub(super) fn unread_row(
    store: &Store,
    roles: &[&str],
    thread: &Thread,
    jobs: &[crate::store::Activation],
) -> Result<Value, StoreError> {
    let last = thread.last();
    let mut value = thread_summary_with(store, roles, thread, Some(jobs))?;
    value["place"] = json!(thread.place());
    value["last"] = match thread.standup {
        Some(_) => json!({ "by": value["last_from"], "line": value["headline"] }),
        None => json!({ "by": last.sender, "line": thread.line_of(last) }),
    };
    direct(&mut value);
    Ok(value)
}

/// Whether Unread lists `thread`: unread, and not among the Needs you rows, `owed`.
fn listed(thread: &Thread, owed: &BTreeSet<i64>) -> bool {
    thread.unread() && !thread.owed() && !owed.contains(&thread.topic.root.id)
}

/// `POST /api/seen?in=inbox`: move the `reads` row of every thread Unread lists to its newest
/// post at or before `through`, in one transaction, so a later post stays unread. A mark also
/// clears every reaction up to now (D-1521-1), and every unread mark up to `view`, the `mark`
/// of the read (every mark when `None`). Returns the threads whose row moved or whose reaction
/// or unread mark cleared, so a repeat returns 0.
pub(crate) fn mark(store: &Store, through: i64, view: Option<i64>) -> Result<usize, StoreError> {
    store.joined(|| {
        let all = live_threads(store)?;
        let jobs = store.active_activations()?;
        let fill = needs_you_with(store, &all, &jobs)?;
        let owed: BTreeSet<i64> = fill["topics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["id"].as_i64())
            .collect();
        let mut marked = 0;
        for thread in all.iter().filter(|thread| listed(thread, &owed)) {
            let root = thread.topic.root.id;
            let target = std::iter::once(&thread.topic.root)
                .chain(&thread.topic.replies)
                .map(|post| post.id)
                .filter(|id| *id <= through)
                .max();
            let moved =
                target.is_some_and(|target| thread.read.is_none_or(|(post, _)| post < target));
            let cleared: BTreeSet<i64> = thread
                .marks
                .iter()
                .filter(|(_, mark)| view.is_none_or(|view| **mark <= view))
                .map(|(top, _)| *top)
                .collect();
            // A row the owner does not follow is listed for its mark alone: one made
            // after the read stays as it is.
            if !(moved && thread.subscribed(OWNER))
                && cleared.is_empty()
                && !thread.reaction_unread()
            {
                continue;
            }
            // With no post that old, the row's post stays and only its time moves.
            let target = target.unwrap_or(0);
            store.see(root, target, view)?;
            // Each cleared mark counts its thread, and what else was unread in it counts one.
            let beside = !thread.unread_through(through).is_subset(&cleared);
            marked += (cleared.len() + usize::from(beside)).max(1);
        }
        Ok(marked)
    })
}

/// Installed apps read `direct_role` and `direct_thread` on each row; both are always null.
pub(super) fn direct(value: &mut Value) {
    value["direct_role"] = Value::Null;
    value["direct_thread"] = Value::Null;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::{NewPost, PostKind};

    const ROLES: [&str; 2] = ["flywheel", "switchyard"];

    fn post(store: &Store, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| to.to_string()),
            kind,
            ticket: None,
            reply_to,
            body: format!("From {sender}.\nMore."),
        };
        store.new_post(&new).unwrap().id
    }

    fn ids(value: &Value, list: &str) -> Vec<i64> {
        value[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_i64().unwrap())
            .collect()
    }

    #[test]
    fn inbox_gives_needs_you_then_other_unread_threads_latest_first() {
        let (store, clock) = crate::store::testing::store();
        let tick = || clock.advance(Duration::from_secs(60));
        // A question to the owner: in Needs you, and unread too, but only in `needs`.
        let asked = post(&store, "flywheel", OWNER, PostKind::Question, None);
        tick();
        // Two threads the owner started, each with a role's reply: unread.
        let older = post(&store, OWNER, "flywheel", PostKind::Post, None);
        tick();
        let newer = post(&store, OWNER, "switchyard", PostKind::Post, None);
        tick();
        post(&store, "switchyard", "", PostKind::Post, Some(newer));
        tick();
        post(&store, "flywheel", "", PostKind::Post, Some(older));
        tick();
        // A thread holding only the owner's post is not unread.
        let own = post(&store, OWNER, "flywheel", PostKind::Post, None);

        let inbox = inbox(&store, &ROLES).unwrap();
        assert_eq!(ids(&inbox, "needs"), vec![asked]);
        assert_eq!(inbox["needs"][0]["place"], json!("flywheel"));
        assert_eq!(inbox["needs"][0]["asked_by"], json!("flywheel"));
        assert_eq!(inbox["needs"][0]["owes"], json!([OWNER]));
        // The latest post first: `older` got the last reply.
        assert_eq!(ids(&inbox, "unread"), vec![older, newer]);
        assert!(!ids(&inbox, "unread").contains(&own));
        let first = &inbox["unread"][0];
        assert_eq!(first["place"], json!("flywheel"));
        assert_eq!(first["unread"], json!(true));
        assert_eq!(
            first["last"],
            json!({"by": "flywheel", "line": "From flywheel."})
        );
    }

    #[test]
    fn a_thread_read_leaves_unread() {
        let (store, _) = crate::store::testing::store();
        let root = post(&store, OWNER, "flywheel", PostKind::Post, None);
        let reply = post(&store, "flywheel", "", PostKind::Post, Some(root));
        assert_eq!(ids(&inbox(&store, &ROLES).unwrap(), "unread"), vec![root]);

        store.mark_read(root, reply).unwrap();
        assert_eq!(
            ids(&inbox(&store, &ROLES).unwrap(), "unread"),
            Vec::<i64>::new()
        );

        // A new post brings it back.
        post(&store, "flywheel", "", PostKind::Post, Some(root));
        assert_eq!(ids(&inbox(&store, &ROLES).unwrap(), "unread"), vec![root]);
    }

    #[test]
    fn an_answered_question_leaves_needs_and_its_later_posts_are_unread() {
        let (store, _) = crate::store::testing::store();
        let asked = post(&store, "flywheel", OWNER, PostKind::Question, None);
        assert_eq!(ids(&inbox(&store, &ROLES).unwrap(), "needs"), vec![asked]);
        let answer = post(&store, OWNER, "", PostKind::Answer, Some(asked));
        store.mark_read(asked, answer).unwrap();
        let after = inbox(&store, &ROLES).unwrap();
        assert_eq!(ids(&after, "needs"), Vec::<i64>::new());
        assert_eq!(ids(&after, "unread"), Vec::<i64>::new());

        post(&store, "flywheel", "", PostKind::Post, Some(asked));
        assert_eq!(ids(&inbox(&store, &ROLES).unwrap(), "unread"), vec![asked]);
    }

    #[test]
    fn a_thread_the_owner_is_not_subscribed_to_is_not_unread() {
        let (store, _) = crate::store::testing::store();
        // Between two roles: the owner is not tagged, so not subscribed.
        let apart = post(&store, "flywheel", "switchyard", PostKind::Post, None);
        let mine = post(&store, "flywheel", OWNER, PostKind::Post, None);
        let found = inbox(&store, &ROLES).unwrap();
        assert_eq!(ids(&found, "unread"), vec![mine]);
        assert!(!ids(&found, "needs").contains(&apart));
    }

    #[test]
    fn an_inbox_thread_names_no_direct_thread() {
        let (store, _) = crate::store::testing::store();
        let root = post(&store, OWNER, "flywheel", PostKind::Post, None);
        post(&store, "flywheel", "", PostKind::Post, Some(root));
        let found = inbox(&store, &ROLES).unwrap();
        assert_eq!(found["unread"][0]["direct_role"], Value::Null);
        assert_eq!(found["unread"][0]["direct_thread"], Value::Null);
    }
}
