//! Lanes held on a host for a repo (repos.md section 5, "Lanes held for a
//! repo"): a held lane goes to another repo while its own has no ticket
//! waiting, and back to its own at the next lane that frees.

use super::*;
use crate::ports::clock::fake::FakeClock;

pub(super) const HELD: &str = "example/widgets";
pub(super) const OTHER: &str = "example/other";

/// Passes that hold their lane until the test opens them, so a tick's
/// starts stay running.
#[derive(Default)]
pub(super) struct Gate {
    /// Whether every host's harness refuses a step (a gap in the fit).
    gap: std::sync::atomic::AtomicBool,
    open: std::sync::Mutex<BTreeSet<TicketId>>,
    moved: std::sync::Condvar,
}

impl Gate {
    pub(super) fn open(&self, id: TicketId) {
        self.open.lock().unwrap().insert(id);
        self.moved.notify_all();
    }
}

impl Lanes for Gate {
    fn pass(&self, id: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        let mut open = self.open.lock().unwrap();
        while !open.contains(&id) {
            let (next, timeout) = self
                .moved
                .wait_timeout(open, std::time::Duration::from_secs(20))
                .unwrap();
            open = next;
            assert!(!timeout.timed_out(), "pass of {id:?} never opened");
        }
        Err(ConductorError::Port(PortError::Failed {
            port: "git",
            message: "cannot lock ref".to_string(),
        }))
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(
        &self,
        _: &Store,
        ticket: TicketId,
        _: &str,
        _: crate::ports::job_runner::JobKind,
        _: crate::types::Tier,
    ) -> Option<bool> {
        // Only the holder's tickets (the lowest ids in these tests) lack a fit.
        Some(self.gap.load(std::sync::atomic::Ordering::SeqCst) && ticket == TicketId(1))
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

pub(super) struct Rig {
    pub(super) store: Store,
    pub(super) shared: Arc<Shared>,
    pub(super) gate: Arc<Gate>,
    pub(super) dispatcher: Dispatcher,
    pub(super) _dir: TempDir,
}

/// The service host with 2 lanes, `held` of them held for `example/widgets`,
/// and a second repo, `example/other`, with no hold.
pub(super) fn rig(name: &str, held: u32, edit: impl FnOnce(&mut Config)) -> Rig {
    let (config, dir) = config(name);
    let mut config = one_build_entry(config, 2);
    let host = config.service.host.clone();
    config
        .hosts
        .get_mut(&host)
        .unwrap()
        .reserve
        .insert(HELD.to_string(), held);
    let other = config.repos[HELD].clone();
    config.repos.insert(OTHER.to_string(), other);
    edit(&mut config);
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    shared
        .slots(&host)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    let gate = Arc::new(Gate::default());
    let dispatcher = Dispatcher::new(config, clock, gate.clone(), shared.clone()).unwrap();
    Rig {
        store,
        shared,
        gate,
        dispatcher,
        _dir: dir,
    }
}

impl Rig {
    pub(super) fn ticket_of(&self, title: &str, repo: &str) -> TicketId {
        let mut new = new_ticket(title, &[]);
        new.repo = repo.to_string();
        self.store.new_ticket(&new).unwrap().id
    }

    /// Let `id`'s pass end and wait until its lane is free again.
    pub(super) fn finish(&self, id: TicketId) {
        self.gate.open(id);
        for _ in 0..2000 {
            if !self.shared.lock().running.contains(&id) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{id:?} still running");
    }
}

/// With no ticket of the holding repo waiting, another repo takes both
/// lanes, the held one too. Once a ticket of the holding repo waits, the
/// next lane that frees goes to it, not to the other repo's older ticket,
/// which waits on the hold. No running ticket is stopped for it.
#[test]
fn access_only_repo_does_not_hold_lanes_or_places() {
    let mut rig = rig("reserve-access-only", 1, |config| {
        config.repos.get_mut(HELD).unwrap().access_only = true;
    });
    rig.ticket_of("inactive", HELD);
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [first, second]);
    assert!(
        !rig.shared
            .lock()
            .lane_wanted
            .iter()
            .any(|(_, repo)| repo == HELD)
    );
    assert!(!rig.shared.lock().place_wanted.contains(HELD));
    rig.gate.open(first);
    rig.gate.open(second);
}

#[test]
fn a_held_lane_is_lent_while_idle_and_returned_at_the_next_free_lane() {
    let mut rig = rig("reserve-lend", 1, |_| {});
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [first, second]);

    let third = rig.ticket_of("third", OTHER);
    let own = rig.ticket_of("own", HELD);
    // Both lanes are taken: no eviction, nothing starts.
    assert!(rig.dispatcher.tick().unwrap().is_empty());
    assert!(rig.shared.lock().running.contains(&first));
    assert!(rig.shared.lock().running.contains(&second));

    rig.finish(first);
    assert_eq!(rig.dispatcher.tick().unwrap(), [own]);
    assert!(rig.shared.lock().running.contains(&second));
    assert!(!rig.shared.lock().running.contains(&third));

    // The hold is met: the next free lane goes to the waiting repo.
    rig.finish(second);
    assert_eq!(rig.dispatcher.tick().unwrap(), [third]);
    rig.gate.open(own);
    rig.gate.open(third);
}

/// A holding repo whose only waiting ticket is marked for a host this one
/// is not keeps no lane from the other repo.
#[test]
fn a_hold_is_lent_when_the_holders_ticket_cannot_start_on_the_host() {
    let mut rig = rig("reserve-mark", 1, |_| {});
    let away = rig.ticket_of("away", HELD);
    rig.store
        .set_host_mark(away, Some("elsewhere"), "surveyor")
        .unwrap();
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [first, second]);
    rig.gate.open(first);
    rig.gate.open(second);
}

/// A holding repo whose waiting ticket is placed on this host but barred
/// from it by its repo's `host_for_label` (it waits there, runs nowhere)
/// keeps no lane from the other repo.
#[test]
fn a_hold_is_lent_when_the_holders_placed_ticket_is_barred_by_its_kind() {
    let wrong = match crate::config::HostKind::of(crate::config::own_os()) {
        Some(crate::config::HostKind::Mac) => crate::config::HostKind::Linux,
        _ => crate::config::HostKind::Mac,
    };
    let mut rig = rig("reserve-kind", 1, |config| {
        config
            .repos
            .get_mut(HELD)
            .unwrap()
            .host_for_label
            .insert("area:app".to_string(), wrong);
    });
    let host = rig.dispatcher.config.service.host.clone();
    let away = rig.ticket_of("away", HELD);
    rig.store.label(away, "area:app", false).unwrap();
    rig.store
        .append_event(away, PLACED, &json!({ "host": host }))
        .unwrap();
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [first, second]);
    rig.gate.open(first);
    rig.gate.open(second);
}

/// A holding repo whose waiting ticket's pipeline no harness on the host
/// can run (it is not placed there) keeps no lane from the other repo.
#[test]
fn a_hold_is_lent_when_the_holders_pipeline_does_not_fit_the_host() {
    let mut rig = rig("reserve-fit", 1, |_| {});
    let unfit = rig.ticket_of("unfit", HELD);
    assert_eq!(unfit, TicketId(1));
    rig.gate
        .gap
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [first, second]);
    rig.gate.open(first);
    rig.gate.open(second);
}

/// A hold larger than the repo's own lane ceiling holds no more than the
/// ceiling lets it use: its second ticket waits on the ceiling, so the lane
/// goes to the other repo.
#[test]
fn a_hold_past_the_repos_own_ceiling_is_lent() {
    let mut rig = rig("reserve-ceiling", 2, |config| {
        config.repos.get_mut(HELD).unwrap().lanes = Some(1);
    });
    let one = rig.ticket_of("one", HELD);
    let two = rig.ticket_of("two", HELD);
    let other = rig.ticket_of("other", OTHER);
    assert_eq!(rig.dispatcher.tick().unwrap(), [one, other]);
    assert!(!rig.shared.lock().running.contains(&two));
    rig.gate.open(one);
    rig.gate.open(other);
}

/// A hold changed with `yard caps --reserve` takes the config's place, and
/// a hold of 0 holds nothing.
#[test]
fn a_hold_set_live_replaces_the_configs_and_zero_drops_it() {
    let rig = rig("reserve-live", 1, |_| {});
    let host = rig.dispatcher.config.service.host.clone();
    let held = |rig: &Rig| reserves(&rig.store, &rig.dispatcher.config, &host).unwrap();
    assert_eq!(held(&rig), BTreeMap::from([(HELD.to_string(), 1)]));
    rig.store.set_reserve(&host, OTHER, 1).unwrap();
    rig.store.set_reserve(&host, HELD, 0).unwrap();
    assert_eq!(held(&rig), BTreeMap::from([(OTHER.to_string(), 1)]));
}

#[test]
fn cross_repo_milestone_fairness_repro() {
    let mut rig = rig("cross-repo-milestone", 0, |_| {});
    let a = rig.ticket_of("ranked one", HELD);
    let b = rig.ticket_of("ranked two", HELD);
    let c = rig.ticket_of("unranked other", OTHER);
    rig.store.set_milestone(a, Some("first")).unwrap();
    rig.store.set_milestone(b, Some("first")).unwrap();
    let started = rig.dispatcher.tick().unwrap();
    rig.gate.open(a);
    rig.gate.open(b);
    rig.gate.open(c);
    assert!(
        started.contains(&c),
        "unranked repo must get a lane; started {started:?}"
    );
}

#[test]
fn a_repo_with_an_existing_lane_yields_the_next_to_another_repo() {
    let mut rig = rig("cross-repo-held", 0, |_| {});
    let held = rig.ticket_of("held", HELD);
    assert_eq!(rig.dispatcher.tick().unwrap(), [held]);
    let ranked = rig.ticket_of("ranked", HELD);
    rig.store.set_milestone(ranked, Some("first")).unwrap();
    let other = rig.ticket_of("other", OTHER);
    let started = rig.dispatcher.tick().unwrap();
    rig.gate.open(held);
    rig.gate.open(ranked);
    rig.gate.open(other);
    assert_eq!(started, [other]);
}

#[test]
fn a_single_repo_keeps_its_milestone_order() {
    let mut rig = rig("single-repo-milestone", 0, |_| {});
    let unranked = rig.ticket_of("unranked", HELD);
    let first = rig.ticket_of("first", HELD);
    let second = rig.ticket_of("second", HELD);
    rig.store.set_milestone(first, Some("first")).unwrap();
    rig.store.set_milestone(second, Some("first")).unwrap();
    let started = rig.dispatcher.tick().unwrap();
    rig.gate.open(unranked);
    rig.gate.open(first);
    rig.gate.open(second);
    assert_eq!(started, [first, second]);
}
