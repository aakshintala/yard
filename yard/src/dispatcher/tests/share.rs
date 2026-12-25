//! A repo's lane share in a tick (order.md section 3, "A share of lanes for
//! some milestones"); the rule alone is tested beside `share.rs`.

use super::wait_rows::{Rig, job_cap, rig_with};
use super::*;
use crate::types::Priority;

const REPO: &str = "example/widgets";

/// `lanes` lanes, a quarter of them for `app`, one already held by a ticket
/// of another milestone, `one`.
fn shared_rig(name: &str, lanes: u32, edit: impl FnOnce(&mut Config)) -> (Rig, TicketId) {
    let rig = rig_with(name, lanes, |config| {
        let repo = config.repos.get_mut(REPO).unwrap();
        repo.share_milestones = vec!["app".to_string()];
        repo.share_percent = 25;
        edit(config);
    });
    let filler = rig.filler("filler");
    rig.store.set_milestone(filler, Some("one")).unwrap();
    (rig, filler)
}

fn in_milestone(rig: &Rig, title: &str, milestone: &str) -> TicketId {
    let id = ticket(&rig.store, title, &[]).id;
    rig.store.set_milestone(id, Some(milestone)).unwrap();
    rig.script(id, vec![job_cap(); 10]);
    id
}

/// What `ticket ready` lists now.
fn listed(rig: &Rig) -> Vec<TicketId> {
    let none = BTreeSet::new();
    Shares::count(&rig.store, &rig.config, &none, &none)
        .unwrap()
        .ready_list(&rig.store, &rig.config, rig.store.ready_ordered().unwrap())
        .unwrap()
        .into_iter()
        .map(|(ticket, _)| ticket.id)
        .collect()
}

/// The set takes the first free lane and is then at its share, so the next
/// two go to the other milestone though a set ticket waits.
#[test]
fn placements_in_one_tick_change_the_turn() {
    let (mut rig, held) = shared_rig("share-turn", 4, |_| {});
    let first = in_milestone(&rig, "first", "one");
    let second = in_milestone(&rig, "second", "one");
    let fix = in_milestone(&rig, "fix", "app");
    let later = in_milestone(&rig, "later", "app");

    assert_eq!(listed(&rig)[..3], [fix, first, second]);
    // A tick also runs the pass of the ticket already holding a lane.
    assert_eq!(rig.dispatcher.tick().unwrap(), [held, fix, first, second]);
    rig.dispatcher.settle();
    assert!(!rig.store.is_claimed(later).unwrap());
}

/// With a lane for each, the dispatcher starts them as `ticket ready` lists
/// them.
#[test]
fn ready_and_the_dispatcher_agree_when_all_are_let_in() {
    let (mut rig, held) = shared_rig("share-agree", 10, |_| {});
    for title in ["a", "b", "c", "d", "e"] {
        in_milestone(&rig, title, "one");
    }
    for title in ["f", "g", "h"] {
        in_milestone(&rig, title, "app");
    }
    let mut expected = vec![held];
    expected.extend(listed(&rig));
    assert_eq!(rig.dispatcher.tick().unwrap(), expected);
    rig.dispatcher.settle();
}

/// A set ticket no host takes keeps no lane: the other milestone has it.
#[test]
fn a_set_ticket_its_host_refuses_leaves_the_lane_to_another() {
    let wrong = match crate::config::HostKind::of(crate::config::own_os()) {
        Some(crate::config::HostKind::Mac) => crate::config::HostKind::Linux,
        _ => crate::config::HostKind::Mac,
    };
    let (mut rig, held) = shared_rig("share-refused", 2, |config| {
        let repo = config.repos.get_mut(REPO).unwrap();
        repo.host_for_label.insert("area:app".to_string(), wrong);
    });
    let other = in_milestone(&rig, "other", "one");
    let fix = in_milestone(&rig, "fix", "app");
    rig.store.label(fix, "area:app", false).unwrap();

    assert_eq!(rig.dispatcher.tick().unwrap(), [held, other]);
    rig.dispatcher.settle();
}

/// The ticket the share put another ahead of says so.
#[test]
fn a_ticket_the_share_passed_over_is_outranked_by_share() {
    let (mut rig, _) = shared_rig("share-outranked", 2, |_| {});
    let other = in_milestone(&rig, "other", "one");
    let fix = in_milestone(&rig, "fix", "app");

    rig.tick();
    let rows = rig.rows(other);
    assert_eq!(rows.last().unwrap().cause, Some(format!("{fix} share")));
}

/// An urgent ticket, a started one, one marked for a host and the red main's
/// fix keep their places, though it is the set's turn: the set ticket takes
/// only the first place left to the share.
#[test]
fn tickets_the_share_may_not_move_keep_their_places() {
    let (rig, _) = shared_rig("share-fixed", 10, |_| {});
    let urgent = in_milestone(&rig, "urgent", "one");
    let started = in_milestone(&rig, "started", "one");
    let marked = in_milestone(&rig, "marked", "one");
    let main_fix = in_milestone(&rig, "main fix", "one");
    let other = in_milestone(&rig, "other", "one");
    let fix = in_milestone(&rig, "fix", "app");
    rig.store
        .set_priority(urgent, Priority::Urgent, "owner", Some("needed"))
        .unwrap();
    rig.store
        .append_event(started, "build.done", &json!({"job": 1, "commit": "abc"}))
        .unwrap();
    rig.store
        .set_host_mark(marked, Some(&rig.config.service.host), "surveyor")
        .unwrap();
    rig.store
        .set_fixes_main(main_fix, true, "surveyor", Some("main is red"))
        .unwrap();
    // The mark is in effect only while its repo's main is red.
    let repo = rig.store.ticket(main_fix).unwrap().repo;
    rig.store.record_main(&repo, true).unwrap();

    let ready = rig.store.ready_ordered().unwrap();
    let waiting = ready.iter().map(|(ticket, _)| (ticket.id, None)).collect();
    let movable: BTreeSet<TicketId> = launch::lane_keys(&rig.store, &rig.config, waiting, &ready)
        .unwrap()
        .into_iter()
        .filter(|(_, _, key)| key.share_may_move())
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(movable, BTreeSet::from([other, fix]));
    assert_eq!(
        listed(&rig),
        [main_fix, urgent, started, marked, fix, other]
    );
}

/// A ticket with a close asked for takes no lane in the dispatcher, so
/// `ticket ready` neither moves it nor counts it.
#[test]
fn a_closing_ticket_keeps_its_place_and_takes_no_lane() {
    let (rig, _) = shared_rig("share-closing", 10, |_| {});
    let other = in_milestone(&rig, "other", "one");
    let closing = in_milestone(&rig, "closing", "app");
    let fix = in_milestone(&rig, "fix", "app");
    let close = json!({"reason": "abandon", "by": "owner"});
    rig.store
        .request_close(closing, "close.requested", &close)
        .unwrap();

    assert_eq!(listed(&rig), [fix, closing, other]);
}
