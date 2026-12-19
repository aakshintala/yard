//! Lanes held on a host for a repo (repos.md section 5, "Lanes held for a
//! repo"): a held lane goes to another repo while its own has no ticket
//! waiting, and back to its own at the next lane that frees.

use super::*;
use crate::ports::clock::fake::FakeClock;

const HELD: &str = "example/widgets";
const OTHER: &str = "example/other";

struct Rig {
    config: Config,
    store: Store,
    shared: Arc<Shared>,
    dispatcher: Dispatcher,
    _dir: TempDir,
}

/// The service host with 2 lanes, one held for `example/widgets`, and a
/// second repo, `example/other`, with no hold.
fn rig(name: &str) -> Rig {
    let (config, dir) = config(name);
    let mut config = one_build_entry(config, 2);
    let host = config.service.host.clone();
    config
        .hosts
        .get_mut(&host)
        .unwrap()
        .reserve
        .insert(HELD.to_string(), 1);
    let other = config.repos[HELD].clone();
    config.repos.insert(OTHER.to_string(), other);
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    shared
        .slots(&host)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    let dispatcher =
        Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared.clone()).unwrap();
    Rig {
        config,
        store,
        shared,
        dispatcher,
        _dir: dir,
    }
}

impl Rig {
    fn ticket_of(&self, title: &str, repo: &str) -> TicketId {
        let mut new = new_ticket(title, &[]);
        new.repo = repo.to_string();
        self.store.new_ticket(&new).unwrap().id
    }

    /// What the tick does with its waiting tickets: note the repos that
    /// want a lane.
    fn waiting(&self, ids: &[TicketId]) {
        let ordered: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(at, id)| (*id, None, key(*id, at)))
            .collect();
        let wanted = self.dispatcher.lane_wanted(&ordered).unwrap();
        self.shared.lock().lane_wanted = wanted;
    }

    fn admit(&self, id: TicketId) -> Result<String, Refusal> {
        admission(
            &self.store,
            &self.config,
            &Failing,
            &self.shared,
            id,
            None,
            &mut Default::default(),
        )
        .unwrap()
    }

    /// Admit `id` and count it running, as the tick does when it starts.
    fn start(&self, id: TicketId) {
        assert_eq!(self.admit(id), Ok(self.config.service.host.clone()));
        self.shared.lock().running.insert(id);
    }
}

fn key(id: TicketId, at: usize) -> LaneKey {
    LaneKey {
        level: None,
        not_fix: true,
        fixes_main_at: None,
        lead: false,
        unplaced: true,
        resumed: None,
        at,
        urgent_at: None,
        milestone: 0,
        id,
    }
}

/// With no ticket of the holding repo waiting, another repo takes both
/// lanes, the held one too. Once a ticket of the holding repo waits, the
/// next lane that frees goes to it, and the other repo's next ticket is
/// refused there with `Reserved`. No running ticket is stopped for it.
#[test]
fn a_held_lane_is_lent_while_idle_and_returned_at_the_next_free_lane() {
    let rig = rig("reserve-lend");
    let host = rig.config.service.host.clone();
    let first = rig.ticket_of("first", OTHER);
    let second = rig.ticket_of("second", OTHER);
    rig.waiting(&[first, second]);
    assert!(rig.shared.lock().lane_wanted.is_empty());
    rig.start(first);
    rig.start(second);

    let third = rig.ticket_of("third", OTHER);
    let own = rig.ticket_of("own", HELD);
    rig.waiting(&[third, own]);
    assert_eq!(
        rig.shared.lock().lane_wanted,
        BTreeSet::from([(None, HELD.to_string())])
    );
    // Both lanes are taken: no eviction, so both wait on the cap.
    let cap = Refusal::LaneCap {
        host: host.clone(),
        lanes: 2,
    };
    assert_eq!(rig.admit(own), Err(cap.clone()));
    assert_eq!(rig.admit(third), Err(cap));

    rig.shared.lock().running.remove(&first);
    let refused = rig.admit(third).unwrap_err();
    assert_eq!(
        refused,
        Refusal::Reserved {
            host: host.clone(),
            lanes: 2,
            held: 1,
        }
    );
    assert_eq!(refused.reason(), Some(crate::store::Reason::LaneCap));
    rig.start(own);
    assert!(rig.shared.lock().running.contains(&second));

    // The hold is met: the holding repo's lane in use holds nothing more.
    rig.shared.lock().running.remove(&second);
    assert_eq!(rig.admit(third), Ok(host));
}

/// A hold changed with `yard caps --reserve` takes the config's place, and
/// a hold of 0 holds nothing.
#[test]
fn a_hold_set_live_replaces_the_configs_and_zero_drops_it() {
    let rig = rig("reserve-live");
    let host = rig.config.service.host.clone();
    let held = |rig: &Rig| reserves(&rig.store, &rig.config, &host).unwrap();
    assert_eq!(held(&rig), BTreeMap::from([(HELD.to_string(), 1)]));
    rig.store.set_reserve(&host, OTHER, 1).unwrap();
    rig.store.set_reserve(&host, HELD, 0).unwrap();
    assert_eq!(held(&rig), BTreeMap::from([(OTHER.to_string(), 1)]));
}
