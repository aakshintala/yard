//! A repo's lane share in a tick (order.md section 3, "A share of lanes for
//! some milestones"); the rule alone is tested beside `share.rs`.

use super::wait_rows::{Rig, job_cap, rig_with};
use super::*;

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
