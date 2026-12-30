use serde_json::json;

use super::*;
use crate::store::cards::Card;
use crate::store::testing::{store, ticket};
use crate::store::{NewPost, OWNER, ParkRouting};

fn park(store: &Store, id: TicketId, reason: &str, seen: &str) -> EventRow {
    let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
    store.append_event(id, "parked", &payload).unwrap()
}

#[test]
fn annotations_leave_the_last_park_answerable() {
    let (store, _) = store();
    let id = ticket(&store, "parked PR", &[]).id;
    park(&store, id, "head_moved", "head changed");
    for (name, payload) in [
        ("pr.observed_closed", json!({"pr": 1})),
        ("pr.observed_open", json!({"pr": 1})),
        (
            crate::store::CHECK_MACHINE_RESERVED,
            json!({
                "key": "check-job", "machine": "check-machine", "max_seconds": 3600,
                "hourly_dollars": 1.0, "dollars": 1.0
            }),
        ),
        (
            crate::store::CHECK_MACHINE_STARTED,
            json!({"key": "check-job", "machine_id": "m1", "process": 7}),
        ),
        (
            crate::store::CHECK_MACHINE_USAGE,
            json!({
                "key": "check-job", "machine": "check-machine", "seconds": 1800,
                "dollars": 0.5, "result": "stopped"
            }),
        ),
    ] {
        store.append_event(id, name, &payload).unwrap();
        let events = store.events(id).unwrap();
        assert_eq!(last_record(&events).unwrap().name, "parked", "{name}");
    }
}

#[test]
fn open_ticket_and_park_reads_ignore_closed_park_history() {
    fn work(closed: usize) -> (usize, usize) {
        let (mut store, _) = store();
        for n in 0..closed {
            let id = ticket(&store, &format!("old {n}"), &[]).id;
            park(&store, id, "ci_failed", "old");
            store.close_ticket(id).unwrap();
        }
        let open = ticket(&store, "open", &[]).id;
        park(&store, open, "ci_failed", "current");
        let counted = crate::store::testing::count_work(&mut store);
        assert_eq!(store.open_tickets().unwrap().len(), 1);
        assert_eq!(store.parks().unwrap().len(), 1);
        counted.taken()
    }
    let (small, big) = (work(20), work(200));
    assert!(big.0 * 5 <= small.0 * 6, "{small:?} versus {big:?}");
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} versus {big:?}");
}

#[test]
fn a_park_moved_to_an_activating_role_wakes_it_with_no_thread() {
    let (store, _) = store();
    let mut routing = crate::store::testing::team();
    routing.activating.insert(
        "switchyard".to_string(),
        crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    let woken = |store: &Store| -> i64 {
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM activations WHERE role = 'switchyard' AND subject_kind = 'park'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(woken(&store), 0, "a stop for another taker wakes it not");
    store
        .move_park(id, "switchyard", "flywheel", Some("a design call"), || {
            Ok(())
        })
        .unwrap();
    assert_eq!(woken(&store), 1, "the move wakes the new taker once");
}

#[test]
fn a_park_moved_to_the_owner_says_who_moved_it_and_why_with_both_controls() {
    let (store, _) = store();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    store
        .move_park(
            id,
            OWNER,
            "flywheel",
            Some("only you can merge past it"),
            || Ok(()),
        )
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
    let detail = root.detail.as_deref().unwrap();
    // The controls open the detail fold; the text keeps the template.
    for control in crate::store::cards::park_controls() {
        assert!(detail.contains(&control), "{detail}");
        assert!(!root.body.contains(&control), "{}", root.body);
    }
    crate::store::cards::tests::assert_budget("moved park", &root.body);
    assert!(
        detail.contains("ci red") && detail.contains("moved by flywheel"),
        "{detail}"
    );
    assert!(!root.body.contains("ci red"), "seen stays in the detail");
}

#[test]
fn a_park_calls_its_mover_by_name_for_the_owner_and_by_id_for_a_role() {
    let (store, _) = store();
    store
        .set_role_name("flywheel", "Lantern", &["flywheel"])
        .unwrap();
    for (to, mover, noted) in [
        (OWNER, "Lantern handed it to you", "moved by Lantern"),
        (
            "switchyard",
            "Flywheel handed it to role at",
            "moved by flywheel",
        ),
    ] {
        let id = ticket(&store, "Fix the socket path", &[]).id;
        park(&store, id, "ci_failed", "ci red");
        store
            .move_park(id, to, "flywheel", Some("yours"), || Ok(()))
            .unwrap();
        let root = store.open_park(id).unwrap().unwrap();
        let detail = root.detail.clone().unwrap_or_default();
        assert!(detail.contains(noted), "{detail}");
        if to == OWNER {
            assert!(root.body.contains(mover), "{}", root.body);
        } else {
            assert!(!root.body.contains("Lantern"), "{}", root.body);
        }
    }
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
        .move_park(id, OWNER, "flywheel", Some("no grant holder"), || Ok(()))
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
            Some("r".repeat(POST_MAX_BYTES * 2).as_str()),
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
        assert!(detail.contains(&control), "the controls stay whole");
    }
    crate::store::cards::tests::assert_budget("huge park", &root.body);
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

/// Every reason a park is filed for: each `ParkReason`, as the config's
/// route check lists them, not a list kept here (a reason added to the
/// enum is tested at once). `spend.stopped` is an event of its own, parked
/// by the test apart.
fn reasons() -> Vec<String> {
    crate::config::route_check::reasons()
        .into_iter()
        .filter(|reason| reason != "spend.stopped")
        .collect()
}

/// parks.md section 2 (D-1064-1): every reason with no fixed route goes
/// to the ticket's repo's role, so two repos with different roles send
/// the same reason to different takers; `host_fit` and `workflow_edit`
/// keep their fixed routes in both.
#[test]
fn each_reason_parks_to_its_repos_role() {
    let mut routed = routing(&["alpha", "beta", "hosts", "keys"], &["keys"], &[]);
    routed.alerts.host = crate::values::authority::RoleList::of(&["hosts"]);
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    let (store, _) = store();
    let store = store.with_routing(routed);
    let reasons = reasons();
    // The ones the old hand list left out (finding 5077).
    for reason in ["branch_missing", "cause_not_found"] {
        assert!(reasons.iter().any(|each| each == reason), "{reason}");
    }
    for (repo, role) in [("example/a", "alpha"), ("example/b", "beta")] {
        for reason in reasons.iter().map(String::as_str) {
            let expected = match reason {
                "host_fit" => "hosts",
                "workflow_edit" => "keys",
                _ => role,
            };
            let mut new = crate::store::testing::new_ticket(reason, &[]);
            new.repo = repo.to_string();
            let id = store.new_ticket(&new).unwrap().id;
            let row = park(&store, id, reason, "seen");
            assert_eq!(taker(&store, id, &row), expected, "{repo} {reason}");
        }
        let mut new = crate::store::testing::new_ticket("spend", &[]);
        new.repo = repo.to_string();
        let id = store.new_ticket(&new).unwrap().id;
        let row = store
            .append_event(
                id,
                "spend.stopped",
                &json!({"tokens": 9, "median_tokens": 1}),
            )
            .unwrap();
        assert_eq!(taker(&store, id, &row), role, "{repo} spend");
    }

    // A repo no config lists has no role: its parks go to the owner.
    let mut new = crate::store::testing::new_ticket("unlisted", &[]);
    new.repo = "example/other".to_string();
    let id = store.new_ticket(&new).unwrap().id;
    let row = park(&store, id, "job_failed", "seen");
    assert_eq!(taker(&store, id, &row), OWNER);
}

/// D-1064-1: a reason on a role's `parks` list goes to that role ahead
/// of the repo's role, in every repo.
#[test]
fn a_reason_on_a_roles_list_wins_ahead_of_the_repos_role() {
    let mut routed = routing(
        &["alpha", "beta", "tools"],
        &[],
        &[("stopped", "tools"), ("pass_failed", "tools")],
    );
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    let (store, _) = store();
    let store = store.with_routing(routed);
    for (repo, role) in [("example/a", "alpha"), ("example/b", "beta")] {
        for (reason, expected) in [
            ("stopped", "tools"),
            ("pass_failed", "tools"),
            ("job_failed", role),
        ] {
            let mut new = crate::store::testing::new_ticket(reason, &[]);
            new.repo = repo.to_string();
            let id = store.new_ticket(&new).unwrap().id;
            let row = park(&store, id, reason, "seen");
            assert_eq!(taker(&store, id, &row), expected, "{repo} {reason}");
        }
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
        ..crate::store::testing::routing()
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
        ..crate::store::testing::routing()
    };
    assert_eq!(routing.alerts.host, "switchyard");
    let widgets = Some("example/widgets");
    assert_eq!(routing.taker_in("host_fit", None, widgets), "switchyard");
    assert_eq!(routing.taker_in("job_failed", None, widgets), "flywheel");
}

/// Review-rounds section 1d, parks.md section 2 (D-1064-1): a
/// `spec_gap` park goes to the role that filed the ticket while that role
/// owns the repo, ahead of a `parks` list; else to the role whose list holds
/// `spec_gap`, else to the repo's role.
#[test]
fn a_spec_gap_park_goes_to_the_filer_while_it_owns_the_repo() {
    let roles = ["alpha", "beta", "tools"];
    let mut routed = routing(&roles, &[], &[("spec_gap", "tools")]);
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    let (store, _) = store();
    let store = store.with_routing(routed);
    let mut a = crate::store::testing::new_ticket("a gap", &[]);
    a.repo = "example/a".to_string();
    let mut b = crate::store::testing::new_ticket("b gap", &[]);
    b.repo = "example/b".to_string();

    let filed = store.new_ticket_by(Some("alpha"), &a).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", filed).unwrap(), "alpha");
    let row = park(&store, filed, "spec_gap", "spec gap");
    assert_eq!(taker(&store, filed, &row), "alpha");

    // Filed by alpha in beta's repo: alpha no longer owns it.
    let elsewhere = store.new_ticket_by(Some("alpha"), &b).unwrap().id;
    let row = park(&store, elsewhere, "spec_gap", "spec gap");
    assert_eq!(taker(&store, elsewhere, &row), "tools");

    // Filed by no role: the list that holds spec_gap.
    let admin = store.new_ticket_by(Some("admin"), &b).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", admin).unwrap(), "tools");
    let owner = store.new_ticket_by(Some("owner"), &a).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", owner).unwrap(), "tools");

    // With no list holding it, the repo's role.
    let mut bare = routing(&roles, &[], &[]);
    bare.repo_roles = [("example/b".to_string(), "beta".to_string())].into();
    let store2 = crate::store::testing::store().0.with_routing(bare);
    let admin = store2.new_ticket_by(Some("alpha"), &b).unwrap().id;
    assert_eq!(store2.park_taker("spec_gap", admin).unwrap(), "beta");

    // In a repo with no role and no list holding it, the owner.
    let store = store2;
    let mut other = crate::store::testing::new_ticket("unlisted gap", &[]);
    other.repo = "example/other".to_string();
    let admin = store.new_ticket_by(Some("alpha"), &other).unwrap().id;
    assert_eq!(store.park_taker("spec_gap", admin).unwrap(), OWNER);
}

/// D-1064-1: a `questions` park goes to the repo's role whoever filed
/// the ticket.
#[test]
fn a_questions_park_goes_to_the_repos_role_whoever_filed_it() {
    let (store, _) = store();
    let new = crate::store::testing::new_ticket("filed", &[]);
    for filer in ["surveyor", "owner"] {
        let id = store.new_ticket_by(Some(filer), &new).unwrap().id;
        let row = park(&store, id, "questions", "what is meant");
        assert_eq!(taker(&store, id, &row), "flywheel", "{filer}");
    }
}

/// pipeline.md section 2: `[questions]` takes a kind it names, a
/// `parks` list holding `question` the kinds it leaves out, and with
/// neither the repo's role takes every kind.
#[test]
fn a_question_goes_to_the_questions_role_then_a_parks_list_then_the_repos_role() {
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
    for kind in ["design", "process", "tools"] {
        assert_eq!(asking(&store, kind), "flywheel", "the repo's role");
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

/// The ticket's posts from `yardd`, oldest first.
fn notices(store: &Store, id: TicketId) -> Vec<crate::store::Post> {
    let mut posts = store.posts_since(Timestamp(0)).unwrap();
    posts.retain(|post| post.ticket == Some(id) && post.sender == "yardd");
    posts
}

#[test]
fn unpark_and_close_request_end_the_park_with_no_post() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    assert!(store.open_park(id).unwrap().is_some());
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    assert!(store.open_park(id).unwrap().is_none());
    assert!(store.parks().unwrap().is_empty());
    assert_eq!(notices(&store, id).len(), 1, "the unpark posts nothing");

    park(&store, id, "ci_failed", "ci red again");
    assert!(store.open_park(id).unwrap().is_some());
    let close = json!({"reason": "won't do", "by": "surveyor"});
    store.append_event(id, "close.requested", &close).unwrap();
    assert!(store.open_park(id).unwrap().is_none());
    assert_eq!(notices(&store, id).len(), 2);
}

#[test]
fn a_ticket_that_closes_while_parked_ends_its_park() {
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
    assert!(store.open_park(id).unwrap().is_some());
    store.claim(id, "lane-a", lease).unwrap();
    store
        .finish_ticket(held(id), None, |_| {
            Ok(("after_merge.done".to_string(), json!({})))
        })
        .unwrap();
    assert!(store.open_park(id).unwrap().is_none());
    assert!(store.parks().unwrap().is_empty());
    // Closed outright.
    let id = ticket(&store, "two", &[]).id;
    park(&store, id, "ci_failed", "red");
    store.close_ticket(id).unwrap();
    assert!(store.parks().unwrap().is_empty());
}

/// console-api, What `yardd` posts: a park is a notice to its taker in no
/// thread, and the stop wakes the taker (t-697).
#[test]
fn a_park_is_a_notice_to_its_taker_in_no_thread_that_wakes_it() {
    let (store, _) = store();
    let mut routing = routing(&["flywheel", "surveyor"], &[], &[]);
    let activating = crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 3,
        max_tokens_per_day: None,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    routing.activating = [("flywheel".to_string(), activating)].into();
    let store = store.with_routing(routing);
    let id = ticket(&store, "one", &[]).id;
    let row = park(&store, id, "ci_failed", "ci red");
    let notice = store.open_park(id).unwrap().unwrap();
    assert_eq!(
        (notice.sender.as_str(), notice.addressee.as_str()),
        ("yardd", "flywheel")
    );
    assert_eq!(row.payload["for"], "flywheel");
    assert_eq!(notice.topic, None);
    assert!(matches!(
        store.topic(notice.id),
        Err(StoreError::NotInTopic(_))
    ));
    assert!(store.open_topics("flywheel").unwrap().is_empty());
    let woken = store.startable_activations().unwrap();
    assert!(
        woken.iter().any(|activation| activation.role == "flywheel"),
        "{woken:?}"
    );
}

#[test]
fn the_same_stop_again_posts_nothing_and_keeps_its_taker() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "job_failed", "first");
    let first = store.open_park(id).unwrap().unwrap();
    // A blank `seen`, and the same reason again: the event is the record.
    park(&store, id, "job_failed", "  ");
    park(&store, id, "job_failed", "second");
    assert_eq!(notices(&store, id).len(), 1);
    assert_eq!(store.open_park(id).unwrap().unwrap().id, first.id);
}

#[test]
fn the_same_reason_again_keeps_the_taker_and_a_new_reason_tells_it_anew() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "job_failed", "first");
    // Moved, then parked again with the same reason: the taker stays, and
    // nothing more is posted.
    let moved = store
        .move_park(id, "switchyard", "flywheel", Some("a tool"), || Ok(()))
        .unwrap();
    assert_eq!(moved.name, PARK_MOVED);
    let notice = store.open_park(id).unwrap().unwrap();
    assert_eq!(notice.addressee, "switchyard");
    let before = notices(&store, id).len();
    let row = park(&store, id, "job_failed", "second");
    assert_eq!(row.payload["for"], "switchyard");
    assert_eq!(store.open_park(id).unwrap().unwrap().id, notice.id);
    assert_eq!(notices(&store, id).len(), before);
    // A different reason is a new notice to its taker.
    let row = park(&store, id, "pass_failed", "three errors");
    let new = store.open_park(id).unwrap().unwrap();
    assert_ne!(new.id, notice.id);
    assert_eq!(
        Some(new.headline().as_str()),
        Some("t-1 stopped in build: Yard itself failed three times on this")
    );
    assert_eq!(taker(&store, id, &row), "flywheel");
    let parks = store.parks().unwrap();
    assert_eq!(parks.len(), 1);
    assert_eq!(
        (parks[0].reason.as_str(), parks[0].taker.as_str()),
        ("pass_failed", "flywheel")
    );
    assert_eq!(parks[0].since, row.at);
}

#[test]
fn a_park_move_tells_the_new_taker_in_no_thread() {
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "ci_failed", "ci red");
    let old = store.open_park(id).unwrap().unwrap();
    let row = store
        .move_park(
            id,
            "surveyor",
            "flywheel",
            Some("is the ticket still wanted"),
            || Ok(()),
        )
        .unwrap();
    assert_eq!(
        row.payload,
        json!({"from": "flywheel", "to": "surveyor", "by": "flywheel", "ruling": "is the ticket still wanted"})
    );
    let new = store.open_park(id).unwrap().unwrap();
    assert_ne!(new.id, old.id);
    assert_eq!(new.addressee, "surveyor");
    assert!(matches!(
        store.topic(new.id),
        Err(StoreError::NotInTopic(_))
    ));
    assert_eq!(store.parks().unwrap()[0].taker, "surveyor");

    // Not a role: refused. Not parked: refused, and nothing written.
    assert!(
        store
            .move_park(id, "nobody", "flywheel", Some("why"), || Ok(()))
            .is_err()
    );
    store
        .append_event(id, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    let before = store.events(id).unwrap().len();
    let error = store
        .move_park(id, "switchyard", "surveyor", Some("why"), || Ok(()))
        .unwrap_err();
    assert!(error.to_string().contains("is not parked"), "{error}");
    assert_eq!(store.events(id).unwrap().len(), before);
}

#[test]
fn park_moves_are_counted_per_reason_and_pair_of_roles_in_the_window() {
    let (store, clock) = store();
    let roles = ["surveyor", "flywheel", "switchyard"];
    let parks = [("questions", "surveyor"), ("ci_missing", "switchyard")];
    let store = store.with_routing(routing(&roles, &["switchyard"], &parks));
    let id = ticket(&store, "one", &[]).id;
    park(&store, id, "questions", "q");
    let mv = |to: &str| {
        store
            .move_park(id, to, "surveyor", Some("yours"), || Ok(()))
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
            .move_park(other, "surveyor", "switchyard", Some("a filter"), || Ok(()))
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
        .move_park(id, "flywheel", "surveyor", Some("yours"), || Ok(()))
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
    let text = "Host lane-host has had no worker for over 600 s (down since 5 ms since \
                the epoch). If it will not return, `yard host forget lane-host` parks \
                its tickets.";
    let old = store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: text.into(),
        })
        .unwrap();
    // Written before the one template: its text whole, and no detail.
    store
        .conn
        .execute(
            "UPDATE posts SET body = ?2, detail = NULL WHERE id = ?1",
            rusqlite::params![old.id, text],
        )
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
            Some("flywheel holds it now"),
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
        .move_park(id, "flywheel", "switchyard", Some("to flywheel"), || Ok(()))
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
            .move_off(id, "box", "other", crate::store::MoveWhy::LaneWait)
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

/// console-api.md, What `yardd` posts: a lane wait move is recorded by
/// its event, which names both hosts, and posts nothing (t-697).
#[test]
fn a_lane_wait_move_posts_nothing_and_its_event_names_both_hosts() {
    let (store, _) = store();
    let id = ticket(&store, "Waits", &[]).id;
    placed_and_saved(&store, id, "long-host");
    store
        .move_off(id, "long-host", "mac", crate::store::MoveWhy::LaneWait)
        .unwrap();
    let posts = store.posts_since(Timestamp(0)).unwrap();
    assert!(
        posts.iter().all(|post| post.ticket != Some(id)),
        "{posts:?}"
    );
    let moved = store
        .events(id)
        .unwrap()
        .into_iter()
        .find(|event| event.name == crate::dispatcher::PLACEMENT_MOVED)
        .expect("placement.moved");
    assert_eq!(
        (
            &moved.payload["from"],
            &moved.payload["to"],
            &moved.payload["why"]
        ),
        (&json!("long-host"), &json!("mac"), &json!("lane_wait"))
    );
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

/// The open park threads of `ticket`: a park opens none now, so these are
/// threads an old store holds (t-697).
fn open_park_roots(store: &Store, ticket: TicketId) -> i64 {
    store
        .conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM posts r WHERE r.kind = 'park' AND r.ticket = ?1
                   AND r.id IN (SELECT root FROM topic_roots)
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})"
            ),
            [ticket.0],
            |row| row.get(0),
        )
        .unwrap()
}

/// An open park thread on `ticket`, as an old store holds.
fn stale_root(store: &Store, ticket: TicketId) {
    store
        .old_park_thread(ticket, "flywheel", &[], "stopped in build: older")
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
    assert_eq!(open_park_roots(&store, id), 0, "a park opens no thread");
}

#[test]
fn t941_closing_or_unparking_resolves_every_open_park_of_the_ticket() {
    let (store, _) = store();
    let unparked = ticket(&store, "unparked", &[]).id;
    park(&store, unparked, "ci_failed", "red");
    stale_root(&store, unparked);
    stale_root(&store, unparked);
    assert_eq!(open_park_roots(&store, unparked), 2);
    store
        .append_event(unparked, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    assert_eq!(open_park_roots(&store, unparked), 0);

    let closed = ticket(&store, "closed", &[]).id;
    park(&store, closed, "ci_failed", "red");
    stale_root(&store, closed);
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
    assert_eq!(open_park_roots(&store, parked), 0);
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
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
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
    assert_eq!(open_park_roots(&store, live), 0);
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

/// What every open of the store looks for, with nothing to find, costs the
/// same however many parks, threads, posts and answers the store holds
/// (t-1989).
#[test]
fn a_store_opens_clean_at_the_same_cost_when_it_is_larger() {
    let open = |settled: i64| {
        let (mut store, _) = store();
        crate::store::testing::seed_settled_rows(&store, settled);
        let work = crate::store::testing::count_work(&mut store);
        // The stale park threads first, then the parks to route.
        store.route_backfilled().unwrap();
        let parks = work.taken().1;
        store.alert_old_records().unwrap();
        (parks, work.taken().1 - parks)
    };
    let (small, large) = (open(100), open(2_000));
    assert!(
        large.0 <= small.0 + 1 && large.1 <= small.1 + 1,
        "(parks, old records) in thousands of steps: {small:?} grew to {large:?}"
    );
}

/// A park from before parks had takers gets its taker at the next open, and
/// the open after that writes nothing.
#[test]
fn opening_the_store_routes_a_backfilled_park_once() {
    let dir = crate::testing::TempDir::new("parks", "t1989-routed");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let file =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let read = |store: &Store, root: i64| -> (String, String) {
        store
            .conn
            .query_row(
                "SELECT addressee, body FROM posts WHERE id = ?1",
                [root],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let (id, root, taker) = {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        let id = ticket(&store, "old", &[]).id;
        park(&store, id, "ci_failed", "red");
        let taker = store.park_taker("ci_failed", id).unwrap();
        let body = format!("stopped in build: red\n\n{BACKFILLED}");
        let root = store.old_park_thread(id, "nobody", &[], &body).unwrap();
        (id, root, taker)
    };
    let routed = (taker, format!("stopped in build: red\n\n{ROUTED}"));
    assert_ne!(routed.0, "nobody");
    for _ in 0..2 {
        let store = Store::open_configured(&file, clock.clone()).unwrap();
        assert_eq!(read(&store, root), routed);
        assert_eq!(open_park_roots(&store, id), 1);
    }
}

/// The migration lists the park threads an old store left open, and no
/// settled one or notice, so the next open resolves the stale ones.
#[test]
fn the_migration_lists_the_open_park_threads_of_an_old_store() {
    let (store, _) = store();
    let closed = ticket(&store, "closed", &[]).id;
    park(&store, closed, "ci_failed", "red");
    store.close_ticket(closed).unwrap();
    stale_root(&store, closed);
    stale_root(&store, closed);
    let listed = || -> Vec<i64> {
        store
            .conn
            .prepare("SELECT root FROM open_park_roots ORDER BY root")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let open = listed();
    assert_eq!(open.len(), 2);
    store.resolve_topic(open[0], YARDD, Some("done")).unwrap();
    assert_eq!(listed(), open[1..], "a settled thread leaves the list");

    store.resolve_stale_parks().unwrap();
    assert_eq!(open_park_roots(&store, closed), 0);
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

/// D-1064-1: the factory lines of a role's brief (`Store::factory_lines`,
/// "The factory now") name the repo's role as each park's taker. The
/// stand-up's own brief reads no parks, so this branch does not change it.
#[test]
fn the_factory_lines_name_each_repos_own_role_as_its_parks_taker() {
    let mut routed = routing(&["alpha", "beta"], &[], &[]);
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    let store = crate::store::testing::store().0.with_routing(routed);
    let mut a = crate::store::testing::new_ticket("a stopped", &[]);
    a.repo = "example/a".to_string();
    let mut b = crate::store::testing::new_ticket("b stopped", &[]);
    b.repo = "example/b".to_string();
    let a = store.new_ticket_by(Some("owner"), &a).unwrap().id;
    let b = store.new_ticket_by(Some("owner"), &b).unwrap().id;
    park(&store, a, "too_big", "big");
    park(&store, b, "too_big", "big");
    let lines = store.factory_lines(None).unwrap().join("\n");
    assert!(
        lines.contains(&format!("parked {a}: too_big for alpha")),
        "{lines}"
    );
    assert!(
        lines.contains(&format!("parked {b}: too_big for beta")),
        "{lines}"
    );
}

/// D-1064-1: a park wakes its taker, the repo's role, and the improve
/// run's `parks` input of each role (`improve::input_text`) holds the
/// parks of its own repo and none of the other's.
#[test]
fn each_roles_improve_parks_input_holds_only_its_own_repos_parks() {
    let activating = || crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 4,
        max_tokens_per_day: None,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    let mut routed = routing(&["alpha", "beta"], &[], &[]);
    routed.repo_roles = [
        ("example/a".to_string(), "alpha".to_string()),
        ("example/b".to_string(), "beta".to_string()),
    ]
    .into();
    routed.activating = [
        ("alpha".to_string(), activating()),
        ("beta".to_string(), activating()),
    ]
    .into();
    let store = crate::store::testing::store().0.with_routing(routed);
    let mut a = crate::store::testing::new_ticket("a stopped", &[]);
    a.repo = "example/a".to_string();
    let mut b = crate::store::testing::new_ticket("b stopped", &[]);
    b.repo = "example/b".to_string();
    let a = store.new_ticket_by(Some("owner"), &a).unwrap().id;
    let b = store.new_ticket_by(Some("owner"), &b).unwrap().id;
    park(&store, a, "too_big", "big");
    park(&store, b, "too_big", "big");
    let input = |role: &str| crate::improve::input_text(&store, role, "parks").unwrap();
    let (alpha, beta) = (input("alpha"), input("beta"));
    assert!(
        alpha.contains(&format!("{a} ")) && !alpha.contains(&format!("{b} ")),
        "{alpha}"
    );
    assert!(
        beta.contains(&format!("{b} ")) && !beta.contains(&format!("{a} ")),
        "{beta}"
    );
}
