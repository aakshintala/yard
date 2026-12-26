//! The frozen alert sweep's subject entries and per-alert reply instructions.
use super::*;

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_alert_batch_members(batch)?
        .into_iter()
        .map(|id| {
            let post = store.post(id)?;
            let ticket = post
                .ticket
                .map_or_else(|| "No ticket".into(), |t| t.to_string());
            let tests = store.failure_group_tests(post.id)?;
            let names = if tests.len() > 1 {
                format!("Tests in this alert:\n{}\n", plain(&tests.join("\n")))
            } else {
                String::new()
            };
            Ok(format!(
                "{ticket}\n{}{names}",
                post_entry(&post, None, &Owners::default())
            ))
        })
        .collect()
}

pub(super) const ASK: &str = "Act on each listed alert in its own thread with `yard post --reply-to <alert post id>`. Only that reply marks delivery; a general post or ticket action answers none. A reply does not resolve the alert. Once its cause ends, explicitly resolve a role-resolved alert with `yard resolve <alert post id> --by <role>`. Stop after handling the listed alerts; unanswered alerts wait for the next sweep, never retry this batch.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use serde_json::json;

    #[test]
    fn grouped_alert_sweep_includes_every_test_name() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let names: Vec<_> = (0..13)
            .map(|n| format!("long_test_name_{n:02}_with_extra_words"))
            .collect();
        for id in [a, b] {
            store
                .append_event(id, "wait_ci.failed", &json!({"new": names}))
                .unwrap();
        }
        let post = store
            .group_failures("example/widgets", 24 * 60 * 60 * 1000)
            .unwrap()
            .remove(0);
        store
            .track_alert_delivery(post.id, &post.addressee)
            .unwrap();
        let batch = store
            .create_alert_batch(&post.addressee, 600_000, &[post.id])
            .unwrap();
        let entries = entries(&store, batch).unwrap();
        assert_eq!(entries.len(), 1);
        let subject = Subject::parse(&format!("alerts:{batch}")).unwrap();
        let about = super::super::about(&store, subject).unwrap();
        let (part, _) = super::super::subject_part(
            &store,
            &post.addressee,
            &Role::default(),
            subject,
            &about,
            None,
            &Owners::default(),
        )
        .unwrap();
        for name in names {
            assert!(entries[0].contains(&name), "missing {name}: {}", entries[0]);
            assert!(part.text.contains(&name), "missing {name}: {}", part.text);
        }
    }
}
