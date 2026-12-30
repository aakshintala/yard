//! Large-board regression: count payload rows decoded, not noisy process
//! RSS or SQLite's page cache. These reads must not scale with history.

use crate::ports::job_runner::JobKind;
use crate::service::console::topics;
use crate::store::*;
use crate::types::TicketId;
use rusqlite::params;

fn history(store: &Store, ticket: TicketId) {
    crate::store::testing::connection(store)
        .execute_batch("BEGIN")
        .unwrap();
    crate::store::testing::connection(store).execute(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO posts (id, at, sender, addressee, kind, ticket, body, reach, repo, doc, doc_ticket)
         SELECT 100000 + i, 1000, 'surveyor', 'flywheel', 'decision', ?1,
                'Historical decision ' || hex(zeroblob(2048)), 'repo', 'example/widgets', 'docs/rules.md', ?1 FROM n",
        [ticket.0],
    ).unwrap();
    crate::store::testing::connection(store).execute_batch(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO posts (id, at, sender, addressee, kind, body)
         SELECT 200000 + i, 1000, 'owner', 'flywheel', 'post', 'Root ' || hex(zeroblob(2048)) FROM n;
         INSERT INTO topic_roots SELECT id FROM posts WHERE id > 200000;
         INSERT INTO subscriptions SELECT root, 'owner', 1000 FROM topic_roots WHERE root > 200000;
         INSERT INTO subscriptions SELECT root, 'flywheel', 1000 FROM topic_roots WHERE root > 200000;
         INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body)
         SELECT id + 100000, 1001, 'flywheel', 'all', 'post', id, id,
                'Reply ' || hex(zeroblob(2048)) FROM posts WHERE id > 200000 AND id < 300000;
         COMMIT;",
    ).unwrap();
}

#[test]
fn send_pass_and_nav_do_not_decode_the_boards_history() {
    let (store, _) = testing::store();
    let target = testing::ticket(&store, "active lane", &[]).id;
    let other = testing::ticket(&store, "history", &[]).id;
    let run = store.start_run(target, "lane-host").unwrap();
    let job = store.new_job(run, target, JobKind::Build).unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    store.set_job_briefed(job.id, store.now()).unwrap();
    crate::store::testing::connection(&store).execute(
        "INSERT INTO posts (at, sender, addressee, kind, ticket, body, reach, repo, doc, doc_ticket)
         VALUES (1000, 'surveyor', 'flywheel', 'decision', ?1, 'Use scoped reads.', 'repo',
                 'example/widgets', 'docs/rules.md', ?2)",
        params![target.0, other.0],
    ).unwrap();
    let (_, before) = measured_post_reads(|| crate::sends::queue_ticket_sends(&store).unwrap());
    history(&store, other);
    let (_, after) = measured_post_reads(|| crate::sends::queue_ticket_sends(&store).unwrap());
    assert_eq!(
        after, before,
        "a send pass decoded unrelated decision payloads"
    );
    assert!(after < 10, "send pass decoded {after} payload rows");
    let sends = store.pending_sends().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].text.contains("Use scoped reads."));

    let (nav, reads) =
        measured_post_reads(|| topics::nav(&store, &["flywheel"], &["flywheel"], false).unwrap());
    assert_eq!(reads, 0, "navigation decoded post bodies or cards");
    assert_eq!(nav["direct"][0]["unread"], 3000);
    assert_eq!(nav["direct"][0]["last_at"], 1001);
    assert_eq!(nav["needs_you"], 0);
    let (needs, reads) = measured_post_reads(|| topics::needs_you(&store).unwrap());
    assert_eq!(reads, 0, "Needs you decoded unrelated topic payloads");
    assert_eq!(needs["topics"], serde_json::json!([]));
}
