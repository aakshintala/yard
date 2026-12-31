//! Console read costs (t-1324): search, a ticket's threads and the round
//! alerts, each against ten times the history, on the badge reads' seed with
//! its long open thread.

use serde_json::Value;

use super::cost_tests::{ROLES, post, store};
use super::inbox::inbox;
use super::needs_you;
use crate::conductor::Event;
use crate::ports::git::Worktree;
use crate::store::testing::{count_work, execute, merge_search_index, ticket};
use crate::store::{NewPost, OWNER, PostKind, ReviewKind, Store, YARDD, measured_post_reads};
use crate::types::{CommitSha, FindingId, JobId, PrNumber, ReviewId, TicketId};

/// A post with `body`, by `sender`: a new thread to `to`, or a reply.
fn say(store: &Store, sender: &str, to: &str, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: sender.to_string(),
        addressee: reply_to.is_none().then(|| to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to,
        body: body.to_string(),
    };
    store.new_post(&new).unwrap().id
}

/// `big` is no more statements than `small` and, with `steps`, at most 20%
/// more SQL steps.
fn bounded(name: &str, small: (usize, usize), big: (usize, usize), steps: bool) {
    assert!(big.0 <= small.0, "{name}: {small:?} versus {big:?}");
    assert!(
        !steps || big.1 * 5 <= small.1.max(1) * 6,
        "{name}: {small:?} versus {big:?}"
    );
}

#[test]
#[should_panic(expected = "one more")]
fn one_more_statement_is_over_the_bound() {
    bounded("one more", (100, 1), (101, 1), false);
}

/// A search for `zebra` over more than a page of current matches, with
/// `closed` of each kind of old history holding `old`: a message with its
/// reply in a Direct thread, a resolved thread and a closed ticket.
/// The reply's work, the posts it loaded and the reply.
fn search(closed: usize, old: &str) -> ((usize, usize), usize, Value) {
    let mut store = store(closed);
    for n in 0..closed {
        let note = post(&store, OWNER, "flywheel", None);
        say(&store, OWNER, "", Some(note), &format!("{old} note {n}"));
        say(
            &store,
            "flywheel",
            "",
            Some(note),
            &format!("{old} reply {n}"),
        );
        let root = say(&store, OWNER, "switchyard", None, &format!("{old} {n}"));
        store.resolve_topic(root, YARDD, None).unwrap();
        let id = ticket(&store, &format!("{old} ticket {n}"), &[]).id;
        store.close_ticket(id).unwrap();
    }
    for n in 0..25 {
        say(&store, OWNER, "switchyard", None, &format!("zebra {n}"));
    }
    let note = say(&store, OWNER, "flywheel", None, "A zebra in Direct.");
    say(&store, "flywheel", "", Some(note), "Seen the zebra.");
    ticket(&store, "zebra ticket", &[]);
    let counted = count_work(&mut store);
    let (reply, loaded) = measured_post_reads(|| {
        super::search::answer(&store, &ROLES, "q=zebra")
            .unwrap()
            .unwrap()
    });
    (counted.taken(), loaded, reply)
}

fn shown(reply: &Value) -> usize {
    reply["results"].as_array().unwrap().len()
}

#[test]
fn search_cost_ignores_closed_history_that_does_not_match() {
    let ((small, _, first), (big, _, last)) = (search(40, "quiet"), search(400, "quiet"));
    assert_eq!((shown(&first), shown(&last)), (20, 20));
    bounded("search", small, big, true);
}

#[test]
fn search_statements_and_loaded_threads_ignore_closed_history_that_matches() {
    let ((small, few, first), (big, many, last)) = (search(40, "zebra"), search(400, "zebra"));
    assert_eq!((shown(&first), shown(&last)), (20, 20));
    bounded("search", small, big, false);
    // Loading a thread reads its root twice, once to find the thread, and
    // the page's one thread with a reply reads that too. Only the page's 20
    // threads and the one after it may be loaded.
    assert_eq!(few, many, "posts loaded");
    assert!(many <= 21 * 2 + 1, "{many} posts loaded for a page of 20");
}

/// Seed unrelated Direct threads, with each root immediately followed by its
/// reply as it would be when written through the board.
fn history_direct(store: &Store, after: i64, count: usize) {
    store.atomically(|| {
        execute(store,
            "WITH RECURSIVE n(i) AS (SELECT 0 WHERE ?1 > 0 UNION ALL SELECT i+1 FROM n WHERE i+1 < ?1),
             base(id) AS (SELECT coalesce(max(id), 0) FROM posts),
             rows(id, sender, addressee, reply_to, topic, body) AS (
                 SELECT base.id + 2*i + 1, 'owner', 'flywheel', NULL, NULL, 'quiet ' || i FROM n, base
                 UNION ALL
                 SELECT base.id + 2*i + 2, 'flywheel', 'owner', base.id + 2*i + 1, base.id + 2*i + 1, 'quiet ' || i FROM n, base)
             INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body)
             SELECT id, ?2, sender, addressee, 'post', reply_to, topic, body FROM rows ORDER BY id",
            rusqlite::params![count as i64, store.now().0]);
        execute(store,
            "INSERT INTO topic_roots (root) SELECT id FROM posts WHERE id > ?1 AND sender = 'owner' AND topic IS NULL",
            [after]);
        // The subscription and split triggers each recompute page keys per
        // root. For this fixture, materialize the same rows once in bulk.
        crate::store::testing::without_triggers(store, || {
            execute(store,
                "INSERT INTO subscriptions (topic, name, since)
                 SELECT root, name, ?2 FROM topic_roots, (SELECT 'owner' AS name UNION ALL SELECT 'flywheel') WHERE root > ?1",
                rusqlite::params![after, store.now().0]);
            execute(store,
                "INSERT INTO direct_splits (root, role) SELECT root, 'flywheel' FROM topic_roots WHERE root > ?1",
                [after]);
            execute(store, "UPDATE topic_last SET owner_sub=1, direct_role='flywheel' WHERE root > ?1", [after]);
            execute(store, "INSERT OR IGNORE INTO live_roots SELECT root FROM topic_roots WHERE root > ?1", [after]);
            execute(store, "DELETE FROM topic_page_keys WHERE root > ?1", [after]);
            execute(store, "DELETE FROM between_keys WHERE root > ?1", [after]);
            execute(store, "INSERT INTO topic_page_keys SELECT * FROM topic_page_keys_now WHERE root > ?1", [after]);
            execute(store, "INSERT OR IGNORE INTO role_thread_totals (member, total) VALUES ('owner', 0), ('flywheel', 0)", []);
            execute(store, "UPDATE role_thread_totals SET total = total + ?1 WHERE member IN ('owner', 'flywheel')", [count as i64]);
            execute(store, "INSERT OR REPLACE INTO recent_keys SELECT * FROM recent_keys_now WHERE root > ?1", [after]);
        });
        execute(store,
            "INSERT OR IGNORE INTO post_recipients (post, name)
             SELECT p.id, s.name FROM posts p JOIN subscriptions s ON s.topic = coalesce(p.topic, p.id) WHERE p.id > ?1",
            [after]);
        Ok::<_, crate::store::StoreError>(())
    }).unwrap();
}

#[test]
fn bulk_history_direct_matches_real_posts() {
    let (real, _) = crate::store::testing::store();
    let (bulk, _) = crate::store::testing::store();
    let real_note = say(&real, OWNER, "flywheel", None, "An old zebra");
    say(&real, "flywheel", "", Some(real_note), "quiet");
    let bulk_note = say(&bulk, OWNER, "flywheel", None, "An old zebra");
    say(&bulk, "flywheel", "", Some(bulk_note), "quiet");
    real.atomically(|| {
        for n in 0..3 {
            let root = say(&real, OWNER, "flywheel", None, &format!("quiet {n}"));
            say(&real, "flywheel", "", Some(root), &format!("quiet {n}"));
        }
        Ok::<_, crate::store::StoreError>(())
    })
    .unwrap();
    history_direct(&bulk, bulk_note, 3);
    // A real write after the bulk fixture also verifies trigger restoration.
    say(&real, OWNER, "flywheel", None, "after bulk");
    say(&bulk, OWNER, "flywheel", None, "after bulk");
    for store in [&real, &bulk] {
        // Normalize FTS segment allocation, which depends on statement count.
        execute(
            store,
            "INSERT INTO board_text (board_text) VALUES ('rebuild')",
            [],
        );
        execute(
            store,
            "INSERT INTO search_text (search_text) VALUES ('rebuild')",
            [],
        );
    }
    assert_eq!(
        crate::store::testing::dump(&real),
        crate::store::testing::dump(&bulk)
    );
}

/// Append plain replies to an existing Direct thread, including the derived
/// recipient and ticket-name rows normally written by `new_post`.
fn history_replies(store: &Store, root: i64, count: usize, prefix: &str, named: Option<TicketId>) {
    store.atomically(|| {
        execute(store,
            "WITH RECURSIVE n(i) AS (SELECT 0 WHERE ?1 > 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?1)
             INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body)
             SELECT ?2, 'switchyard', 'owner', 'post', ?3, ?3, ?4 || i FROM n",
            rusqlite::params![count as i64, store.now().0, root, prefix]);
        execute(store,
            "INSERT OR IGNORE INTO post_recipients (post, name)
             SELECT p.id, s.name FROM posts p JOIN subscriptions s ON s.topic = p.topic
             WHERE p.topic = ?1 AND p.sender = 'switchyard' AND p.body LIKE ?2 || '%'",
            rusqlite::params![root, prefix]);
        if let Some(id) = named {
            execute(store,
                "INSERT OR IGNORE INTO post_names (ticket, root, post)
                 SELECT ?1, ?2, id FROM posts WHERE topic = ?2 AND sender = 'switchyard' AND body LIKE ?3 || '%'",
                rusqlite::params![id.0, root, prefix]);
        }
        Ok::<_, crate::store::StoreError>(())
    }).unwrap();
}

#[test]
fn bulk_history_replies_match_real_posts() {
    let (real, _) = crate::store::testing::store();
    let (bulk, _) = crate::store::testing::store();
    let real_id = ticket(&real, "named", &[]).id;
    let bulk_id = ticket(&bulk, "named", &[]).id;
    let real_root = say(&real, OWNER, "switchyard", None, "root");
    let bulk_root = say(&bulk, OWNER, "switchyard", None, "root");
    let prefix = format!("{real_id}: ");
    real.atomically(|| {
        for n in 0..3 {
            say(
                &real,
                "switchyard",
                "",
                Some(real_root),
                &format!("{prefix}{n}"),
            );
        }
        Ok::<_, crate::store::StoreError>(())
    })
    .unwrap();
    history_replies(&bulk, bulk_root, 3, &prefix, Some(bulk_id));
    for store in [&real, &bulk] {
        // Normalize FTS segment allocation, which depends on statement count.
        execute(
            store,
            "INSERT INTO board_text (board_text) VALUES ('rebuild')",
            [],
        );
        execute(
            store,
            "INSERT INTO search_text (search_text) VALUES ('rebuild')",
            [],
        );
    }
    assert_eq!(
        crate::store::testing::dump(&real),
        crate::store::testing::dump(&bulk)
    );
}

/// Write the unrelated events with the same payload and timestamp as append_event.
fn history_events(store: &Store, id: TicketId, count: usize) {
    store.atomically(|| {
        execute(store,
            "WITH RECURSIVE n(i) AS (SELECT 0 WHERE ?1 > 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?1)
             INSERT INTO events (ticket_id, name, payload, at)
             SELECT ?2, 'history.noted', json_object('n', i), ?3 FROM n",
            rusqlite::params![count as i64, id.0, store.now().0]);
        store.rebuild_states(Some(id))?;
        Ok::<_, crate::store::StoreError>(())
    }).unwrap();
}

#[test]
fn bulk_history_events_match_real_appends() {
    let (real, _) = crate::store::testing::store();
    let (bulk, _) = crate::store::testing::store();
    let real_id = ticket(&real, "An old zebra", &[]).id;
    let bulk_id = ticket(&bulk, "An old zebra", &[]).id;
    for n in 0..3 {
        real.append_event(real_id, "history.noted", &serde_json::json!({"n": n}))
            .unwrap();
    }
    history_events(&bulk, bulk_id, 3);
    assert_eq!(
        crate::store::testing::dump(&real),
        crate::store::testing::dump(&bulk)
    );
}

/// More than a page of matches, then an older match, off the page, whose
/// own history holds `old` entries
/// without the word.
#[test]
fn search_cost_ignores_the_history_of_a_match_off_the_page() {
    /// Adds the older match and `old` entries of its history.
    type Old = fn(&Store, usize);
    fn work(old: usize, add: Old) -> ((usize, usize), Value) {
        let mut store = store(40);
        add(&store, old);
        for n in 0..25 {
            say(&store, OWNER, "switchyard", None, &format!("zebra {n}"));
            ticket(&store, &format!("zebra {n}"), &[]);
        }
        merge_search_index(&store);
        let counted = count_work(&mut store);
        let reply = super::search::answer(&store, &ROLES, "q=zebra")
            .unwrap()
            .unwrap();
        (counted.taken(), reply)
    }
    let histories: [(&str, Old); 3] = [
        ("replies in a thread", |store, old| {
            let root = say(store, OWNER, "switchyard", None, "An old zebra");
            history_replies(store, root, old, "quiet ", None);
        }),
        ("other Direct threads", |store, old| {
            let note = say(store, OWNER, "flywheel", None, "An old zebra");
            say(store, "flywheel", "", Some(note), "quiet");
            history_direct(store, note, old);
        }),
        ("events on a ticket", |store, old| {
            let id = ticket(store, "An old zebra", &[]).id;
            history_events(store, id, old);
        }),
    ];
    for (name, add) in histories {
        let ((small, first), (big, last)) = (work(400, add), work(4000, add));
        assert_eq!((shown(&first), shown(&last)), (20, 20), "{name}");
        bounded(name, small, big, true);
    }
}

#[derive(Clone, Copy)]
enum TicketHistory {
    Prefixes,
    Actions,
    Alerts,
    Replies,
}

fn ticket_history_real(store: &Store, id: TicketId, root: i64, count: usize, kind: TicketHistory) {
    for n in 0..count {
        match kind {
            TicketHistory::Prefixes => {
                let other = say(
                    store,
                    OWNER,
                    "switchyard",
                    None,
                    &format!("About {id}{n:03}."),
                );
                store.resolve_topic(other, YARDD, None).unwrap();
            }
            TicketHistory::Actions => {
                store
                    .action_post(OWNER, None, &format!("Stopped {id}"))
                    .unwrap();
            }
            TicketHistory::Alerts => {
                store
                    .insert_old_post(&NewPost {
                        sender: "flywheel".into(),
                        addressee: Some("switchyard".into()),
                        kind: PostKind::Alert,
                        ticket: None,
                        reply_to: None,
                        body: format!("{id} is late"),
                    })
                    .unwrap();
            }
            TicketHistory::Replies => {
                say(store, "switchyard", "", Some(root), &format!("{id}: {n}"));
            }
        }
    }
}

fn ticket_history_bulk(store: &Store, id: TicketId, root: i64, count: usize, kind: TicketHistory) {
    if matches!(kind, TicketHistory::Replies) {
        history_replies(store, root, count, &format!("{id}: "), Some(id));
        return;
    }
    store.atomically(|| {
        let now = store.now().0;
        match kind {
            TicketHistory::Prefixes => {
                let prefix = format!("About {id}");
                execute(store,
                    "WITH RECURSIVE n(i) AS (SELECT 0 WHERE ?1 > 0 UNION ALL SELECT i+1 FROM n WHERE i+1 < ?1),
                     base(id) AS (SELECT coalesce(max(id), 0) FROM posts),
                     rows(id, sender, addressee, kind, reply_to, topic, body, detail) AS (
                         SELECT base.id+2*i+1, 'owner', 'switchyard', 'post', NULL, NULL, ?3 || printf('%03d.', i), NULL FROM n, base
                         UNION ALL
                         SELECT base.id+2*i+2, 'yardd', 'all', 'event', base.id+2*i+1, base.id+2*i+1, 'Resolved', 'card resolved' FROM n, base)
                     INSERT INTO posts (id, at, sender, addressee, kind, reply_to, topic, body, detail)
                     SELECT id, ?2, sender, addressee, kind, reply_to, topic, body, detail FROM rows ORDER BY id",
                    rusqlite::params![count as i64, now, prefix]);
                let pattern = format!("{prefix}[0-9][0-9][0-9].");
                execute(store, "INSERT INTO topic_roots SELECT id FROM posts WHERE id > ?1 AND body GLOB ?2 AND sender = 'owner'", rusqlite::params![root, pattern]);
                execute(store, "INSERT INTO subscriptions SELECT r.root, names.name, ?3 FROM topic_roots r JOIN posts p ON p.id=r.root, (SELECT 'owner' AS name UNION ALL SELECT 'switchyard') names WHERE r.root > ?1 AND p.body GLOB ?2", rusqlite::params![root, pattern, now]);
                // In normal writes each resolution removes its root after
                // subscriptions are added. Here the resolutions came first.
                execute(store, "DELETE FROM live_roots WHERE root IN (SELECT id FROM posts WHERE id > ?1 AND body GLOB ?2 AND sender='owner')", rusqlite::params![root, pattern]);
                execute(store, "INSERT INTO direct_splits SELECT r.root, 'switchyard' FROM topic_roots r JOIN posts p ON p.id=r.root WHERE r.root > ?1 AND p.body GLOB ?2", rusqlite::params![root, pattern]);
                execute(store, "INSERT INTO post_names SELECT CAST(substr(p.body, 9, length(p.body)-9) AS INTEGER), p.id, p.id FROM posts p WHERE p.id > ?1 AND p.body GLOB ?2 AND p.sender='owner'", rusqlite::params![root, pattern]);
                execute(store, "INSERT OR IGNORE INTO post_recipients SELECT p.id, s.name FROM posts p JOIN posts r ON r.id=coalesce(p.topic,p.id) JOIN subscriptions s ON s.topic=r.id WHERE r.id > ?1 AND r.body GLOB ?2", rusqlite::params![root, pattern]);
            }
            TicketHistory::Actions | TicketHistory::Alerts => {
                let (sender, to, post_kind, body) = match kind {
                    TicketHistory::Actions => (OWNER, "all", "post", format!("Stopped {id}")),
                    _ => ("flywheel", "switchyard", "alert", format!("{id} is late")),
                };
                execute(store, "WITH RECURSIVE n(i) AS (SELECT 0 WHERE ?1 > 0 UNION ALL SELECT i+1 FROM n WHERE i+1 < ?1) INSERT INTO posts (at,sender,addressee,kind,body) SELECT ?2,?3,?4,?5,?6 FROM n", rusqlite::params![count as i64, now, sender, to, post_kind, body]);
                if matches!(kind, TicketHistory::Actions) {
                    execute(store, "INSERT OR IGNORE INTO post_recipients SELECT p.id, names.name FROM posts p, (SELECT 'owner' AS name UNION ALL SELECT 'flywheel' UNION ALL SELECT 'switchyard' UNION ALL SELECT 'surveyor') names WHERE p.id > ?1 AND p.body = ?2 AND p.sender='owner' AND p.topic IS NULL", rusqlite::params![root, body]);
                }
            }
            TicketHistory::Replies => unreachable!(),
        }
        Ok::<_, crate::store::StoreError>(())
    }).unwrap();
}

#[test]
fn bulk_ticket_histories_match_real_writes() {
    for kind in [
        TicketHistory::Prefixes,
        TicketHistory::Actions,
        TicketHistory::Alerts,
        TicketHistory::Replies,
    ] {
        let (real, _) = crate::store::testing::store();
        let (bulk, _) = crate::store::testing::store();
        let a = ticket(&real, "named", &[]).id;
        let b = ticket(&bulk, "named", &[]).id;
        let ar = say(&real, OWNER, "switchyard", None, &format!("About {a}: 0."));
        let br = say(&bulk, OWNER, "switchyard", None, &format!("About {b}: 0."));
        assert_eq!(
            crate::store::testing::dump(&real),
            crate::store::testing::dump(&crate::store::testing::copy_store(&real))
        );
        real.atomically(|| {
            ticket_history_real(&real, a, ar, 3, kind);
            Ok::<_, crate::store::StoreError>(())
        })
        .unwrap();
        ticket_history_bulk(&bulk, b, br, 3, kind);
        for store in [&real, &bulk] {
            execute(
                store,
                "INSERT INTO board_text (board_text) VALUES ('rebuild')",
                [],
            );
            execute(
                store,
                "INSERT INTO search_text (search_text) VALUES ('rebuild')",
                [],
            );
        }
        assert_eq!(
            crate::store::testing::dump(&real),
            crate::store::testing::dump(&bulk)
        );
    }
}

#[test]
fn ticket_threads_cost_ignores_closed_history() {
    fn work(base: &Store, count: usize, old: TicketHistory) -> ((usize, usize), usize) {
        let mut store = crate::store::testing::copy_store(base);
        let id = ticket(&store, "named", &[]).id;
        let named = [0, 1, 2].map(|n| {
            let body = format!("About {id}: {n}.");
            say(&store, OWNER, "switchyard", None, &body)
        });
        ticket_history_bulk(&store, id, named[0], count, old);
        store.resolve_topic(named[0], YARDD, None).unwrap();
        let counted = count_work(&mut store);
        let threads = crate::service::console::tickets::threads(&store, id).unwrap();
        (counted.taken(), threads.len())
    }
    let histories = [
        (
            "tickets whose ids start with this one's",
            TicketHistory::Prefixes,
        ),
        ("actions naming it", TicketHistory::Actions),
        (
            "alerts to a role naming it, in no thread",
            TicketHistory::Alerts,
        ),
        (
            "replies naming it in a listed thread",
            TicketHistory::Replies,
        ),
    ];
    let (small_base, big_base) = (store(40), store(400));
    for (name, old) in histories {
        let ((small, first), (big, last)) = (work(&small_base, 40, old), work(&big_base, 400, old));
        assert_eq!((first, last), (3, 3), "{name}");
        bounded(name, small, big, true);
    }
}

fn append(store: &Store, id: TicketId, event: &Event) {
    let (name, payload) = event.to_record().unwrap();
    store.append_event(id, &name, &payload).unwrap();
}

/// Claimed, built, reviewed and fixed three times, so round 4 is starting.
fn to_round_four(store: &Store, id: TicketId) {
    let commit = |n: u32| CommitSha(n.to_string().repeat(40));
    let checked = |n| {
        [
            Event::Checked {
                job: JobId(2),
                commit: commit(n),
                receipt: None,
            },
            Event::Pushed { commit: commit(n) },
            Event::CiPassed {
                commit: commit(n),
                checks: Vec::new(),
            },
        ]
    };
    let review = |kind, findings| Event::Reviewed {
        node: None,
        job: JobId(3),
        review: ReviewId(1),
        commit: commit(0),
        findings,
        kind,
        causes: Vec::new(),
    };
    let mut events = vec![
        Event::Claimed {
            holder: crate::service::holder("box"),
            worktree: Worktree {
                path: "wt".into(),
                branch: "lane".to_string(),
            },
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job: JobId(1),
            commit: commit(0),
            node: None,
        },
        Event::PrOpened { pr: PrNumber(5) },
    ];
    events.extend(checked(0));
    events.push(review(ReviewKind::Code, vec![FindingId(1)]));
    events.push(review(ReviewKind::Behaviour, Vec::new()));
    for round in 1..=3 {
        events.push(Event::Fixed {
            job: JobId(4),
            commit: commit(round),
            round,
            report: None,
            findings: Vec::new(),
            unclaimed: Vec::new(),
            claims: Vec::new(),
            evidence_notes: Vec::new(),
            node: None,
        });
        events.extend(checked(round));
        events.push(Event::Verified {
            unquoted: Vec::new(),
            node: None,
            warning: None,
            reading: None,
            job: JobId(5),
            commit: commit(round),
            open: vec![FindingId(i64::from(round) + 1)],
            surveyor: Vec::new(),
            causes: Default::default(),
            failed: Vec::new(),
            refused: Vec::new(),
            unsent: Vec::new(),
        });
    }
    for event in &events {
        append(store, id, event);
    }
}

#[test]
fn round_alert_cost_ignores_ticket_history() {
    type Read = fn(&Store) -> Value;
    fn work(closed: usize, read: Read) -> ((usize, usize), Value) {
        let mut store = store(closed);
        for n in 0..closed {
            let id = ticket(&store, &format!("old {n}"), &[]).id;
            to_round_four(&store, id);
            store.close_ticket(id).unwrap();
        }
        let alerting = ticket(&store, "alerting", &[]).id;
        let quiet = ticket(&store, "quiet", &[]).id;
        to_round_four(&store, alerting);
        // The open tickets' own history grows with the closed.
        for n in 0..closed {
            for id in [alerting, quiet] {
                // Each differs, so the run does not park for no progress.
                let noted = serde_json::json!({ "n": n });
                store.append_event(id, "history.noted", &noted).unwrap();
            }
        }
        let counted = count_work(&mut store);
        let reply = read(&store);
        (counted.taken(), reply["alerts"].clone())
    }
    let reads: [(&str, Read); 2] = [
        ("needs-you", |store| needs_you(store).unwrap()),
        ("inbox", |store| inbox(store, &ROLES).unwrap()),
    ];
    for (name, read) in reads {
        let ((small, first), (big, last)) = (work(40, read), work(400, read));
        if name == "needs-you" {
            assert_eq!(first.as_array().map(Vec::len), Some(1), "{first}");
            assert_eq!(last.as_array().map(Vec::len), Some(1), "{last}");
        }
        bounded(name, small, big, true);
    }
}
