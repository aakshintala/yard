//! Unit tests of the topic reads in `topics.rs`: Needs you, the thread lists
//! and the JSON of posts, questions and threads.
//! Edit it for: Tests of what these reads return.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::ports::clock::Clock;
use crate::ports::clock::fake::FakeClock;
use crate::store::testing::TicketEvents;
use crate::store::{Activating, Ended, Exit, NewPost, Started, Subject};

const ROLES: [&str; 2] = ["flywheel", "switchyard"];

fn store() -> (Store, Arc<FakeClock>) {
    let (store, clock) = crate::store::testing::store();
    let mut routing = crate::store::testing::routing();
    routing.role_host = "execution-host".into();
    for role in ROLES {
        routing.activating.insert(
            role.to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 4,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
    }
    (store.with_routing(routing), clock)
}

fn post(store: &Store, sender: &str, to: &str, reply_to: Option<i64>, tags: &[&str]) -> Post {
    let new = NewPost {
        sender: sender.to_string(),
        addressee: reply_to.is_none().then(|| to.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to,
        body: "Text.".to_string(),
    };
    let tags: Vec<String> = tags.iter().map(ToString::to_string).collect();
    store.new_post_tagged(&new, &tags).unwrap()
}

/// Run a job of `role` started by the post `subject`: the one queued
/// for it, or one started by hand. Its id.
fn run(store: &Store, role: &str, subject: i64) -> i64 {
    let queued = store
        .activations(Some(role), None)
        .unwrap()
        .into_iter()
        .find(|row| {
            row.state == crate::store::ActivationState::Queued
                && row.subject.ends_with(&format!(":{subject}"))
        });
    let id = match queued {
        Some(row) => row.id,
        None => {
            let subject = Subject::parse(&format!("post:{subject}")).unwrap();
            store.start_activation(role, subject, "owner").unwrap().id
        }
    };
    let started = Started {
        key: format!("A-{id}"),
        ..Started::default()
    };
    store.mark_running(id, &started).unwrap();
    id
}

fn stop(store: &Store, id: i64) {
    store
        .end_activation(id, Exit::Stopped, &Ended::default())
        .unwrap();
}

fn activity_of(store: &Store, root: i64) -> Value {
    activity(store, &store.topic(root).unwrap()).unwrap()
}

fn later(clock: &FakeClock) -> i64 {
    clock.advance(Duration::from_secs(60));
    clock.now().0
}

fn entry(role: &str, state: &str, since: i64) -> Value {
    json!({"role": role, "state": state, "since": since})
}

#[test]
fn queued_and_running_jobs_keep_their_activity_through_a_reply() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
    let queued_at = 1_000;
    let queued = store
        .activations(Some("flywheel"), None)
        .unwrap()
        .into_iter()
        .find(|a| a.subject.ends_with(&format!(":{root}")))
        .unwrap()
        .id;
    store.pick_up("flywheel", &[root]).unwrap();
    assert_eq!(
        activity_of(&store, root),
        json!([
            entry("flywheel", "queued", queued_at),
            entry("switchyard", "queued", queued_at)
        ])
    );
    let started_at = later(&clock);
    let other = run(&store, "switchyard", root);
    assert_eq!(
        activity_of(&store, root),
        json!([
            entry("switchyard", "working", started_at),
            entry("flywheel", "queued", queued_at)
        ])
    );
    store
        .mark_running(
            queued,
            &Started {
                key: "A-queued".into(),
                ..Started::default()
            },
        )
        .unwrap();
    post(&store, "flywheel", "all", Some(root), &[]);
    assert_eq!(
        activity_of(&store, root),
        json!([
            entry("flywheel", "working", started_at),
            entry("switchyard", "working", started_at)
        ])
    );
    stop(&store, queued);
    stop(&store, other);
    assert_eq!(activity_of(&store, root), json!([]));
}

#[test]
fn working_for_a_role_wins_over_its_queued_job() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    let reply = post(&store, "flywheel", "all", Some(root), &[]).id;
    store
        .start_activation(
            "flywheel",
            Subject::parse(&format!("post:{reply}")).unwrap(),
            "owner",
        )
        .unwrap();
    let started = later(&clock);
    let running = run(&store, "flywheel", root);
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "working", started)])
    );
    stop(&store, running);
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "queued", 1_000)])
    );
    let remaining = run(&store, "flywheel", reply);
    stop(&store, remaining);
    assert_eq!(activity_of(&store, root), json!([]));
}

#[test]
fn needs_you_and_activity_report_machine_delivery_and_stop_state() {
    let (store, _) = store();
    store.set_activation_host("execution-host").unwrap();
    let root = store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "Please check the waiting work".into(),
        })
        .unwrap();
    let row = store
        .start_activation(
            "flywheel",
            Subject::parse(&format!("topic:{}", root.id)).unwrap(),
            OWNER,
        )
        .unwrap();
    store
        .hold_activation(row.id, Some("target login unavailable"))
        .unwrap();
    let needs = needs_you(&store).unwrap();
    let machine = &needs["topics"][0]["role_machines"][0];
    assert_eq!(machine["role"], "flywheel");
    assert_eq!(machine["selected_host"], "execution-host");
    assert_eq!(machine["sessions"][0]["machines"]["state"], "blocked");
    assert_eq!(
        machine["sessions"][0]["machines"]["blocking_reason"],
        "target login unavailable"
    );
    assert_eq!(
        machine["sessions"][0]["machines"]["delivery_state"],
        "pending"
    );
    assert!(machine["sessions"][0]["machines"]["actual_host"].is_null());
    store.hold_activation(row.id, None).unwrap();
    store
        .bind_role_route(
            &row,
            &crate::store::RoleMapping {
                account: None,
                runner: None,
                remote: None,
                granted: true,
            },
            "execution-host",
        )
        .unwrap();
    store
        .mark_running(
            row.id,
            &Started {
                key: row.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    store.stop_activation(row.id).unwrap();
    let activity = super::super::activity::list(&store, false).unwrap();
    let item = activity["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["post"]["id"] == root.id)
        .unwrap();
    let machine = &item["role_machines"][0]["sessions"][0]["machines"];
    assert_eq!(machine["actual_host"], "execution-host");
    assert_eq!(machine["state"], "stop pending");
}

#[test]
fn queued_activity_is_carried_by_thread_list_rows() {
    let (store, _) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    let recent = recent::recent(&store, &ROLES, None).unwrap();
    let row = recent["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == root)
        .unwrap();
    assert_eq!(row["activity"], json!([entry("flywheel", "queued", 1_000)]));
    let search = search::answer(&store, &ROLES, "q=Text").unwrap().unwrap();
    let row = search["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == root)
        .unwrap();
    assert_eq!(row["activity"], json!([entry("flywheel", "queued", 1_000)]));

    let find = |page: &Value, field: &str, id: i64| {
        page[field]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("missing thread {id} in {field}: {page}"))["activity"]
            .clone()
    };
    let expected = json!([entry("flywheel", "queued", 1_000)]);
    let page = list(&store, &ROLES, &Query::parse("").unwrap()).unwrap();
    assert_eq!(find(&page, "topics", root), expected, "topics");
    let page = direct(&store, &ROLES, "flywheel", None).unwrap().unwrap();
    assert_eq!(find(&page, "topics", root), expected, "Direct topic");
    assert_eq!(page["activity"], expected, "Direct activity");

    // A question to the owner is still unanswered while a thread-started job is queued.
    let question = store
        .new_post(&NewPost {
            sender: "flywheel".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: None,
            body: "Please answer.".into(),
        })
        .unwrap()
        .id;
    store
        .start_activation(
            "flywheel",
            Subject::parse(&format!("post:{question}")).unwrap(),
            "owner",
        )
        .unwrap();
    let needs = needs_you(&store).unwrap();
    assert_eq!(find(&needs, "topics", question), expected, "Needs you");
    let inbox = inbox::inbox(&store, &ROLES).unwrap();
    assert_eq!(find(&inbox, "needs", question), expected, "Inbox needs");

    // A reply makes the owner's other thread unread without ending its queued job.
    post(&store, "flywheel", "all", Some(root), &[]);
    let inbox = inbox::inbox(&store, &ROLES).unwrap();
    assert_eq!(find(&inbox, "unread", root), expected, "Inbox unread");

    let between = post(&store, "flywheel", "switchyard", None, &[]).id;
    let page = list(&store, &ROLES, &Query::parse("between=roles").unwrap()).unwrap();
    assert_eq!(
        find(&page, "topics", between),
        json!([entry("switchyard", "queued", 1_000)]),
        "between roles"
    );
}

#[test]
fn roles_running_names_each_running_activation_and_the_thread_it_works_in() {
    let (store, clock) = store();
    store.set_activation_host("execution-host").unwrap();
    assert_eq!(roles_running(&store).unwrap(), Vec::<Value>::new());
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    let reply = post(&store, "flywheel", "all", Some(root), &[]).id;
    let title = store.topic(root).unwrap().title();
    // Started by a post inside the thread: the thread is the root's.
    let first = later(&clock);
    run(&store, "flywheel", reply);
    // An `improve` run: no thread started it.
    let second = later(&clock);
    let improve = store
        .start_activation("switchyard", Subject::parse("improve").unwrap(), "yardd")
        .unwrap()
        .id;
    let started = Started {
        key: format!("A-{improve}"),
        ..Started::default()
    };
    store.mark_running(improve, &started).unwrap();
    let machines = json!({"selected_host":"execution-host", "generation":1,
        "actual_host":null, "actual_generation":null, "account_label":null,
        "state":"running", "blocking_reason":null, "delivery_state":null,
        "deliveries":[], "last_seen":null});
    assert_eq!(
        roles_running(&store).unwrap(),
        vec![
            json!({"role": "flywheel", "topic": root, "title": title, "since": first, "machines": machines}),
            json!({"role": "switchyard", "topic": null, "title": null, "since": second, "machines": machines}),
        ]
    );
    stop(&store, improve);
    assert_eq!(
        roles_running(&store).unwrap().len(),
        1,
        "an ended one is gone"
    );
}

#[test]
fn a_role_has_it_once_it_picks_up_and_works_while_its_job_runs_and_its_post_clears_it() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "queued", 1_000)])
    );
    later(&clock);
    store.pick_up("flywheel", &[root]).unwrap();
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "queued", 1_000)])
    );
    let started = later(&clock);
    let job = run(&store, "flywheel", root);
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "working", started)]),
        "a role working that has also picked up is working, once"
    );
    stop(&store, job);
    assert_eq!(activity_of(&store, root)[0]["state"], "has_it");
    post(&store, "flywheel", "all", Some(root), &[]);
    assert_eq!(activity_of(&store, root), json!([]), "its post clears it");
    // The owner's next post, picked up again, is held again.
    let next = post(&store, OWNER, "all", Some(root), &[]).id;
    assert_eq!(activity_of(&store, root)[0]["state"], "queued");
    store.pick_up("flywheel", &[next]).unwrap();
    assert_eq!(activity_of(&store, root)[0]["state"], "queued");
}

#[test]
fn two_roles_working_are_listed_by_the_earlier_start_and_the_first_hands_over_when_it_stops() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "all", None, &["switchyard", "flywheel"]).id;
    let first = later(&clock);
    let job = run(&store, "flywheel", root);
    let second = later(&clock);
    run(&store, "switchyard", root);
    assert_eq!(
        activity_of(&store, root),
        json!([
            entry("flywheel", "working", first),
            entry("switchyard", "working", second)
        ])
    );
    stop(&store, job);
    assert_eq!(
        activity_of(&store, root),
        json!([entry("switchyard", "working", second)])
    );
}

#[test]
fn a_tie_on_time_goes_to_the_role_the_owners_post_names_first() {
    let (store, _clock) = store();
    let root = post(&store, OWNER, "all", None, &["switchyard", "flywheel"]).id;
    store.pick_up("flywheel", &[root]).unwrap();
    store.pick_up("switchyard", &[root]).unwrap();
    let listed = activity_of(&store, root);
    let roles: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["switchyard", "flywheel"]);
}

#[test]
fn a_role_working_is_listed_before_one_that_has_held_it_longer() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
    let finished = run(&store, "flywheel", root);
    stop(&store, finished);
    store.pick_up("flywheel", &[root]).unwrap();
    let started = later(&clock);
    let job = run(&store, "switchyard", root);
    assert_eq!(
        activity_of(&store, root),
        json!([
            entry("switchyard", "working", started),
            entry("flywheel", "has_it", 1_000)
        ])
    );
    stop(&store, job);
    assert_eq!(
        activity_of(&store, root),
        json!([entry("flywheel", "has_it", 1_000)])
    );
}

#[test]
fn a_job_a_post_in_a_park_thread_started_shows_its_role_working_there() {
    let (store, clock) = store();
    let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    store.append_event(ticket, "parked", &payload).unwrap();
    // A park thread of old (t-697): a park opens none now.
    let root = store.old_park_root(ticket).unwrap();
    let taker = store.post(root).unwrap().addressee;
    let seq = store
        .events(ticket)
        .unwrap()
        .iter()
        .rev()
        .find(|event| event.name == "parked")
        .unwrap()
        .seq;
    let reply = NewPost {
        sender: OWNER.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: Some(ticket),
        reply_to: Some(root),
        body: "Go on.".to_string(),
    };
    store.new_post(&reply).unwrap();
    assert_eq!(
        activity_of(&store, root),
        json!([entry(&taker, "queued", 1_000)])
    );
    let started = later(&clock);
    let queued = store
        .activations(Some(&taker), None)
        .unwrap()
        .into_iter()
        .find(|row| row.subject == format!("park:{seq}"))
        .unwrap();
    let key = Started {
        key: "A-park".to_string(),
        ..Started::default()
    };
    store.mark_running(queued.id, &key).unwrap();
    assert_eq!(
        activity_of(&store, root),
        json!([entry(&taker, "working", started)])
    );
}

#[test]
fn a_repo_decision_with_no_ticket_carries_its_repo_for_the_apps_pr_links() {
    let (store, _) = store();
    let asked = crate::store::NewReach {
        reach: Some(crate::store::ReachKind::Repo),
        repo: Some("example/yard".to_string()),
        doc: Some("docs/design/worker.md".to_string()),
        doc_ticket: None,
        replaces: None,
        major: false,
        repos: vec!["example/yard".to_string()],
    };
    let new = NewPost {
        sender: "flywheel".to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Decision,
        ticket: None,
        reply_to: None,
        body: "Merged in PR #1589".to_string(),
    };
    let root = store.new_post_reaching(&new, Some(&asked)).unwrap();
    let thread = one(&store, &ROLES, root.id).unwrap().unwrap();
    assert_eq!(thread["ticket_repo"], json!(null));
    assert_eq!(thread["posts"][0]["repo"], json!("example/yard"));
    assert_eq!(thread["posts"][0]["for"], json!(["surveyor"]));
    // A post with no reach has none.
    let plain = store.new_post(&NewPost {
        kind: PostKind::Post,
        addressee: None,
        reply_to: Some(root.id),
        body: "ok".to_string(),
        ..new
    });
    let plain = plain.unwrap();
    let thread = one(&store, &ROLES, root.id).unwrap().unwrap();
    let reply = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|post| post["id"] == json!(plain.id))
        .unwrap();
    assert_eq!(reply["repo"], json!(null));
}

#[test]
fn a_thread_names_the_pull_request_while_its_ticket_is_parked_on_a_failing_check() {
    let (store, _) = store();
    let ticket = crate::store::testing::ticket(&store, "one", &[]);
    let id = ticket.id;
    store
        .append_event(id, "open_pr.done", &json!({"pr": 42}))
        .unwrap();
    let ask = |body: &str| NewPost {
        sender: "flywheel".to_string(),
        addressee: Some(OWNER.to_string()),
        kind: PostKind::Question,
        ticket: Some(id),
        reply_to: None,
        body: body.to_string(),
    };
    // Before the park: nothing to add.
    let before = store.new_post(&ask("Merge past it?")).unwrap().id;
    assert_eq!(
        one(&store, &ROLES, before).unwrap().unwrap()["posts"][0]["for"],
        json!(["owner"])
    );
    assert_eq!(
        one(&store, &ROLES, before).unwrap().unwrap()["ci_failed"],
        Value::Null
    );

    let payload = json!({"step": "wait_ci", "reason": "ci_failed", "seen": "red", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    let root = store
        .new_post(&ask("Merge past the failing check?"))
        .unwrap()
        .id;
    let url = format!("https://github.com/{}/pull/42", ticket.repo);
    assert_eq!(
        one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
        json!({"pr": 42, "pr_url": url})
    );
    // The ticket's repo rides along for the app's `PR #<n>` links.
    assert_eq!(
        one(&store, &ROLES, root).unwrap().unwrap()["ticket_repo"],
        json!(ticket.repo)
    );
    // An annotation after the park leaves it the last record.
    store
        .append_event(id, "ticket.marked", &json!({"by": "flywheel"}))
        .unwrap();
    assert_eq!(
        one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"]["pr"],
        42
    );

    // The park ends: the line goes.
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    assert_eq!(
        one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
        Value::Null
    );

    // Another reason does not count.
    let payload = json!({"step": "build", "reason": "round_limit", "seen": "", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    assert_eq!(
        one(&store, &ROLES, root).unwrap().unwrap()["ci_failed"],
        Value::Null
    );
}

#[test]
fn thread_and_channel_reads_name_recipients_without_the_reply_default() {
    let (store, _) = store();
    let root = post(&store, OWNER, "all", None, &[]);
    let new = NewPost {
        sender: OWNER.into(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root.id),
        body: "Reply".into(),
    };
    let asked = store
        .write_post_fyi(
            &new,
            &["flywheel".into()],
            &["switchyard".into()],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    let plain = store.new_post(&new).unwrap();
    // Older board rows can contain questions inside a thread, even though new questions are
    // roots. Their addressees still belong in the thread read.
    let legacy = |kind, to: &str| {
        store
            .insert_old_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some(to.into()),
                kind,
                ..new.clone()
            })
            .unwrap()
    };
    let question = legacy(PostKind::Question, "owner");
    // The current store forbids decision replies. Exercise the serializer's decision branch
    // with an in-memory reply so it does not silently lose an addressee if it is ever given one.
    let mut decision = question.clone();
    decision.kind = PostKind::Decision;
    decision.addressee = "switchyard".into();
    let topic = store.topic(root.id).unwrap();
    let decision_json = show::post_json(
        &store,
        &decision,
        &[],
        &topic,
        &Default::default(),
        &[],
        &Default::default(),
    )
    .unwrap();
    let thread = one(&store, &ROLES, root.id).unwrap().unwrap();
    let posts = thread["posts"].as_array().unwrap();
    let read = |id| posts.iter().find(|p| p["id"] == id).unwrap();
    assert_eq!(read(root.id)["for"], json!(["all"]));
    assert_eq!(read(asked.id)["for"], json!(["flywheel"]));
    assert_eq!(read(asked.id)["fyi"], json!(["switchyard"]));
    assert_eq!(read(plain.id)["for"], json!([]));
    assert_eq!(read(plain.id)["fyi"], json!([]));
    assert_eq!(read(question.id)["for"], json!(["owner"]));
    assert_eq!(decision_json["for"], json!(["switchyard"]));
    let page = list(&store, &ROLES, &Query::parse("").unwrap()).unwrap();
    let row = page["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == root.id)
        .unwrap();
    assert_eq!(row["for"], json!(["all"]));
    assert_eq!(row["fyi"], json!([]));

    let multi = post(&store, OWNER, "flywheel", None, &["flywheel", "switchyard"]);
    let read = one(&store, &ROLES, multi.id).unwrap().unwrap();
    assert_eq!(read["posts"][0]["for"], json!(["flywheel", "switchyard"]));
    let root_fyi = store
        .write_post_fyi(
            &NewPost {
                reply_to: None,
                addressee: Some("all".into()),
                ..new.clone()
            },
            &[],
            &["switchyard".into()],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    store
        .open_work(&crate::store::NewWork {
            slug: "release".into(),
            name: "Release".into(),
            scope: "Ship".into(),
            keeper: None,
            by: OWNER.into(),
        })
        .unwrap();
    store
        .place_topic(root_fyi.id, Some("release"), OWNER)
        .unwrap();
    let page = list(&store, &ROLES, &Query::parse("work=release").unwrap()).unwrap();
    let row = page["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == root_fyi.id)
        .unwrap();
    assert_eq!(row["fyi"], json!(["switchyard"]));
    let only_fyi = store
        .write_post_fyi(
            &new,
            &[],
            &["switchyard".into()],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    let only_asked = store
        .write_post_fyi(
            &new,
            &["flywheel".into()],
            &[],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    let read = one(&store, &ROLES, root.id).unwrap().unwrap();
    let posts = read["posts"].as_array().unwrap();
    let find = |id| posts.iter().find(|p| p["id"] == id).unwrap();
    assert_eq!(
        (
            find(only_fyi.id)["for"].clone(),
            find(only_fyi.id)["fyi"].clone()
        ),
        (json!([]), json!(["switchyard"]))
    );
    assert_eq!(
        (
            find(only_asked.id)["for"].clone(),
            find(only_asked.id)["fyi"].clone()
        ),
        (json!(["flywheel"]), json!([]))
    );
}

#[test]
fn the_owners_post_lists_who_picked_it_up_and_whether_all_it_names_did() {
    let (store, clock) = store();
    let both = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
    let none = post(&store, OWNER, "flywheel", None, &[]).id;
    let note = post(&store, "flywheel", "owner", None, &[]).id;
    let read = |id: i64| {
        let thread = one(&store, &ROLES, id).unwrap().unwrap();
        thread["posts"][0].clone()
    };
    // The list's row says the same of its root.
    let row = |id: i64| {
        let query = Query::parse("").unwrap();
        let page = list(&store, &ROLES, &query).unwrap();
        let rows = page["topics"].as_array().unwrap();
        let row = rows.iter().find(|row| row["id"] == id).unwrap();
        (
            row["root_picked_up"].clone(),
            row["root_picked_up_by_all"].clone(),
        )
    };
    assert_eq!(row(both), (json!([]), json!(false)));
    store.pick_up("flywheel", &[note]).unwrap();
    assert_eq!(row(note), (json!([]), json!(false)), "a role's root");
    assert_eq!(
        (&read(none)["picked_up"], &read(none)["picked_up_by_all"]),
        (&json!([]), &json!(false))
    );
    store.pick_up("flywheel", &[both]).unwrap();
    assert_eq!(
        (&read(both)["picked_up"], &read(both)["picked_up_by_all"]),
        (&json!([{"role": "flywheel", "at": 1_000}]), &json!(false))
    );
    assert_eq!(
        row(both),
        (json!([{"role": "flywheel", "at": 1_000}]), json!(false))
    );
    let at = later(&clock);
    store.pick_up("switchyard", &[both]).unwrap();
    assert_eq!(
        read(both)["picked_up"][1],
        json!({"role": "switchyard", "at": at})
    );
    assert_eq!(read(both)["picked_up_by_all"], true);
    assert_eq!(
        row(both),
        (
            json!([{"role": "flywheel", "at": 1_000}, {"role": "switchyard", "at": at}]),
            json!(true)
        )
    );
    // A role's post lists none.
    let reply = post(&store, "flywheel", "all", Some(both), &[]).id;
    let thread = one(&store, &ROLES, both).unwrap().unwrap();
    let reply = thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|post| post["id"] == reply)
        .unwrap();
    assert_eq!(reply["picked_up"], json!([]));
}

#[test]
fn an_admin_wait_for_a_role_turns_the_owners_post_picked_up_by_that_role() {
    let (store, clock) = store();
    let note = post(&store, OWNER, "flywheel", None, &[]).id;
    let store = store.with_caller("admin");
    let pace = crate::cli::Pace {
        clock: clock.as_ref(),
        sleep: &|_| {},
    };
    let waited =
        crate::cli::wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
    assert_eq!(waited.value["posts"][0]["id"], note);
    let thread = one(&store, &ROLES, note).unwrap().unwrap();
    assert_eq!(
        (
            &thread["posts"][0]["picked_up"],
            &thread["posts"][0]["picked_up_by_all"]
        ),
        (&json!([{"role": "flywheel", "at": 1_000}]), &json!(true))
    );
}

#[test]
fn direct_shows_the_roles_working_thread_and_among_equals_the_newest() {
    let (store, clock) = store();
    let one = post(&store, OWNER, "flywheel", None, &[]).id;
    let two = post(&store, OWNER, "flywheel", None, &[]).id;
    let first = run(&store, "flywheel", one);
    stop(&store, first);
    let second = run(&store, "flywheel", two);
    stop(&store, second);
    store.pick_up("flywheel", &[one]).unwrap();
    let newer = later(&clock);
    store.pick_up("flywheel", &[two]).unwrap();
    let direct = |store: &Store| direct(store, &ROLES, "flywheel", None).unwrap().unwrap();
    assert_eq!(
        direct(&store)["activity"],
        json!([entry("flywheel", "has_it", newer)])
    );
    let started = later(&clock);
    run(&store, "flywheel", one);
    assert_eq!(
        direct(&store)["activity"],
        json!([entry("flywheel", "working", started)])
    );
}

/// Each owner post of `root`'s thread with its `picked_up_by_all`.
fn by_all(store: &Store, root: i64) -> Vec<(i64, bool)> {
    let thread = one(store, &ROLES, root).unwrap().unwrap();
    thread["posts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|post| post["from"] == OWNER || post["sender"] == OWNER)
        .map(|post| {
            (
                post["id"].as_i64().unwrap(),
                post["picked_up_by_all"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_tagged_reply_waits_only_for_the_role_it_tags() {
    let (store, _clock) = store();
    // A thread to flywheel, then the owner's reply that tags switchyard:
    // it does not go to flywheel, though flywheel still owes the root
    // (t-3019).
    let root = store
        .new_post(&NewPost {
            sender: "switchyard".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Which?".to_string(),
        })
        .unwrap()
        .id;
    let reply = post(&store, OWNER, "all", Some(root), &["switchyard"]).id;
    assert_eq!(by_all(&store, root), [(reply, false)]);
    store.pick_up("switchyard", &[reply]).unwrap();
    assert_eq!(by_all(&store, root), [(reply, true)]);
}

#[test]
fn an_owner_reply_to_all_with_no_tags_counts_the_roles_an_earlier_post_tagged() {
    let (store, _clock) = store();
    let root = post(&store, OWNER, "all", None, &["flywheel", "switchyard"]).id;
    let reply = post(&store, OWNER, "all", Some(root), &[]).id;
    store.pick_up("flywheel", &[root, reply]).unwrap();
    assert_eq!(by_all(&store, root), [(root, false), (reply, false)]);
    store.pick_up("switchyard", &[root, reply]).unwrap();
    assert_eq!(by_all(&store, root), [(root, true), (reply, true)]);
}
#[test]
fn nav_keeps_tagged_direct_thread_in_direct_not_general() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    clock.advance(Duration::from_secs(1));
    let reply = post(&store, OWNER, "all", Some(root), &["switchyard"]);
    let nav = nav(&store, &ROLES, &ROLES, false).unwrap();
    let direct = nav["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["role"] == "flywheel")
        .unwrap();
    assert_eq!(direct["last_at"], reply.at.0);
    assert!(nav["general"]["last_at"].is_null());
}
#[test]
fn nav_general_last_excludes_direct_thread_of_removed_role() {
    let (store, clock) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    clock.advance(Duration::from_secs(1));
    post(&store, OWNER, "all", Some(root), &[]);
    assert!(
        nav(&store, &["switchyard"], &["switchyard"], false).unwrap()["general"]["last_at"]
            .is_null()
    );
}
#[test]
fn nav_general_last_excludes_resolved_yardd_notice() {
    let (store, clock) = store();
    let alert = store
        .new_post(&NewPost {
            sender: "yardd".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "Alert".into(),
        })
        .unwrap();
    assert_eq!(
        nav(&store, &ROLES, &ROLES, false).unwrap()["general"]["last_at"],
        alert.at.0
    );
    clock.advance(Duration::from_secs(1));
    store.resolve_topic(alert.id, "yardd", None).unwrap();
    assert!(nav(&store, &ROLES, &ROLES, false).unwrap()["general"]["last_at"].is_null());
}

#[test]
fn a_thread_says_who_a_reply_goes_to() {
    let (store, _clock) = store();
    let root = post(&store, OWNER, "flywheel", None, &[]).id;
    let goes_to =
        |store: &Store| one(store, &ROLES, root).unwrap().unwrap()["reply_goes_to"].clone();
    assert_eq!(
        goes_to(&store),
        json!({"lead": ["flywheel"], "waiting": []})
    );
    // A Direct thread stays with its role, whoever posted last.
    post(&store, "switchyard", OWNER, Some(root), &[]);
    assert_eq!(
        goes_to(&store),
        json!({"lead": ["flywheel"], "waiting": []})
    );
    // In a thread that is not Direct, the role the owner tagged last.
    let root = post(&store, OWNER, "all", None, &["flywheel"]).id;
    post(&store, OWNER, "all", Some(root), &["switchyard"]);
    let thread = one(&store, &ROLES, root).unwrap().unwrap();
    assert_eq!(
        thread["reply_goes_to"],
        json!({"lead": ["switchyard"], "waiting": []})
    );
    // A role dropping in on another role's answer does not take the lead.
    let root = post(&store, OWNER, "all", None, &[]).id;
    let answer = post(&store, "flywheel", OWNER, Some(root), &[]).id;
    post(&store, "switchyard", OWNER, Some(answer), &[]);
    let thread = one(&store, &ROLES, root).unwrap().unwrap();
    assert_eq!(
        thread["reply_goes_to"],
        json!({"lead": ["flywheel"], "waiting": []})
    );
}
