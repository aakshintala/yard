//! The global work-in-progress limit holds new starts (order.md section 3,
//! Work in progress limits new starts).

use super::reserve::{HELD, OTHER, rig};
use super::*;
use crate::ports::job_runner::JobKind;

/// A rig whose service host has 10 lanes, none held, and this limit.
fn limited(name: &str, limit: Option<u32>) -> super::reserve::Rig {
    rig(name, 0, |config| {
        config.started_limit = limit;
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().lanes = 10;
    })
}

impl super::reserve::Rig {
    /// Admit `id`, and leave it marked as running its pass.
    fn admit(&self, id: TicketId) -> Result<String, Refusal> {
        admission(
            &self.store,
            &self.dispatcher.config,
            &Failing,
            &self.shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap()
    }

    /// Record `id`'s first job, with no pass running and no pull request.
    fn start(&self, id: TicketId) {
        let run = self.store.start_run(id, "box").unwrap();
        let job = self.store.new_job(run, id, JobKind::Build).unwrap();
        self.store.set_job_handle(job.id, "handle").unwrap();
    }

    fn refused(&self, id: TicketId) -> Option<Refusal> {
        let result = self.admit(id);
        if result.is_ok() {
            self.shared.lock().running.remove(&id);
        }
        result.err()
    }
}

fn full(count: usize, limit: u32) -> Option<Refusal> {
    Some(Refusal::StartedLimit {
        count,
        limit,
        owed: 0,
    })
}

#[test]
fn starts_stop_at_the_limit_until_work_merges_closes_or_parks() {
    let rig = limited("wip-frees", Some(3));
    let started = ["merges", "closes", "parks"].map(|title| {
        let id = rig.ticket_of(title, HELD);
        rig.start(id);
        id
    });
    let next = rig.ticket_of("next", OTHER);
    assert_eq!(rig.refused(next), full(3, 3));
    // Started work is never held, and nothing is with the limit unset.
    for id in started {
        assert_eq!(rig.refused(id), None);
    }

    rig.store
        .append_event(started[0], "merge.done", &json!({}))
        .unwrap();
    assert_eq!(rig.refused(next), None);
    rig.start(rig.ticket_of("fills", HELD));
    assert_eq!(rig.refused(next), full(3, 3));

    rig.store.close_ticket(started[1]).unwrap();
    assert_eq!(rig.refused(next), None);
    rig.start(rig.ticket_of("fills again", HELD));
    assert_eq!(rig.refused(next), full(3, 3));

    rig.store
        .append_event(
            started[2],
            "parked",
            &json!({"step": "build", "reason": "blocked", "seen": "x", "logs": []}),
        )
        .unwrap();
    assert_eq!(rig.refused(next), None);
}

#[test]
fn urgent_work_and_a_red_mains_fix_start_over_the_limit_and_count() {
    let rig = limited("wip-exempt", Some(1));
    rig.start(rig.ticket_of("running", HELD));
    let plain = rig.ticket_of("plain", HELD);
    let urgent = rig.ticket_of("urgent", HELD);
    rig.store
        .set_priority(urgent, crate::types::Priority::Urgent, "owner", Some("now"))
        .unwrap();
    let fix = rig.ticket_of("fix", OTHER);
    rig.store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    assert_eq!(rig.refused(fix), full(1, 1));
    rig.shared.lock().red.insert(OTHER.to_string());
    assert_eq!(rig.refused(fix), None);
    assert_eq!(rig.refused(urgent), None);
    rig.start(urgent);
    assert_eq!(rig.refused(plain), full(2, 1));
}

#[test]
fn starts_in_one_tick_do_not_pass_the_limit() {
    let mut rig = limited("wip-tick", Some(2));
    let ids = ["a", "b", "c", "d"].map(|title| rig.ticket_of(title, HELD));
    assert_eq!(rig.dispatcher.tick().unwrap(), ids[..2]);
    assert!(rig.dispatcher.tick().unwrap().is_empty());
    assert_eq!(rig.refused(ids[2]), full(2, 2));
    for id in ids {
        rig.gate.open(id);
    }
}

#[test]
fn an_unset_limit_holds_nothing() {
    let mut rig = limited("wip-unset", None);
    rig.start(rig.ticket_of("running", HELD));
    let ids = ["a", "b", "c"].map(|title| rig.ticket_of(title, OTHER));
    let started = rig.dispatcher.tick().unwrap();
    for id in ids {
        assert!(started.contains(&id), "{started:?}");
        rig.gate.open(id);
    }
}

/// 3 places, 2 of them the minimum of the repo that reserves lanes: another
/// repo takes only 1 while that repo has a ticket ready, and all 3 while it
/// has none.
#[test]
fn a_repo_below_its_minimum_gets_the_next_free_place() {
    let mut rig = rig("wip-minimum", 2, |config| {
        config.started_limit = Some(3);
        let host = config.service.host.clone();
        config.hosts.get_mut(&host).unwrap().lanes = 10;
    });
    let running = rig.ticket_of("running", OTHER);
    rig.start(running);
    let other = rig.ticket_of("other", OTHER);

    // Nothing of the reserving repo is ready: its places are free.
    assert_eq!(rig.refused(other), None);

    rig.shared.lock().place_wanted.insert(HELD.to_string());
    assert_eq!(
        rig.refused(other),
        Some(Refusal::StartedLimit {
            count: 1,
            limit: 3,
            owed: 2,
        })
    );
    let own = rig.ticket_of("own", HELD);
    assert_eq!(rig.refused(own), None);

    // A tick finds the ready ticket itself and gives it the place.
    rig.shared.lock().place_wanted.clear();
    let started = rig.dispatcher.tick().unwrap();
    assert!(
        started.contains(&own) && !started.contains(&other),
        "{started:?}"
    );
    for id in [running, other, own] {
        rig.gate.open(id);
    }
}

/// Limit 4, two repos with a minimum of 2 each, a third repo holding 2: the
/// last place goes to the repo two short, not to the one that is one short.
#[test]
fn the_last_place_goes_to_the_repo_furthest_below_its_minimum() {
    let rig = rig("wip-furthest", 2, |config| {
        config.started_limit = Some(4);
        let host = config.service.host.clone();
        let host = config.hosts.get_mut(&host).unwrap();
        host.lanes = 10;
        host.reserve.insert(OTHER.to_string(), 2);
    });
    for (title, repo) in [("a", HELD), ("b", "example/third"), ("c", "example/third")] {
        rig.start(rig.ticket_of(title, repo));
    }
    for repo in [HELD, OTHER] {
        rig.shared.lock().place_wanted.insert(repo.to_string());
    }
    let nearer = rig.ticket_of("one short", HELD);
    assert_eq!(
        rig.refused(nearer),
        Some(Refusal::StartedLimit {
            count: 3,
            limit: 4,
            owed: 1,
        })
    );
    assert_eq!(rig.refused(rig.ticket_of("two short", OTHER)), None);
}
