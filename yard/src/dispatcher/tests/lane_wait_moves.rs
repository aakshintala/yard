//! A placed ticket moved to a free host after a long wait for a lane
//! (parks.md section 3, "Moved after a lane wait").

use std::net::{TcpListener, TcpStream};

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobState;
use crate::ports::job_runner::remote::Connection;
use crate::worker::protocol::Message;

/// Each pass claims its ticket on the host it runs on, as the conductor's
/// does, notes that host, and ends `Done`. A worktree removal is noted.
struct Moves {
    database: PathBuf,
    clock: Arc<FakeClock>,
    service: String,
    ran_on: Mutex<Vec<(TicketId, String)>>,
    removed: Mutex<Vec<(String, TicketId)>>,
}

impl Lanes for Moves {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let host = shared.lock().on_host.get(&id).cloned();
        let host = host.unwrap_or_else(|| self.service.clone());
        self.ran_on.lock().unwrap().push((id, host.clone()));
        let store = Store::open(&self.database, self.clock.clone()).unwrap();
        if !store.is_claimed(id).unwrap() {
            store
                .claim(id, &holder(&host), Duration::from_secs(3600))
                .unwrap();
        }
        Ok(Report {
            outcome: Outcome::Done,
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn remove_worktree(&self, host: &str, _: &str, ticket: TicketId) -> Result<(), PortError> {
        self.removed
            .lock()
            .unwrap()
            .push((host.to_string(), ticket));
        Ok(())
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

const WAIT: u64 = 1800;

struct Rig {
    dispatcher: Dispatcher,
    store: Store,
    clock: Arc<FakeClock>,
    shared: Arc<Shared>,
    lanes: Arc<Moves>,
    /// The host the waiting ticket is placed on, and the other one.
    from: String,
    to: String,
    _dir: TempDir,
}

/// Two hosts of one lane each; `edit` changes the config first.
fn rig(name: &str, edit: impl FnOnce(&mut Config)) -> Rig {
    let (config, dir, from) = two_hosts(name);
    let mut config = one_build_entry(config, 1);
    let to = "fit-host".to_string();
    config.hosts.get_mut(&to).unwrap().lanes = 1;
    edit(&mut config);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(Moves {
        database: config.database.clone(),
        clock: clock.clone(),
        service: config.service.host.clone(),
        ran_on: Mutex::new(Vec::new()),
        removed: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(4));
    let dispatcher = Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
    Rig {
        dispatcher,
        store,
        clock,
        shared,
        lanes,
        from,
        to,
        _dir: dir,
    }
}

impl Rig {
    fn tick(&mut self) {
        self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
    }

    fn advance(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
    }

    /// A ticket claimed on `host`, holding its lane.
    fn filler(&self, host: &str) -> TicketId {
        let id = ticket(&self.store, "filler", &[]).id;
        self.store
            .claim(id, &holder(host), Duration::from_secs(3600))
            .unwrap();
        id
    }

    /// `id`, placed and claimed on `host`, parked and unparked there: it
    /// waits for a lane on `host`.
    fn unparked_on(&self, id: TicketId, host: &str) {
        self.store
            .append_event(id, PLACED, &json!({ "host": host }))
            .unwrap();
        if !self.store.is_claimed(id).unwrap() {
            self.store
                .claim(id, &holder(host), Duration::from_secs(3600))
                .unwrap();
        }
        let park = json!({"reason": "nothing_built", "step": "build"});
        self.store.append_event(id, "parked", &park).unwrap();
        self.store
            .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
            .unwrap();
    }

    /// A ticket waiting for the lane a filler holds on the first host, its
    /// `lane_cap` row open from the first tick.
    fn waiting(&mut self) -> TicketId {
        self.filler(&self.from.clone());
        let id = ticket(&self.store, "waits", &[]).id;
        self.unparked_on(id, &self.from.clone());
        self.tick();
        let open = self.store.open_wait(id).unwrap().expect("a wait row");
        assert_eq!(open.reason, "lane_cap", "{open:?}");
        assert_eq!(open.cause.as_deref(), Some("placed"), "{open:?}");
        assert_eq!(open.host.as_deref(), Some(self.from.as_str()), "{open:?}");
        id
    }

    fn moves(&self, id: TicketId) -> Vec<serde_json::Value> {
        self.store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == PLACEMENT_MOVED)
            .map(|event| event.payload)
            .collect()
    }

    fn ran_on(&self, id: TicketId) -> Vec<String> {
        let ran = self.lanes.ran_on.lock().unwrap();
        ran.iter()
            .filter(|(ran, _)| *ran == id)
            .map(|(_, host)| host.clone())
            .collect()
    }
}

/// After the wait, the ticket moves to the free host with no mark, every
/// claim released, is claimed and run there the same tick, the old host
/// is told to remove its worktree, and the topic gets the line.
#[test]
fn a_ticket_moves_to_a_free_host_after_the_wait() {
    let mut rig = rig("move-after-wait", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();

    let moves = rig.moves(id);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0]["from"], rig.from.as_str());
    assert_eq!(moves[0]["to"], rig.to.as_str());
    assert_eq!(moves[0]["by"], "yardd");
    assert_eq!(moves[0]["why"], "lane_wait");
    assert_eq!(moves[0]["saved"], "none");
    assert_eq!(rig.store.ticket(id).unwrap().host_mark, None, "no mark");
    assert_eq!(rig.ran_on(id), [rig.to.clone()], "run on the new host");
    assert_eq!(rig.store.held_by(&holder(&rig.to)).unwrap(), [id]);
    assert!(!rig.store.held_by(&holder(&rig.from)).unwrap().contains(&id));
    assert_eq!(*rig.lanes.removed.lock().unwrap(), [(rig.from.clone(), id)]);
    // The store writes each host name in a post as `[host]`.
    let posts = rig.store.posts_since(Timestamp(0)).unwrap();
    let line = "Moved from [host] to [host] by yardd after 30 minutes waiting for a lane";
    assert!(
        posts
            .iter()
            .any(|post| post.ticket == Some(id) && post.body == line),
        "{posts:?}"
    );
}

/// Before the wait is long enough, the ticket stays.
#[test]
fn no_move_before_the_wait() {
    let mut rig = rig("move-before-wait", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT - 1);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert_eq!(rig.ran_on(id), Vec::<String>::new());
}

/// A host mark is a role's choice: a marked ticket is never moved.
#[test]
fn a_marked_ticket_is_not_moved() {
    let mut rig = rig("move-marked", |_| {});
    let id = rig.waiting();
    let from = rig.from.clone();
    rig.store
        .set_host_mark(id, Some(&from), "surveyor")
        .unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// A job ended with no save after it: the move would give work up, so the
/// ticket stays and its wait row says why.
#[test]
fn no_move_without_a_save_after_the_last_job() {
    let mut rig = rig("move-no-save", |_| {});
    let id = rig.waiting();
    let run = rig.store.start_run(id, &rig.from.clone()).unwrap();
    let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
    rig.store
        .finish_job(job.id, JobState::Succeeded, "log", None)
        .unwrap();
    rig.store.end_run(run, "done").unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    let open = rig.store.open_wait(id).unwrap().expect("still waiting");
    assert_eq!(
        open.detail.as_deref(),
        Some("not moved: no save after the last job")
    );

    // A save after the job lets the move go ahead.
    let saved = json!({"commit": "abc123", "after_job": job.id.0});
    rig.store.append_event(id, "wip.saved", &saved).unwrap();
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// With the other host's lane taken, the ticket keeps waiting; it moves
/// once a lane there frees.
#[test]
fn no_move_while_no_other_host_has_a_free_lane() {
    let mut rig = rig("move-no-lane", |_| {});
    let to = rig.to.clone();
    let busy = rig.filler(&to);
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());

    rig.store.release_claim(busy, &holder(&to)).unwrap();
    rig.store.close_ticket(busy).unwrap();
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);
}

/// A lane taken by the other host's own placed ticket waiting for it is
/// not free for a move.
#[test]
fn a_hosts_own_waiting_ticket_has_its_lane_first() {
    let mut rig = rig("move-own-first", |_| {});
    let to = rig.to.clone();
    let id = rig.waiting();
    // Placed there after the wait row opened, so it has not started yet.
    let own = ticket(&rig.store, "own", &[]).id;
    rig.store
        .append_event(own, PLACED, &json!({ "host": to }))
        .unwrap();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
    assert_eq!(rig.ran_on(own), [to]);
}

/// `service.lane_wait_move_secs = 0` turns the move off.
#[test]
fn zero_turns_the_move_off() {
    let mut rig = rig("move-off", |config| config.service.lane_wait_move_secs = 0);
    let id = rig.waiting();
    rig.advance(WAIT * 10);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());
}

/// A moved ticket that waits on its new host moves back only after a
/// second full wait there.
#[test]
fn no_bounce_before_a_second_full_wait() {
    let mut rig = rig("move-bounce", |_| {});
    let id = rig.waiting();
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1);

    // It parks on the new host, a filler takes that lane, the first
    // host's lane frees, and it waits on the new host.
    let (from, to) = (rig.from.clone(), rig.to.clone());
    rig.store.release_claim(id, &holder(&to)).unwrap();
    for filler in rig.store.held_by(&holder(&from)).unwrap() {
        rig.store.release_claim(filler, &holder(&from)).unwrap();
        rig.store.close_ticket(filler).unwrap();
    }
    rig.filler(&to);
    rig.store
        .claim(id, &holder(&to), Duration::from_secs(3600))
        .unwrap();
    let park = json!({"reason": "nothing_built", "step": "build"});
    rig.store.append_event(id, "parked", &park).unwrap();
    rig.store
        .append_event(id, UNPARKED, &json!({ "by": "yard unpark" }))
        .unwrap();
    // The first host's lane is kept by one of its own while the row opens.
    let keep = rig.filler(&from);
    rig.tick();
    let open = rig
        .store
        .open_wait(id)
        .unwrap()
        .expect("waits on the new host");
    assert_eq!(open.host.as_deref(), Some(to.as_str()), "{open:?}");
    rig.store.release_claim(keep, &holder(&from)).unwrap();
    rig.store.close_ticket(keep).unwrap();

    rig.advance(WAIT - 1);
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "not before a second full wait");
    rig.advance(1);
    rig.tick();
    let moves = rig.moves(id);
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!(moves[1]["to"], from.as_str());
}

/// P-4095: a host that takes only marked tickets is never a target for an
/// unmarked one; the same host taking any ticket is.
#[test]
fn an_only_marked_host_is_never_a_target() {
    let mut rig = rig("move-only-marked", |config| {
        let host = config.hosts.get_mut("fit-host").unwrap();
        host.worker_token = Some(PathBuf::from("token"));
    });
    let to = rig.to.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&to, stream));
    let id = rig.waiting();
    let repo = rig.store.ticket(id).unwrap().repo;
    let capacity = |only_marked| Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: vec![repo.clone()],
        only_marked,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    };
    connection.receive(capacity(true));
    assert!(rig.shared.workers.insert(connection.clone()));
    rig.shared
        .slots(&to)
        .set_gauges(Some(crate::gauges::Gauges::default()));
    rig.advance(WAIT);
    rig.tick();
    assert_eq!(rig.moves(id), Vec::<serde_json::Value>::new());

    connection.receive(capacity(false));
    rig.tick();
    assert_eq!(rig.moves(id).len(), 1, "the same host takes it once open");
}
