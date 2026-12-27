//! Test slots through the gate (ci-throughput.md section 5): a split check
//! frees its build slot when its build passes and tests in a test slot,
//! which a full pool or a guard holds; with no test slots nothing splits.

use super::*;

/// A runner that splits checks: a check launched to build alone ends its
/// build when the test says, then waits for its tests, which run until the
/// test ends them too.
#[derive(Default)]
struct Split {
    state: Mutex<Halves>,
    changed: Condvar,
}

#[derive(Default)]
struct Halves {
    /// Each start's key and whether it was launched to build alone.
    started: Vec<(String, bool)>,
    built: HashSet<String>,
    /// Each test start: the check's key, the slot and the threads.
    tests: Vec<(String, u32, Option<u32>)>,
    ended: HashSet<String>,
    /// The checks whose runner lost their token, and each token given.
    tokenless: HashSet<String>,
    given: Vec<(String, LaneToken)>,
    /// How many times a wait looked at its job's state.
    looks: usize,
}

impl Halves {
    fn build_only(&self, key: &str) -> bool {
        self.started.iter().any(|(at, alone)| at == key && *alone)
    }

    fn testing(&self, key: &str) -> bool {
        self.tests.iter().any(|(at, _, _)| at == key)
    }
}

impl Split {
    fn build_ends(&self, key: &str) {
        self.state.lock().unwrap().built.insert(key.to_string());
        self.changed.notify_all();
    }

    fn end(&self, key: &str) {
        self.state.lock().unwrap().ended.insert(key.to_string());
        self.changed.notify_all();
    }

    /// Block until `key`'s tests have started, and give their slot and
    /// threads.
    fn until_testing(&self, key: &str) -> (u32, Option<u32>) {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some((_, slot, threads)) = state.tests.iter().find(|(at, _, _)| at == key) {
                return (*slot, *threads);
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    /// Block until a wait has looked at its job's state more than `after`
    /// times, and give how many it has.
    fn until_looked_past(&self, after: usize) -> usize {
        let mut state = self.state.lock().unwrap();
        while state.looks <= after {
            state = self.changed.wait(state).unwrap();
        }
        state.looks
    }

    fn launched(&self) -> Vec<(String, bool)> {
        self.state.lock().unwrap().started.clone()
    }
}

impl JobRunner for Split {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        Held::default().pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let mut state = self.state.lock().unwrap();
        state.started.push((key.to_string(), spec.build_only));
        self.changed.notify_all();
        Ok(JobHandle(key.to_string()))
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        Ok(Some(JobHandle(key.to_string())))
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.end(key);
        Ok(())
    }
    /// A build-alone check's wait ends with its build until its tests
    /// start, then with them; any other job's with its end.
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        let key = job.0.as_str();
        let mut state = self.state.lock().unwrap();
        loop {
            state.looks += 1;
            self.changed.notify_all();
            let over = match state.build_only(key) && !state.testing(key) {
                true => state.built.contains(key) || state.ended.contains(key),
                false => state.ended.contains(key),
            };
            if over {
                return Ok(JobState::Succeeded);
            }
            // A check that wants a token ends its wait as failed.
            if state.tokenless.contains(key) {
                return Ok(JobState::Failed);
            }
            state = self.changed.wait(state).unwrap();
        }
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        Held::default().result(job)
    }
    fn splits_checks(&self) -> bool {
        true
    }
    fn awaits_test(&self, job: &JobHandle) -> bool {
        let state = self.state.lock().unwrap();
        state.build_only(&job.0)
            && state.built.contains(&job.0)
            && !state.testing(&job.0)
            && !state.ended.contains(&job.0)
    }
    fn needs_token(&self, job: &JobHandle) -> bool {
        self.state.lock().unwrap().tokenless.contains(&job.0)
    }
    fn give_token(&self, job: &JobHandle, token: LaneToken) -> Result<(), PortError> {
        let mut state = self.state.lock().unwrap();
        state.tokenless.remove(&job.0);
        state.given.push((job.0.clone(), token));
        self.changed.notify_all();
        Ok(())
    }
    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        let mut state = self.state.lock().unwrap();
        if !state.testing(&job.0) {
            state.tests.push((job.0.clone(), slot, threads));
        }
        self.changed.notify_all();
        Ok(())
    }
}

fn split_gate<'a>(jobs: &'a Split, slots: &'a BuildSlots, store: &'a Store) -> Gated<'a> {
    Gated {
        jobs,
        ..gate(&HELD, slots, store, Duration::ZERO)
    }
}

static HELD: std::sync::LazyLock<Held> = std::sync::LazyLock::new(Held::default);

fn claimed() -> Store {
    let (store, _) = store();
    let id = ticket(&store, "t", &[]).id;
    store.claim(id, HOLDER, LEASE).unwrap();
    store
}

/// With a test slot, a check builds alone and its build slot frees when
/// the build passes: another build takes it while the check's tests run in
/// the test slot, with the host's threads, and the check's wait ends with
/// its tests.
#[test]
fn a_check_s_build_slot_is_free_while_its_tests_run() {
    let jobs = Arc::new(Split::default());
    let slots = Arc::new(BuildSlots::new(1));
    slots.set_test_caps(1, Some(3));
    let waiting = {
        let (jobs, slots) = (jobs.clone(), slots.clone());
        std::thread::spawn(move || {
            let store = claimed();
            let gate = split_gate(&jobs, &slots, &store);
            let handle = gate.start("c1", &spec(JobKind::Check)).unwrap();
            gate.wait(&handle).unwrap()
        })
    };
    while jobs.launched().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(jobs.launched(), vec![("c1".to_string(), true)]);
    assert_eq!((slots.in_use(), slots.number("c1")), (1, Some(1)));
    jobs.build_ends("c1");
    assert_eq!(jobs.until_testing("c1"), (1, Some(3)));
    assert_eq!(slots.number("c1"), None, "the build slot is freed");
    assert_eq!(slots.test_number("c1"), Some(1));
    let store = claimed();
    let gate = split_gate(&jobs, &slots, &store);
    gate.start("b2", &spec(JobKind::Check))
        .expect("another build takes the freed slot at once");
    assert_eq!(slots.number("b2"), Some(1));
    assert!(!waiting.is_finished(), "the check is not over");
    jobs.end("c1");
    assert_eq!(waiting.join().unwrap(), JobState::Succeeded);
    assert_eq!(slots.test_number("c1"), None, "the test slot is freed");
}

/// A check whose runner restarted wants a new lane token before its next
/// run: the gate mints one under the live claim and waits on, with the build
/// slot held, then the test slot in its test half, and each freed once.
#[test]
fn a_check_given_a_new_token_after_a_restart_keeps_its_slot() {
    for testing in [false, true] {
        let jobs = Split::default();
        let slots = BuildSlots::new(1);
        slots.set_test_caps(u32::from(testing), None);
        let store = claimed();
        let gate = split_gate(&jobs, &slots, &store);
        let key = "t-1-check-1-1";
        let handle = gate.start(key, &spec(JobKind::Check)).unwrap();
        let bound = Duration::from_millis(50);
        if testing {
            jobs.build_ends(key);
            assert_eq!(gate.wait_for(&handle, bound).unwrap(), None);
            jobs.until_testing(key);
        }
        let held = || match testing {
            true => slots.test_number(key),
            false => slots.number(key),
        };
        assert_eq!(held(), Some(1));
        jobs.state.lock().unwrap().tokenless.insert(key.to_string());
        assert_eq!(gate.wait_for(&handle, bound).unwrap(), None);
        assert_eq!(held(), Some(1), "the slot is held over the new token");
        {
            let state = jobs.state.lock().unwrap();
            let [(given, token)] = state.given.as_slice() else {
                panic!("one token: {}", state.given.len());
            };
            assert_eq!(given, key);
            assert!(!token.0.is_empty());
        }
        jobs.end(key);
        assert_eq!(
            gate.wait_for(&handle, bound).unwrap(),
            Some(JobState::Succeeded)
        );
        assert_eq!(held(), None, "freed at its end");
    }
}

/// With the ticket's claim gone no token is minted for a check that wants
/// one: the wait fails, and the check is left for the next holder.
#[test]
fn a_check_gets_no_new_token_without_a_live_claim() {
    let jobs = Split::default();
    let slots = BuildSlots::new(1);
    let store = claimed();
    let gate = split_gate(&jobs, &slots, &store);
    let key = "t-1-check-1-1";
    let handle = gate.start(key, &spec(JobKind::Check)).unwrap();
    jobs.state.lock().unwrap().tokenless.insert(key.to_string());
    let ticket: TicketId = "t-1".parse().unwrap();
    store.release_claim(ticket, HOLDER).unwrap();
    assert!(gate.wait_for(&handle, Duration::from_millis(50)).is_err());
    let state = jobs.state.lock().unwrap();
    assert!(state.given.is_empty());
    assert!(state.tokenless.contains(key));
}

/// A guard holds a passed build's tests out of the test slot: the wait
/// ends at its bound with the build slot freed and no tests started, and
/// the next wait starts them once the host has the memory.
#[test]
fn a_guard_holds_the_test_slot_and_the_next_wait_starts_the_tests() {
    let jobs = Split::default();
    let slots = BuildSlots::new(1);
    slots.set_test_caps(1, None);
    // 8 GB plus the 3 GB floor is 11 GB; 6 GB is available.
    slots.set_gauges(Some(reading(6_000, 100)));
    let store = claimed();
    let wants = Need {
        test_mem_mb: 8_000,
        ..need("a/b", 0, 0)
    };
    let gate = Gated {
        need: &|_| wants.clone(),
        ..split_gate(&jobs, &slots, &store)
    };
    let handle = gate.start("c1", &spec(JobKind::Check)).unwrap();
    jobs.build_ends("c1");
    let bound = Duration::from_millis(50);
    assert_eq!(gate.wait_for(&handle, bound).unwrap(), None);
    assert_eq!(slots.in_use(), 0, "the build slot is freed");
    assert_eq!(
        slots.test_number("c1"),
        None,
        "the guard holds the test slot"
    );
    assert!(jobs.state.lock().unwrap().tests.is_empty());
    slots.set_gauges(Some(reading(12_000, 100)));
    assert_eq!(gate.wait_for(&handle, bound).unwrap(), None);
    assert_eq!(jobs.until_testing("c1"), (1, None));
    jobs.end("c1");
    assert_eq!(
        gate.wait_for(&handle, bound).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(slots.test_number("c1"), None);
}

/// A check stopped while its passed build waits for a test slot starts no
/// tests when the slot frees, and holds no test slot.
#[test]
fn a_stopped_check_waiting_for_a_test_slot_starts_no_tests() {
    let jobs = Arc::new(Split::default());
    let slots = Arc::new(BuildSlots::new(1));
    slots.set_test_caps(1, None);
    let hot = Gauges {
        cpu_pressure: Some(90),
        max_cpu_pressure: Some(50),
        ..reading(20_000, 100)
    };
    slots.set_gauges(Some(reading(20_000, 100)));
    let waiting = {
        let (jobs, slots) = (jobs.clone(), slots.clone());
        std::thread::spawn(move || {
            let store = claimed();
            let gate = Gated {
                need: &|_| need("a/b", 0, 0),
                ..split_gate(&jobs, &slots, &store)
            };
            let handle = gate.start("c1", &spec(JobKind::Check)).unwrap();
            gate.wait_for(&handle, Duration::from_secs(20)).unwrap()
        })
    };
    // The build starts under a cool CPU; the CPU is hot when it ends.
    while jobs.launched().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    slots.set_gauges(Some(hot));
    jobs.build_ends("c1");
    // The slots record the ticket once its take is held back by the CPU
    // guard: the check is in its wait for the test slot.
    while slots.guarded(Limit::Cpu).is_none() {
        assert!(!waiting.is_finished(), "the check ended before it waited");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(jobs.state.lock().unwrap().built.contains("c1"));
    jobs.end("c1");
    slots.set_gauges(Some(reading(20_000, 100)));
    assert_eq!(waiting.join().unwrap(), None);
    assert!(jobs.state.lock().unwrap().tests.is_empty());
    assert_eq!(slots.test_number("c1"), None, "no test slot is held");
}

/// With no test slots a check is launched whole and holds its build slot
/// to its end, as before test slots.
#[test]
fn with_no_test_slots_a_check_runs_whole_in_its_build_slot() {
    let jobs = Arc::new(Split::default());
    let slots = Arc::new(BuildSlots::new(1));
    let waiting = {
        let (jobs, slots) = (jobs.clone(), slots.clone());
        std::thread::spawn(move || {
            let store = claimed();
            let gate = split_gate(&jobs, &slots, &store);
            let handle = gate.start("c1", &spec(JobKind::Check)).unwrap();
            gate.wait(&handle).unwrap()
        })
    };
    while jobs.launched().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(jobs.launched(), vec![("c1".to_string(), false)]);
    // The waiter is in its wait; the build's end wakes it, and it looks at
    // the state again before the slot is read.
    let looked = jobs.until_looked_past(0);
    jobs.build_ends("c1");
    jobs.until_looked_past(looked);
    assert!(!waiting.is_finished());
    assert_eq!(slots.number("c1"), Some(1), "the check keeps its slot");
    jobs.end("c1");
    assert_eq!(waiting.join().unwrap(), JobState::Succeeded);
    assert_eq!(slots.in_use(), 0);
    assert!(jobs.state.lock().unwrap().tests.is_empty());
}

/// A full pool, the CPU ceiling, and the repo's `test_free_gb` each hold a
/// test slot, each with its own cause.
#[test]
fn a_full_pool_or_a_guard_holds_the_test_slot() {
    let slots = BuildSlots::new(2);
    slots.set_test_caps(1, None);
    slots.set_gauges(Some(reading(20_000, 100)));
    let none = |_: &HeldBack| {};
    let plain = need("a/b", 0, 0);
    assert_eq!(slots.take_test("t1", &plain, Duration::ZERO, &none), Ok(1));
    let full = slots.take_test("t2", &plain, Duration::ZERO, &none);
    assert_eq!(full, Err(HeldBack::TestsFull { cap: 1 }));
    assert_eq!(full.unwrap_err().cause(), "test_full");
    slots.free_test("t1");

    let hot = Gauges {
        cpu_pressure: Some(90),
        max_cpu_pressure: Some(50),
        ..reading(20_000, 100)
    };
    slots.set_gauges(Some(hot));
    let held = slots
        .take_test("t2", &plain, Duration::ZERO, &none)
        .unwrap_err();
    assert_eq!(held.cause(), "test_guard_cpu", "{held}");
    assert_eq!(
        slots.guarded(Limit::Cpu),
        Some(BTreeSet::from([TicketId(1)]))
    );

    // 30 GB plus the 20 GB floor is 50 GB; 40 GB is free.
    slots.set_gauges(Some(reading(20_000, 40)));
    let wide = Need {
        test_disk_gb: 30,
        ..need("a/b", 0, 0)
    };
    let noted = Mutex::new(Vec::new());
    let note = |why: &HeldBack| noted.lock().unwrap().push(why.cause());
    let held = slots
        .take_test("t2", &wide, Duration::ZERO, &note)
        .unwrap_err();
    assert_eq!(held.cause(), "test_disk");
    assert_eq!(*noted.lock().unwrap(), vec!["test_disk"]);
    slots.set_gauges(Some(reading(20_000, 60)));
    assert_eq!(slots.take_test("t2", &wide, Duration::ZERO, &none), Ok(1));
}

/// A test slot's promise counts against a build's memory: a build that
/// would fit alone waits while a test slot holds the memory.
#[test]
fn a_test_slot_s_memory_is_promised_against_builds() {
    let slots = BuildSlots::new(2);
    slots.set_test_caps(1, None);
    slots.set_gauges(Some(reading(12_000, 100)));
    let tests = Need {
        test_mem_mb: 6_000,
        ..need("a/b", 0, 0)
    };
    let none = |_: &HeldBack| {};
    assert_eq!(slots.take_test("t1", &tests, Duration::ZERO, &none), Ok(1));
    let held = slots
        .take("b1", Duration::ZERO, &need("a/b", 6_000, 0))
        .unwrap_err();
    assert!(matches!(held, HeldBack::Memory { .. }), "{held:?}");
    slots.free_test("t1");
    assert_eq!(
        slots.take("b1", Duration::ZERO, &need("a/b", 6_000, 0)),
        Ok(1)
    );
}

/// A ticket's build takes the slot its last build used when that one is
/// free, and the lowest free one when it is taken.
#[test]
fn a_build_prefers_its_ticket_s_last_slot() {
    let slots = BuildSlots::new(3);
    let of = |ticket: i64| Need {
        ticket: Some(TicketId(ticket)),
        ..need("a/b", 0, 0)
    };
    assert_eq!(slots.take("x", Duration::ZERO, &of(2)), Ok(1));
    assert_eq!(slots.take("y", Duration::ZERO, &of(1)), Ok(2));
    slots.free_key("x");
    slots.free_key("y");
    assert_eq!(slots.take("y2", Duration::ZERO, &of(1)), Ok(2));
    assert_eq!(slots.take("z", Duration::ZERO, &of(3)), Ok(1));
    // Ticket 1's slot is taken: it takes the lowest free.
    slots.free_key("y2");
    assert_eq!(slots.take("w", Duration::ZERO, &of(3)), Ok(2));
    assert_eq!(slots.take("y3", Duration::ZERO, &of(1)), Ok(3));
}
