//! Recent threads: a page of the owner's followed threads by latest post.

use serde_json::{Value, json};

use super::{Thread, inbox};
use crate::store::{Store, StoreError};

const PAGE: usize = 30;

/// A snapshot of the page and its continuation cursor.
pub(crate) fn recent(
    store: &Store,
    roles: &[&str],
    before: Option<i64>,
) -> Result<Value, StoreError> {
    store.reading(|| {
        let keys = store.recent_threads(before, PAGE + 1)?;
        let jobs = store.running_activations()?;
        let next_before = (keys.len() > PAGE).then(|| keys[PAGE - 1].1);
        let mut topics = Vec::new();
        for (root, _) in keys.into_iter().take(PAGE) {
            let thread = Thread::read(store, store.topic(root)?)?;
            topics.push(inbox::unread_row(store, roles, &thread, &jobs)?);
        }
        Ok(json!({"topics": topics, "next_before": next_before}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewPost, OWNER, PostKind};

    fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>) -> i64 {
        store
            .new_post(&NewPost {
                sender: sender.into(),
                addressee: reply_to.is_none().then(|| to.into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to,
                body: "A message".into(),
            })
            .unwrap()
            .id
    }

    #[test]
    fn recent_cost_ignores_closed_history() {
        fn work(closed: usize) -> (usize, usize) {
            let mut store = super::super::cost_tests::store(closed);
            let counted = crate::store::testing::count_work(&mut store);
            recent(&store, &["flywheel", "switchyard"], None).unwrap();
            counted.taken()
        }
        let (small, big) = (work(40), work(400));
        assert!(big.0 <= small.0, "{small:?} versus {big:?}");
        assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
    }

    #[test]
    fn direct_threads_and_finished_notices_are_separate() {
        let (store, _) = crate::store::testing::store();
        let first = post(&store, OWNER, "flywheel", None);
        let second = post(&store, OWNER, "flywheel", None);
        let reply = post(&store, "flywheel", "", Some(first));
        let notice = store
            .new_post(&NewPost {
                sender: "yardd".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "A notice".into(),
            })
            .unwrap()
            .id;
        store.resolve_topic(notice, "yardd", None).unwrap();
        let page = recent(&store, &["flywheel"], None).unwrap();
        let rows = page["topics"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], first);
        assert_eq!(rows[0]["last_id"], reply);
        assert_eq!(rows[1]["id"], second);
        assert_eq!(rows[0]["direct_thread"], Value::Null);
        assert_eq!(rows[1]["direct_thread"], Value::Null);
    }

    #[test]
    fn pages_follow_latest_posts_and_keep_read_threads() {
        let (store, _) = crate::store::testing::store();
        let mut roots = Vec::new();
        for _ in 0..32 {
            roots.push(post(&store, OWNER, "flywheel", None));
        }
        let apart = post(&store, "flywheel", "switchyard", None);
        let newest = post(&store, OWNER, "", Some(roots[0]));
        store.mark_read(roots[0], newest).unwrap();
        let first = recent(&store, &["flywheel", "switchyard"], None).unwrap();
        assert_eq!(first["topics"].as_array().unwrap().len(), 30);
        assert_eq!(first["topics"][0]["id"], roots[0]);
        assert_eq!(first["topics"][0]["unread"], false);
        assert_eq!(first["topics"][0]["direct_thread"], Value::Null);
        let second = recent(
            &store,
            &["flywheel", "switchyard"],
            first["next_before"].as_i64(),
        )
        .unwrap();
        assert_eq!(second["next_before"], Value::Null);
        let ids: Vec<_> = first["topics"]
            .as_array()
            .unwrap()
            .iter()
            .chain(second["topics"].as_array().unwrap())
            .map(|v| v["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.len(), 32);
        assert!(!ids.contains(&apart));
        roots.sort();
        let mut sorted = ids;
        sorted.sort();
        assert_eq!(sorted, roots);
    }
}
