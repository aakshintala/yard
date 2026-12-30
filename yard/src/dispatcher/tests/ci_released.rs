//! A ticket waiting on GitHub's checks gives up its lane, up to the host's
//! `ci_released`, and takes it back when its pass goes on to work (worker.md
//! section 6a).

use crate::StoreConfig;
use std::sync::Barrier;
use std::sync::mpsc::{Sender, channel};

use super::wait_rows::{Rig, ci, job_cap, reasons, rig_with};
use super::*;
use crate::store::TicketKind;

/// Longer than any wait between two passes of a ticket.
const RETRY: u64 = 120;
const HELD: &str = "example/widgets";
const OTHER: &str = "example/other";

/// The service host with `lanes` lanes and `ci_released`, `None` for the
/// default.
fn rig(name: &str, lanes: u32, most: Option<u32>) -> Rig {
    rig_with(name, lanes, |config| released_to(config, most))
}

fn released_to(config: &mut Config, most: Option<u32>) {
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().ci_released = most;
}

/// The service host's lanes in use, and its tickets on checks without one.
fn lanes(rig: &Rig) -> (Vec<TicketId>, Vec<TicketId>) {
    lanes_of(&rig.store, &rig.config, &rig.shared)
}

fn lanes_of(store: &Store, config: &Config, shared: &Shared) -> (Vec<TicketId>, Vec<TicketId>) {
    let lanes = host_lanes(store, config, shared, &config.service.host).unwrap();
    (lanes.taking, lanes.released)
}

fn last_reason(rig: &Rig, id: TicketId) -> Option<String> {
    rig.rows(id).last().map(|row| row.reason.clone())
}

fn ticket_of(rig: &Rig, title: &str, repo: &str, kind: TicketKind) -> TicketId {
    let mut new = new_ticket(title, &[]);
    new.repo = repo.to_string();
    new.kind = kind;
    rig.store.new_ticket(&new).unwrap().id
}

/// `id`'s next pass takes its lane back, says so, and works until told to
/// end.
fn works(rig: &Rig, id: TicketId) -> (std::sync::mpsc::Receiver<()>, Sender<()>) {
    let (at_work, seen) = channel();
    let (end, ended) = channel::<()>();
    let config = rig.config.clone();
    rig.work(id, move |store, shared| {
        take_lane_back(store, &config, shared, id).unwrap();
        // A second call does nothing.
        take_lane_back(store, &config, shared, id).unwrap();
        at_work.send(()).unwrap();
        let _ = ended.recv();
    });
    (seen, end)
}

/// A host whose lanes are all held starts a ready ticket once one of its
/// tickets waits on checks, and the waiting one keeps its claim.
#[test]
fn a_full_host_starts_a_ticket_when_one_of_its_own_waits_on_checks() {
    let mut rig = rig("released-start", 2, None);
    let filler = rig.filler("filler");
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![filler], vec![id]));
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!((open.reason.as_str(), open.holds_lane), ("ci", false));

    let next = ticket(&rig.store, "next", &[]).id;
    assert!(rig.dispatcher.tick().unwrap().contains(&next));
    rig.dispatcher.settle();
    assert_eq!(lanes(&rig), (vec![filler, next], vec![id]));
    assert!(rig.store.is_claimed(id).unwrap());
}

#[test]
fn an_urgent_slot_waiter_waits_for_a_ci_pass_to_settle() {
    let mut rig = rig("ci-before-slot-waiter", 2, Some(1));
    let host = rig.config.service.host.clone();
    rig.store
        .set_caps(
            &host,
            crate::store::Caps {
                lanes: 1,
                builds: 2,
            },
        )
        .unwrap();
    let ci_ticket = ticket(&rig.store, "checks", &[]).id;
    rig.script(ci_ticket, vec![ci()]);
    rig.tick();
    assert_eq!(lanes(&rig).1, vec![ci_ticket]);
    rig.shared.lock().running.insert(ci_ticket);
    let urgent = ticket(&rig.store, "urgent slot waiter", &[]).id;
    rig.store
        .set_priority(
            urgent,
            crate::types::Priority::Urgent,
            "owner",
            Some("needed"),
        )
        .unwrap();
    rig.store
        .append_event(urgent, PLACED, &json!({"host": host}))
        .unwrap();
    let who = holder(&host);
    let lease = Duration::from_secs(3600);
    rig.store.claim(urgent, &who, lease).unwrap();
    rig.store.record_slot_wait(urgent, "job", "full").unwrap();
    rig.store
        .begin_slot_wait(crate::store::Held {
            ticket: urgent,
            holder: &who,
            lease,
        })
        .unwrap();
    rig.tick();
    assert!(!rig.shared.lock().running.contains(&urgent));
    assert!(rig.store.open_wait(urgent).unwrap().is_some());
    assert!(rig.shared.slots(&host).kept().is_none());
    rig.shared.lock().running.remove(&ci_ticket);
}

/// `ci_released = 0`: a ticket waiting on checks keeps its lane, and none
/// starts beside it.
#[test]
fn with_ci_released_at_zero_a_waiting_ticket_keeps_its_lane() {
    let mut rig = rig("released-off", 2, Some(0));
    let filler = rig.filler("filler");
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 9]);
    rig.tick();
    let next = ticket(&rig.store, "next", &[]).id;
    rig.tick();
    assert_eq!(lanes(&rig), (vec![filler, id], vec![]));
    assert!(rig.store.open_wait(id).unwrap().unwrap().holds_lane);
    assert_eq!(last_reason(&rig, next).as_deref(), Some("lane_cap"));
}

/// Two passes end together, both waiting on checks, on a host that lets one
/// go without a lane: one does, the other keeps its lane, and one ready
/// ticket starts, not two.
#[test]
fn two_passes_ending_at_the_bound_release_one() {
    let mut rig = rig("released-bound", 2, None);
    let ids = [(); 2].map(|()| ticket(&rig.store, "a", &[]).id);
    let together = Arc::new(Barrier::new(2));
    for id in ids {
        rig.script(id, vec![ci(); 9]);
        let together = together.clone();
        rig.work(id, move |_, _| {
            together.wait();
        });
    }
    rig.tick();
    let (taking, released) = lanes(&rig);
    assert_eq!((taking.len(), released.len()), (1, 1));

    let more = [(); 2].map(|()| ticket(&rig.store, "more", &[]).id);
    rig.script(more[0], vec![job_cap(); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![taking[0], more[0]], released.clone()));
    assert!(!rig.store.is_claimed(more[1]).unwrap());

    // Reading again changes neither: one keeps its lane, one has none.
    rig.advance(RETRY);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![taking[0], more[0]], released));
}

/// Only `ci` and `ci_queued` give the lane up: a wait on GitHub itself, or
/// on a job slot, keeps it, also right after one on checks.
#[test]
fn a_wait_on_anything_else_holds_the_lane() {
    let mut rig = rig("released-reasons", 1, Some(1));
    let id = ticket(&rig.store, "a", &[]).id;
    let pr = |on| Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Pr(on),
    };
    let missing = crate::ports::github::PrWait::NoChecks {
        mergeable: crate::ports::github::Mergeable::Mergeable,
    };
    rig.script(id, vec![pr(missing), job_cap(), ci(), Outcome::Done]);
    let mut seen = Vec::new();
    for _ in 0..4 {
        rig.tick();
        seen.push(lanes(&rig).1.contains(&id));
        rig.advance(RETRY);
    }
    assert_eq!(seen, [true, false, true, false]);
    assert_eq!(reasons(&rig.rows(id)), ["ci", "job_cap", "ci"]);
}

/// A pass that only reads GitHub on a full host is let in, and counts no
/// lane while it runs or after. Its row stays the one it had.
#[test]
fn a_pass_that_only_reads_checks_takes_no_lane_on_a_full_host() {
    let mut rig = rig("released-read", 1, Some(1));
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 9]);
    rig.tick();
    let next = ticket(&rig.store, "next", &[]).id;
    rig.script(next, vec![job_cap(); 9]);
    rig.tick();
    let full = (vec![next], vec![id]);
    assert_eq!(lanes(&rig), full);

    rig.advance(RETRY);
    let (sent, seen) = channel();
    let config = rig.config.clone();
    rig.work(id, move |store, shared| {
        assert!(shared.lock().running.contains(&id));
        sent.send(lanes_of(store, &config, shared)).unwrap();
    });
    assert!(rig.dispatcher.tick().unwrap().contains(&id));
    rig.dispatcher.settle();
    assert_eq!(seen.try_recv().unwrap(), full);
    assert_eq!(lanes(&rig), full);
    assert_eq!(rig.rows(id).len(), 1, "{:?}", rig.rows(id));
}

/// A ticket whose checks failed goes to its fix on a host at its cap, ahead
/// of a ready ticket: it counts at once, over the cap, and nothing new
/// starts until the count is back under it.
#[test]
fn a_ticket_that_goes_on_to_work_counts_at_once_over_the_cap() {
    let mut rig = rig("released-back", 1, Some(1));
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(), job_cap(), job_cap(), job_cap(), job_cap()]);
    rig.tick();
    let next = ticket(&rig.store, "next", &[]).id;
    rig.script(next, vec![job_cap(); 9]);
    rig.tick();
    let ready = ticket(&rig.store, "ready", &[]).id;
    let urgent = ticket(&rig.store, "urgent", &[]).id;
    rig.store
        .set_priority(urgent, crate::types::Priority::Urgent, "owner", Some("now"))
        .unwrap();

    rig.advance(RETRY);
    let (at_work, end) = works(&rig, id);
    let started = rig.dispatcher.tick().unwrap();
    assert!(started.contains(&id), "{started:?}");
    at_work.recv().unwrap();
    assert_eq!(lanes(&rig), (vec![id, next], vec![]));
    let started = rig.dispatcher.tick().unwrap();
    assert!(!started.contains(&ready) && !started.contains(&urgent));
    end.send(()).unwrap();
    rig.dispatcher.settle();
    assert_eq!(lanes(&rig), (vec![id, next], vec![]), "its fix holds it");

    // One of the two lanes frees: the host is at its cap, not under it.
    rig.free(next);
    rig.advance(RETRY);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![id], vec![]));
    rig.free(id);
    rig.tick();
    assert_eq!(lanes(&rig).0, [urgent]);
}

/// While the pass of a ticket without a lane runs, it may yet go on to work,
/// so no ready ticket is let in beside it in the same tick. One that ends
/// still waiting lets the next tick start it.
#[test]
fn new_work_waits_for_a_pass_of_a_ticket_without_a_lane_to_return() {
    for goes_on in [true, false] {
        let mut rig = rig("released-unsettled", 1, Some(1));
        let id = ticket(&rig.store, "a", &[]).id;
        // What the pass that takes its lane back ends in.
        let then = if goes_on { job_cap() } else { ci() };
        rig.script(id, vec![ci(), then]);
        rig.tick();
        let ready = ticket(&rig.store, "ready", &[]).id;
        rig.script(ready, vec![job_cap(); 9]);

        rig.advance(RETRY);
        let (go, gone) = channel::<()>();
        let config = rig.config.clone();
        rig.work(id, move |store, shared| {
            let _ = gone.recv();
            if goes_on {
                take_lane_back(store, &config, shared, id).unwrap();
            }
        });
        let started = rig.dispatcher.tick().unwrap();
        assert!(
            started.contains(&id) && !started.contains(&ready),
            "{started:?}"
        );
        go.send(()).unwrap();
        rig.dispatcher.settle();
        rig.tick();
        let expected = match goes_on {
            true => (vec![id], vec![]),
            false => (vec![ready], vec![id]),
        };
        assert_eq!(lanes(&rig), expected);
    }
}

/// The open row is the only record, so a restart of yardd counts the same,
/// and the row's time begins at the new run's first tick.
#[test]
fn a_restart_keeps_the_ticket_without_a_lane() {
    let mut rig = rig("released-restart", 1, Some(1));
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 9]);
    rig.tick();
    let before = lanes(&rig);
    assert_eq!(before, (vec![], vec![id]));

    rig.store.start_yardd_run().unwrap();
    rig.shared = Arc::new(Shared::new(1));
    assert_eq!(lanes(&rig), before);
    rig.advance(60);
    rig.store.yardd_ticked().unwrap();
    assert_eq!(lanes(&rig), before);
    let rows = rig.rows(id);
    assert_eq!(reasons(&rows), ["ci", "ci"]);
    assert!(rows[0].ended_at.is_some());
    assert_eq!(
        rows[1].started_at,
        crate::ports::clock::Clock::now(&*rig.clock)
    );
}

/// A ticket without a lane uses none of its repo's hold; it counts again
/// when it goes on, over another repo's hold, and stops nothing.
#[test]
fn a_ticket_without_a_lane_uses_none_of_its_repos_hold() {
    let mut rig = rig_with("released-hold", 2, |config| {
        released_to(config, None);
        let host = config.service.host.clone();
        let hold = &mut config.hosts.get_mut(&host).unwrap().reserve;
        hold.insert(HELD.to_string(), 1);
        let other = config.repos[HELD].clone();
        config.repos.insert(OTHER.to_string(), other);
    });
    let host = rig.config.service.host.clone();
    rig.shared
        .slots(&host)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    let used = |rig: &Rig| {
        let taking = lanes(rig).0;
        reserve_use(&rig.store, &rig.config, &host, &taking).unwrap()[0].used
    };
    let id = ticket_of(&rig, "a", HELD, TicketKind::Task);
    rig.script(id, vec![ci(), job_cap(), job_cap()]);
    rig.tick();
    assert_eq!((lanes(&rig).1, used(&rig)), (vec![id], 0));

    // The other repo borrows both lanes, since none of the holder waits.
    let borrowed = [(); 2].map(|()| ticket_of(&rig, "b", OTHER, TicketKind::Task));
    for other in borrowed {
        rig.script(other, vec![job_cap(); 9]);
    }
    rig.tick();
    assert_eq!(lanes(&rig).0, borrowed);

    rig.advance(RETRY);
    let (at_work, end) = works(&rig, id);
    rig.dispatcher.tick().unwrap();
    at_work.recv().unwrap();
    assert_eq!(lanes(&rig).0.len(), 3);
    assert_eq!(used(&rig), 1);
    end.send(()).unwrap();
    rig.dispatcher.settle();
    for other in borrowed {
        assert!(stopped(&rig.store.events(other).unwrap()).is_none());
    }
}

/// A sweep of the repo still finds a ticket without a lane in its way, and
/// starts once that ticket is gone. The ticket is not refused for the sweep
/// that waits.
#[test]
fn a_sweep_waits_for_a_ticket_without_a_lane() {
    let mut rig = rig("released-sweep", 2, None);
    let id = ticket(&rig.store, "a", &[]).id;
    rig.script(id, vec![ci(); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![], vec![id]));
    let sweep = ticket_of(&rig, "sweep", HELD, TicketKind::Sweep);
    rig.advance(RETRY);
    let started = rig.dispatcher.tick().unwrap();
    rig.dispatcher.settle();
    assert!(started.contains(&id) && !started.contains(&sweep));
    assert!(!rig.store.is_claimed(sweep).unwrap());

    rig.free(id);
    assert!(rig.dispatcher.tick().unwrap().contains(&sweep));
    rig.dispatcher.settle();
}
