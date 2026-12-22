//! repos.md section 6: figures measured through yardd's own paths. A build
//! run through `yard slot run` has its peak memory sampled by the guard,
//! carried by `yard slot free` to yardd, and kept with the build's row; a
//! change of a host's builds cap is kept as an event.

use super::*;

/// The slot holds of a test's yardd, kept in its store: what `yardd` does
/// with its own ledger.
struct Ledger {
    database: PathBuf,
    clock: Arc<FakeClock>,
}

impl Ledger {
    fn store(&self) -> Store {
        Store::open(&self.database, self.clock.clone()).unwrap()
    }
}

impl yard::service::gate::HoldLedger for Ledger {
    fn kept(&self, hold: &yard::store::SlotHold) -> Result<(), String> {
        self.store().keep_slot_hold(hold).map_err(|e| e.to_string())
    }

    fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String> {
        self.store()
            .claim_slot_hold(key, pid.map(i64::from))
            .map_err(|e| e.to_string())
    }

    fn dropped(&self, key: &str) {
        self.store().drop_slot_hold(key).unwrap();
    }
}

/// A command that holds about 20 MB for three seconds, so the guard's
/// once-a-second sampler reads it at least once, ends with its peak in the
/// build's row: `yard slot free` carried it.
#[test]
fn a_slot_run_commands_sampled_peak_memory_is_kept_with_its_build() {
    let world = World::with("slot-measure", |text| {
        text.replacen(
            "base_branch = \"main\"\n",
            "base_branch = \"main\"\njob_build_dir = \"worktree\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let token = claimed_lane_token(&world, a, holder, "yard_lane_slot_measure");
    let host = world.config().service.host.clone();
    world.shared.slots(&host).free_key(&job);
    world.shared.slots(&host).set_cap(1);
    world.shared.keep_holds(Arc::new(Ledger {
        database: world.config().database.clone(),
        clock: world.clock.clone(),
    }));
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || console.serve(listener));
    let lane = world
        .config()
        .worktrees
        .join("example/widgets")
        .join(a.to_string());
    std::fs::create_dir_all(&lane).unwrap();
    let init = hermetic::command("git")
        .args(["init", "-q"])
        .current_dir(&lane)
        .status()
        .unwrap();
    assert!(init.success());

    let script = "x=$(head -c 20000000 /dev/zero | tr '\\0' a); sleep 3";
    let freer_file = world.dir.join("measure-freer.pid");
    let child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("YARD_TEST_FREER_PID", &freer_file)
        .current_dir(&lane)
        .env("YARD_URL", &url)
        .env("YARD_TOKEN", &token)
        .env("YARD_JOB", &job)
        .args(["slot", "run", "--", "sh", "-c", script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut child = freer_support::GuardedChild::new(
        child,
        freer_file,
        world.config().worktrees.join(".guards"),
        &job,
    );
    // Observe while the command runs; the guard removes its file on exit.
    wait_until("the measured guard is recorded", || {
        child.observe_guard();
        world
            .config()
            .worktrees
            .join(".guards")
            .read_dir()
            .is_ok_and(|mut entries| entries.next().is_some())
    });
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}");

    let peak = || {
        let figures = world.store.repo_host_builds(&Default::default()).unwrap();
        let figure = figures.iter().find(|f| f.repo == "example/widgets")?;
        assert_eq!(figure.job_builds, 1, "{figure:?}");
        figure.peak_mem_mb
    };
    wait_until("the build's peak memory is kept", || peak().is_some());
    let peak = peak().unwrap();
    assert!(peak.high >= 15, "a command holding 20 MB measured {peak:?}");
}

/// repos.md section 6: `yard caps` is a change of the host's builds cap, and
/// is kept as one, so the slot time a week's builds held is measured against
/// the slots the host had then: two slots a day, then one for a day.
#[test]
fn a_change_of_the_builds_cap_is_kept_with_the_time_it_took_effect() {
    let world = job_world("cap-events", 4, None);
    let ask = |builds: &str| {
        let caps = [
            "caps",
            "--host",
            "lane-host",
            "--lanes",
            "4",
            "--builds",
            builds,
        ];
        world.ask(&caps)
    };
    ask("2");
    // The cap of 2 was in effect before the 7 days began.
    world.clock.advance(Duration::from_secs(8 * 86_400));
    let hold = yard::store::SlotHold {
        key: "check".to_string(),
        host: "lane-host".to_string(),
        ticket: None,
        repo: "example/widgets".to_string(),
        slot: 1,
        builds: None,
        mem_mb: 0,
        disk_gb: 0,
        until_ms: None,
        claim_by_ms: None,
        guard_pid: None,
        started_ms: None,
    };
    world.store.keep_slot_hold(&hold).unwrap();
    world.clock.advance(Duration::from_secs(86_400));
    ask("1");
    world.clock.advance(Duration::from_secs(86_400));
    world.store.drop_slot_hold("check").unwrap();

    // The cap now is not what the figure reads: the cap-2 stretch of 6 days
    // and the cap-1 day of the 7 give 13 slot days; the build held 2.
    let figures = world.store.repo_host_builds(&Default::default()).unwrap();
    let day = 86_400_000;
    assert_eq!(figures.len(), 1);
    assert_eq!(
        (figures[0].busy_ms, figures[0].open_ms),
        (2 * day, 13 * day)
    );
}
