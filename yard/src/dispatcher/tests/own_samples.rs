//! `yardd`'s samples of its own memory and CPU, and the conditions
//! `yardd:memory` and `yardd:cpu` (contracts.md, Service).

use super::super::own_samples::Usage;
use super::*;
use crate::config::RoleList;
use crate::memory::Own;
use crate::ports::clock::fake::FakeClock;
use crate::store::{Post, YarddSample};

/// What the next readings give: memory in MB, the CPU share in percent of a
/// core, and the processor time used so far.
#[derive(Default)]
struct Reads {
    memory_mb: Option<u64>,
    cpu_percent: Option<u64>,
    /// The share the process is really using, readable or not.
    busy: u64,
    used: Duration,
}

struct Rig {
    dispatcher: Dispatcher,
    clock: Arc<FakeClock>,
    store: Store,
    reads: Arc<Mutex<Reads>>,
    _dir: TempDir,
}

impl Rig {
    fn new() -> Rig {
        Rig::with(|_| {})
    }

    fn with(change: impl FnOnce(&mut Config)) -> Rig {
        let (mut config, dir) = config("own-samples");
        change(&mut config);
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let reads = Arc::new(Mutex::new(Reads {
            memory_mb: Some(40),
            cpu_percent: Some(1),
            busy: 1,
            used: Duration::ZERO,
        }));
        let dispatcher = start(config, &clock, &reads);
        Rig {
            dispatcher,
            clock,
            store,
            reads,
            _dir: dir,
        }
    }

    /// A new run of `yardd` on the same database.
    fn restart(&mut self) {
        self.clock.advance(Duration::from_secs(60));
        let config = self.dispatcher.config.clone();
        self.dispatcher = start(config, &self.clock, &self.reads);
    }

    fn set(&self, memory_mb: Option<u64>, cpu_percent: Option<u64>) {
        let mut reads = self.reads.lock().unwrap();
        reads.memory_mb = memory_mb;
        reads.cpu_percent = cpu_percent;
        reads.busy = cpu_percent.unwrap_or(reads.busy);
    }

    /// Take `n` samples, 5 minutes apart.
    fn sample(&mut self, n: usize) {
        for _ in 0..n {
            self.clock.advance(Duration::from_secs(300));
            self.dispatcher.sample_own();
        }
    }

    fn open(&self) -> Vec<String> {
        let open = self.store.open_conditions().unwrap();
        open.into_iter()
            .map(|c| c.name)
            .filter(|name| name.starts_with("yardd:"))
            .collect()
    }

    fn posts(&self, part: &str) -> Vec<Post> {
        let posts = self.store.posts_since(Timestamp(0)).unwrap();
        posts
            .into_iter()
            .filter(|p| p.sender == "yardd" && p.body.contains(part))
            .collect()
    }

    fn alerts(&self, name: &str) -> usize {
        let head = format!("Wait {name}: yardd is over");
        self.posts(&head).len()
    }

    fn samples(&self) -> Vec<YarddSample> {
        self.store.yardd_samples(Timestamp(0)).unwrap()
    }
}

fn start(config: Config, clock: &Arc<FakeClock>, reads: &Arc<Mutex<Reads>>) -> Dispatcher {
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Gap(Mutex::new(None))),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    // The processor time is the process's, so a new run starts near zero.
    reads.lock().unwrap().used = Duration::ZERO;
    let reads = reads.clone();
    dispatcher.own.read = Box::new(move || {
        let mut reads = reads.lock().unwrap();
        let spent = Duration::from_secs(3 * reads.busy);
        reads.used += spent;
        let cpu = reads.cpu_percent.map(|_| reads.used);
        Usage {
            memory: reads.memory_mb.map(|mb| Own {
                now_bytes: mb << 20,
                peak_bytes: 400 << 20,
            }),
            cpu,
        }
    });
    dispatcher
}

#[test]
fn a_sustained_breach_sends_one_alert_and_clearing_resolves_it() {
    let mut rig = Rig::new();
    rig.sample(1);
    rig.set(Some(40), Some(120));
    rig.sample(5);
    assert!(rig.open().is_empty());
    rig.sample(1);
    assert_eq!(rig.open(), ["yardd:cpu"]);
    rig.sample(10);
    assert_eq!(rig.alerts("yardd:cpu"), 1);
    let alert = rig.posts("Wait yardd:cpu:")[0].clone();
    assert_eq!(alert.kind, crate::store::PostKind::Alert);
    assert!(alert.body.contains("latest sample is 120%"), "{alert:?}");

    // At the limit counts as under it.
    rig.set(Some(40), Some(50));
    rig.sample(5);
    assert_eq!(rig.open(), ["yardd:cpu"]);
    rig.sample(1);
    assert!(rig.open().is_empty());
    assert_eq!(rig.posts("cleared after").len(), 1);
    assert_eq!(rig.alerts("yardd:memory"), 0, "the peak never alerts");
}

#[test]
fn a_brief_spike_stays_quiet() {
    let mut rig = Rig::new();
    rig.sample(14);
    for _ in 0..3 {
        rig.set(Some(200), Some(90));
        rig.sample(5);
        rig.set(Some(40), Some(1));
        rig.sample(1);
    }
    assert!(rig.open().is_empty());
    assert_eq!(rig.alerts("yardd:cpu") + rig.alerts("yardd:memory"), 0);
}

#[test]
fn a_restart_counts_anew_to_open_and_keeps_an_open_condition() {
    let mut rig = Rig::new();
    rig.set(Some(200), Some(90));
    rig.sample(6);
    // The first sample of a run has no share, and the first hour's memory is
    // not counted.
    assert_eq!(rig.samples()[0].cpu_percent, None);
    assert!(rig.open().is_empty());

    rig.restart();
    rig.sample(1);
    assert!(rig.open().is_empty(), "the old run's samples do not count");
    rig.sample(6);
    assert_eq!(rig.open(), ["yardd:cpu"]);
    // An hour after this run started: its memory samples count from here.
    rig.sample(9);
    assert_eq!(rig.open(), ["yardd:cpu"]);
    rig.sample(1);
    assert_eq!(rig.open().len(), 2);
    assert_eq!(rig.alerts("yardd:memory"), 1);

    rig.restart();
    rig.sample(3);
    assert_eq!(rig.open().len(), 2, "open conditions stay open");
    assert_eq!(rig.alerts("yardd:cpu"), 1);
    // Closing counts across runs.
    rig.set(Some(40), Some(1));
    rig.sample(3);
    rig.restart();
    rig.sample(4);
    // The new run's first hour of memory counts for nothing, closing too.
    assert_eq!(rig.open(), ["yardd:memory"]);
    rig.sample(12);
    assert_eq!(rig.open(), ["yardd:memory"]);
    rig.sample(1);
    assert!(rig.open().is_empty());
}

#[test]
fn an_unreadable_figure_neither_counts_nor_starts_the_count_again() {
    let mut rig = Rig::new();
    rig.set(Some(40), Some(90));
    // The run's first sample has no share: five are counted.
    rig.sample(6);
    rig.set(None, None);
    rig.sample(3);
    let last = *rig.samples().last().unwrap();
    assert_eq!(
        (last.now_bytes, last.peak_bytes, last.cpu_percent),
        (None, None, None)
    );
    assert!(rig.open().is_empty());
    rig.set(Some(40), Some(90));
    rig.sample(1);
    assert_eq!(rig.open(), ["yardd:cpu"]);
}

#[test]
fn a_tick_samples_every_five_minutes_and_status_shows_it() {
    let mut rig = Rig::new();
    let clock: Arc<dyn Clock> = rig.clock.clone();
    let shared = Shared::new(1);
    let status = |rig: &Rig| {
        crate::service::server::status(&rig.dispatcher.config, &clock, &shared)
            .unwrap()
            .0
    };
    rig.dispatcher.tick().unwrap();
    assert_eq!(rig.samples().len(), 1);
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // Missing accounting would leave the live memory excess unexplained.
        let allocator = rig.samples()[0]
            .allocator
            .expect("five-minute samples keep allocator accounting");
        assert!(allocator.in_use_bytes > 0);
        assert!(allocator.arenas > Some(0));

        let value = status(&rig);
        let allocator = &value["memory"]["allocator"];
        assert!(allocator["in_use_bytes"].as_u64().unwrap() > 0);
        assert!(allocator["free_bytes"].as_u64().is_some());
        assert!(allocator["arenas"].as_u64().unwrap() > 0);
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        assert_eq!(rig.samples()[0].allocator, None);
        assert!(status(&rig)["memory"]["allocator"].is_null());
    }
    assert_eq!(status(&rig)["cpu_percent"], serde_json::Value::Null);
    rig.clock.advance(Duration::from_secs(299));
    rig.dispatcher.tick().unwrap();
    assert_eq!(rig.samples().len(), 1);
    rig.clock.advance(Duration::from_secs(1));
    rig.dispatcher.tick().unwrap();
    assert_eq!(rig.samples().len(), 2);
    assert_eq!(status(&rig)["cpu_percent"], 1.0);

    // 28 days are kept.
    rig.clock.advance(Duration::from_secs(29 * 86_400));
    rig.dispatcher.sample_own();
    assert_eq!(rig.samples().len(), 1);
}

#[test]
fn a_share_just_over_the_limit_counts_as_over_it() {
    let mut rig = Rig::new();
    // 150.12 s of each 300 s: 50.04%.
    let used = Mutex::new(Duration::ZERO);
    rig.dispatcher.own.read = Box::new(move || {
        let mut used = used.lock().unwrap();
        *used += Duration::from_millis(150_120);
        Usage {
            memory: None,
            cpu: Some(*used),
        }
    });
    rig.sample(7);
    assert_eq!(rig.open(), ["yardd:cpu"]);
    rig.sample(6);
    assert_eq!(
        rig.open(),
        ["yardd:cpu"],
        "over the limit does not close it"
    );
}

#[test]
fn each_alert_goes_to_the_yardd_role_or_hosts() {
    for (yardd, to) in [(Some("flywheel"), "flywheel"), (None, "switchyard")] {
        let mut rig = Rig::with(|config| {
            config.alerts.host = RoleList::of(&["switchyard"]);
            config.alerts.yardd = yardd.map(|role| RoleList::of(&[role]));
        });
        rig.set(Some(200), Some(90));
        rig.sample(18);
        for name in ["yardd:memory", "yardd:cpu"] {
            let alerts = rig.posts(&format!("Wait {name}: yardd is over"));
            let addressees: Vec<&str> = alerts.iter().map(|p| p.addressee.as_str()).collect();
            assert_eq!(addressees, [to], "{name}");
        }
    }
}

#[test]
fn kept_work_has_its_figures_and_lists_no_quiet_step() {
    let mut rig = Rig::new();
    let memory = Arc::new(Mutex::new(40_u64));
    let shared = rig.dispatcher.shared.clone();
    let read = memory.clone();
    shared.work.read_with(move || {
        let bytes = *read.lock().unwrap() << 20;
        Some(Own {
            now_bytes: bytes,
            peak_bytes: bytes,
        })
    });
    let clock = rig.clock.clone();
    // Still running at the tick that writes it, as when yardd dies with it.
    let span = shared.work.span(&*clock, "GET /api/tickets");
    *memory.lock().unwrap() = 240;
    rig.dispatcher.tick().unwrap();
    rig.restart();
    drop(span);

    let kept = rig.store.yardd_work(Timestamp(0)).unwrap();
    let kind = &kept[0].kinds["GET /api/tickets"];
    assert_eq!(
        (kind.runs, kind.rise_bytes, kind.high_bytes),
        (1, Some(200 << 20), Some(240 << 20))
    );
    assert!(kept[0].kinds.contains_key("dispatcher tick"));
    assert!(
        !kept[0].kinds.keys().any(|name| name.starts_with("tick: ")),
        "a step that raised nothing is not listed"
    );

    // 28 days are kept.
    rig.clock.advance(Duration::from_secs(29 * 86_400));
    rig.dispatcher.tick().unwrap();
    assert_eq!(rig.store.yardd_work(Timestamp(0)).unwrap().len(), 1);
}

#[test]
fn work_under_way_when_memory_rose_is_kept_over_a_restart() {
    let mut rig = Rig::new();
    let shared = rig.dispatcher.shared.clone();
    let clock = rig.clock.clone();
    // The real reader and real memory: a large allocation, written to, so it
    // is resident. Half of it is asked for, as other tests free memory too.
    let span = shared.work.span(&*clock, "GET /api/tickets");
    let held = std::hint::black_box(vec![1_u8; 256 << 20]);
    rig.dispatcher.tick().unwrap();
    rig.restart();
    drop(held);
    drop(span);

    let kept = rig.store.yardd_work(Timestamp(0)).unwrap();
    let rise = kept[0].kinds["GET /api/tickets"].rise_bytes;
    assert!(rise >= Some(128 << 20), "{rise:?}");
}

#[test]
fn a_dispatcher_pass_is_kept_over_a_restart() {
    let mut rig = Rig::new();
    let clock: Arc<dyn Clock> = rig.clock.clone();
    let ran = crate::dispatcher::pass(
        &super::Failing,
        &rig.dispatcher.shared,
        &clock,
        &rig.dispatcher.config,
        TicketId(1),
    );
    assert!(ran.is_err(), "the lanes' own error");
    rig.dispatcher.tick().unwrap();
    rig.restart();

    let kept = rig.store.yardd_work(Timestamp(0)).unwrap();
    assert_eq!(kept[0].kinds["dispatcher pass"].runs, 1);
}

/// Prints what noting costs, over real ticks and saves
/// (`docs/research/yardd-work-t-3305.md`).
#[test]
#[ignore = "a measurement, run by hand"]
fn measure_what_noting_costs() {
    use std::sync::atomic::Ordering::Relaxed;
    let mut rig = Rig::new();
    let shared = rig.dispatcher.shared.clone();
    let cost = &shared.work.cost;
    for run in 1..=2 {
        rig.dispatcher.tick().unwrap();
        cost.nanos.store(0, Relaxed);
        cost.spans.store(0, Relaxed);
        let ticks = 500;
        let mut whole = Duration::ZERO;
        for _ in 0..ticks {
            rig.clock.advance(Duration::from_secs(1));
            let began = std::time::Instant::now();
            rig.dispatcher.tick().unwrap();
            whole += began.elapsed();
        }
        println!(
            "run {run}: tick {:?}, of it noting and save {} us over {} spans",
            whole / ticks,
            cost.nanos.load(Relaxed) / u64::from(ticks) / 1000,
            cost.spans.load(Relaxed) / u64::from(ticks)
        );
    }
    cost.nanos.store(0, Relaxed);
    let requests = 20_000;
    for _ in 0..requests {
        drop(shared.work.span(&*rig.clock, "GET /api/tickets"));
    }
    println!("per request: {} ns", cost.nanos.load(Relaxed) / requests);
}
