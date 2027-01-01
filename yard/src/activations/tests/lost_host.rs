//! Threads of a machine that is down (`docs/design/role-machines.md`,
//! section 5): which move by themselves, and which a person is told of.

use std::time::Duration;

use super::pick_host::{Listed, listed};
use super::*;
use crate::activations::helpers::run_helper;
use crate::store::alerts::AlertKind;
use crate::store::{MoveAsk, Subject};
use crate::values::authority::Actor;

/// The default of `role_move_after_minutes`.
const LIMIT: Duration = Duration::from_secs(15 * 60);
const MS: Duration = Duration::from_millis(1);

/// A thread whose session ran on `one` and ended: its root and that session.
fn idle(l: &Listed) -> (i64, i64) {
    let (root, first) = l.thread(None);
    assert_eq!(l.tick(), [first]);
    assert_eq!(l.host(first).as_deref(), Some("one"));
    l.h.post(ROLE, "", PostKind::Post, Some(root));
    l.h.jobs.hold(false);
    l.tick();
    l.h.jobs.hold(true);
    assert_eq!(l.h.row(first).state, ActivationState::Ended);
    (root, first)
}

/// The machine of the queued `id` answers no ask about it, as one that is
/// down does; `None` ends that.
fn silent(l: &Listed, id: Option<i64>) {
    let end = id.map_or("no key".to_string(), |id| format!("-{id}"));
    l.h.jobs.unaskable_by(&end, "not connected");
}

/// The machine and generation of the thread's newest work.
fn place(l: &Listed, root: i64) -> (String, i64) {
    let rows = l.h.rows().into_iter().rev();
    let subject = Some(format!("topic:{root}"));
    let newest = rows
        .into_iter()
        .find(|row| l.h.store.thread_of(row).unwrap() == subject);
    let placed = l.h.store.activation_placement(newest.unwrap().id).unwrap();
    (placed.host, placed.generation)
}

fn thread_text(l: &Listed, root: i64) -> String {
    let replies = l.h.store.topic(root).unwrap().replies;
    let bodies: Vec<_> = replies.into_iter().map(|post| post.body).collect();
    bodies.join("\n")
}

/// The open alerts on threads of a machine that is down, as posted.
fn alerts(l: &Listed) -> Vec<String> {
    let keys = l.h.store.open_alert_keys(AlertKind::Host).unwrap();
    keys.iter()
        .filter(|key| key.starts_with("role-lost:"))
        .map(|key| {
            let alert = l.h.store.open_alert(key).unwrap().unwrap();
            let post = alert.post.or(alert.owner).unwrap();
            let post = l.h.store.post(post).unwrap();
            format!("{}\n{}", post.body, post.detail.unwrap_or_default())
        })
        .collect()
}

fn command(root: i64) -> String {
    format!("`yard role move {ROLE} --subject topic:{root} --host two --abandon-lost --confirm`")
}

/// Work that only waits goes on elsewhere, once, and its old machine gets
/// none of it back. Moved too early, it loses its conversation for nothing.
#[test]
fn queued_work_moves_once_after_the_time_and_never_back() {
    let l = listed(3);
    let (root, _) = idle(&l);
    let (quiet, _) = idle(&l);
    l.down("one");
    let (_, id) = l.thread(Some(root));
    silent(&l, Some(id));
    l.h.clock.advance(LIMIT - MS);
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(place(&l, root), ("one".to_string(), 1));

    l.h.clock.advance(MS);
    silent(&l, None);
    assert_eq!(l.tick(), [id]);
    assert_eq!(l.host(id).as_deref(), Some("two"));
    assert_eq!(place(&l, root), ("two".to_string(), 2));
    let said = thread_text(&l, root);
    assert!(said.contains("moved from one to two"), "{said}");
    assert!(
        said.contains("files and unpushed work stay on one"),
        "{said}"
    );
    // Without work a thread keeps its machine, and nobody is told of it.
    assert_eq!(place(&l, quiet), ("one".to_string(), 1));
    assert_eq!(alerts(&l), Vec::<String>::new());

    l.back("one");
    l.h.clock.advance(LIMIT / 3);
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(place(&l, root), ("two".to_string(), 2));
    assert_eq!(l.h.row(id).state, ActivationState::Running);
    // New work, and the thread that never left, use the old machine.
    let (_, new) = l.thread(None);
    let (_, woken) = l.thread(Some(quiet));
    assert_eq!(l.tick(), [new, woken]);
    assert_eq!(l.host(new).as_deref(), Some("one"));
    assert_eq!(l.host(woken).as_deref(), Some("one"));
}

/// A session or helper that may still run is never started a second time
/// unasked: one alert gives the command, and it ends when the machine is back.
#[test]
fn a_thread_that_may_still_run_there_stays_and_raises_one_alert() {
    let mut l = listed(3);
    let (helped, parent) = l.thread(None);
    assert_eq!(l.tick(), [parent]);
    l.h = Harness {
        store: l.h.store.with_activation(parent, ROLE),
        ..l.h
    };
    let helper = run_helper(
        &l.h.store,
        &l.h.config,
        &l.h.jobs,
        "model-a",
        "Test it.",
        None,
        true,
    )
    .unwrap();
    l.h.jobs.hold_job(helper.handle.as_ref().unwrap(), true);
    l.h.post(ROLE, "", PostKind::Post, Some(helped));
    l.h.jobs.hold(false);
    l.tick();
    l.h.jobs.hold(true);
    assert_eq!(l.h.row(parent).state, ActivationState::Ended);
    let (root, id) = l.thread(None);
    assert_eq!(l.tick(), [id]);

    l.down("one");
    let (_, more) = l.thread(Some(helped));
    silent(&l, Some(more));
    l.h.clock.advance(LIMIT - MS);
    l.tick();
    assert_eq!(alerts(&l), Vec::<String>::new());
    l.h.clock.advance(MS);
    assert_eq!(l.tick(), Vec::<i64>::new());
    let [said] = alerts(&l).try_into().unwrap();
    assert!(said.contains(&command(root)), "{said}");
    assert!(said.contains(&command(helped)), "{said}");
    assert!(said.contains("old session may still be running"), "{said}");
    l.h.clock.advance(LIMIT / 3);
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(alerts(&l), [said]);
    for root in [root, helped] {
        assert_eq!(place(&l, root), ("one".to_string(), 1));
    }

    l.back("one");
    l.tick();
    assert_eq!(alerts(&l), Vec::<String>::new());
    assert_eq!(l.h.row(id).state, ActivationState::Running);
    assert_eq!(place(&l, root), ("one".to_string(), 1));
}

/// A machine a person chose is not left without them, and the alert ends once
/// they moved its last thread.
#[test]
fn a_thread_placed_by_hand_waits_for_a_person() {
    let l = listed(3);
    let (root, _) = idle(&l);
    let ask = |host| MoveAsk {
        role: ROLE,
        subject: Subject::parse(&format!("topic:{root}")).unwrap(),
        host,
        abandon_lost: true,
        confirm: true,
    };
    l.h.store.move_role(&Actor::Owner, &ask("three")).unwrap();
    l.h.store.move_role(&Actor::Owner, &ask("one")).unwrap();
    l.down("one");
    let (_, id) = l.thread(Some(root));
    silent(&l, Some(id));
    l.h.clock.advance(LIMIT);
    assert_eq!(l.tick(), Vec::<i64>::new());
    let [said] = alerts(&l).try_into().unwrap();
    assert!(said.contains(&command(root)), "{said}");
    assert!(said.contains("chosen by hand"), "{said}");

    l.h.store.move_role(&Actor::Owner, &ask("two")).unwrap();
    l.tick();
    assert_eq!(alerts(&l), Vec::<String>::new());
}

/// Work with nowhere to go says why, and moves when a machine frees up.
#[test]
fn work_no_other_machine_can_take_waits_with_the_reason() {
    let l = listed(3);
    let (root, _) = idle(&l);
    l.down("one");
    l.full("two", true);
    l.connected("three", false);
    let (_, id) = l.thread(Some(root));
    l.h.clock.advance(LIMIT);
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(place(&l, root), ("one".to_string(), 1));
    assert_eq!(
        l.h.row(id).held.as_deref(),
        Some(
            "waits for a machine: one is down; no other can take it: \
             two: low memory; three: it is not connected"
        )
    );
    l.full("two", false);
    assert_eq!(l.tick(), [id]);
    assert_eq!(l.host(id).as_deref(), Some("two"));
}

/// Two threads never leave for one free session: the second would lose its
/// conversation only to wait again.
#[test]
fn only_as_many_threads_move_as_the_other_machine_has_sessions_free() {
    let mut l = listed(3);
    let (first, _) = idle(&l);
    let (second, _) = idle(&l);
    l.h.config.hosts.get_mut("two").unwrap().role_sessions = Some(1);
    l.down("one");
    l.connected("three", false);
    let (_, moved) = l.thread(Some(first));
    let (_, stays) = l.thread(Some(second));
    l.h.clock.advance(LIMIT);
    assert_eq!(l.tick(), [moved]);
    assert_eq!(place(&l, first), ("two".to_string(), 2));
    assert_eq!(place(&l, second), ("one".to_string(), 1));
    assert_eq!(
        l.h.row(stays).held.as_deref(),
        Some(
            "waits for a machine: one is down; no other can take it: \
             two: it runs 0 role sessions, 1 more wait to start there and its \
             role_sessions cap is 1; three: it is not connected"
        )
    );
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(place(&l, second), ("one".to_string(), 1));
}
