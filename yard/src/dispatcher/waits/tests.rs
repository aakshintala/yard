use std::time::Duration;

use super::*;
use crate::ports::github::{Mergeable, PrWait};
use crate::ports::job_runner::JobKind;

fn t(n: i64) -> TicketId {
    TicketId(n)
}

#[test]
fn every_refusal_maps_to_its_reason_and_keeps_its_text() {
    let host = || "box".to_string();
    let cases: Vec<(Refusal, Option<Reason>, &str)> = vec![
        (Refusal::Paused, Some(Reason::Paused), "launching is paused"),
        (
            Refusal::PassRunning(t(1)),
            Some(Reason::Pass),
            "a pass over t-1 is running",
        ),
        (
            Refusal::JobNotStopped(t(1)),
            Some(Reason::Pass),
            "has not stopped yet",
        ),
        (
            Refusal::NotInHosts {
                id: t(1),
                host: host(),
            },
            Some(Reason::Host),
            "which is not in [hosts]",
        ),
        (
            Refusal::Unregistered(host()),
            Some(Reason::Host),
            "has not registered",
        ),
        (
            Refusal::Disconnected(host()),
            Some(Reason::Host),
            "is not connected",
        ),
        (
            Refusal::PlacedElsewhere {
                id: t(1),
                pinned: host(),
                asked: "mac".into(),
            },
            Some(Reason::Host),
            "t-1 is placed on box, not mac",
        ),
        (
            Refusal::HostNotInHosts(host()),
            Some(Reason::Host),
            "host box is not in [hosts]",
        ),
        (
            Refusal::NotListed {
                host: host(),
                repo: "a/b".into(),
            },
            Some(Reason::Host),
            "box does not list a/b",
        ),
        (
            Refusal::Marked {
                host: host(),
                bar: "box takes only marked".into(),
            },
            Some(Reason::Host),
            "box takes only marked",
        ),
        (
            Refusal::Stopped {
                id: t(1),
                by: "parked".into(),
            },
            None,
            "t-1 is stopped by parked: yard unpark it first",
        ),
        (Refusal::Held(t(1)), None, "t-1 is held"),
        (
            Refusal::Blocked {
                id: t(1),
                by: vec![t(2), t(3)],
            },
            None,
            "t-1 is blocked by t-2, t-3: it runs once they close",
        ),
        (
            Refusal::LaneCap {
                host: host(),
                lanes: 2,
            },
            Some(Reason::LaneCap),
            "all 2 lanes on box are taken",
        ),
        (
            Refusal::RepoLanes {
                host: host(),
                repo: "a/b".into(),
                most: 1,
            },
            Some(Reason::RepoLanes),
            "a/b has its 1 lanes on box",
        ),
        (
            Refusal::Unread(host()),
            Some(Reason::Host),
            "box has sent no reading",
        ),
        (
            Refusal::Guard {
                host: host(),
                limit: Limit::Disk,
                why: "low".into(),
            },
            Some(Reason::Disk),
            "box is past its disk floor: low",
        ),
        (
            Refusal::Guard {
                host: host(),
                limit: Limit::Memory,
                why: "low".into(),
            },
            Some(Reason::Memory),
            "box is past its memory floor: low",
        ),
        (
            Refusal::Sweep {
                host: host(),
                repo: "a/b".into(),
            },
            Some(Reason::Sweep),
            "a sweep keeps a/b to itself",
        ),
        (
            Refusal::Spend {
                id: t(1),
                host: host(),
            },
            Some(Reason::Spend),
            "the spend brake stopped t-1",
        ),
    ];
    for (refusal, reason, text) in cases {
        assert_eq!(refusal.reason(), reason, "{refusal:?}");
        assert!(refusal.to_string().contains(text), "{refusal}");
    }
}

#[test]
fn every_placement_refusal_maps_to_its_reason() {
    let held = |why| Unplaced::HeldFor {
        marked: "mac".into(),
        why,
    };
    let cases = [
        (
            Unplaced::Guard {
                host: "box".into(),
                limit: Limit::Disk,
                why: "low".into(),
            },
            Reason::Disk,
            "box is past its disk floor: low",
        ),
        (
            Unplaced::Guard {
                host: "box".into(),
                limit: Limit::Memory,
                why: "low".into(),
            },
            Reason::Memory,
            "box is past its memory floor: low",
        ),
        (
            held(HeldFor::NotInHosts),
            Reason::Host,
            "held for host mac: it is not in [hosts]",
        ),
        (held(HeldFor::Down), Reason::Host, "held for host mac: down"),
        (
            held(HeldFor::NotListed("a/b".into())),
            Reason::Host,
            "held for host mac: it does not list a/b",
        ),
        (
            held(HeldFor::Bar("barred".into())),
            Reason::Host,
            "held for host mac: barred",
        ),
        (
            held(HeldFor::NoLane),
            Reason::LaneCap,
            "held for host mac: no lane",
        ),
        (
            Unplaced::OnlyMarked { repo: "a/b".into() },
            Reason::Host,
            "every connected host that lists a/b takes only tickets marked for it",
        ),
        (
            Unplaced::Unread("box".into()),
            Reason::Host,
            "box has sent no reading",
        ),
        (
            Unplaced::NoHost { repo: "a/b".into() },
            Reason::Host,
            "no connected host lists a/b",
        ),
        (
            Unplaced::NoFit {
                hosts: vec![
                    ("box".into(), JobKind::Review),
                    ("mac".into(), JobKind::Build),
                ],
            },
            Reason::Host,
            "box (review), mac (build)",
        ),
        (
            Unplaced::FitUnread("box".into()),
            Reason::Host,
            "whether box can run",
        ),
        (
            Unplaced::HostSpend {
                host: "box".into(),
                cause: LIMIT,
            },
            Reason::HostSpend,
            "box: its monthly limit leaves no money",
        ),
    ];
    for (unplaced, reason, text) in cases {
        assert_eq!(unplaced.reason(), reason, "{unplaced:?}");
        assert!(unplaced.to_string().contains(text), "{unplaced}");
    }
    let lane = held(HeldFor::NoLane).waiting(true);
    assert_eq!(lane.cause.as_deref(), Some("placed"));
    assert_eq!(lane.host.as_deref(), Some("mac"));
}

#[test]
fn every_wait_maps_to_its_reason() {
    let secs = Duration::from_secs(60);
    let held = |held_by| Wait::Held(secs, held_by);
    let cases = [
        (
            Wait::Pr(PrWait::NoChecks {
                mergeable: Mergeable::Unknown,
            }),
            false,
            Reason::Ci,
            None,
        ),
        (Wait::PrNotRead, false, Reason::Github, None),
        (Wait::MergeRefused("no".into()), false, Reason::Merge, None),
        (Wait::ChecksPending, false, Reason::Ci, None),
        (Wait::ChecksPending, true, Reason::CiQueued, None),
        (Wait::RateLimited(secs), false, Reason::Github, None),
        (held(HeldBy::Port), false, Reason::OwnLimit, None),
        (held(HeldBy::Paused), false, Reason::Paused, None),
        (
            held(HeldBy::BuildSlot {
                cause: "full",
                detail: "all taken".into(),
            }),
            false,
            Reason::BuildSlot,
            Some("full"),
        ),
        (held(HeldBy::MainRed), false, Reason::MainRed, None),
        (
            held(HeldBy::MergeLock {
                repo: "example/widgets".into(),
                holder: t(12),
            }),
            false,
            Reason::MergeLock,
            Some("t-12"),
        ),
        (
            held(HeldBy::ReleaseRed),
            false,
            Reason::Merge,
            Some("release_red"),
        ),
        (
            held(HeldBy::JobCap {
                ahead: None,
                placed: true,
                host: "mac".into(),
            }),
            false,
            Reason::JobCap,
            Some("placed"),
        ),
        (
            held(HeldBy::JobCap {
                ahead: None,
                placed: false,
                host: "mac".into(),
            }),
            false,
            Reason::JobCap,
            Some("unplaced"),
        ),
        (
            held(HeldBy::JobCap {
                ahead: Some((t(12), "priority")),
                placed: true,
                host: "mac".into(),
            }),
            false,
            Reason::Outranked,
            Some("t-12 priority"),
        ),
        (Wait::HostDown("mac".into()), false, Reason::Host, None),
        (Wait::Marked("mac".into()), false, Reason::Host, None),
        (Wait::NoTools("mac".into()), false, Reason::NoTools, None),
        (
            Wait::BuildSlot("mac".into()),
            false,
            Reason::BuildSlot,
            Some("full"),
        ),
        (Wait::PassRunning, false, Reason::Pass, None),
        (Wait::Rerun, false, Reason::Ci, None),
        (Wait::FailedRunNotDone, false, Reason::Ci, None),
        (Wait::NoModel("none".into()), false, Reason::NoModel, None),
        (
            Wait::Quota(JobKind::Build, vec!["out".into()]),
            false,
            Reason::NoModel,
            Some("build"),
        ),
        (Wait::MainRed("lint".into()), false, Reason::MainRed, None),
        (Wait::StaleConflict, false, Reason::Github, None),
        (
            Wait::SecondReview("surveyor's approval".into()),
            false,
            Reason::Merge,
            Some("second_review"),
        ),
        (
            Wait::Blockers("waiting for t-3".into()),
            false,
            Reason::Merge,
            Some("blocker"),
        ),
        (
            Wait::Overlap("waits for t-3 (src/a.rs)".into()),
            false,
            Reason::Merge,
            Some("overlap"),
        ),
    ];
    for (wait, queued, reason, cause) in cases {
        let waiting = wait_waiting(&wait, queued, Some("box"));
        assert_eq!(waiting.reason, reason, "{wait:?}");
        assert_eq!(waiting.cause.as_deref(), cause, "{wait:?}");
    }
}

/// A job cap's row names the host whose slots refused, not the host the
/// pass runs on: a review sent to the review worker is its saturation.
#[test]
fn a_job_cap_row_names_the_pool_that_refused() {
    for ahead in [None, Some((t(12), "priority"))] {
        let wait = Wait::Held(
            Duration::from_secs(60),
            HeldBy::JobCap {
                ahead,
                placed: true,
                host: "worker:review".into(),
            },
        );
        let waiting = wait_waiting(&wait, false, Some("box"));
        assert_eq!(waiting.host.as_deref(), Some("worker:review"), "{ahead:?}");
    }
}

#[test]
fn a_recovering_slot_wait_names_the_jobs_host() {
    let row = wait_waiting(
        &Wait::BuildSlot("build-host".into()),
        false,
        Some("lane-host"),
    );
    assert_eq!(row.reason, Reason::BuildSlot);
    assert_eq!(row.host.as_deref(), Some("build-host"));
    assert_eq!(row.cause.as_deref(), Some("full"));
}

fn key(id: i64) -> LaneKey {
    LaneKey {
        level: Some(Priority::Normal),
        not_fix: true,
        fixes_main_at: None,
        lead: false,
        unplaced: true,
        resumed: None,
        at: id as usize,
        urgent_at: None,
        milestone: usize::MAX,
        marked: false,
        id: t(id),
        slot_wait_age: None,
    }
}

#[test]
fn a_lane_winner_is_ahead_on_the_first_key_that_differs() {
    let loser = key(2);
    let cases = [
        (
            LaneKey {
                level: Some(Priority::Urgent),
                ..key(1)
            },
            "priority",
        ),
        (
            LaneKey {
                not_fix: false,
                fixes_main_at: Some(Timestamp(5)),
                ..key(1)
            },
            "main_fix",
        ),
        (
            LaneKey {
                lead: true,
                unplaced: false,
                resumed: Some(Timestamp(5)),
                ..key(1)
            },
            "placed",
        ),
        (
            LaneKey {
                lead: true,
                ..key(1)
            },
            "started",
        ),
        (
            LaneKey {
                unplaced: false,
                resumed: Some(Timestamp(5)),
                ..key(1)
            },
            "placed",
        ),
        (
            LaneKey {
                urgent_at: Some(Timestamp(5)),
                ..key(1)
            },
            "urgent_time",
        ),
        (
            LaneKey {
                milestone: 0,
                ..key(1)
            },
            "milestone",
        ),
        (key(1), "id"),
    ];
    for (winner, word) in cases {
        assert!(winner.order() < loser.order(), "{word}");
        assert_eq!(winner.ahead_on(&loser), word);
    }
    // Two placed tickets: the one waiting longer goes first.
    let placed = |id, since| LaneKey {
        unplaced: false,
        resumed: Some(Timestamp(since)),
        ..key(id)
    };
    let (early, late) = (placed(2, 5), placed(1, 9));
    assert!(early.order() < late.order());
    assert_eq!(early.ahead_on(&late), "waited_longer");
}

/// A started or placed `normal` ticket goes before an unstarted one in an
/// earlier milestone (order.md, Amendment 2026-12-10 (2)).
#[test]
fn a_leading_ticket_goes_before_an_earlier_milestone() {
    let leading = LaneKey {
        lead: true,
        milestone: 5,
        ..key(2)
    };
    let fresh = LaneKey {
        milestone: 0,
        ..key(1)
    };
    assert!(leading.order() < fresh.order());
    assert_eq!(leading.ahead_on(&fresh), "started");
}

/// Two `urgent` tickets set at the same time go by id, whatever their
/// milestones, and the cause says so.
#[test]
fn tied_urgent_tickets_are_ahead_on_id_not_milestone() {
    let urgent = |id, milestone| LaneKey {
        level: Some(Priority::Urgent),
        urgent_at: Some(Timestamp(5)),
        milestone,
        ..key(id)
    };
    let (first, second) = (urgent(1, 7), urgent(2, 3));
    assert!(first.order() < second.order());
    assert_eq!(first.ahead_on(&second), "id");
}

/// DECISION-1102-1: a marked ticket goes before the unmarked tickets of its
/// level directly ahead of it, whatever their milestone or start, and stops
/// at a higher level, a red main's fix, an urgent ticket or another marked
/// one.
#[test]
fn a_marked_ticket_goes_before_unmarked_tickets_of_its_level() {
    let normal = |id, milestone| LaneKey {
        milestone,
        ..key(id)
    };
    let low = |id| LaneKey {
        level: Some(Priority::Low),
        ..key(id)
    };
    let marked = |key: LaneKey| LaneKey {
        marked: true,
        ..key
    };
    let fix = LaneKey {
        level: Some(Priority::Urgent),
        not_fix: false,
        fixes_main_at: Some(Timestamp(1)),
        ..key(1)
    };
    let urgent = LaneKey {
        level: Some(Priority::Urgent),
        urgent_at: Some(Timestamp(2)),
        ..key(2)
    };
    let leading = LaneKey {
        lead: true,
        ..normal(3, 9)
    };
    let ids = |keyed: &[(LaneKey, ())]| keyed.iter().map(|(key, _)| key.id).collect::<Vec<_>>();
    let mut keyed: Vec<(LaneKey, ())> = vec![
        (fix, ()),
        (urgent, ()),
        (leading, ()),
        (normal(4, 0), ()),
        (marked(normal(5, 7)), ()),
        (marked(normal(6, 8)), ()),
        (low(7), ()),
        (marked(low(8)), ()),
    ];
    keyed.sort_by_key(|(key, _)| key.order());
    LaneKey::promote_marked(&mut keyed);
    assert_eq!(ids(&keyed), [1, 2, 5, 6, 3, 4, 8, 7].map(t));
    let (first, passed) = (keyed[2].0, keyed[4].0);
    assert_eq!(first.ahead_on(&passed), "marked");
    // Ahead by its own keys, it is ahead on them.
    assert_eq!(keyed[0].0.ahead_on(&first), "main_fix");
    // Never before a ticket of a higher level: the low marked one stops
    // behind the normal ones.
    assert_eq!(keyed[5].0.ahead_on(&keyed[6].0), "milestone");
}

/// A marked ticket goes before an unmarked one of its level though a ticket
/// of another level, or one marked for another host, lies between them
/// (DECISION-1102-1).
#[test]
fn a_marked_ticket_passes_other_levels_and_other_marks() {
    let normal = |id, milestone| LaneKey {
        milestone,
        ..key(id)
    };
    let low = |id, milestone| LaneKey {
        level: Some(Priority::Low),
        milestone,
        ..key(id)
    };
    let marked = |key: LaneKey| LaneKey {
        marked: true,
        ..key
    };
    let ids = |keyed: &[(LaneKey, ())]| keyed.iter().map(|(key, _)| key.id).collect::<Vec<_>>();
    // Milestone before level: unmarked normal, unmarked low, marked normal.
    let mut keyed: Vec<(LaneKey, ())> = vec![
        (normal(1, 0), ()),
        (low(2, 1), ()),
        (marked(normal(3, 2)), ()),
    ];
    keyed.sort_by_key(|(key, _)| key.order());
    assert_eq!(ids(&keyed), [1, 2, 3].map(t));
    LaneKey::promote_marked(&mut keyed);
    assert_eq!(ids(&keyed), [3, 1, 2].map(t));
    // A ticket marked for another host ahead of it does not stop it.
    let mut keyed: Vec<(LaneKey, ())> = vec![
        (normal(1, 0), ()),
        (marked(normal(2, 1)), ()),
        (marked(normal(3, 2)), ()),
    ];
    keyed.sort_by_key(|(key, _)| key.order());
    LaneKey::promote_marked(&mut keyed);
    assert_eq!(ids(&keyed), [2, 3, 1].map(t));
}
