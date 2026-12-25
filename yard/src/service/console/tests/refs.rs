//! A thread read's `refs[]` (console-api.md, `GET /api/topics/{id}`): the
//! tickets a thread names and those filed from it, on a real store.

use super::passkey::enrolled_with;
use super::threads::{reply, thread};
use super::tickets::json_of;
use super::*;

/// A ticket titled `title` filed by a flywheel activation the thread `topic`
/// started, as a role's token files one (roles.md section 4).
fn filed_from(world: &World, topic: i64, title: &str) -> TicketId {
    filed_by(world, &format!("topic:{topic}"), title)
}

/// A ticket titled `title` filed by a flywheel activation of `subject`.
pub(super) fn filed_by(world: &World, subject: &str, title: &str) -> TicketId {
    let mut routing = crate::store::testing::team();
    let on = crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 4,
        max_minutes: 60,
        max_tokens_per_day: None,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    routing.activating.insert("flywheel".to_string(), on);
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing);
    let subject = crate::store::Subject::parse(subject).unwrap();
    let id = store
        .start_activation("flywheel", subject, "owner")
        .unwrap()
        .id;
    let new = NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    store
        .with_activation(id, "flywheel")
        .new_ticket_by(Some("flywheel"), &new)
        .unwrap()
        .id
}

#[test]
fn thread_refs_do_not_multiply_ready_list_work() {
    let (world, _phone) = enrolled_with("threads-refs-ready-work", false);
    for i in 0..400 {
        crate::store::testing::ticket(&world.store, &format!("Ready {i}"), &[]);
    }
    let topic = thread(&world, "A thread with filed tickets.");
    for i in 0..40 {
        let post = reply(&world, "owner", topic, &format!("Reply {i}"));
        filed_by(&world, &format!("post:{post}"), &format!("Filed {i}"));
    }
    let started = std::time::Instant::now();
    for _ in 0..3 {
        world.store.ready_list().unwrap();
    }
    let one_ready = started.elapsed() / 3;
    world.store.count_ready_reads(true);
    let started = std::time::Instant::now();
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    let elapsed = started.elapsed();
    assert_eq!(world.store.count_ready_reads(false), 1);
    eprintln!("40-ticket thread read {elapsed:?}; one ready-list read {one_ready:?}");
    assert_eq!(read["refs"].as_array().unwrap().len(), 40);
    assert!(
        elapsed < one_ready * 15,
        "thread read {elapsed:?} multiplies one ready-list read {one_ready:?}"
    );
}

#[test]
fn a_thread_read_marks_only_the_ticket_it_filed_made_here() {
    let (world, _phone) = enrolled_with("threads-refs-made", false);
    let named = super::tickets::ticket(&world, "example/yard", "Named one", "", Some(31));
    let topic = thread(&world, "Filing one.");
    let made = filed_from(&world, topic, "Made one");
    let elsewhere = thread(&world, "Another thread.");
    filed_from(&world, elsewhere, "Made elsewhere");
    let text = format!("Like https://github.com/example/yard/issues/31 and t-{named}, t-999.");
    reply(&world, "owner", topic, &text);
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    let row = |id: TicketId, title: &str, made_here: bool, shown: String| {
        json!({"id": id.to_string(), "title": title, "state": "ready", "made_here": made_here,
               "waits_on_owner": false, "ref": shown})
    };
    assert_eq!(
        read["refs"],
        json!([
            row(named, "Named one", false, "#31".to_string()),
            row(made, "Made one", true, made.to_string()),
        ]),
    );
}

/// A ticket parked on `ci_failed`, which flywheel takes first.
fn parked(world: &World, title: &str) -> TicketId {
    let id = crate::store::testing::ticket(&world.store, title, &[]).id;
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "red", "logs": []});
    world.store.append_event(id, "parked", &payload).unwrap();
    id
}

fn waits(read: &Value, id: TicketId) -> Value {
    let row = read["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id.to_string())
        .unwrap_or_else(|| panic!("{id} not in {read}"));
    row["waits_on_owner"].clone()
}

#[test]
fn a_ticket_parked_on_the_owner_waits_on_owner_and_one_moved_or_released_does_not() {
    let (world, _phone) = enrolled_with("threads-refs-waits", false);
    let owner = parked(&world, "Owner holds");
    world
        .store
        .move_park(owner, "owner", "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    let moved = parked(&world, "Role holds");
    world
        .store
        .move_park(moved, "surveyor", "flywheel", Some("yours"), || Ok(()))
        .unwrap();
    let released = parked(&world, "Released");
    world.store.unpark(released, "owner", || Ok(())).unwrap();
    let topic = thread(&world, &format!("Look at {owner}, {moved} and {released}."));
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    assert_eq!(waits(&read, owner), json!(true), "{read}");
    assert_eq!(waits(&read, moved), json!(false), "{read}");
    assert_eq!(waits(&read, released), json!(false), "{read}");
}

#[test]
fn a_ticket_filed_from_a_post_or_a_park_belongs_to_that_thread_only() {
    let (world, _phone) = enrolled_with("threads-refs-subjects", false);
    let topic = thread(&world, "Root.");
    let post = reply(&world, "owner", topic, "A reply.");
    let other = thread(&world, "Elsewhere.");
    let other_post = reply(&world, "owner", other, "Another reply.");
    let from_post = filed_by(&world, &format!("post:{post}"), "From a post");
    filed_by(&world, &format!("post:{other_post}"), "From another post");
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    let ids: Vec<_> = read["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(from_post.to_string())], "{read}");
    assert_eq!(read["refs"][0]["made_here"], true);

    // A park opens no thread now (t-697); one of old still has its refs.
    let held = parked(&world, "Parked");
    let root = world.store.old_park_root(held).unwrap();
    let seq = world.store.events(held).unwrap().last().unwrap().seq;
    let other_held = parked(&world, "Parked too");
    let other_seq = world.store.events(other_held).unwrap().last().unwrap().seq;
    let from_park = filed_by(&world, &format!("park:{seq}"), "From a park");
    filed_by(&world, &format!("park:{other_seq}"), "From another park");
    let read = json_of(&world, &format!("/api/topics/{root}"));
    let ids: Vec<_> = read["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    // The park thread names its own ticket; the other park's filing is absent.
    assert_eq!(
        ids,
        vec![json!(held.to_string()), json!(from_park.to_string())],
        "{read}"
    );
    assert_eq!(read["refs"][1]["made_here"], true);
}
