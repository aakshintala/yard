//! The role's other business in a brief (t-1472): commitments off the
//! subject on one line, headlines of the subject alone, and the factory's
//! state about the subject's ticket.

use super::*;
use crate::StoreConfig;
use crate::store::journal_tests::running;

/// The store as another activation of the role on `ticket` writes in it.
fn another_session(store: Store, ticket: TicketId) -> Store {
    let activation = running(&store, ROLE, "park:1", Some(ticket.0));
    store.with_activation(activation, ROLE)
}

/// The role's own post: a topic on `ticket`, or a reply to `reply_to`.
fn said(store: &Store, ticket: TicketId, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: reply_to.is_none().then(|| "surveyor".to_string()),
        kind: PostKind::Post,
        ticket: Some(ticket),
        reply_to,
        body: body.to_string(),
    };
    store.new_post_headed(&new, &[], HEADLINE).unwrap().id
}

fn ruled(store: &Store, ticket: TicketId, body: &str) -> i64 {
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Decision,
        ticket: Some(ticket),
        reply_to: None,
        body: body.to_string(),
    };
    store
        .new_post_with(&new, &[], (None, None), Some(&NewReach::default()))
        .unwrap()
        .id
}

fn park(store: &Store, ticket: TicketId) -> i64 {
    store
        .append_event(ticket, "parked", &json!({"reason": "questions"}))
        .unwrap()
        .seq
}

#[test]
fn a_commitment_on_the_subject_is_whole_and_another_is_one_line() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let long = format!("first line\nsecond line {} TAIL", "y".repeat(100));
    let here = store
        .add_commitment(ROLE, "ticket:t-1:merged", &long, 30)
        .unwrap();
    let there = store
        .add_commitment(ROLE, "ticket:t-2:merged", &long, 30)
        .unwrap();
    let alert = write(&store, PostKind::Alert, Some(t1), "Look.").id;
    let built = brief(&store, &format!("post:{alert}"));
    let part = part(&built, "Commitments");
    let whole = part
        .lines()
        .find(|line| line.starts_with(&format!("- {} ", here.name())))
        .unwrap();
    assert!(
        whole.contains("when ticket:t-1:merged: first line"),
        "{part}"
    );
    assert!(part.contains("TAIL"), "{part}");
    let short = part
        .lines()
        .find(|line| line.starts_with(&format!("- {} ", there.name())))
        .unwrap();
    let text = format!("first line second line {}", "y".repeat(57));
    assert_eq!(text.chars().count(), 80);
    assert_eq!(
        short,
        format!(
            "- {} (open) when ticket:t-2:merged, {t2}: {text}",
            there.name()
        )
    );
    assert!(
        part.contains("Full text: `yard commitment list --role coordinator`\n"),
        "{part}"
    );
}

#[test]
fn headlines_keep_what_other_sessions_did_on_the_subject_and_nothing_else() {
    let (store, clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let asked = write(&store, PostKind::Post, Some(t1), "Look.").id;
    let parked = park(&store, t1);
    let store = another_session(store, t1);
    let tick = || clock.advance(Duration::from_secs(60));
    let root = said(&store, t1, None, "A thread.");
    tick();
    let opened = said(&store, t1, None, "KEPT topic");
    tick();
    let reply = said(&store, t1, Some(root), "KEPT reply");
    tick();
    let elsewhere = said(&store, t2, None, "UNRELATED topic");
    let line = store.add_journal("held: a journal line", None).unwrap();
    store.label(t1, "a-label", false).unwrap();
    store.append_event(t1, "unparked", &json!({})).unwrap();
    store.append_event(t2, "unparked", &json!({})).unwrap();
    let ruling = ruled(&store, t1, "Read at: none.\nThe ruling.");
    let built = brief(&store, &format!("post:{asked}"));
    let headlines = part(&built, HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{opened}")),
        "{headlines}"
    );
    assert!(
        headlines.contains(&format!("reply P-{reply}")),
        "{headlines}"
    );
    assert!(headlines.contains("unparked"), "{headlines}");
    assert!(
        !headlines.contains(&format!("P-{elsewhere}")),
        "{headlines}"
    );
    assert!(!headlines.contains(&format!("{t2}")), "{headlines}");
    assert!(
        !headlines.contains(&format!("J-{}", line.id)),
        "{headlines}"
    );
    assert!(!headlines.contains("label"), "{headlines}");
    // The decision is in the subject's decisions, and only there.
    let decisions = part(&built, "Decisions");
    assert!(decisions.contains(&format!("P-{ruling}")), "{decisions}");
    assert!(!headlines.contains(&format!("P-{ruling}")), "{headlines}");
    // The park's subject lists the ticket's events, the unpark among them.
    let built = brief(&store, &format!("park:{parked}"));
    assert!(part(&built, "Subject").contains(" unparked: "));
    let headlines = part(&built, HEADLINES);
    assert!(!headlines.contains("unparked"), "{headlines}");
}

#[test]
fn an_alert_session_reply_without_a_ticket_is_a_park_headline() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let root = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Alert,
            ticket: Some(t1),
            reply_to: None,
            body: "Look at the ticket.".to_string(),
        })
        .unwrap()
        .id;
    store.subscribe_topic(root, "surveyor").unwrap();
    let parked = park(&store, t1);
    let activation = running(&store, ROLE, "alerts", None);
    let store = store.with_activation(activation, ROLE);
    let reply = store
        .write_post_seen(
            &NewPost {
                sender: ROLE.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body: "The reply belongs to the ticket discussion.".to_string(),
            },
            &[],
            (None, None),
            None,
            Some(root),
            &[],
        )
        .unwrap()
        .id;
    let built = brief(&store, &format!("park:{parked}"));
    let headlines = part(&built, HEADLINES);
    assert!(
        headlines.contains(&format!("reply P-{reply}")),
        "{headlines}"
    );
}

#[test]
fn an_action_whose_event_the_subject_leaves_out_keeps_its_headline() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let parked = park(&store, t1);
    let store = another_session(store, t1);
    let event = |name: &str| store.append_event(t1, name, &json!({})).unwrap().seq;
    // Two of one kind in one minute, more events apart than the subject lists.
    let left_out = event("unparked");
    (0..EVENTS_CAP).for_each(|_| {
        event("noted");
    });
    let listed = event("unparked");
    let built = brief(&store, &format!("park:{parked}"));
    let subject = part(&built, "Subject");
    assert!(!subject.contains(&format!("- E-{left_out} ")), "{subject}");
    assert!(subject.contains(&format!("- E-{listed} ")), "{subject}");
    let headlines = part(&built, HEADLINES);
    assert_eq!(
        headlines.matches("- unparked on ").count(),
        1,
        "{headlines}"
    );
}

#[test]
fn split_work_leaves_out_the_decisions_of_a_ticket_it_blocks() {
    let (store, _) = store();
    let t1 = ticket(&store, "slice", &[]).id;
    let blocker = ticket(&store, "slice before", &[]).id;
    let dependent = ticket(&store, "waits on the slice", &[]).id;
    store.block(t1, blocker).unwrap();
    store.block(dependent, t1).unwrap();
    store
        .append_event(t1, crate::store::TICKET_SPLIT, &json!({"parent": "t-9"}))
        .unwrap();
    let seq = park(&store, t1);
    let store = another_session(store, blocker);
    let before = ruled(&store, blocker, "Read at: none.\nThe shared shape.");
    let after = ruled(&store, dependent, "Read at: none.\nIts own matter.");
    // No room in the decisions part, so only the headlines could tell.
    let role = Role {
        decisions_max_bytes: 100,
        ..Role::default()
    };
    let built = brief_with(&store, &role, &format!("park:{seq}"));
    let headlines = part(&built, HEADLINES);
    assert!(headlines.contains(&format!("P-{before}")), "{headlines}");
    assert!(!headlines.contains(&format!("P-{after}")), "{headlines}");
}

#[test]
fn split_work_lists_a_joined_tickets_decision_first() {
    let (store, clock) = store();
    let t1 = ticket(&store, "slice two", &[]).id;
    let t2 = ticket(&store, "slice one", &[]).id;
    store.block(t1, t2).unwrap();
    let seq = park(&store, t1);
    let store = another_session(store, t2);
    let joined = ruled(&store, t2, "Read at: none.\nThe shared shape.");
    clock.advance(Duration::from_secs(60));
    let shown = ruled(&store, t2, "Read at: none.\nAnother shape.");
    clock.advance(Duration::from_secs(60));
    let newer = said(&store, t1, None, "A newer topic.");
    // No room for the two in the decisions part, so headlines are all that
    // can tell of them.
    let role = Role {
        decisions_max_bytes: 100,
        ..Role::default()
    };
    let subject = format!("park:{seq}");
    let built = brief_with(&store, &role, &subject);
    let headlines = part(&built, HEADLINES);
    assert!(!headlines.contains(&format!("P-{joined}")), "{headlines}");

    store
        .append_event(t1, crate::store::TICKET_SPLIT, &json!({"parent": "t-9"}))
        .unwrap();
    let built = brief_with(&store, &role, &subject);
    let headlines = part(&built, HEADLINES);
    let at = |id: i64| headlines.find(&format!("P-{id}")).expect(headlines);
    assert!(at(joined) < at(newer), "{headlines}");
    assert!(at(shown) < at(newer), "{headlines}");
}

#[test]
fn the_factory_keeps_to_the_subjects_ticket_and_counts_the_rest() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let seq = park(&store, t1);
    park(&store, t2);
    let built = brief(&store, &format!("park:{seq}"));
    let factory = part(&built, "The factory now");
    assert!(factory.contains("- parked t-1: questions"), "{factory}");
    assert!(!factory.contains("t-2"), "{factory}");
    assert!(
        factory.contains("elsewhere: 0 running, 1 parked,")
            && factory.contains("; yard status for the rest\n"),
        "{factory}"
    );
    // A subject with no ticket keeps the whole list.
    let note = write(&store, PostKind::Post, None, "Look.");
    let built = brief(&store, &format!("post:{}", note.id));
    let factory = part(&built, "The factory now");
    assert!(factory.contains("parked t-1"), "{factory}");
    assert!(factory.contains("parked t-2"), "{factory}");
    assert!(!factory.contains("elsewhere:"), "{factory}");
}

#[test]
fn the_factory_shows_a_red_main_of_the_tickets_repo_and_no_other() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let seq = park(&store, t1);
    let subject = format!("park:{seq}");
    store.record_main(REPO, false).unwrap();
    store.record_main("example/other", true).unwrap();
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(!factory.contains(REPO), "{factory}");
    assert!(!factory.contains("example/other"), "{factory}");
    store.record_main(REPO, true).unwrap();
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(factory.contains(REPO), "{factory}");
    assert!(!factory.contains("example/other"), "{factory}");
}

#[test]
fn a_merge_hold_and_its_release_are_told_apart_and_not_given_twice() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let asked = write(&store, PostKind::Post, Some(t1), "Look.").id;
    let parked = park(&store, t1);
    let store = another_session(store, t1);
    let post = format!("post:{asked}");
    store
        .set_merge_hold(t1, true, ROLE, Some("wait for the release"))
        .unwrap();
    let built = brief(&store, &post);
    let held = part(&built, HEADLINES);
    assert!(held.contains("- merge hold set on t-1, "), "{held}");
    assert!(!held.contains("merge hold cleared"), "{held}");
    store.set_merge_hold(t1, false, ROLE, None).unwrap();
    let built = brief(&store, &post);
    let released = part(&built, HEADLINES);
    let at = |what: &str| released.find(what).expect(released);
    assert!(
        at("- merge hold cleared on t-1, ") < at("- merge hold set on t-1, "),
        "{released}"
    );
    // The park's subject lists both events, so no headline repeats them.
    let built = brief(&store, &format!("park:{parked}"));
    assert!(part(&built, "Subject").contains(" ticket.merge_hold: "));
    let headlines = part(&built, HEADLINES);
    assert!(!headlines.contains("merge hold"), "{headlines}");
}

#[test]
fn the_factory_keeps_the_conditions_on_the_tickets_repo_and_hosts_alone() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    // Runs on one host and is marked for another: both are its hosts.
    store
        .claim(t1, "run@box", Duration::from_secs(3600))
        .unwrap();
    store.set_host_mark(t1, Some("mac"), "surveyor").unwrap();
    for repo in [REPO, "example/other"] {
        store.record_main(repo, true).unwrap();
        store.record_main(repo, false).unwrap();
    }
    let about = [
        format!("ci:{REPO}"),
        format!("release:{REPO}"),
        "github".to_string(),
        "host:mac".to_string(),
        "host:mac:harness".to_string(),
        "host:box:disk".to_string(),
        "idle:box".to_string(),
        "stall:t-1".to_string(),
    ];
    let unrelated = [
        "ci:example/other",
        "release:example/other",
        "host:machine",
        "host:spare:disk",
        "idle:spare",
        "stall:t-2",
    ];
    for name in about.iter().map(String::as_str).chain(unrelated) {
        store.condition_set(name, &[], None).unwrap();
    }
    // Neither names the ticket's repo or host: who waits on it decides.
    store.condition_set("quota:build", &[t1], None).unwrap();
    store.condition_set("quota:review", &[t2], None).unwrap();
    let note = write(&store, PostKind::Post, Some(t1), "Look.");
    let built = brief(&store, &format!("post:{}", note.id));
    let factory = part(&built, "The factory now");
    for name in about.iter().map(String::as_str).chain(["quota:build"]) {
        assert!(
            factory.contains(&format!("- wait {name} for ")),
            "{name}: {factory}"
        );
    }
    for name in unrelated.into_iter().chain(["quota:review"]) {
        assert!(
            !factory.contains(&format!("wait {name} ")),
            "{name}: {factory}"
        );
    }
    assert!(factory.contains(" 1 waiting, "), "{factory}");
    assert!(factory.contains(" 7 open conditions; "), "{factory}");
    // A red release run holds the repo's merges, so its green main shows.
    assert!(
        factory.contains(&format!("- main {REPO}: green\n")),
        "{factory}"
    );
    assert!(!factory.contains("main example/other"), "{factory}");
}

#[test]
fn the_factory_shows_the_tickets_host_only_while_something_is_wrong_with_it() {
    /// Three hosts with caps and a connected worker; the ticket is marked
    /// for `mac`, runs on `box` and has nothing to do with `spare`.
    fn hosts() -> (Store, String) {
        let (store, _) = store();
        let t1 = ticket(&store, "subject", &[]).id;
        for host in ["mac", "box", "spare"] {
            let caps = crate::store::Caps {
                lanes: 2,
                builds: 2,
            };
            store.set_caps(host, caps).unwrap();
            store.worker_registered(host, "1").unwrap();
        }
        store
            .claim(t1, "run@box", Duration::from_secs(3600))
            .unwrap();
        store.set_host_mark(t1, Some("mac"), "surveyor").unwrap();
        let note = write(&store, PostKind::Post, Some(t1), "Look.");
        (store, format!("post:{}", note.id))
    }
    fn host_lines(store: &Store, subject: &str) -> Vec<String> {
        let built = brief(store, subject);
        let lines = part(&built, "The factory now").lines();
        lines
            .filter(|line| line.starts_with("- host "))
            .map(str::to_string)
            .collect()
    }
    let mac = "- host mac: lanes 0 of 2, builds 0 of 2";
    let on = "- host box: lanes 1 of 2, builds 0 of 2";

    let (store, subject) = hosts();
    assert!(host_lines(&store, &subject).is_empty());
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(factory.contains(" 3 of 3 hosts connected, "), "{factory}");

    // Each fault, on a host of the ticket and on one that is not.
    for host in ["mac", "spare"] {
        store.worker_gone(host, 1).unwrap();
    }
    assert_eq!(
        host_lines(&store, &subject),
        [format!("{mac}; disconnected")]
    );
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(factory.contains(" 1 of 3 hosts connected, "), "{factory}");

    let (store, subject) = hosts();
    for (job, host) in [(1, "box"), (2, "spare")] {
        store
            .dispatch_failed(
                host,
                "review",
                "a-model",
                crate::types::JobId(job),
                "no login",
                1,
            )
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        host_lines(&store, &subject),
        [format!("{on}; paused for review:a-model")]
    );

    let (store, subject) = hosts();
    for host in ["mac", "spare"] {
        store
            .condition_set(&format!("host:{host}:disk"), &[], None)
            .unwrap();
    }
    assert_eq!(
        host_lines(&store, &subject),
        [format!("{mac}; low on disk")]
    );
}

/// A host with caps whose worker has never registered is disconnected; one
/// that runs inside `yardd` registers none and is connected.
#[test]
fn a_host_whose_worker_never_registered_is_disconnected_unless_it_runs_in_yardd() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let caps = crate::store::Caps {
        lanes: 2,
        builds: 2,
    };
    store.set_caps("mac", caps).unwrap();
    store.set_host_mark(t1, Some("mac"), "surveyor").unwrap();
    let note = write(&store, PostKind::Post, Some(t1), "Look.");
    let subject = format!("post:{}", note.id);
    let line = "- host mac: lanes 0 of 2, builds 0 of 2; disconnected\n";

    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(factory.contains(line), "{factory}");
    assert!(factory.contains(" 0 of 1 hosts connected, "), "{factory}");

    let store = store.with_local_hosts(["mac".to_string()].into());
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(!factory.contains("- host "), "{factory}");
    assert!(factory.contains(" 1 of 1 hosts connected, "), "{factory}");

    // A store opened from the config knows which hosts those are.
    let dir = crate::testing::TempDir::new("brief", "local-hosts");
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = crate::config::testing::full("yard.db");
    let mut config = crate::config::Config::parse(&text, dir.path()).unwrap();
    let host = config.host_order[0].clone();
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    assert!(store.host_connected(&host).unwrap());
    drop(store);
    config.hosts.get_mut(&host).unwrap().worker_token = Some("lane.token".into());
    let store = Store::open_configured(&config, clock).unwrap();
    assert!(!store.host_connected(&host).unwrap());
}

/// The bytes `built` had before t-1472 with this preamble: its commitments,
/// headlines and factory parts are given in full, as they were then.
fn bytes_in_full(store: &Store, built: &Brief) -> usize {
    let role = Role::default();
    // About nothing, so headlines and the factory leave nothing out.
    let nothing = About {
        ticket: None,
        topic: None,
        thread: None,
        repo: Some(REPO.to_string()),
        alert: false,
    };
    let live = [crate::store::CommitmentState::Open];
    let entries: Vec<String> = store
        .commitments(Some(ROLE), &live)
        .unwrap()
        .iter()
        .map(|c| format!("- {} (open) when {}: {}\n", c.name(), c.trigger, c.text))
        .collect();
    let none = std::collections::BTreeSet::new();
    let budget = role.headlines_max_bytes;
    let full = [
        fit(
            "Commitments",
            &entries,
            role.commitments_max_bytes,
            "None.\n",
            |n| format!("{n} commitments left out; `yard commitment list --role {ROLE}`\n"),
        )
        .0,
        headlines(store, ROLE, budget, &nothing, None, None, &none, "").unwrap(),
        super::super::factory(store, ROLE, &role, None).unwrap(),
    ];
    let mut bytes = built.text().len();
    for part in full {
        let now = built.parts.iter().find(|now| now.name == part.name);
        bytes = bytes - now.unwrap().text.len() + part.text.len();
    }
    bytes
}

/// One fixed store: the role has commitments on other tickets, another
/// session of it wrote about them, and they are parked. Run with
/// `--nocapture` to read the size of the brief of a park on the one ticket,
/// before t-1472 and with it, both of this one store.
#[test]
fn the_size_of_one_fixed_stores_brief() {
    let (store, clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let others: Vec<TicketId> = (0..8)
        .map(|n| ticket(&store, &format!("other {n}"), &[]).id)
        .collect();
    let parked = store
        .append_event(t1, "parked", &json!({"reason": "questions"}))
        .unwrap()
        .seq;
    for other in &others {
        store
            .append_event(*other, "parked", &json!({"reason": "questions"}))
            .unwrap();
        store
            .add_commitment(
                ROLE,
                &format!("ticket:{other}:merged"),
                &"Check what the change left behind and say so. ".repeat(8),
                30,
            )
            .unwrap();
    }
    let activation = running(&store, ROLE, "park:1", Some(others[0].0));
    let store = store.with_activation(activation, ROLE);
    for other in &others {
        clock.advance(Duration::from_secs(60));
        said(
            &store,
            *other,
            None,
            &"Held until the base is fixed. ".repeat(5),
        );
    }
    let built = brief(&store, &format!("park:{parked}"));
    let (before, after) = (bytes_in_full(&store, &built), built.text().len());
    println!("fixed store brief: {before} bytes before, {after} bytes after");
    assert!(after < before, "{after} of {before}");
}

#[test]
fn a_park_or_post_session_is_given_what_touches_its_subject_and_a_count_of_the_rest() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let asked = write(&store, PostKind::Post, Some(t1), "Look.").id;
    let parked = park(&store, t1);
    let here = store
        .add_commitment(ROLE, "ticket:t-1:merged", "HERE", 30)
        .unwrap();
    store
        .add_commitment(ROLE, "ticket:t-2:merged", "THERE", 30)
        .unwrap();
    let store = another_session(store, t2);
    store.add_journal("held: about t-1 too", None).unwrap();
    store.add_journal("held: ELSEWHERE", None).unwrap();
    for subject in [format!("park:{parked}"), format!("post:{asked}")] {
        let built = brief(&store, &subject);
        let commitments = part(&built, "Commitments");
        assert!(commitments.contains(&here.name()), "{commitments}");
        assert!(!commitments.contains("THERE"), "{commitments}");
        assert!(
            commitments.contains(
                "1 commitments not about this subject left out; \
                 `yard commitment list --role coordinator`\n"
            ),
            "{commitments}"
        );
        let journal = part(&built, "Your journal");
        assert!(journal.contains("about t-1 too"), "{journal}");
        assert!(!journal.contains("ELSEWHERE"), "{journal}");
        assert!(
            journal.contains("1 lines left out; `yard journal list --role coordinator`\n"),
            "{journal}"
        );
    }
}

#[test]
fn an_alert_post_keeps_the_whole_context_even_with_a_ticket() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let alert = write(&store, PostKind::Alert, Some(t1), "Look.").id;
    park(&store, t2);
    store
        .add_commitment(ROLE, "ticket:t-2:merged", "THERE", 30)
        .unwrap();
    let store = another_session(store, t2);
    store.add_journal("held: ELSEWHERE", None).unwrap();
    let built = brief(&store, &format!("post:{alert}"));
    assert!(part(&built, "Commitments").contains("THERE"));
    assert!(part(&built, "Your journal").contains("ELSEWHERE"));
    let factory = part(&built, "The factory now");
    assert!(factory.contains("parked t-2"), "{factory}");
}

#[test]
fn a_matched_lesson_is_cut_to_300_characters_and_says_where_it_is_whole() {
    let (store, _) = store();
    let post = write(&store, PostKind::Post, None, "Look.");
    let id = lesson(&store, &["kind:post"], &format!("{} TAIL", "y".repeat(320)));
    let built = brief(&store, &format!("post:{}", post.id));
    let lessons = part(&built, "Lessons for this subject");
    let line = format!("- L-{id}: {}...\n", "y".repeat(297));
    assert!(lessons.contains(&line), "{lessons}");
    assert!(!lessons.contains("TAIL"), "{lessons}");
    assert!(
        lessons.contains(&format!(
            "Full text: `yard lesson list --role coordinator --subject post:{}`\n",
            post.id
        )),
        "{lessons}"
    );
}
