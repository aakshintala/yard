use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use super::super::watcher::Watcher;
use super::*;
use crate::ports::job_runner::remote::Connection;
use crate::ports::job_runner::supervise::tests::LeasedJob;
use crate::ports::network::{Device, fake::Fake as FakeNetwork};
use crate::ports::rental::Limits;
use crate::ports::rental::fake::Fake;
use crate::store::{Reason, Waiting, testing};

#[path = "idle_tests.rs"]
mod idle_tests;
#[path = "spend_tests.rs"]
mod spend_tests;

const HOST: &str = "rented-1";
const START: i64 = 1_000 * DAY;
/// The deadline yard sets, from machines.md section 4: the default lease of
/// two hours, and ten minutes.
const AHEAD: i64 = 130 * MINUTE;

fn config_of(rentals: &str) -> Config {
    config_in(std::path::Path::new("config"), rentals)
}

fn config_in(dir: &std::path::Path, rentals: &str) -> Config {
    let text = crate::config::testing::full("yard.db")
        .replace(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7879\"\n",
        )
        .replace("[roles.flywheel]\n", "[roles.flywheel]\nchief = true\n");
    Config::parse(
        &format!(
            "{text}\n[network]\nkind = \"tailscale\"\ntag = \"tag:yard-rented\"\n\
             key_path = \"network.key\"\n{rentals}"
        ),
        dir,
    )
    .unwrap()
}

const RENTAL: &str = "[rentals.boat]\nkind = \"boat\"\nkey_path = \"boat.key\"\n";

fn rented_host(name: &str) -> String {
    format!(
        "[hosts.{name}]\nlanes = 1\nbuilds = 1\n[hosts.{name}.rented]\n\
         rental = \"boat\"\nsize = \"default\"\nmonthly_limit_usd = 40\n"
    )
}

fn machine(id: &str, state: State) -> Machine {
    Machine {
        id: id.into(),
        state,
        size: Some("default".into()),
        deadline: None,
        started: None,
        stopped_reason: None,
        created: None,
        billing_multiplier: None,
    }
}

fn row(host: &str, wanted: &str, why: &str) -> RentedMachine {
    RentedMachine {
        id: 0,
        host: host.into(),
        service: "boat".into(),
        service_id: Some(format!("m-{host}")),
        label: format!("yard-{host}"),
        wanted: wanted.into(),
        why: why.into(),
        setup_step: None,
        leaving_step: None,
        question: "none".into(),
        size: "default".into(),
        hourly_price: 0.036,
        storage_price: 0.0,
        plan: "$20 a month".into(),
        monthly_limit: 40.0,
        gone: false,
    }
}

struct World {
    store: Store,
    config: Config,
    shared: Arc<Shared>,
    fake: Arc<Fake>,
    network: Arc<FakeNetwork>,
    now: Arc<AtomicI64>,
    peers: Vec<TcpStream>,
    /// Whether the host's runner answers that it is ready for a stop, and
    /// how often it was asked.
    ready: AtomicBool,
    prepares: AtomicI64,
    /// Whether the worker ends a job it is told to stop.
    ends_jobs: AtomicBool,
}

impl World {
    /// One machine, `m-rented-1`, in `state` at the service.
    fn new(wanted: &str, why: &str, state: State) -> World {
        let config = config_of(&format!("{RENTAL}{}", rented_host(HOST)));
        let store = testing::store().0.with_routing(config.park_routing());
        store
            .create_rented_machine(&row(HOST, wanted, why))
            .unwrap();
        let world = World {
            store,
            config,
            shared: Arc::new(Shared::new(1)),
            fake: Arc::new(Fake::default()),
            network: Arc::default(),
            now: Arc::new(AtomicI64::new(START)),
            peers: Vec::new(),
            ready: AtomicBool::new(true),
            prepares: AtomicI64::new(0),
            ends_jobs: AtomicBool::new(false),
        };
        world.new_workers_clock();
        world
            .fake
            .insert_machine("yard-rented-1".into(), machine("m-rented-1", state));
        world.fake.set_terms(Some(0.0), Some("$20 a month"));
        world.fake.set_time((START / 1000) as u64);
        world
    }

    fn new_workers_clock(&self) {
        let now = self.now.clone();
        self.shared
            .workers
            .set_clock(Arc::new(move || now.load(Ordering::SeqCst)));
    }

    /// Everything yardd holds in memory is lost; the store stays.
    fn restart(&mut self) {
        self.shared = Arc::new(Shared::new(1));
        self.new_workers_clock();
    }

    fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    /// Let time pass with no pass running: yardd is stopped.
    fn wait(&self, by: i64) {
        self.now.fetch_add(by, Ordering::SeqCst);
        self.fake.set_time((self.now() / 1000) as u64);
    }

    fn with<T>(&self, run: impl FnOnce(&Pass<'_>) -> T) -> T {
        run(&Pass {
            store: &self.store,
            config: &self.config,
            shared: &self.shared,
            rental: &|_| Some(self.fake.clone()),
            network: Some(self.network.clone()),
            stop_jobs: &|_, keys| {
                for key in keys
                    .iter()
                    .filter(|_| self.ends_jobs.load(Ordering::SeqCst))
                {
                    let ended = (None, Default::default());
                    self.store.end_job_unfenced(key, "stopped", ended).unwrap();
                }
                Ok(())
            },
            prepare: &|_, _| {
                self.prepares.fetch_add(1, Ordering::SeqCst);
                let ready = self.ready.load(Ordering::SeqCst);
                ready.then_some(()).ok_or_else(|| "no answer".into())
            },
            now: self.now(),
        })
    }

    fn look(&self) {
        self.with(|pass| pass.look(HOST)).unwrap();
    }

    fn after(&self, by: i64) {
        self.wait(by);
        self.look();
    }

    /// A look each five minutes until `by` has passed.
    fn run(&self, by: i64) {
        for _ in 0..by / (5 * MINUTE) {
            self.after(5 * MINUTE);
        }
    }

    fn connect(&mut self) -> Arc<Connection> {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        self.peers
            .push(TcpStream::connect(tcp.local_addr().unwrap()).unwrap());
        let connection = Arc::new(Connection::new(HOST, tcp.accept().unwrap().0));
        assert!(self.shared.workers.insert(connection.clone()));
        connection
    }

    /// Wanted up, started by the pass, its worker connected.
    fn up() -> (World, Arc<Connection>) {
        let mut world = World::new(UP, "a ticket needs it", State::Stopped);
        world.look();
        world.fake.set_state("m-rented-1", State::Up);
        let connection = world.connect();
        world.after(MINUTE);
        (world, connection)
    }

    /// A job running on the host.
    fn job(&self) -> TicketId {
        let ticket = testing::ticket(&self.store, "t", &[]).id;
        let run = self.store.start_run(ticket, HOST).unwrap();
        let kind = crate::ports::job_runner::JobKind::Build;
        let job = self.store.new_job(run, ticket, kind).unwrap();
        self.store.set_job_host(job.id, HOST).unwrap();
        self.store.set_job_handle(job.id, &job.key).unwrap();
        ticket
    }

    fn jobs(&self) -> usize {
        self.store.unfinished_jobs_on(HOST).unwrap().len()
    }

    fn row(&self) -> RentedMachine {
        self.store.rented_machine(1).unwrap().unwrap()
    }

    fn wants(&self) -> (String, String) {
        (self.row().wanted, self.row().why)
    }

    fn at_service(&self) -> Machine {
        self.fake.read("m-rented-1").unwrap()
    }

    fn deadline(&self) -> i64 {
        self.at_service().deadline.unwrap().parse::<i64>().unwrap() * 1000
    }

    /// How often yard sent this call.
    fn sent(&self, operation: &str) -> usize {
        let ops = self.store.machine_ops(1).unwrap();
        ops.iter().filter(|op| op.operation == operation).count()
    }

    fn alerts(&self) -> Vec<String> {
        self.store.open_alert_keys(AlertKind::Host).unwrap()
    }

    fn asked_to_delete(&self) -> Option<String> {
        let ask = self
            .store
            .open_machine_ask(KeepItem::Deletion, HOST)
            .unwrap()?;
        Some(self.store.post(ask).unwrap().body)
    }

    fn price(&self, hourly: f64) {
        self.fake.set_limits(Ok(Limits {
            hours_remaining: None,
            period_end: None,
            hourly_dollars: Some(hourly),
        }));
    }
}

/// Machines.md section 3, "Asleep, waking or dead", row by row.
#[test]
fn each_row_of_the_table_has_its_reading() {
    let gone = Failure::Gone;
    let silent = Failure::NoAnswer;
    let (short, long) = (9 * MINUTE, 11 * MINUTE);
    for (wanted_up, service, connected, up_for, reading) in [
        (false, Ok(State::Stopped), false, 0, Reading::Asleep),
        (false, Ok(State::Up), false, long, Reading::CostsMoney),
        (false, Ok(State::Up), true, long, Reading::CostsMoney),
        (true, Ok(State::Starting), false, long, Reading::Waking),
        (true, Ok(State::Up), false, short, Reading::Waking),
        (true, Ok(State::Up), false, long, Reading::Down),
        (true, Ok(State::Stopped), false, 0, Reading::StoppedUnasked),
        (true, Ok(State::Failed), false, 0, Reading::Failed),
        (false, Ok(State::Failed), false, 0, Reading::Failed),
        (true, Err(&gone), false, 0, Reading::Lost),
        (false, Err(&gone), false, 0, Reading::Lost),
        (true, Err(&silent), true, 0, Reading::Late),
        (true, Err(&silent), false, 0, Reading::Unknown),
        (false, Err(&silent), false, 0, Reading::Unknown),
    ] {
        let seen = Seen {
            wanted_up,
            service,
            connected,
            started: true,
            up_for,
        };
        assert_eq!(judge(seen), reading, "{seen:?}");
    }
}

/// A sleeping machine is no outage, also after yardd restarts.
#[test]
fn a_sleeping_machine_is_neither_alerted_nor_started_across_a_restart() {
    let mut world = World::new(ASLEEP, "idle", State::Stopped);
    world.run(2 * HOUR);
    world.restart();
    world.run(2 * HOUR);
    assert_eq!(world.alerts(), Vec::<String>::new());
    assert!(world.store.machine_ops(1).unwrap().is_empty());
    assert_eq!(
        hosts::down_since(&world.store, &world.config, &world.shared, HOST).unwrap(),
        None
    );
}

/// A lost answer to `start` must not make a second machine-hour or an unseen
/// one: the restarted yardd reads first, and charges from the send.
#[test]
fn a_start_with_a_lost_answer_is_read_after_a_restart_and_not_sent_again() {
    let mut world = World::new(UP, "a ticket needs it", State::Stopped);
    world.fake.lose_next_machine_start_answer();
    world.look();
    world.restart();
    world.after(MINUTE);
    assert_eq!(world.sent("start"), 1);
    assert!(world.store.open_machine_op(1).unwrap().is_none());
    let runs = world.store.machine_runs_between(1, 0, i64::MAX).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].started_at, START);
}

/// yardd dies while it stores a start's answer, and is back after the
/// deadline: the machine ran and was stopped, so it is not started again.
#[test]
fn a_start_whose_answer_was_not_stored_is_not_sent_again_after_its_deadline() {
    let mut world = World::new(UP, "a ticket needs it", State::Stopped);
    let sql = |text: &str| {
        testing::connection(&world.store)
            .execute_batch(text)
            .unwrap()
    };
    sql(
        "CREATE TRIGGER dies BEFORE UPDATE OF answer ON machine_ops \
         BEGIN SELECT RAISE(ABORT, 'yardd died'); END",
    );
    assert!(world.with(|pass| pass.look(HOST)).is_err());
    sql("DROP TRIGGER dies");
    world.fake.set_state("m-rented-1", State::Up);
    world.restart();
    world.after(AHEAD + MINUTE);
    assert_eq!(world.sent("start"), 1);
    assert_eq!(
        world.wants(),
        (ASLEEP.into(), "it was stopped at its deadline".into())
    );
}

/// Yard may not spend on a price it has not read or got a yes for.
#[test]
fn no_machine_starts_without_a_price_within_the_yes() {
    let world = World::new(UP, "a ticket needs it", State::Stopped);
    world.fake.hide_price(true);
    world.look();
    assert_eq!(world.sent("start"), 0);
    assert_eq!(world.wants().0, UP);
    world.fake.hide_price(false);
    world.price(0.05);
    world.after(MINUTE);
    assert_eq!(world.sent("start"), 0);
    assert_eq!(world.wants(), (ASLEEP.into(), "its price went up".into()));
    let ask = world.store.open_machine_ask(KeepItem::Spend, HOST).unwrap();
    assert!(ask.is_some(), "no new yes was asked for");
}

/// The multiplier a machine is billed at counts as its price too, and the
/// question for a new yes states it.
#[test]
fn a_machine_billed_above_its_size_is_not_started() {
    let world = World::new(UP, "a ticket needs it", State::Stopped);
    let mut billed = machine("m-rented-1", State::Stopped);
    billed.billing_multiplier = Some(2.0);
    world.fake.insert_machine("yard-rented-1".into(), billed);
    world.look();
    assert_eq!(world.sent("start"), 0);
    let ask = world.store.open_machine_ask(KeepItem::Spend, HOST).unwrap();
    let ask = world
        .store
        .post(ask.expect("no new yes was asked for"))
        .unwrap();
    assert!(ask.body.contains("$0.072"), "{}", ask.body);
}

#[test]
fn an_up_machines_deadline_moves_each_ten_minutes_past_the_lease() {
    let (world, _worker) = World::up();
    assert_eq!(world.deadline(), START + AHEAD);
    world.after(8 * MINUTE);
    assert_eq!(world.deadline(), START + AHEAD);
    world.after(MINUTE);
    assert_eq!(world.deadline(), START + 10 * MINUTE + AHEAD);
}

/// Section 4, point 1: yardd stops just before it would move the deadline,
/// the lease ends the jobs, and only then does the service stop the machine.
/// Yard then finds it asleep, not down.
#[test]
fn a_stopped_yardd_leaves_a_machine_that_stops_after_its_lease() {
    let (mut world, _worker) = World::up();
    let ticket = world.job();
    world.after(8 * MINUTE);
    let lease = world.config.service.worker_lease_secs;
    let running = LeasedJob::start(Duration::from_secs(lease));
    world.wait(2 * HOUR);
    running.advance(Duration::from_secs(2 * 60 * 60));
    assert_eq!(running.end(), "lost");
    assert_eq!(world.at_service().state, State::Up);
    world.wait(MINUTE);
    assert_eq!(world.at_service().state, State::Stopped);
    world.restart();
    world.look();
    assert_eq!(
        world.wants(),
        (ASLEEP.into(), "it was stopped at its deadline".into())
    );
    assert_eq!(world.jobs(), 0);
    assert_eq!(world.store.jobs(ticket).unwrap().len(), 1);
    assert_eq!(world.alerts(), Vec::<String>::new());
}

/// With no price the old deadline stays, and yard stops the machine itself
/// ten minutes before it, so no job is cut off by it.
#[test]
fn an_unread_price_stops_the_machine_ten_minutes_before_its_deadline() {
    let (world, _worker) = World::up();
    world.placed();
    world.fake.hide_price(true);
    world.wait(AHEAD - 12 * MINUTE);
    world.look();
    assert_eq!(world.sent("stop"), 0);
    assert_eq!(world.deadline(), START + AHEAD);
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
    assert_eq!(world.wants().0, ASLEEP);
}

/// Setup gave the machine its deadline; yard has moved none yet.
#[test]
fn an_unread_price_stops_a_machine_from_setup_before_its_first_deadline() {
    let mut world = World::new(UP, "setup", State::Up);
    world.placed();
    let mut made = machine("m-rented-1", State::Up);
    made.deadline = Some(((START + HOUR) / 1000).to_string());
    world.fake.insert_machine("yard-rented-1".into(), made);
    world.fake.hide_price(true);
    let _worker = world.connect();
    world.look();
    world.after(49 * MINUTE);
    assert_eq!(world.sent("stop"), 0);
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
    assert_eq!(world.wants().0, ASLEEP);
}

#[test]
fn a_higher_price_stops_an_up_machine_at_the_next_move() {
    let (world, _worker) = World::up();
    world.price(0.05);
    world.after(10 * MINUTE);
    assert_eq!(world.sent("stop"), 1);
    assert_eq!(world.sent("set_deadline"), 0);
    let ask = world.store.open_machine_ask(KeepItem::Spend, HOST).unwrap();
    assert!(ask.is_some(), "no new yes was asked for");
}

/// Sleep asked for with `--now` ends the jobs first; without it, it waits for
/// them.
#[test]
fn a_machine_sleeps_after_its_jobs() {
    let (world, _worker) = World::up();
    let ticket = world.job();
    let mut row = world.row();
    (row.wanted, row.why) = (ASLEEP.into(), SLEEP_WHEN_DONE.into());
    world.store.update_rented_machine(&row).unwrap();
    world.run(HOUR);
    assert_eq!(world.sent("stop"), 0);
    assert_eq!(world.prepares.load(Ordering::SeqCst), 0, "a job still runs");
    assert!(
        world.deadline() > world.now() + 2 * HOUR,
        "a job outlives the deadline"
    );
    let job = world.store.jobs(ticket).unwrap().remove(0);
    world
        .store
        .end_job_unfenced(&job.key, "done", (None, Default::default()))
        .unwrap();
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
}

#[test]
fn a_machine_that_will_not_sleep_is_stopped_again_and_told_after_three_tries() {
    let world = World::new(ASLEEP, "yard host sleep --now", State::Up);
    for tries in 1..=3 {
        world.after(10 * MINUTE);
        world.fake.set_state("m-rented-1", State::Up);
        assert_eq!(world.sent("stop"), tries);
        assert!(world.alerts().is_empty());
    }
    world.after(10 * MINUTE);
    assert_eq!(world.alerts(), ["machine rented-1 stop"]);
    world.fake.set_state("m-rented-1", State::Stopped);
    world.after(MINUTE);
    assert!(world.alerts().is_empty(), "it sleeps, and the alert stays");
}

/// Somebody started a sleeping machine by hand: ten minutes are theirs.
#[test]
fn a_machine_started_unasked_is_stopped_after_ten_minutes() {
    let world = World::new(ASLEEP, "idle", State::Stopped);
    world.look();
    world.fake.set_state("m-rented-1", State::Up);
    world.after(MINUTE);
    world.after(9 * MINUTE);
    assert_eq!(world.sent("stop"), 0);
    world.after(2 * MINUTE);
    assert_eq!(world.sent("stop"), 1);
}

#[test]
fn an_up_machine_with_no_worker_is_alerted_like_any_host_until_it_is_back() {
    let (mut world, worker) = World::up();
    world.placed();
    world.after(5 * MINUTE);
    world.shared.workers.remove(&worker);
    world.run(55 * MINUTE);
    assert!(world.alerts().is_empty());
    world.run(5 * MINUTE);
    assert_eq!(world.alerts(), [hosts::down_key(HOST)]);
    world.connect();
    world.after(MINUTE);
    assert!(world.alerts().is_empty());
}

/// One unasked stop is slept through; the second within an hour holds it.
#[test]
fn a_second_unasked_stop_within_an_hour_alerts_and_holds_the_machine() {
    for (apart, held) in [(50 * MINUTE, true), (70 * MINUTE, false)] {
        let world = World::new(UP, "a ticket needs it", State::Stopped);
        let ask_up = || {
            let mut row = world.row();
            row.wanted = UP.into();
            world.store.update_rented_machine(&row).unwrap();
        };
        world.look();
        world.fake.set_state("m-rented-1", State::Stopped);
        world.look();
        assert_eq!(world.wants().0, ASLEEP);
        assert!(world.alerts().is_empty());
        ask_up();
        world.after(apart);
        world.fake.set_state("m-rented-1", State::Stopped);
        world.look();
        assert_eq!(world.wants().0, ASLEEP);
        ask_up();
        world.after(MINUTE);
        assert_eq!(world.alerts().is_empty(), !held, "{apart}");
        assert_eq!(world.sent("start"), if held { 2 } else { 3 }, "{apart}");
    }
}

#[test]
fn a_failed_machine_gets_one_stop_and_one_start_and_then_an_alert() {
    let (world, worker) = World::up();
    world.shared.workers.remove(&worker);
    world.fake.set_state("m-rented-1", State::Failed);
    world.after(MINUTE);
    assert_eq!((world.sent("stop"), world.sent("start")), (1, 1));
    world.fake.set_state("m-rented-1", State::Stopped);
    world.after(MINUTE);
    assert_eq!((world.sent("stop"), world.sent("start")), (1, 2));
    assert!(world.alerts().is_empty());
    world.fake.set_state("m-rented-1", State::Failed);
    world.after(MINUTE);
    world.after(MINUTE);
    assert_eq!((world.sent("stop"), world.sent("start")), (1, 2));
    assert_eq!(world.alerts(), [hosts::down_key(HOST)]);
}

/// The disk is lost with the machine, so its tickets park; the host's token
/// and network device must not outlive it.
#[test]
fn a_vanished_machine_leaves_and_alerts() {
    let (world, worker) = World::up();
    world.job();
    let identity = format!("worker:{HOST}");
    let token = crate::store::NewToken {
        identity: identity.clone(),
        hash: "00".into(),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&token, "admin").unwrap();
    world.network.insert(Device {
        id: "d-1".into(),
        name: HOST.into(),
    });
    world.shared.workers.remove(&worker);
    world.fake.remove("m-rented-1");
    // The person hears of it though the private network can't be asked.
    world.wait(MINUTE);
    let offline = |pass: &Pass<'_>| {
        Pass {
            network: None,
            ..*pass
        }
        .look(HOST)
    };
    world.with(offline).unwrap();
    assert_eq!(world.alerts(), ["machine rented-1 gone"]);
    assert!(!world.row().gone);
    world.after(MINUTE);
    assert!(world.row().gone);
    assert_eq!(world.jobs(), 0);
    assert!(world.network.find(HOST).unwrap().is_empty());
    assert_eq!(world.alerts(), ["machine rented-1 gone"]);
    let tokens = world.store.live_tokens().unwrap();
    assert!(tokens.iter().all(|token| token.identity != identity));
}

/// A silent service says nothing about a machine whose worker is there; with
/// the worker away it is an outage like any other, and nothing is started.
#[test]
fn a_silent_service_alerts_only_when_the_worker_is_away() {
    let (world, worker) = World::up();
    world.placed();
    world.fake.silence(true);
    world.run(HOUR / 2);
    assert!(world.alerts().is_empty());
    assert_eq!(world.wants().0, UP);
    world.shared.workers.remove(&worker);
    world.run(55 * MINUTE);
    assert!(world.alerts().is_empty());
    world.run(5 * MINUTE);
    assert_eq!(world.alerts(), [hosts::down_key(HOST)]);
    assert_eq!(world.sent("start"), 1);
}

#[test]
fn a_sleeping_machines_outage_ends_when_its_service_answers() {
    let mut world = World::new(ASLEEP, "idle", State::Stopped);
    let worker = world.connect();
    world.shared.workers.remove(&worker);
    world.look();
    world.fake.silence(true);
    world.run(HOUR + 5 * MINUTE);
    assert_eq!(world.alerts(), [hosts::down_key(HOST)]);
    world.fake.silence(false);
    world.after(MINUTE);
    assert!(world.alerts().is_empty());
}

/// The service deletes a stopped disk after 14 days: yard wakes it on day 9.
#[test]
fn a_sleeping_machine_is_woken_on_day_nine_and_sleeps_again() {
    let world = World::new(ASLEEP, "idle", State::Stopped);
    world.look();
    world.after(9 * DAY - MINUTE);
    assert_eq!(world.sent("start"), 0);
    world.after(MINUTE);
    assert_eq!(world.sent("start"), 1);
    world.fake.set_state("m-rented-1", State::Up);
    world.after(MINUTE);
    assert_eq!((world.wants().0.as_str(), world.sent("stop")), (ASLEEP, 1));
    world.fake.set_state("m-rented-1", State::Stopped);
    world.after(MINUTE);
    world.after(8 * DAY);
    assert_eq!(world.sent("start"), 1);
    assert!(world.alerts().is_empty());
}

/// A stop yardd did not see happen counts from when it can first have
/// happened, not from when yardd is back: the disk's days ran meanwhile.
#[test]
fn a_disks_days_count_from_a_stop_yardd_was_not_there_to_see() {
    let asleep = |why: &str| {
        let (world, _) = World::up();
        let mut row = world.row();
        (row.wanted, row.why) = (ASLEEP.into(), why.into());
        world.store.update_rented_machine(&row).unwrap();
        world
    };
    // Stopped by yard's own call, and by its deadline while a job kept it up.
    let sent = asleep("idle");
    sent.look();
    assert_eq!(sent.sent("stop"), 1);
    let failed = World::new(ASLEEP, "idle", State::Failed);
    failed.look();
    assert_eq!(failed.sent("stop"), 1);
    let cut_off = asleep(SLEEP_WHEN_DONE);
    cut_off.job();
    cut_off.look();
    assert_eq!(cut_off.sent("stop"), 0);
    for (mut world, stopped) in [
        (sent, START + MINUTE),
        (failed, START),
        (cut_off, START + AHEAD),
    ] {
        let starts = world.sent("start");
        world.wait(5 * DAY);
        world.fake.set_state("m-rented-1", State::Stopped);
        world.restart();
        world.look();
        world.after(stopped + 9 * DAY - MINUTE - world.now());
        assert_eq!(world.sent("start"), starts);
        world.after(MINUTE);
        assert_eq!(world.sent("start"), starts + 1);
    }
}

#[test]
fn a_disk_wake_the_price_holds_back_tells_the_day_the_disk_goes() {
    let world = World::new(ASLEEP, "idle", State::Stopped);
    world.look();
    world.fake.hide_price(true);
    world.after(9 * DAY);
    assert_eq!(world.sent("start"), 0);
    assert_eq!(world.alerts(), ["machine rented-1 disk"]);
    let alert = world
        .store
        .open_alert("machine rented-1 disk")
        .unwrap()
        .unwrap();
    let body = world
        .store
        .post(alert.post.or(alert.owner).unwrap())
        .unwrap()
        .body;
    let day = utc_date(START + 14 * DAY);
    assert!(body.contains(&day), "{body}");
}

#[test]
fn a_machine_whose_host_left_the_config_is_stopped_and_asked_about_once() {
    let (mut world, _worker) = World::up();
    world.config = config_of(RENTAL);
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
    let first = world.asked_to_delete().expect("asked");
    world.after(MINUTE);
    assert_eq!(world.asked_to_delete().unwrap(), first);
    assert!(!world.row().gone);
}

/// Section 4, point 5, with the monthly cost of keeping it.
#[test]
fn a_machine_no_ticket_used_for_thirty_days_is_asked_about() {
    let world = World::new(ASLEEP, "idle", State::Stopped);
    world.store.begin_machine_run(1, START, 0.036).unwrap();
    world.look();
    world.after(30 * DAY - MINUTE);
    assert_eq!(world.asked_to_delete(), None);
    world.after(MINUTE);
    let body = world.asked_to_delete().expect("asked");
    assert!(
        body.contains("30 days") && body.contains("$20 a month"),
        "{body}"
    );
}

/// Section 4, point 4: a machine yard has no row for, and one too many.
#[test]
fn forgotten_machines_are_recorded_stopped_and_asked_about() {
    let sweep = |world: &World| {
        assert!(world.with(|pass| pass.find_forgotten("boat")).unwrap());
        world.store.live_rented_machines().unwrap()
    };
    // Its stop is on record, and the person is asked by its own name.
    let stopped_and_asked = |world: &World, row: &RentedMachine| {
        world.with(|pass| pass.look(&row.host)).unwrap();
        let ops = world.store.machine_ops(row.id).unwrap();
        let ops: Vec<_> = ops.iter().map(|op| op.operation.as_str()).collect();
        assert_eq!(ops, ["stop"], "{}", row.host);
        let id = row.service_id.as_deref().unwrap();
        assert_eq!(world.fake.read(id).unwrap().state, State::Stopping);
        let ask = world.store.open_machine_ask(KeepItem::Deletion, &row.host);
        assert!(ask.unwrap().is_some(), "{} is not asked about", row.host);
    };
    let world = World::new(ASLEEP, "idle", State::Stopped);
    // The recorded one is kept though another is older.
    let mut older = machine("a-older", State::Up);
    older.created = Some("2020-01-01T00:00:00Z".into());
    world.fake.insert_machine("yard-rented-1".into(), older);
    let rows = sweep(&world);
    let [extra] = &rows.iter().filter(|row| row.id != 1).collect::<Vec<_>>()[..] else {
        panic!("{} rows", rows.len());
    };
    assert_eq!(extra.service_id.as_deref(), Some("a-older"));
    assert_eq!(world.row().service_id.as_deref(), Some("m-rented-1"));
    stopped_and_asked(&world, extra);
    assert_eq!(world.asked_to_delete(), None, "the host's own is kept");
    assert_eq!(sweep(&world).len(), 2, "recorded twice");

    // With no live row, the older is the host's.
    let world = World::new(ASLEEP, "idle", State::Stopped);
    let mut row = world.row();
    row.gone = true;
    world.store.update_rented_machine(&row).unwrap();
    world.fake.set_state("m-rented-1", State::Up);
    sweep(&world);
    let adopted = world.store.live_rented_machine(HOST).unwrap().unwrap();
    assert_eq!(adopted.service_id.as_deref(), Some("m-rented-1"));
    stopped_and_asked(&world, &adopted);
}

/// `yard host sleep` typed while the service is asked must not be undone by
/// what the pass writes next.
#[test]
fn a_command_during_the_pass_wins() {
    let world = World::new(UP, "a ticket needs it", State::Stopped);
    let sleeps = || {
        let mut row = world.row();
        (row.wanted, row.why) = (ASLEEP.into(), "yard host sleep --now".into());
        world.store.update_rented_machine(&row).unwrap();
    };
    let asked = std::cell::Cell::new(false);
    let pass = Pass {
        store: &world.store,
        config: &world.config,
        shared: &world.shared,
        // The row is read before the service is found.
        rental: &|_| {
            if !asked.replace(true) {
                sleeps();
            }
            Some(world.fake.clone())
        },
        network: None,
        stop_jobs: &|_, _| Ok(()),
        prepare: &|_, _| Ok(()),
        now: world.now(),
    };
    assert!(matches!(pass.look(HOST), Err(PassError::Changed)));
    assert_eq!(world.wants().1, "yard host sleep --now");
    assert_eq!(world.sent("start"), 0);
}

struct NoLanes;

impl crate::service::Lanes for NoLanes {
    fn pass(
        &self,
        _: TicketId,
        _: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        unreachable!("the watcher runs no ticket")
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        unreachable!("the watcher reads no CI")
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the watcher adopts nothing")
    }
}

/// A service that hangs holds up its own machine only, and that one still
/// goes to sleep before its deadline.
#[test]
fn a_hanging_service_does_not_hold_up_another_host() {
    use crate::StoreConfig;
    let dir = crate::testing::TempDir::new("machines", "hang");
    let slow = "[rentals.slow]\nkind = \"boat\"\nkey_path = \"slow.key\"\n";
    let config = config_in(
        &dir,
        &format!(
            "{RENTAL}{slow}{}{}",
            rented_host(HOST),
            rented_host("rented-2").replace("\"boat\"", "\"slow\"")
        ),
    );
    let clock = testing::store().1;
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    store
        .create_rented_machine(&row(HOST, UP, "a ticket"))
        .unwrap();
    let mut other = row("rented-2", UP, "a ticket");
    other.service = "slow".into();
    let other = store.create_rented_machine(&other).unwrap();
    let (fast, hung) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
    fast.insert_machine(
        "yard-rented-1".into(),
        machine("m-rented-1", State::Stopped),
    );
    hung.insert_machine("yard-rented-2".into(), machine("m-rented-2", State::Up));
    let now = crate::ports::clock::Clock::now(clock.as_ref()).0;
    for fake in [&fast, &hung] {
        fake.set_time((now / 1000) as u64);
    }
    let mut watch = store.machine_watch(other).unwrap();
    watch.deadline = Some(now + 9 * MINUTE);
    store.put_machine_watch(other, &watch).unwrap();
    let (one, two) = (fast.clone(), hung.clone());
    let mut watcher = Watcher::new(
        crate::config::Live::loaded(config, toml::Table::new()),
        clock,
        Arc::new(Shared::new(1)),
        Arc::new(NoLanes),
        Box::new(move |_, name| match name {
            "slow" => Some(two.clone()),
            _ => Some(one.clone()),
        }),
        Box::new(|_| None),
    );
    watcher.limit = Duration::from_secs(1);
    let watcher = Arc::new(watcher);
    let hold = hung.hang();
    let looks = watcher.tick().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while fast.read("m-rented-1").unwrap().state != State::Starting {
        assert!(std::time::Instant::now() < deadline, "held up");
        std::thread::sleep(Duration::from_millis(5));
    }
    while !looks.iter().all(|look| look.is_finished()) {
        assert!(std::time::Instant::now() < deadline, "its own look hangs");
        std::thread::sleep(Duration::from_millis(5));
    }
    let slept = store.rented_machine(other).unwrap().unwrap();
    assert_eq!(
        (slept.wanted.as_str(), slept.why.as_str()),
        (ASLEEP, "slow gave no price in time")
    );
    drop(hold);
}

/// The watcher asks the host's own worker to settle, and sends the stop only
/// when it has answered.
#[test]
fn the_watcher_stops_a_machine_once_its_worker_says_it_is_ready() {
    use crate::StoreConfig;
    use crate::worker::protocol::{CacheCall, Message};
    use std::io::BufRead;
    let dir = crate::testing::TempDir::new("machines", "settle");
    let config = config_in(&dir, &format!("{RENTAL}{}", rented_host(HOST)));
    let clock = testing::store().1;
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let asleep = row(HOST, ASLEEP, SLEEP_WHEN_DONE);
    let id = store.create_rented_machine(&asleep).unwrap();
    let fake = Arc::new(Fake::default());
    fake.insert_machine("yard-rented-1".into(), machine("m-rented-1", State::Up));
    let mut world = World::new(ASLEEP, SLEEP_WHEN_DONE, State::Up);
    let worker = world.connect();
    let watcher = Arc::new(Watcher::new(
        crate::config::Live::loaded(config, toml::Table::new()),
        clock,
        world.shared.clone(),
        Arc::new(NoLanes),
        Box::new(move |_, _| Some(fake.clone())),
        Box::new(|_| None),
    ));
    let looks = watcher.tick().unwrap();
    let peer = world.peers.remove(0);
    peer.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(peer).read_line(&mut line).unwrap();
    let Message::Cache { id: call, call: op } = serde_json::from_str(&line).unwrap() else {
        panic!("{line}");
    };
    assert_eq!(op, CacheCall::Settle);
    let stops = || {
        let ops = store.machine_ops(id).unwrap();
        ops.iter().filter(|op| op.operation == "stop").count()
    };
    assert_eq!(stops(), 0, "stopped before the answer");
    let ok = serde_json::Value::Null;
    worker.receive(Message::Reply { id: call, ok });
    for look in looks {
        look.join().unwrap();
    }
    assert_eq!(stops(), 1);
}

/// A worker that is there and never answers holds a bounded call no longer
/// than its limit.
#[test]
fn a_bounded_call_to_a_silent_worker_ends_at_its_limit() {
    use crate::worker::protocol::{CacheCall, Message};
    let mut world = World::new(ASLEEP, SLEEP_WHEN_DONE, State::Up);
    let worker = world.connect();
    let call = CacheCall::Settle;
    let limit = Duration::from_millis(20);
    let answer = worker.call_within("cache", limit, |id| Message::Cache { id, call });
    let error = answer.unwrap_err().to_string();
    assert!(error.contains("no answer within"), "{error}");
}

/// `yard status` says why a host sleeps and which ticket wakes it, and never offers to forget it:
/// forgetting parks its tickets as lost while its disk is safe.
#[test]
fn an_asleep_host_shows_its_reason_and_is_not_forgotten() {
    use crate::StoreConfig;
    let dir = crate::testing::TempDir::new("machines", "status");
    let config = config_in(&dir, &format!("{RENTAL}{}", rented_host(HOST)));
    let clock: Arc<dyn crate::ports::clock::Clock> = testing::store().1;
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    store
        .create_rented_machine(&row(HOST, ASLEEP, "no ticket for 20 minutes"))
        .unwrap();
    let waits = testing::ticket(&store, "waits", &[]).id;
    let waking = Waiting::new(Reason::HostWaking).on(HOST).cause("starting");
    store.start_yardd_run_of("test").unwrap();
    store.yardd_ticked().unwrap();
    store.wait_set(waits, &waking).unwrap();
    let shared = Shared::new(1);
    let (json, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(text.contains("asleep: no ticket for 20 minutes"), "{text}");
    let shown = format!("{waits} waits host_waking (starting)");
    assert!(text.contains(&shown), "{text}");
    let hosts = json["hosts"].as_array().unwrap();
    let rented = hosts.iter().find(|host| host["name"] == HOST).unwrap();
    let row = serde_json::json!({"ticket": waits, "reason": "host_waking", "cause": "starting"});
    assert_eq!(rented["machine_waiting"], serde_json::json!([row]));
    let error = hosts::forget(&store, &config, &shared, HOST, "admin", 0).unwrap_err();
    assert!(error.to_string().contains("asleep"), "{error}");
}

/// A sleep asked for while a forget is under way is seen before it parks.
#[test]
fn a_host_put_to_sleep_during_a_forget_is_not_forgotten() {
    use crate::StoreConfig;
    let dir = crate::testing::TempDir::new("machines", "forget");
    let config = config_in(&dir, &format!("{RENTAL}{}", rented_host(HOST)));
    let clock = testing::store().1;
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let id = store
        .create_rented_machine(&row(HOST, UP, "a ticket needs it"))
        .unwrap();
    let ticket = testing::ticket(&store, "t", &[]).id;
    store.start_run(ticket, HOST).unwrap();
    let shared = Shared::new(1);
    let registration = shared.workers.registering(HOST);
    let held = registration.lock().unwrap();
    let forgotten = std::thread::scope(|scope| {
        let forget = scope.spawn(|| {
            let store = Store::open_configured(&config, clock.clone()).unwrap();
            hosts::forget(&store, &config, &shared, HOST, "admin", i64::MAX)
        });
        // It has read the machine as up once it waits for the registration.
        let before = std::time::Instant::now() + Duration::from_secs(20);
        while Arc::strong_count(&registration) < 3 {
            assert!(std::time::Instant::now() < before, "forget never waited");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut machine = store.rented_machine(id).unwrap().unwrap();
        machine.wanted = ASLEEP.into();
        store.update_rented_machine(&machine).unwrap();
        drop(held);
        forget.join().unwrap()
    });
    let error = forgotten.expect_err("its ticket was parked as lost");
    assert!(error.contains("asleep"), "{error}");
}
