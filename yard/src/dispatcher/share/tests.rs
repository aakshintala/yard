//! The share's rule over plain places: no store, no dispatcher.

use super::*;

const REPO: &str = "example/widgets";
const OTHER: &str = "example/other";

/// Places in the order with no share: `s` the set's, `b` the set's bug, `o`
/// another milestone's, `u` one the share may not move (urgent or started),
/// `v` such a one of the set, `x` one of a second repo with no share.
fn places(kinds: &str) -> Vec<Place> {
    kinds
        .chars()
        .enumerate()
        .map(|(at, kind)| Place {
            id: TicketId(at as i64 + 1),
            repo: if kind == 'x' { OTHER } else { REPO }.to_string(),
            in_set: matches!(kind, 's' | 'b' | 'v'),
            bug: kind == 'b',
            movable: !matches!(kind, 'u' | 'v'),
            at,
        })
        .collect()
}

/// A quarter share, the set holding `set` of the repo's `all` lanes.
fn quarter(set: usize, all: usize) -> BTreeMap<String, Share> {
    let share = Share {
        milestones: vec!["app".to_string()],
        percent: 25,
        set,
        all,
    };
    BTreeMap::from([(REPO.to_string(), share)])
}

/// The order every ticket goes in when each is let in, the counts moving
/// with it.
fn order(kinds: &str, mut shares: BTreeMap<String, Share>) -> Vec<i64> {
    let left = places(kinds);
    let in_set: BTreeSet<TicketId> = left.iter().filter(|p| p.in_set).map(|p| p.id).collect();
    let repo_of: BTreeMap<TicketId, String> = left.iter().map(|p| (p.id, p.repo.clone())).collect();
    let mut queue = Queue::new(left);
    let mut order = Vec::new();
    while let Some(id) = queue.pick(&shares) {
        queue.let_in();
        if let Some(share) = shares.get_mut(&repo_of[&id]) {
            share.all += 1;
            share.set += usize::from(in_set.contains(&id));
        }
        order.push(id.0);
    }
    order
}

#[test]
fn under_its_share_the_set_goes_first_bugs_before_the_rest() {
    let left = places("oosb");
    assert_eq!(next(&left, &quarter(0, 4)), Some(3), "the set's bug");
    let left = places("ooss");
    assert_eq!(next(&left, &quarter(0, 4)), Some(2));
}

#[test]
fn at_its_share_or_with_no_lane_held_the_others_go_first() {
    let left = places("soo");
    assert_eq!(next(&left, &quarter(1, 4)), Some(1));
    assert_eq!(next(&left, &quarter(2, 4)), Some(1));
    assert_eq!(next(&left, &quarter(0, 0)), Some(1));
}

#[test]
fn a_side_with_nothing_ready_leaves_its_lanes_to_the_other() {
    assert_eq!(next(&places("oo"), &quarter(0, 4)), Some(0));
    assert_eq!(next(&places("sb"), &quarter(4, 4)), Some(1));
    assert_eq!(next(&places("ss"), &quarter(4, 4)), Some(0));
    assert_eq!(next(&places(""), &quarter(0, 4)), None);
}

#[test]
fn an_urgent_or_started_ticket_keeps_its_place() {
    assert_eq!(next(&places("us"), &quarter(0, 4)), Some(0));
    assert_eq!(next(&places("vo"), &quarter(4, 4)), Some(0));
    assert_eq!(order("uoso", quarter(0, 4))[..2], [1, 3]);
}

#[test]
fn with_no_share_the_order_is_todays() {
    assert_eq!(order("oosbuo", BTreeMap::new()), [1, 2, 3, 4, 5, 6]);
}

/// From no lane held, one in four or so is the set's.
#[test]
fn each_ticket_let_in_changes_the_turn() {
    assert_eq!(order("ooooooss", quarter(0, 0)), [1, 7, 2, 3, 4, 8, 5, 6]);
}

#[test]
fn another_repos_tickets_keep_their_places() {
    assert_eq!(order("oxsxo", quarter(0, 1)), [3, 2, 1, 4, 5]);
}

/// A set ticket passed over changes no count: its repo's next for the turn
/// takes the place, and the second repo stays where it was.
#[test]
fn a_ticket_passed_over_gives_up_its_place() {
    let mut queue = Queue::new(places("oxss"));
    let shares = quarter(0, 4);
    assert_eq!(queue.pick(&shares), Some(TicketId(3)));
    assert_eq!(queue.pick(&shares), Some(TicketId(4)));
    queue.let_in();
    assert_eq!(queue.pick(&quarter(1, 5)), Some(TicketId(2)));
    queue.let_in();
    assert_eq!(queue.pick(&quarter(1, 5)), Some(TicketId(1)));
}
