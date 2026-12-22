//! Console read costs (t-1324): search, a ticket's threads and the round
//! alerts, each against ten times the history, on the badge reads' seed with
//! its long open thread.

use serde_json::Value;

use super::cost_tests::{ROLES, post, store};
use super::inbox::inbox;
use super::needs_you;
use crate::conductor::Event;
use crate::ports::git::Worktree;
use crate::store::testing::{count_work, merge_search_index, ticket};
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
/// reply in a role's standing topic, a resolved thread and a closed ticket.
/// The reply's work, the posts it loaded and the reply.
fn search(closed: usize, old: &str) -> ((usize, usize), usize, Value) {
    let mut store = store(closed);
    let standing = store.open_standing_topic("flywheel").unwrap();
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
    let note = say(&store, OWNER, "", Some(standing), "A zebra in Direct.");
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

/// More than a page of matches, then an older match, off the page, whose
/// own history, or the rest of its standing topic, holds `old` entries
/// without the word. The exception (D-1324-2, console-api.md): a match in a
/// standing topic is ranked by walking its own message thread's replies, so
/// that thread does not grow here.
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
            for n in 0..old {
                say(store, "switchyard", "", Some(root), &format!("quiet {n}"));
            }
        }),
        ("other message threads of a standing topic", |store, old| {
            let standing = store.open_standing_topic("flywheel").unwrap();
            let note = say(store, OWNER, "", Some(standing), "An old zebra");
            say(store, "flywheel", "", Some(note), "quiet");
            for n in 0..old {
                let other = say(store, OWNER, "", Some(standing), &format!("quiet {n}"));
                say(store, "flywheel", "", Some(other), &format!("quiet {n}"));
            }
        }),
        ("events on a ticket", |store, old| {
            let id = ticket(store, "An old zebra", &[]).id;
            for n in 0..old {
                let noted = serde_json::json!({ "n": n });
                store.append_event(id, "history.noted", &noted).unwrap();
            }
        }),
    ];
    for (name, add) in histories {
        let ((small, first), (big, last)) = (work(400, add), work(4000, add));
        assert_eq!((shown(&first), shown(&last)), (20, 20), "{name}");
        bounded(name, small, big, true);
    }
}

#[test]
fn ticket_threads_cost_ignores_closed_history() {
    /// Adds the `n`th piece of old history to a store with ticket `id`,
    /// named in thread `root`.
    type Old = fn(&Store, TicketId, i64, usize);
    fn work(closed: usize, old: Old) -> ((usize, usize), usize) {
        let mut store = store(closed);
        let id = ticket(&store, "named", &[]).id;
        let named = [0, 1, 2].map(|n| {
            let body = format!("About {id}: {n}.");
            say(&store, OWNER, "switchyard", None, &body)
        });
        for n in 0..closed {
            old(&store, id, named[0], n);
        }
        store.resolve_topic(named[0], YARDD, None).unwrap();
        let counted = count_work(&mut store);
        let threads = crate::service::console::tickets::threads(&store, id).unwrap();
        (counted.taken(), threads.len())
    }
    let histories: [(&str, Old); 4] = [
        (
            "tickets whose ids start with this one's",
            |store, id, _, n| {
                let body = format!("About {id}{n:03}.");
                let root = say(store, OWNER, "switchyard", None, &body);
                store.resolve_topic(root, YARDD, None).unwrap();
            },
        ),
        ("actions naming it", |store, id, _, _| {
            let body = format!("Stopped {id}");
            store.action_post(OWNER, None, &body).unwrap();
        }),
        (
            "alerts to a role naming it, in no thread",
            |store, id, _, _| {
                let alert = NewPost {
                    sender: "flywheel".to_string(),
                    addressee: Some("switchyard".to_string()),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: format!("{id} is late"),
                };
                store.insert_old_post(&alert).unwrap();
            },
        ),
        (
            "replies naming it in a listed thread",
            |store, id, root, n| {
                say(store, "switchyard", "", Some(root), &format!("{id}: {n}"));
            },
        ),
    ];
    for (name, old) in histories {
        let ((small, first), (big, last)) = (work(40, old), work(400, old));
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
            Event::CiPassed { commit: commit(n) },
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
