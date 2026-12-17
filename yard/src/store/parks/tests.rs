use serde_json::json;

use super::*;
use crate::store::cards::Card;
use crate::store::testing::{store, ticket};
use crate::store::{NewPost, OWNER};

fn park(store: &Store, id: TicketId, reason: &str, seen: &str) -> EventRow {
    let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
    store.append_event(id, "parked", &payload).unwrap()
}

#[test]
fn a_park_moved_to_the_owner_says_who_moved_it_and_why_with_both_controls() {
    let (store, _) = store();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    store
        .move_park(id, OWNER, "flywheel", "only you can merge past it", || {
            Ok(())
        })
        .unwrap();
    let root = store.open_park(id).unwrap().unwrap();
    assert_eq!(root.addressee, OWNER);
    let first = root.body.lines().next().unwrap();
    assert!(
        first.starts_with(&format!("{id} stopped in build: ")),
        "{first}"
    );
    assert_eq!(Some(root.headline().as_str()), Some(first));
    assert!(
        root.body.contains("Flywheel handed it to you at ")
            && root.body.contains(": only you can merge past it"),
        "{}",
        root.body
    );
    for control in crate::store::cards::park_controls() {
        assert!(root.body.contains(&control), "{}", root.body);
    }
    let detail = root.detail.as_deref().unwrap();
    assert!(
        detail.contains("ci red") && detail.contains("moved by flywheel"),
        "{detail}"
    );
    assert!(!root.body.contains("ci red"), "seen stays in the detail");
}

#[test]
fn a_workflow_edit_park_whose_push_is_not_done_offers_no_bare_continue() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    store
        .append_event(
            id,
            "push.held",
            &json!({"commit": "a".repeat(40), "branch": "b", "remote": null}),
        )
        .unwrap();
    park(
        &store,
        id,
        "workflow_edit",
        "edits .github/workflows/ci.yml",
    );
    store
        .move_park(id, OWNER, "flywheel", "no grant holder", || Ok(()))
        .unwrap();
    let root = store.open_park(id).unwrap().unwrap();
    assert_eq!(root.addressee, OWNER);
    assert!(
        !root.body.contains("Let it continue"),
        "a continue that cannot complete is offered: {}",
        root.body
    );
}

#[test]
fn a_park_moved_with_a_huge_reason_keeps_the_post_size_limit() {
    use crate::store::cards::POST_MAX_BYTES;

    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(&store, id, "ci_failed", &"s".repeat(POST_MAX_BYTES * 2));
    store
        .move_park(
            id,
            OWNER,
            "flywheel",
            &"r".repeat(POST_MAX_BYTES * 2),
            || Ok(()),
        )
        .unwrap();
    let root = store.open_park(id).unwrap().unwrap();
    let detail = root.detail.as_deref().unwrap_or("");
    assert!(
        root.body.len() + detail.len() <= POST_MAX_BYTES,
        "{} + {}",
        root.body.len(),
        detail.len()
    );
    for control in crate::store::cards::park_controls() {
        assert!(root.body.contains(&control), "the controls stay whole");
    }
}

#[test]
fn the_failing_check_card_closes_when_the_park_ends_or_the_head_changes() {
    use crate::store::cards::red_check_key;

    // A card written before a `ci_failed` park stopped sending one.
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    let card = |head: &str| {
        let card = Card {
            first: "Fix it (t-1) can merge only past a failing check".into(),
            detail: Some(head.into()),
            ..Card::default()
        };
        store
            .card_once(
                PostKind::Alert,
                OWNER,
                Some(id),
                &red_check_key(id, head),
                card,
            )
            .unwrap()
            .expect("a new card")
    };
    let closed_with = |root: i64| {
        let topic = store.topic(root).unwrap();
        assert!(!topic.open);
        topic.replies.last().unwrap().body.clone()
    };

    // The park ends: the card closes, saying so.
    park(&store, id, "ci_failed", "red");
    let first = card("aaa");
    assert_eq!(
        store.open_card(&red_check_key(id, "aaa")).unwrap(),
        Some(first.id)
    );
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    assert_eq!(closed_with(first.id), "The stop on the failing check ended");

    // A new head: the old head's card closes; the new head's would stay.
    park(&store, id, "ci_failed", "red again");
    let second = card("bbb");
    store
        .append_event(id, "push.done", &json!({"commit": "bbb"}))
        .unwrap();
    assert!(
        store.topic(second.id).unwrap().open,
        "the card of the pushed head stays"
    );
    store
        .append_event(id, "push.done", &json!({"commit": "ccc"}))
        .unwrap();
    assert_eq!(
        closed_with(second.id),
        "A new commit was pushed: the failing check was on the one before"
    );
    // Written once per head.
    assert!(
        store
            .card_once(
                PostKind::Alert,
                OWNER,
                Some(id),
                &red_check_key(id, "bbb"),
                Card::default()
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn another_card_once_caller_stays_suppressed_after_its_card_closes() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    let write = || {
        store
            .card_once(
                PostKind::Alert,
                OWNER,
                Some(id),
                "other key",
                Card {
                    first: "Something else needs you".into(),
                    ..Card::default()
                },
            )
            .unwrap()
    };
    let first = write().expect("the first card");
    store.close_card("other key", None, "it ended").unwrap();
    assert!(!store.topic(first.id).unwrap().open);
    assert!(write().is_none(), "card_once still writes a key once ever");
}

/// The taker of the ticket's open park topic, and that the event's
/// `for` names the same.
fn taker(store: &Store, id: TicketId, row: &EventRow) -> String {
    let root = store.open_park(id).unwrap().expect("an open park topic");
    assert_eq!(root.sender, "yardd");
    assert_eq!(row.payload["for"], root.addressee.as_str());
    root.addressee
}

#[test]
fn each_reason_parks_to_its_default_taker() {
    let (store, _) = store();
    let table = [
        ("questions", "surveyor"),
        // A `question` with no job's question recorded: the filer's
        // table has no row, so flywheel, as any reason it does not know.
        ("question", "flywheel"),
        ("spec_gap", "surveyor"),
        ("surveyor", "surveyor"),
        ("no_ci_job", "surveyor"),
        ("pr_closed", "surveyor"),
        ("nothing_built", "surveyor"),
        ("job_failed", "flywheel"),
        ("finding_stuck", "flywheel"),
        ("ci_failed", "flywheel"),
        ("merge_conflict", "flywheel"),
        ("merge_refused", "flywheel"),
        ("head_moved", "flywheel"),
        ("round_limit", "flywheel"),
        ("no_progress", "flywheel"),
        ("stopped", "flywheel"),
        ("pipeline_changed", "flywheel"),
        ("ci_missing", "switchyard"),
        ("environment", "switchyard"),
        ("denied", "switchyard"),
        ("pass_failed", "switchyard"),
        ("host_lost", "switchyard"),
        ("ready_failed", "switchyard"),
        ("workflow_edit", "switchyard"),
        // `[alerts] host`, whose default is switchyard (models.md M6).
        ("host_fit", "switchyard"),
        ("no_issue", "flywheel"),
    ];
    for (reason, expected) in table {
        let id = ticket(&store, reason, &[]).id;
        let row = park(&store, id, reason, "seen");
        assert_eq!(taker(&store, id, &row), expected, "{reason}");
    }
    let id = ticket(&store, "spend", &[]).id;
    let row = store
        .append_event(
            id,
            "spend.stopped",
            &json!({"tokens": 9, "median_tokens": 1}),
        )
        .unwrap();
    assert_eq!(taker(&store, id, &row), "flywheel");

    // A `stopped` park goes to the role whose `parks` list holds it, and
    // to flywheel when no list does.
    let roles = ["surveyor", "flywheel", "switchyard"];
    for (parks, expected) in [
        (&[("stopped", "switchyard")][..], "switchyard"),
        (&[("job_failed", "switchyard")][..], "flywheel"),
    ] {
        let (routed, _) = crate::store::testing::store();
        let routed = routed.with_routing(routing(&roles, &[], parks));
        let id = ticket(&routed, "stop", &[]).id;
        let row = park(&routed, id, "stopped", "by hand");
        assert_eq!(taker(&routed, id, &row), expected, "{parks:?}");
    }
}

fn routing(roles: &[&str], workflows: &[&str], parks: &[(&str, &str)]) -> ParkRouting {
    ParkRouting {
        roles: roles.iter().map(|role| role.to_string()).collect(),
        parks: parks
            .iter()
            .map(|(reason, role)| (reason.to_string(), role.to_string()))
            .collect(),
        workflows: workflows.iter().map(|role| role.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn workflow_edit_goes_to_the_first_grant_holder_and_to_owner_with_none() {
    let (two, _) = store();
    let two = two.with_routing(routing(&["zeta", "alpha"], &["zeta", "alpha"], &[]));
    let id = ticket(&two, "two", &[]).id;
    let row = park(
        &two,
        id,
        "workflow_edit",
        "touches .github/workflows/ci.yml",
    );
    assert_eq!(taker(&two, id, &row), "zeta");

    let (none, _) = store();
    let none = none.with_routing(routing(&["design"], &[], &[]));
    let id = ticket(&none, "none", &[]).id;
    let row = park(
        &none,
        id,
        "workflow_edit",
        "touches .github/workflows/ci.yml",
    );
    assert_eq!(taker(&none, id, &row), "owner");
}

/// models.md M6: a `host_fit` park goes to `[alerts] host` whatever a
/// role's `parks` list holds.
#[test]
fn a_host_fit_park_goes_to_the_alerts_host_whatever_a_parks_list_holds() {
    let routing = ParkRouting {
        parks: [("host_fit".to_string(), "surveyor".to_string())].into(),
        ..Default::default()
    };
    assert_eq!(routing.alerts.host, "switchyard");
    assert_eq!(routing.taker("host_fit", None), "switchyard");
    assert_eq!(routing.taker("job_failed", None), "flywheel");
}

/// Review-rounds section 1d: the filer is asked whatever a `parks` list
/// holds, and surveyor when the filer is no role.
#[test]
fn a_spec_gap_park_goes_to_the_filer_whatever_a_parks_list_holds() {
    let (store, _) = store();
    let roles = ["surveyor", "flywheel", "switchyard"];
    let store = store.with_routing(routing(&roles, &[], &[("spec_gap", "switchyard")]));
    let new = crate::store::testing::new_ticket("one", &[]);
    let filed = store.new_ticket_by(Some("flywheel"), &new).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", filed).unwrap(), "flywheel");
    let row = park(&store, filed, "spec_gap", "spec gap");
    assert_eq!(taker(&store, filed, &row), "flywheel");
    let unknown = store.new_ticket_by(Some("owner"), &new).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", unknown).unwrap(), "surveyor");
}

/// parks.md section 2 (yard#1244): a `spec_gap` park on a ticket no
/// role filed goes to its repo's triage role, surveyor when that is not a
/// configured role; a role's filing still takes it first.
#[test]
fn a_spec_gap_park_on_an_unfiled_ticket_goes_to_the_repos_triage_role() {
    let roles = ["surveyor", "flywheel", "switchyard", "design"];
    let mut routed = routing(&roles, &[], &[]);
    routed
        .repo_triage
        .insert("example/yard".to_string(), "design".to_string());
    routed
        .repo_triage
        .insert("example/widgets".to_string(), "surveyor".to_string());
    routed
        .repo_triage
        .insert("example/ghost".to_string(), "nonexistent".to_string());
    let (store, _) = store();
    let store = store.with_routing(routed);
    let mut yard = crate::store::testing::new_ticket("yard gap", &[]);
    yard.repo = "example/yard".to_string();
    let admin = store.new_ticket_by(Some("admin"), &yard).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", admin).unwrap(), "design");
    let row = park(&store, admin, "spec_gap", "spec gap");
    assert_eq!(taker(&store, admin, &row), "design");

    let widgets = crate::store::testing::new_ticket("widgets gap", &[]);
    let admin = store.new_ticket_by(Some("admin"), &widgets).unwrap().id;
    let row = park(&store, admin, "spec_gap", "spec gap");
    assert_eq!(taker(&store, admin, &row), "surveyor");

    let mut other = crate::store::testing::new_ticket("unlisted gap", &[]);
    other.repo = "example/other".to_string();
    let admin = store.new_ticket_by(Some("admin"), &other).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", admin).unwrap(), "surveyor");

    // A repo whose triage role is not configured falls back to surveyor.
    let mut ghost = crate::store::testing::new_ticket("ghost gap", &[]);
    ghost.repo = "example/ghost".to_string();
    let admin = store.new_ticket_by(Some("admin"), &ghost).unwrap().id;
    let row = park(&store, admin, "spec_gap", "spec gap");
    assert_eq!(taker(&store, admin, &row), "surveyor");

    let filed = store.new_ticket_by(Some("flywheel"), &yard).unwrap().id;
    let row = park(&store, filed, "spec_gap", "spec gap");
    assert_eq!(taker(&store, filed, &row), "flywheel");

    // A `questions` park keeps its own row: the filer, else surveyor.
    let admin = store.new_ticket_by(Some("admin"), &yard).unwrap().id;
    assert_eq!(store.park_taker("questions", admin).unwrap(), "surveyor");
}

/// D-741-1: a repo the routing does not list falls back to `[console]
/// triage`, not to surveyor.
#[test]
fn a_spec_gap_park_in_an_unlisted_repo_goes_to_the_console_triage_role() {
    let roles = ["surveyor", "flywheel", "switchyard"];
    let mut routed = routing(&roles, &[], &[]);
    routed.triage = "switchyard".to_string();
    let (store, _) = store();
    let store = store.with_routing(routed);
    let mut other = crate::store::testing::new_ticket("unlisted gap", &[]);
    other.repo = "example/other".to_string();
    let admin = store.new_ticket_by(Some("admin"), &other).unwrap().id;
    let row = park(&store, admin, "spec_gap", "spec gap");
    assert_eq!(taker(&store, admin, &row), "switchyard");
}

#[test]
fn a_reason_on_a_roles_list_goes_to_that_role() {
    let (store, _) = store();
    let roles = ["surveyor", "flywheel", "switchyard"];
    let store = store.with_routing(routing(&roles, &[], &[("pass_failed", "flywheel")]));
    let id = ticket(&store, "one", &[]).id;
    let row = park(&store, id, "pass_failed", "three errors");
    assert_eq!(taker(&store, id, &row), "flywheel");
}

#[test]
fn a_questions_park_goes_to_the_role_that_filed_the_ticket() {
    let (store, _) = store();
    let new = crate::store::testing::new_ticket("filed", &[]);
    let id = store.new_ticket_by(Some("flywheel"), &new).unwrap().id;
    let row = park(&store, id, "questions", "what is meant");
    assert_eq!(taker(&store, id, &row), "flywheel");
    // A filer that is not a role, such as the owner, gives surveyor.
    let id = store.new_ticket_by(Some("owner"), &new).unwrap().id;
    let row = park(&store, id, "questions", "what is meant");
    assert_eq!(taker(&store, id, &row), "surveyor");
}

/// pipeline.md section 2: `[questions]` takes a kind it names, a
/// `parks` list holding `question` the kinds it leaves out, and with
/// neither each kind goes to today's role.
#[test]
fn a_question_goes_to_the_questions_role_then_a_parks_list_then_its_kinds_default() {
    use crate::ports::job_runner::JobKind;
    let asking = |store: &Store, kind: &str| {
        let id = ticket(store, kind, &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let asked = json!({"question": "Which?", "kind": kind, "checked": "docs"});
        store
            .insert_handoff(job.id, id, "build", "question", &asked)
            .unwrap();
        store.park_taker("question", id).unwrap()
    };
    let (store, _) = store();
    for (kind, role) in [
        ("design", "surveyor"),
        ("process", "flywheel"),
        ("tools", "switchyard"),
    ] {
        assert_eq!(asking(&store, kind), role, "today's default");
    }
    let roles = ["surveyor", "flywheel", "switchyard", "ops", "pace"];
    let mut routed = routing(&roles, &[], &[("question", "pace")]);
    routed.questions.tools = Some("ops".to_string());
    let store = store.with_routing(routed);
    assert_eq!(asking(&store, "tools"), "ops", "[questions] wins");
    assert_eq!(
        asking(&store, "design"),
        "pace",
        "the parks list catches the rest"
    );
}

#[test]
fn unpark_and_close_request_close_the_topic_naming_who() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    let root = store.open_park(id).unwrap().unwrap();
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    let topic = store.topic(root.id).unwrap();
    assert!(!topic.open);
    let closed = topic.replies.last().unwrap();
    assert_eq!(
        (closed.sender.as_str(), closed.body.as_str()),
        ("yardd", "unparked by flywheel")
    );
    assert!(store.parks().unwrap().is_empty());

    park(&store, id, "ci_failed", "ci red again");
    let root = store.open_park(id).unwrap().unwrap();
    let close = json!({"reason": "won't do", "by": "surveyor"});
    store.append_event(id, "close.requested", &close).unwrap();
    let topic = store.topic(root.id).unwrap();
    assert!(!topic.open);
    assert!(topic.replies.last().unwrap().body.contains("surveyor"));
}

#[test]
fn a_ticket_that_closes_while_parked_closes_its_topic() {
    use crate::store::Held;

    let (store, _) = store();
    let lease = std::time::Duration::from_secs(60);
    let held = |ticket| Held {
        ticket,
        holder: "lane-a",
        lease,
    };
    // Finished by the store, as a settled round-limit park is.
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "round_limit", "findings left");
    let root = store.open_park(id).unwrap().unwrap();
    store.claim(id, "lane-a", lease).unwrap();
    store
        .finish_ticket(held(id), |_| {
            Ok(("after_merge.done".to_string(), json!({})))
        })
        .unwrap();
    assert!(!store.topic(root.id).unwrap().open);
    assert!(store.parks().unwrap().is_empty());
    // Closed outright.
    let id = ticket(&store, "two", &[]).id;
    park(&store, id, "ci_failed", "red");
    store.close_ticket(id).unwrap();
    assert!(store.parks().unwrap().is_empty());
}

#[test]
fn a_seen_that_goes_blank_is_posted_to_the_open_topic() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "job_failed", "first");
    let root = store.open_park(id).unwrap().unwrap();
    park(&store, id, "job_failed", "  ");
    let replies = store.topic(root.id).unwrap().replies;
    assert_eq!(replies.len(), 1);
    let detail = replies[0].detail.as_deref().unwrap_or_default();
    assert!(detail.starts_with("seen"), "{detail}");
    // Blank again: unchanged, nothing new.
    park(&store, id, "job_failed", "  ");
    assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
}

#[test]
fn the_same_reason_again_keeps_the_topic_and_a_new_reason_opens_one() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "job_failed", "first");
    // Moved, then parked again with the same reason: the topic and its
    // taker stay, and the new `seen` is a reply in it.
    let moved = store
        .move_park(id, "switchyard", "flywheel", "a tool", || Ok(()))
        .unwrap();
    assert_eq!(moved.name, PARK_MOVED);
    let root = store.open_park(id).unwrap().unwrap();
    let row = park(&store, id, "job_failed", "second");
    assert_eq!(row.payload["for"], "switchyard");
    assert_eq!(store.open_park(id).unwrap().unwrap().id, root.id);
    let replies = store.topic(root.id).unwrap().replies;
    assert_eq!(replies.len(), 1);
    assert_eq!(
        (replies[0].sender.as_str(), replies[0].detail.as_deref()),
        ("yardd", Some("seen: second"))
    );
    assert_eq!(
        Some(replies[0].headline().as_str()),
        Some(PARK_SEEN_HEADLINE)
    );
    assert_eq!(
        Some(store.post(root.id).unwrap().headline().as_str()),
        Some("t-1 stopped in build: The build job failed")
    );
    // The same `seen` again posts nothing.
    park(&store, id, "job_failed", "second");
    assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
    // A different reason closes the topic and opens one to its taker.
    let row = park(&store, id, "pass_failed", "three errors");
    assert!(!store.topic(root.id).unwrap().open);
    let closed = store.topic(root.id).unwrap().replies.pop().unwrap();
    assert_eq!(
        Some(closed.headline().as_str()),
        Some("closed: the ticket parked again with pass_failed")
    );
    assert_eq!(
        Some(store.open_park(id).unwrap().unwrap().headline().as_str()),
        Some("t-1 stopped in build: Yard itself failed three times on this")
    );
    assert_eq!(taker(&store, id, &row), "switchyard");
    let parks = store.parks().unwrap();
    assert_eq!(parks.len(), 1);
    assert_eq!(
        (parks[0].reason.as_str(), parks[0].taker.as_str()),
        ("pass_failed", "switchyard")
    );
    assert_eq!(parks[0].since, row.at);
}

#[test]
fn a_park_move_closes_the_topic_and_opens_one_to_the_new_taker() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    let old = store.open_park(id).unwrap().unwrap();
    let row = store
        .move_park(
            id,
            "surveyor",
            "flywheel",
            "is the ticket still wanted",
            || Ok(()),
        )
        .unwrap();
    assert_eq!(
        row.payload,
        json!({"from": "flywheel", "to": "surveyor", "by": "flywheel", "why": "is the ticket still wanted"})
    );
    let closed = store.topic(old.id).unwrap();
    assert!(!closed.open);
    assert!(closed.replies[0].body.contains("moved to surveyor"));
    let new = store.open_park(id).unwrap().unwrap();
    assert_eq!(new.addressee, "surveyor");
    let detail = new.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains(&format!("moved from topic {}", old.id)),
        "{detail}"
    );
    assert_eq!(store.parks().unwrap()[0].taker, "surveyor");

    // Not a role: refused. Not parked: refused, and nothing written.
    assert!(
        store
            .move_park(id, "nobody", "flywheel", "why", || Ok(()))
            .is_err()
    );
    store
        .append_event(id, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    let before = store.events(id).unwrap().len();
    let error = store
        .move_park(id, "switchyard", "surveyor", "why", || Ok(()))
        .unwrap_err();
    assert!(error.to_string().contains("is not parked"), "{error}");
    assert_eq!(store.events(id).unwrap().len(), before);
}

#[test]
fn only_yardd_resolves_a_park_topic() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    let root = store.open_park(id).unwrap().unwrap();
    for by in ["flywheel", "owner"] {
        let error = store.resolve_topic(root.id, by, None).unwrap_err();
        assert!(matches!(error, StoreError::Board(_)), "{error}");
        assert!(
            error.to_string().contains("a thread never closes"),
            "{error}"
        );
    }
    assert!(store.open_park(id).unwrap().is_some());
    // The taker's reply subscribes the taker.
    let reply = NewPost {
        sender: "flywheel".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: Some(id),
        reply_to: Some(root.id),
        body: "looking".to_string(),
    };
    store.new_post(&reply).unwrap();
    assert!(store.topic(root.id).unwrap().is_subscribed("flywheel"));
    // The park's end resolves the topic.
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    assert!(!store.topic(root.id).unwrap().open);
}

#[test]
fn park_moves_are_counted_per_reason_and_pair_of_roles_in_the_window() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "questions", "q");
    let mv = |to: &str| {
        store
            .move_park(id, to, "surveyor", "yours", || Ok(()))
            .unwrap()
    };
    mv("flywheel");
    clock.advance(std::time::Duration::from_secs(600));
    let since = store.now();
    mv("switchyard");
    for name in ["two", "three"] {
        let other = ticket(&store, name, &[]).id;
        park(&store, other, "ci_missing", "c");
        store
            .move_park(other, "surveyor", "switchyard", "a filter", || Ok(()))
            .unwrap();
    }
    let moves = |reason: &str, from: &str, to: &str, moves| ParkMoves {
        reason: reason.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        moves,
    };
    assert_eq!(
        store.park_moves(since).unwrap(),
        [
            moves("ci_missing", "switchyard", "surveyor", 2),
            moves("questions", "flywheel", "switchyard", 1),
        ]
    );
    assert_eq!(store.park_moves(Timestamp(0)).unwrap().len(), 3);
}

#[test]
fn the_last_record_looks_past_a_park_move() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "questions", "q");
    store
        .move_park(id, "flywheel", "surveyor", "yours", || Ok(()))
        .unwrap();
    let events = store.events(id).unwrap();
    assert_eq!(events.last().unwrap().name, PARK_MOVED);
    assert_eq!(last_record(&events).unwrap().name, "parked");
}

#[test]
fn the_last_record_looks_past_a_fixes_main_mark() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "questions", "q");
    store
        .set_fixes_main(id, true, "surveyor", Some("main is red"))
        .unwrap();
    store.set_fixes_main(id, false, "surveyor", None).unwrap();
    let events = store.events(id).unwrap();
    assert_eq!(events.last().unwrap().name, "ticket.fixes_main");
    assert_eq!(last_record(&events).unwrap().name, "parked");
}

/// A role's approval of a head leaves a park the last record, so
/// `yard answer` still finds the question.
#[test]
fn the_last_record_looks_past_a_second_review_approval() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "questions", "q");
    store
        .append_event(
            id,
            SECOND_REVIEW_APPROVED,
            &json!({"role": "surveyor", "head": "c1"}),
        )
        .unwrap();
    let events = store.events(id).unwrap();
    assert_eq!(events.last().unwrap().name, SECOND_REVIEW_APPROVED);
    assert_eq!(last_record(&events).unwrap().name, "parked");
}

#[test]
fn a_repeated_park_keeps_its_first_time_as_since() {
    let (store, clock) = store();
    let id = ticket(&store, "one", &[]).id;
    let first = park(&store, id, "job_failed", "one");
    clock.advance(std::time::Duration::from_secs(600));
    park(&store, id, "job_failed", "two");
    assert_eq!(store.parks().unwrap()[0].since, first.at);
    // A different reason is a new park.
    clock.advance(std::time::Duration::from_secs(600));
    let third = park(&store, id, "pass_failed", "three");
    assert_eq!(store.parks().unwrap()[0].since, third.at);
}

#[test]
fn only_yardd_writes_a_park_post() {
    let (store, _) = store();
    let post = NewPost {
        sender: "flywheel".to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Park,
        ticket: None,
        reply_to: None,
        body: "parked".to_string(),
    };
    assert!(matches!(store.new_post(&post), Err(StoreError::ParkByPost)));
}

#[test]
fn a_failing_check_card_with_a_long_detail_keeps_its_key_and_the_size_limit() {
    use crate::store::cards::{POST_MAX_BYTES, red_check_key};

    // A card written before a `ci_failed` park stopped sending one.
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(&store, id, "ci_failed", "red");
    let key = red_check_key(id, "aaa");
    let seen = "x".repeat(POST_MAX_BYTES * 2);
    let make = || Card {
        first: "Fix it (t-1) can merge only past a failing check".into(),
        detail: Some(seen.clone()),
        ..Card::default()
    };
    let post = store
        .card_once(PostKind::Alert, OWNER, Some(id), &key, make())
        .unwrap()
        .expect("a new card");
    let detail = post.detail.as_deref().unwrap();
    assert!(
        detail.ends_with(&format!("\ncard: {key}")),
        "the key ends it"
    );
    assert!(post.body.len() + detail.len() <= POST_MAX_BYTES);
    assert_eq!(store.open_card(&key).unwrap(), Some(post.id));
    // Found again: not written twice, and closed when the head changes.
    assert!(
        store
            .card_once(PostKind::Alert, OWNER, Some(id), &key, make())
            .unwrap()
            .is_none()
    );
    store
        .append_event(id, "push.done", &json!({"commit": "bbb"}))
        .unwrap();
    assert!(!store.topic(post.id).unwrap().open);
}

#[test]
fn a_park_with_long_seen_text_keeps_the_post_size_limit() {
    use crate::store::cards::POST_MAX_BYTES;

    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(&store, id, "ci_failed", &"y".repeat(POST_MAX_BYTES * 2));
    let root = store.open_park(id).unwrap().unwrap();
    let detail = root.detail.as_deref().unwrap();
    assert!(
        root.body.len() + detail.len() <= POST_MAX_BYTES,
        "{} + {}",
        root.body.len(),
        detail.len()
    );
}

#[test]
fn a_card_shows_resolved_when_its_cause_ends_and_still_takes_posts() {
    let (store, _) = store();
    let key = "host lane-host";
    let post = store
        .card_once(
            PostKind::Alert,
            OWNER,
            None,
            key,
            Card {
                first: "Lane-host is unreachable".into(),
                ..Card::default()
            },
        )
        .unwrap()
        .expect("a new card");
    // The owner cannot resolve it: only its cause ending does.
    let error = store
        .resolve_topic(post.id, OWNER, Some("done"))
        .unwrap_err();
    assert!(
        error.to_string().contains("a thread never closes"),
        "{error}"
    );
    assert_eq!(store.open_card(key).unwrap(), Some(post.id));
    let closed = store.close_card(key, None, "It is back").unwrap();
    assert!(closed.is_some());
    let topic = store.topic(post.id).unwrap();
    assert!(!topic.open, "resolved");
    let last = topic.replies.last().unwrap();
    assert!(crate::store::resolves(last), "{last:?}");
    assert_eq!(last.body, "It is back");
    // A resolved thread is not closed: a post still lands in it.
    store
        .new_post(&NewPost {
            sender: OWNER.into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(post.id),
            body: "Thanks".into(),
        })
        .unwrap();
    let topic = store.topic(post.id).unwrap();
    assert_eq!(topic.replies.len(), 2);
    assert!(!topic.open, "it stays resolved");
}

#[test]
fn a_host_alert_from_before_cards_had_a_detail_is_found_and_closed() {
    use crate::store::cards::host_legacy_prefix;

    let (store, _) = store();
    let old = store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "Host lane-host has had no worker for over 600 s (down since 5 ms since \
                   the epoch). If it will not return, `yard host forget lane-host` parks \
                   its tickets."
                .into(),
        })
        .unwrap();
    let key = "host lane-host";
    assert_eq!(store.open_card(key).unwrap(), None, "only by its words");
    let legacy = host_legacy_prefix("lane-host", false);
    assert_eq!(
        store.open_card_or_legacy(key, Some(&legacy)).unwrap(),
        Some(old.id)
    );
    assert_eq!(
        store
            .open_card_or_legacy(key, Some(&host_legacy_prefix("other", false)))
            .unwrap(),
        None
    );
    store
        .close_card(key, Some(&legacy), "Lane-host is reachable again")
        .unwrap()
        .expect("the old alert closes");
    assert!(!store.topic(old.id).unwrap().open);
}

/// `yard park bundle` (section 3b): only a `workflow_edit` park's
/// taker gets its commit, which is the held head or what a close saves.
#[test]
fn a_park_bundle_is_for_the_taker_of_an_open_workflow_edit_park_only() {
    use crate::ports::git::live::bundle::Outgoing;
    let (store, _) = store();
    let store = store.with_routing(routing(&["switchyard", "flywheel"], &["switchyard"], &[]));
    let refused =
        |result: Result<crate::store::ParkCommit, StoreError>| result.unwrap_err().to_string();

    let id = ticket(&store, "Edit the workflow", &[]).id;
    let error = refused(store.park_commit(id, "switchyard", false));
    assert!(error.contains("it is not parked"), "{error}");

    // Another reason, even for its own taker.
    park(&store, id, "ci_failed", "ci red");
    let error = refused(store.park_commit(id, "flywheel", false));
    assert!(error.contains("it is parked ci_failed"), "{error}");
    assert!(error.contains("only a workflow_edit park"), "{error}");
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();

    // A held push: its head, to the branch it was going to.
    let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [], "question": null});
    store
        .append_event(id, crate::store::PUSH_HELD, &held)
        .unwrap();
    let payload = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    let got = store.park_commit(id, "switchyard", false).unwrap();
    assert_eq!(got.outgoing, Outgoing::Head);
    assert_eq!(got.held, Some(crate::types::CommitSha("c1".to_string())));
    assert_eq!(got.reference, "refs/heads/yard/t-1");
    for caller in ["flywheel", "owner"] {
        let error = refused(store.park_commit(id, caller, false));
        assert!(
            error.contains("the park's taker is switchyard, not"),
            "{error}"
        );
    }
    // Admin gets any workflow_edit park while roles share yardd's user
    // (D-419-1), and the bundle records admin with the taker beside it.
    let by_admin = store.park_commit(id, "admin", true).unwrap();
    assert_eq!(by_admin.taker, "switchyard");
    let c1 = crate::types::CommitSha("c1".to_string());
    let row = store
        .record_park_bundle(id, &by_admin, &c1, "admin", true)
        .unwrap();
    assert_eq!(row.payload["by"], "admin");
    assert_eq!(row.payload["taker"], "switchyard");

    // It ends for a role once the role has a live token bound to a uid
    // of its own: its sessions are then the role, not admin.
    let bound = |uid| crate::store::NewToken {
        identity: "role:switchyard".to_string(),
        hash: format!("h{uid}"),
        scope: json!({}),
        bind_uid: Some(uid),
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store
        .issue_token(&bound(crate::service::actor::own_uid()), "admin")
        .unwrap();
    assert!(store.park_commit(id, "admin", true).is_ok());
    let own = store
        .issue_token(&bound(crate::service::actor::own_uid() + 1), "admin")
        .unwrap();
    let error = refused(store.park_commit(id, "admin", true));
    assert!(
        error.contains("the park's taker is switchyard, not admin"),
        "{error}"
    );
    assert!(store.park_commit(id, "switchyard", false).is_ok());
    store
        .revoke_tokens(&crate::store::Revoke::Id(own.id), "admin")
        .unwrap();
    assert!(store.park_commit(id, "admin", true).is_ok());

    // A moved park is its new taker's.
    store
        .move_park(
            id,
            "flywheel",
            "switchyard",
            "flywheel holds it now",
            || Ok(()),
        )
        .unwrap();
    let moved = store.park_commit(id, "flywheel", false).unwrap();
    assert!(store.park_commit(id, "switchyard", false).is_err());
    let row = store
        .record_park_bundle(id, &moved, &c1, "flywheel", false)
        .unwrap();
    assert_eq!(row.name, PARK_BUNDLED);
    // An annotation: the park stays the last record.
    assert!(store.parked(id).unwrap());
    assert_eq!(
        last_record(&store.events(id).unwrap()).unwrap().name,
        "parked"
    );

    // Once released, there is nothing to bundle or record.
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    let error = refused(store.park_commit(id, "flywheel", false));
    assert!(error.contains("it is not parked"), "{error}");
    let error = store
        .record_park_bundle(id, &moved, &c1, "flywheel", false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("it is not parked"), "{error}");

    // A park moved to another taker, or released and parked again,
    // while the bundle was made: the caller gets nothing recorded.
    let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [], "question": null});
    store
        .append_event(id, crate::store::PUSH_HELD, &held)
        .unwrap();
    let payload = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    let read = store.park_commit(id, "switchyard", false).unwrap();
    store
        .move_park(id, "flywheel", "switchyard", "to flywheel", || Ok(()))
        .unwrap();
    let error = store
        .record_park_bundle(id, &read, &c1, "switchyard", false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("the park's taker is flywheel"), "{error}");
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    store
        .append_event(id, crate::store::PUSH_HELD, &held)
        .unwrap();
    store.append_event(id, "parked", &payload).unwrap();
    let again = store.park_commit(id, "switchyard", false).unwrap();
    assert_ne!(again.park_seq, read.park_seq);
    let error = store
        .record_park_bundle(id, &read, &c1, "switchyard", false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("its park changed"), "{error}");
    store
        .record_park_bundle(id, &again, &c1, "switchyard", false)
        .unwrap();
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();

    // A close's park: what the close saves, for its ref. With no grant
    // holder the owner takes it, and admin is the owner over SSH.
    let store = store.with_routing(routing(&["flywheel"], &[], &[]));
    let closing = ticket(&store, "Close it", &[]).id;
    let payload =
        json!({"step": "after_merge", "reason": "workflow_edit", "seen": "s", "logs": []});
    store
        .append_event(
            closing,
            crate::store::CLOSE_HELD,
            &json!({"commit": "abc123", "reference": "r", "paths": []}),
        )
        .unwrap();
    store.append_event(closing, "parked", &payload).unwrap();
    let got = store.park_commit(closing, "admin", true).unwrap();
    assert_eq!(got.taker, "owner");
    // The commit the close recorded, not a new snapshot.
    let held = crate::types::CommitSha("abc123".to_string());
    assert_eq!(got.outgoing, Outgoing::Commit(held.clone()));
    assert_eq!(got.held, Some(held));
    assert_eq!(got.reference, format!("refs/yard/closed/{closing}"));
    assert!(store.park_commit(closing, "flywheel", false).is_err());
}

/// A role may mark, park or block a ticket after the dispatcher chose it
/// for a lane wait move and before the move's transaction: the move then
/// leaves it where it is and writes nothing.
#[test]
fn a_lane_wait_move_leaves_a_ticket_stopped_since_it_was_chosen() {
    for stop in ["marked", "parked", "blocked"] {
        let (store, _) = store();
        let blocker = ticket(&store, "Blocker", &[]).id;
        let blocked_by = if stop == "blocked" {
            vec![blocker]
        } else {
            vec![]
        };
        let id = ticket(&store, "Waits", &blocked_by).id;
        let placed = json!({ "host": "box" });
        store
            .append_event(id, crate::dispatcher::PLACED, &placed)
            .unwrap();
        match stop {
            "marked" => {
                store.set_host_mark(id, Some("box"), "surveyor").unwrap();
            }
            "parked" => {
                park(&store, id, "ci_failed", "ci red");
            }
            _ => {}
        }
        let before = store.events(id).unwrap().len();
        let err = store
            .move_after_lane_wait(id, "box", "other", 30)
            .unwrap_err();
        assert!(matches!(err, StoreError::Refused { .. }), "{stop}: {err:?}");
        assert_eq!(store.events(id).unwrap().len(), before, "{stop}");
        assert!(
            !store
                .events(id)
                .unwrap()
                .iter()
                .any(|event| event.name == crate::dispatcher::PLACEMENT_MOVED),
            "{stop}"
        );
    }
}

/// The dry run says whether a move would give work up, and writes nothing.
#[test]
fn the_lane_wait_dry_run_reports_a_missing_save_and_writes_nothing() {
    let (store, _) = store();
    let id = ticket(&store, "Waits", &[]).id;
    let placed = json!({ "host": "box" });
    store
        .append_event(id, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(id, "box").unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Succeeded,
            "log",
            None,
        )
        .unwrap();
    store.end_run(run, "done").unwrap();
    let before = store.events(id).unwrap().len();
    assert!(matches!(
        store.lane_move_saved(id, "box").unwrap(),
        LaneMove::NoSave
    ));
    assert_eq!(store.events(id).unwrap().len(), before);

    let saved = json!({"commit": "abc123", "after_job": job.id.0});
    store.append_event(id, "wip.saved", &saved).unwrap();
    let before = store.events(id).unwrap().len();
    assert!(matches!(
        store.lane_move_saved(id, "box").unwrap(),
        LaneMove::Ready
    ));
    assert_eq!(
        store.events(id).unwrap().len(),
        before,
        "a dry run writes nothing"
    );
    assert!(
        !store
            .events(id)
            .unwrap()
            .iter()
            .any(|e| e.name == crate::dispatcher::PLACEMENT_MOVED)
    );
}

/// A ticket placed on `from`, whose last job ended with a save, ready for a
/// lane wait move.
fn placed_and_saved(store: &Store, id: TicketId, from: &str) {
    let placed = json!({ "host": from });
    store
        .append_event(id, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let run = store.start_run(id, from).unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    store
        .finish_job(
            job.id,
            crate::ports::job_runner::JobState::Succeeded,
            "log",
            None,
        )
        .unwrap();
    store.end_run(run, "done").unwrap();
    let saved = json!({"commit": "abc123", "after_job": job.id.0});
    store.append_event(id, "wip.saved", &saved).unwrap();
}

const MOVE_LINE: &str = "Moved from box to mac by yardd after 30 minutes waiting for a lane";

/// A ticket with a topic gets the move line as a quiet reply in it.
#[test]
fn a_lane_wait_move_replies_in_the_tickets_newest_topic() {
    let (store, _) = store();
    let id = ticket(&store, "Waits", &[]).id;
    let older = store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: None,
            body: "older".to_string(),
        })
        .unwrap();
    let root = store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Post,
            ticket: Some(id),
            reply_to: None,
            body: "newer".to_string(),
        })
        .unwrap();
    placed_and_saved(&store, id, "box");
    store.move_after_lane_wait(id, "box", "mac", 30).unwrap();
    let line = store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .find(|post| post.body == MOVE_LINE)
        .expect("the move line");
    assert_eq!(line.kind, PostKind::Post);
    assert_eq!(line.reply_to, Some(root.id));
    assert_eq!(line.topic, Some(root.id));
    assert_eq!(line.ticket, Some(id));
    assert_eq!(line.sender, "yardd");
    assert_ne!(line.topic, Some(older.id));
    assert_eq!(store.topic_root(line.id).unwrap().id, root.id);
}

/// A ticket with no topic gets a note tagged with it, which opens one.
#[test]
fn a_lane_wait_move_opens_a_topic_when_the_ticket_has_none() {
    let (store, _) = store();
    let id = ticket(&store, "Waits", &[]).id;
    let other = ticket(&store, "Other", &[]).id;
    // A topic on another ticket is not this ticket's.
    store
        .new_post(&NewPost {
            sender: "flywheel".to_string(),
            addressee: Some("surveyor".to_string()),
            kind: PostKind::Post,
            ticket: Some(other),
            reply_to: None,
            body: "elsewhere".to_string(),
        })
        .unwrap();
    placed_and_saved(&store, id, "box");
    store.move_after_lane_wait(id, "box", "mac", 30).unwrap();
    let line = store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .find(|post| post.body == MOVE_LINE)
        .expect("the move line");
    assert_eq!(line.kind, PostKind::Post);
    assert_eq!(line.ticket, Some(id));
    assert_eq!(line.reply_to, None);
    assert_eq!(line.topic, None);
    assert_eq!(store.topic_root(line.id).unwrap().id, line.id, "a root");
}

/// A configured host name of 4 or more characters is masked, as in every
/// post; yard's own `box` and `mac` are shorter and show.
#[test]
fn a_lane_wait_move_line_shows_short_host_names_and_masks_long_ones() {
    use crate::ports::github::redact::Known;
    let (store, _) = store();
    let store = store.with_redactor(Known::new(
        vec![],
        None,
        vec![
            "box".to_string(),
            "mac".to_string(),
            "long-host".to_string(),
        ],
    ));
    let short = ticket(&store, "Short", &[]).id;
    let long = ticket(&store, "Long", &[]).id;
    placed_and_saved(&store, short, "box");
    placed_and_saved(&store, long, "long-host");
    store.move_after_lane_wait(short, "box", "mac", 30).unwrap();
    store
        .move_after_lane_wait(long, "long-host", "mac", 30)
        .unwrap();
    let posts = store.posts_since(Timestamp(0)).unwrap();
    let body_of = |id| {
        posts
            .iter()
            .find(|post| post.ticket == Some(id))
            .map(|post| post.body.clone())
    };
    assert_eq!(body_of(short).as_deref(), Some(MOVE_LINE));
    assert_eq!(
        body_of(long).as_deref(),
        Some("Moved from [host] to mac by yardd after 30 minutes waiting for a lane")
    );
    // The event keeps both names for the ticket page.
    let moved = store
        .events(long)
        .unwrap()
        .into_iter()
        .find(|event| event.name == crate::dispatcher::PLACEMENT_MOVED)
        .expect("placement.moved");
    assert_eq!(moved.payload["from"], "long-host");
}

#[test]
fn t941_status_counts_one_open_park_per_open_ticket() {
    let (store, _) = store();
    // A park that arrives after the ticket closed (a late job end) is
    // not a park the ticket is in.
    let closed = ticket(&store, "late", &[]).id;
    store.close_ticket(closed).unwrap();
    park(&store, closed, "job_failed", "late");
    // Two open park topics on one open ticket (as an old store holds):
    // one line, the newest.
    let open = ticket(&store, "twice", &[]).id;
    park(&store, open, "ci_failed", "red");
    store
        .yardd_post(
            Some(open),
            "flywheel",
            PostKind::Park,
            None,
            ("t-2 stopped in build: older", None),
            "older",
        )
        .unwrap();
    let tickets: Vec<_> = store.parks().unwrap().iter().map(|p| p.ticket).collect();
    assert_eq!(tickets, vec![open]);
}

/// The open `park` roots of `ticket`.
fn open_park_roots(store: &Store, ticket: TicketId) -> i64 {
    store
        .conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM posts r WHERE r.kind = 'park' AND r.ticket = ?1
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})"
            ),
            [ticket.0],
            |row| row.get(0),
        )
        .unwrap()
}

/// A second open park root on `ticket`, as an old store holds.
fn stale_root(store: &Store, ticket: TicketId) {
    store
        .yardd_post(
            Some(ticket),
            "flywheel",
            PostKind::Park,
            None,
            ("stopped in build: older", None),
            "older",
        )
        .unwrap();
}

#[test]
fn t941_a_ticket_parked_unparked_and_parked_again_shows_once() {
    let (store, _) = store();
    let id = ticket(&store, "again", &[]).id;
    park(&store, id, "ci_failed", "red");
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    park(&store, id, "job_failed", "again");
    let parks = store.parks().unwrap();
    assert_eq!(parks.len(), 1, "{parks:?}");
    assert_eq!(parks[0].reason, "job_failed");
    assert_eq!(open_park_roots(&store, id), 1);
}

#[test]
fn t941_closing_or_unparking_resolves_every_open_park_of_the_ticket() {
    let (store, _) = store();
    let unparked = ticket(&store, "unparked", &[]).id;
    park(&store, unparked, "ci_failed", "red");
    stale_root(&store, unparked);
    assert_eq!(open_park_roots(&store, unparked), 2);
    store
        .append_event(unparked, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    assert_eq!(open_park_roots(&store, unparked), 0);

    let closed = ticket(&store, "closed", &[]).id;
    park(&store, closed, "ci_failed", "red");
    stale_root(&store, closed);
    assert_eq!(open_park_roots(&store, closed), 2);
    store.close_ticket(closed).unwrap();
    assert_eq!(open_park_roots(&store, closed), 0);
    assert!(store.parks().unwrap().is_empty());
}

#[test]
fn t941_a_park_on_a_closed_ticket_is_resolved_at_once() {
    let (store, _) = store();
    let id = ticket(&store, "late", &[]).id;
    store.close_ticket(id).unwrap();
    park(&store, id, "job_failed", "late");
    assert_eq!(open_park_roots(&store, id), 0);
    assert!(store.parks().unwrap().is_empty());
}

#[test]
fn t941_the_stale_park_pass_leaves_one_open_park_per_open_ticket() {
    let (store, _) = store();
    let closed = ticket(&store, "closed", &[]).id;
    store.close_ticket(closed).unwrap();
    stale_root(&store, closed);
    stale_root(&store, closed);
    let open = ticket(&store, "open", &[]).id;
    park(&store, open, "ci_failed", "red");
    stale_root(&store, open);
    let newest = store.open_park(open).unwrap().unwrap().id;

    store.resolve_stale_parks().unwrap();

    assert_eq!(open_park_roots(&store, closed), 0);
    assert_eq!(open_park_roots(&store, open), 1);
    assert_eq!(store.open_park(open).unwrap().unwrap().id, newest);
    let parks = store.parks().unwrap();
    assert_eq!(parks.len(), 1);
    assert_eq!(parks[0].topic, newest);
    // Run again on a clean store, it writes nothing.
    let posts: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM posts", [], |row| row.get(0))
        .unwrap();
    store.resolve_stale_parks().unwrap();
    let again: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM posts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(posts, again);
}

/// A ticket with a released stop and open park topics, as an unpark before
/// the repair left it: the older topic of two, or both.
fn unparked_with_open_roots(store: &Store, name: &str, roots: usize) -> TicketId {
    let id = ticket(store, name, &[]).id;
    park(store, id, "ci_failed", "red");
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    for _ in 0..roots {
        stale_root(store, id);
    }
    id
}

#[test]
fn t941_a_resolved_newest_park_supersedes_an_older_open_one() {
    let (store, _) = store();
    let id = ticket(&store, "older", &[]).id;
    park(&store, id, "ci_failed", "red");
    stale_root(&store, id);
    let newest = store.open_park(id).unwrap().unwrap().id;
    store.resolve_topic(newest, YARDD, Some("done")).unwrap();
    assert_eq!(open_park_roots(&store, id), 1);
    // The older topic is open, the newest is not: not parked.
    assert!(store.parks().unwrap().is_empty());

    store.resolve_stale_parks().unwrap();

    assert_eq!(open_park_roots(&store, id), 0);
    assert!(store.parks().unwrap().is_empty());
}

#[test]
fn t941_a_ticket_unparked_before_the_repair_is_not_parked() {
    let (store, _) = store();
    let one = unparked_with_open_roots(&store, "one", 1);
    let two = unparked_with_open_roots(&store, "two", 2);
    // A ticket still parked beside them stays.
    let parked = ticket(&store, "parked", &[]).id;
    park(&store, parked, "job_failed", "again");
    assert_eq!(open_park_roots(&store, one), 1);
    assert_eq!(open_park_roots(&store, two), 2);
    let tickets: Vec<_> = store.parks().unwrap().iter().map(|p| p.ticket).collect();
    assert_eq!(tickets, vec![parked]);

    store.resolve_stale_parks().unwrap();

    assert_eq!(open_park_roots(&store, one), 0);
    assert_eq!(open_park_roots(&store, two), 0);
    assert_eq!(open_park_roots(&store, parked), 1);
    let tickets: Vec<_> = store.parks().unwrap().iter().map(|p| p.ticket).collect();
    assert_eq!(tickets, vec![parked]);
}

/// Opening the store, with no call of the pass, repairs a dirty store, and
/// opening it again writes nothing.
#[test]
fn t941_opening_the_store_resolves_stale_parks_once() {
    let dir = crate::testing::TempDir::new("parks", "t941-open");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let file =
        crate::config::Config::parse(&crate::config::testing::text("yard.db"), &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let (closed, twice, released, live) = {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        let closed = ticket(&store, "closed", &[]).id;
        store.close_ticket(closed).unwrap();
        stale_root(&store, closed);
        let twice = ticket(&store, "twice", &[]).id;
        park(&store, twice, "ci_failed", "red");
        stale_root(&store, twice);
        let released = unparked_with_open_roots(&store, "released", 1);
        let live = ticket(&store, "live", &[]).id;
        park(&store, live, "job_failed", "again");
        assert_eq!(open_park_roots(&store, closed), 1);
        assert_eq!(open_park_roots(&store, twice), 2);
        assert_eq!(open_park_roots(&store, released), 1);
        (closed, twice, released, live)
    };

    let store = Store::open_configured(&file, clock.clone()).unwrap();
    assert_eq!(open_park_roots(&store, closed), 0);
    assert_eq!(open_park_roots(&store, twice), 1);
    assert_eq!(open_park_roots(&store, released), 0);
    assert_eq!(open_park_roots(&store, live), 1);
    let tickets: Vec<_> = store.parks().unwrap().iter().map(|p| p.ticket).collect();
    assert_eq!(tickets, vec![twice, live]);
    let posts = |store: &Store| -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM posts", [], |row| row.get(0))
            .unwrap()
    };
    let before = posts(&store);
    drop(store);

    let again = Store::open_configured(&file, clock).unwrap();
    assert_eq!(posts(&again), before);
}

/// A block, edit, hold, mark, note or priority change written after a
/// questions park leaves it the last record, so `yard answer` finds it.
#[test]
fn the_last_record_looks_past_a_block_and_the_other_triage_records() {
    for name in [
        "ticket.blocked",
        "ticket.unblocked",
        "ticket.edited",
        "ticket.merge_hold",
        "ticket.marked",
        "ticket.notes",
        "ticket.priority",
    ] {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, "questions", "q");
        store.append_event(id, name, &json!({})).unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(events.last().unwrap().name, name);
        assert_eq!(
            last_record(&events).unwrap().name,
            "parked",
            "{name} hides the park"
        );
    }
}
