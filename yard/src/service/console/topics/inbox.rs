//! Inbox's read, `GET /api/inbox` (console-api.md, Read endpoints,
//! `GET /api/inbox`; Screens, Inbox): what waits on the owner, then every
//! other thread the owner is subscribed to that holds an unread post.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};

use super::{Thread, needs_you, thread_summary, threads};
use crate::store::{Store, StoreError};

/// `GET /api/inbox`: `{needs, unread}`. `needs` is Needs you in the order
/// `GET /api/needs-you` fills its `topics`, each thread as the thread list
/// gives it with `place` and `asked_by`; an entry that is no thread (a park)
/// is passed on as that fill gives it. `unread` is every other thread the
/// owner is subscribed to that is unread, the latest post first, each with
/// `place` and `last: {by, line}`.
pub fn inbox(store: &Store, roles: &[&str]) -> Result<Value, StoreError> {
    let all = threads(store)?;
    let by_root: HashMap<i64, &Thread> = all
        .iter()
        .map(|thread| (thread.topic.root.id, thread))
        .collect();
    let fill = needs_you(store)?;
    let mut owed = BTreeSet::new();
    let mut needs = Vec::new();
    for entry in fill["topics"].as_array().into_iter().flatten() {
        let thread = entry["id"].as_i64().and_then(|id| by_root.get(&id));
        let Some(thread) = thread else {
            needs.push(entry.clone());
            continue;
        };
        owed.insert(thread.topic.root.id);
        let mut value = thread_summary(store, roles, thread)?;
        value["place"] = json!(thread.place());
        value["asked_by"] = entry["asked_by"].clone();
        needs.push(value);
    }
    let mut unread: Vec<&Thread> = all
        .iter()
        .filter(|thread| thread.unread() && !thread.owed() && !owed.contains(&thread.topic.root.id))
        .collect();
    unread.sort_by_key(|thread| Reverse((thread.last().at, thread.last().id)));
    let unread = unread
        .into_iter()
        .map(|thread| {
            let last = thread.last();
            let mut value = thread_summary(store, roles, thread)?;
            value["place"] = json!(thread.place());
            value["last"] = json!({ "by": last.sender, "line": last.headline() });
            Ok(value)
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(json!({ "needs": needs, "unread": unread }))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::{NewPost, OWNER, PostKind};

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
}
