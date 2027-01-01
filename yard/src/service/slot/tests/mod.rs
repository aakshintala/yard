//! Shared slot test helpers and tests of taking, freeing and clearing slots.
//! Edit when those operations or their shared test fixtures change.

mod expire;
mod restart;
mod role;

use super::*;
use crate::ports::job_runner::JobKind;
use crate::service::gate::HoldLedger;
use crate::store::SlotHold;
use crate::store::testing::TicketEvents;
use crate::store::testing::{store, ticket};
use std::sync::{Arc, Mutex};

fn config(worktrees: &Path) -> Config {
    let text = crate::config::testing::full("yard.db");
    let mut config = Config::parse(&text, &crate::testing::temp_path("slot-config")).unwrap();
    config.worktrees = worktrees.to_path_buf();
    config
}

/// A lane with a running build job; returns its ticket and the job's key.
fn lane(store: &Store, host: &str) -> (TicketId, String) {
    let id = ticket(store, "t", &[]).id;
    let run = store.start_run(id, host).unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    (id, job.key)
}

#[test]
fn a_wait_record_is_only_for_a_running_own_job() {
    let (store, _) = store();
    let (id, job) = lane(&store, "host");
    let (other, _) = lane(&store, "host");
    waited(&store, Holder::Lane(id), &job, "full").unwrap();
    assert!(waited(&store, Holder::Lane(other), &job, "full").is_err());
    assert!(waited(&store, Holder::Lane(id), "missing", "full").is_err());
    let command = SlotCommand::Waited {
        job: job.clone(),
        cause: "full".into(),
    };
    assert!(own_job("reviewer", Some(&job), &command).is_ok());
    assert!(own_job("reviewer", Some("other"), &command).is_err());
}

/// Registers a worker connection for `host`, as its register leaves one.
fn connect(shared: &Shared, host: &str) -> std::net::TcpStream {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = listener.accept().unwrap().0;
    let connection = Arc::new(crate::ports::job_runner::remote::Connection::new(
        host, stream,
    ));
    assert!(shared.workers.insert(connection));
    peer
}

fn never() -> impl FnMut() -> bool {
    || false
}

/// A ledger that keeps its rows in memory.
#[derive(Default)]
struct Kept(
    Mutex<Vec<SlotHold>>,
    std::sync::atomic::AtomicBool,
    std::sync::atomic::AtomicBool,
    Mutex<Vec<String>>,
    // Whether expiry cannot be recorded, and whether a guard (copying
    // files back) is still running though its command is gone.
    std::sync::atomic::AtomicBool,
    std::sync::atomic::AtomicBool,
    // The holds a sweep asked their worker about.
    Mutex<Vec<String>>,
    // The keys of the jobs the store has as ended.
    Mutex<Vec<String>>,
);

impl Kept {
    /// Make recording an expiry fail: the hold stays.
    fn refuse_expiry(&self, refuse: bool) {
        self.4.store(refuse, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make a guard run on after its command's group is gone.
    fn copying_back(&self, copying: bool) {
        self.5.store(copying, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make the host one yardd does not run, as a worker is.
    fn remote(&self) {
        self.2.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make every write fail, as a full disk does.
    fn refuse(&self, refuse: bool) {
        self.1.store(refuse, std::sync::atomic::Ordering::SeqCst);
    }

    fn refusing(&self) -> Result<(), String> {
        match self.1.load(std::sync::atomic::Ordering::SeqCst) {
            true => Err("database or disk is full".to_string()),
            false => Ok(()),
        }
    }
}

impl HoldLedger for Kept {
    fn kept(&self, hold: &SlotHold) -> Result<(), String> {
        self.refusing()?;
        self.0.lock().unwrap().push(hold.clone());
        Ok(())
    }
    fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String> {
        self.refusing()?;
        for hold in self
            .0
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|hold| hold.key == key)
        {
            hold.claim_by_ms = None;
            hold.guard_pid = pid.map(i64::from);
        }
        Ok(())
    }
    fn dropped(&self, key: &str) {
        self.0.lock().unwrap().retain(|hold| hold.key != key);
    }
    fn holds(&self, host: &str) -> Vec<SlotHold> {
        let kept = self.0.lock().unwrap();
        kept.iter()
            .filter(|hold| hold.host == host)
            .cloned()
            .collect()
    }
    fn expired(&self, hold: &SlotHold) -> bool {
        if self.4.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        self.3.lock().unwrap().push(hold.key.clone());
        self.dropped(&hold.key);
        true
    }
    fn runs(&self, hold: &SlotHold) -> bool {
        self.5.load(std::sync::atomic::Ordering::SeqCst) || guard_alive(hold)
    }
    fn runs_here(&self, _host: &str) -> bool {
        !self.2.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn check_on_worker(&self, hold: &SlotHold) {
        self.6.lock().unwrap().push(hold.key.clone());
    }
    fn ended(&self, keys: &[String]) -> Vec<String> {
        let ended = self.7.lock().unwrap();
        keys.iter()
            .filter(|key| ended.contains(key))
            .cloned()
            .collect()
    }
}

#[test]
fn a_lost_check_without_a_waiting_pass_releases_its_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let host = config.service.host.clone();
    let id = ticket(&store, "t", &[]).id;
    let run = store.start_run(id, &host).unwrap();
    let job = store.new_job(run, id, JobKind::Check).unwrap();
    let shared = Shared::new(1);
    let ledger = Arc::new(Kept::default());
    shared.keep_holds(ledger.clone());
    let slots = shared.slots(&host);
    let need = Need::default();
    assert_eq!(slots.take(&job.key, Duration::ZERO, &need), Ok(1));
    assert_eq!(ledger.0.lock().unwrap().len(), 1);
    crate::cli::stop_jobs(
        &store,
        id,
        &Some("owner".into()),
        "stop the check",
        crate::cli::UntilArg::default(),
        None,
        &|_| Ok(crate::cli::JobStop::Gone("host has no such job".into())),
    )
    .unwrap();
    assert!(store.unfinished_jobs(id).unwrap().is_empty());
    // The ledger answers what the store does, as yardd's own reads it.
    let ended = store.ended_jobs(std::slice::from_ref(&job.key)).unwrap();
    *ledger.7.lock().unwrap() = ended.into_iter().map(|(key, _)| key).collect();
    slots.sweep_holds_now();
    assert_eq!(slots.take("next-check", Duration::ZERO, &need), Ok(1));
    assert!(
        ledger
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|hold| hold.key != job.key)
    );
}

/// A reviewer job's token takes, claims and frees a slot for the job it
/// was minted for, and for no other (pipeline.md, section 2).
#[test]
fn a_reviewer_job_s_token_runs_builds_for_its_own_job_only() {
    let name = "reviewer:t-530";
    let own = Some("t-530-verify-1");
    let take = |job: &str| SlotCommand::Take {
        job: job.to_string(),
        wait_ms: None,
        run: None,
    };
    let free = |key: &str| SlotCommand::Free {
        key: key.to_string(),
        peak_mem_mb: None,
    };
    let claim = |key: &str| SlotCommand::Claim {
        key: key.to_string(),
        pid: None,
    };
    let mine = format!("t-530-verify-1{MARK}1-1");
    let theirs = format!("t-530-build-1{MARK}1-1");
    assert!(own_job(name, own, &take("t-530-verify-1")).is_ok());
    assert!(own_job(name, own, &claim(&mine)).is_ok());
    assert!(own_job(name, own, &free(&mine)).is_ok());
    assert!(own_job(name, own, &take("t-530-build-1")).is_err());
    assert!(own_job(name, own, &claim(&theirs)).is_err());
    assert!(own_job(name, own, &free(&theirs)).is_err());
    assert!(own_job(name, own, &free("no-mark")).is_err());
    // A token that names no job takes nothing.
    assert!(own_job(name, None, &take("t-530-verify-1")).is_err());
    // By the caller's token: a lane for any job of its own (yardd checks
    // the job is the lane's), a reviewer for its token's job only.
    let scope = serde_json::json!({ "job": "t-530-verify-1" });
    let lane = caller("lane:t-530", None, &take("t-530-build-1"));
    assert_eq!(lane.unwrap(), Holder::Lane(TicketId(530)));
    let verify = caller(name, Some(&scope), &take("t-530-verify-1"));
    assert_eq!(verify.unwrap(), Holder::Lane(TicketId(530)));
    assert!(caller(name, Some(&scope), &take("t-530-build-1")).is_err());
    assert!(caller(name, None, &take("t-530-verify-1")).is_err());
    assert!(caller("worker:box", None, &take("t-530-build-1")).is_err());
}

/// A verify sent to the review worker takes its build slot there, where
/// it runs, and frees it there.
#[test]
fn a_job_sent_to_the_review_worker_takes_its_slot_there() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let id = ticket(&store, "t", &[]).id;
    let run = store.start_run(id, &host).unwrap();
    let job = store.new_job(run, id, JobKind::Verify).unwrap().key;
    store
        .order_review(&job, &crate::types::CommitSha("a".repeat(40)))
        .unwrap();
    let review = crate::store::REVIEW_WORKER;
    shared.slots(review).set_cap(1);
    let _peer = connect(&shared, review);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = taken.value["key"].as_str().unwrap().to_string();
    assert!(taken.text.ends_with(review), "{}", taken.text);
    assert_eq!(store.effective_build_cap(review).unwrap(), Some(1));
    assert_eq!(shared.slots(review).in_use(), 1);
    assert_eq!(shared.slots(&host).in_use(), 0);
    free(&config, &store, &shared, id, &key, None).unwrap();
    assert_eq!(shared.slots(review).in_use(), 0);
}

#[test]
fn a_job_without_an_admitted_pass_takes_its_recorded_hosts_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = "box";
    assert_ne!(config.service.host, host);
    let (id, job) = lane(&store, host);
    let row = store
        .jobs(id)
        .unwrap()
        .into_iter()
        .find(|row| row.key == job)
        .unwrap();
    store.set_job_host(row.id, host).unwrap();
    shared.slots(host).set_cap(1);
    shared.slots(&config.service.host).set_cap(1);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(shared.slots(host).in_use(), 1, "{}", taken.text);
    assert_eq!(shared.slots(&config.service.host).in_use(), 0);
    let key = taken.value["key"].as_str().unwrap();
    free(&config, &store, &shared, id, key, None).unwrap();
    assert_eq!(shared.slots(host).in_use(), 0);
}

#[test]
fn a_slot_run_waits_while_every_slot_is_held_and_takes_one_when_it_frees() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let (id, job) = lane(&store, &host);
    let first = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(first.value["slot"], 1);
    let key = first.value["key"].as_str().unwrap().to_string();
    // Every slot is held: the second is told to wait, and holds none.
    let held = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::from_millis(50),
        &mut never(),
    )
    .unwrap();
    assert_eq!(held.value["held"], "full");
    assert_eq!(shared.slots(&host).in_use(), 1);
    // A wait that the free ends takes the slot. The free comes only once
    // the take is queued.
    let waited = std::thread::scope(|scope| {
        scope.spawn(|| {
            shared.slots(&host).until_queued(1);
            shared.slots(&host).free_key(&key);
        });
        take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_secs(30),
            &mut never(),
        )
        .unwrap()
    });
    assert_eq!(waited.value["slot"], 1);
}

#[test]
fn a_disconnected_retry_does_not_free_a_claimed_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let (id, job) = lane(&store, &config.service.host);
    let first = take_run(
        &config,
        &store,
        &shared,
        id,
        &job,
        Some("1-1"),
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = first.value["key"].as_str().unwrap();
    claim(&config, &store, &shared, id, key, None).unwrap();
    let gone = take_run(
        &config,
        &store,
        &shared,
        id,
        &job,
        Some("1-1"),
        Duration::ZERO,
        &mut || true,
    )
    .unwrap();
    assert_eq!(gone.value["held"], "gone");
    let other = take_run(
        &config,
        &store,
        &shared,
        id,
        &job,
        Some("1-2"),
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(other.value["held"], "full");
    free(&config, &store, &shared, id, key, None).unwrap();
}

/// Every ask of one `yard slot run` uses one key, so it keeps one place
/// in the order (t-1509); a name that is not digits and dashes is named
/// by yardd.
#[test]
fn all_asks_of_one_run_use_one_key() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(4);
    let (id, job) = lane(&store, &config.service.host);
    let ask = |run: &str| {
        take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some(run),
            Duration::ZERO,
            &mut never(),
        )
        .unwrap()
    };
    let first = ask("17-4");
    assert_eq!(first.value["key"], format!("{job}{MARK}17-4"));
    assert_eq!(ask("17-4").value["slot"], first.value["slot"]);
    assert_ne!(ask("a b").value["key"], format!("{job}{MARK}a b"));
}

/// A run can end at its cap on an ask of the full length whose answer
/// was delivered, and say nothing: a rerun at once has its job's place.
#[test]
fn a_rerun_at_once_after_a_full_length_last_ask_keeps_the_jobs_place() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let (id, job) = lane(&store, &config.service.host);
    let slots = shared.slots(&config.service.host);
    slots.reserve("x", None);
    let ask = |run: &str, bound: Duration, gone: &mut dyn FnMut() -> bool| {
        take_run(&config, &store, &shared, id, &job, Some(run), bound, gone)
            .unwrap()
            .value
    };
    // One yes ends the wait where its bound would, without the 30 s; the
    // caller is there for the answer.
    let mut ends = [true].into_iter();
    let last = ask("1-1", TAKE_WAIT, &mut || ends.next().unwrap_or(false));
    assert_eq!(last["held"], "full");
    let check = Need {
        retry_secs: 60,
        ..Need::default()
    };
    assert!(slots.take("check", Duration::ZERO, &check).is_err());
    slots.free_key("x");
    let again = ask("2-1", Duration::ZERO, &mut never());
    assert_eq!(again["slot"], 1, "{again}");
}

#[test]
fn a_helper_on_another_machine_uses_that_machines_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = crate::store::testing::as_running_activation(store().0, "coordinator");
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    shared.slots("second").set_cap(1);
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", "second")
        .unwrap();
    let holder = Holder::Helper(helper.key.clone());

    let taken = take(
        &config,
        &store,
        &shared,
        holder,
        &helper.key,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();

    assert_eq!(taken.value["slot"], 1, "{}", taken.value);
    assert_eq!(shared.slots("second").in_use(), 1);
    assert_eq!(shared.slots(&host).in_use(), 0);
}

/// role-machines.md section 8: a placed role's session builds with its
/// execution machine's slots, never yardd's.
#[test]
fn a_placed_roles_session_takes_waits_for_and_frees_its_own_machines_slot() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let yardd = config.service.host.clone();
    shared.slots(&yardd).set_cap(1);
    shared.slots("second").set_cap(0);
    let job = "t-0-activation-0-1".to_string();
    let scope = serde_json::json!({ "job": job, "relay": {
        "role": "coordinator", "activation": 1, "key": job, "host": "second",
        "generation": 1, "uid": 12001, "account": "yard-role", "runner": "r.sock",
        "mapping_revision": "m",
    }});
    let take_of = |job: &str| SlotCommand::Take {
        job: job.to_string(),
        wait_ms: None,
        run: None,
    };
    assert!(caller("role:coordinator", Some(&scope), &take_of("t-1-build-1")).is_err());
    assert!(caller("role:surveyor", Some(&scope), &take_of(&job)).is_err());
    let holder = caller("role:coordinator", Some(&scope), &take_of(&job)).unwrap();
    let ask = || {
        take(
            &config,
            &store,
            &shared,
            holder.clone(),
            &job,
            Duration::ZERO,
            &mut never(),
        )
        .unwrap()
        .value
    };

    // No capacity there: it waits, though yardd has a free slot.
    assert!(ask()["held"].is_string());
    assert_eq!(shared.slots(&yardd).in_use(), 0);

    shared.slots("second").set_cap(1);
    let taken = ask();
    assert_eq!(taken["slot"], 1, "{taken}");
    assert_eq!(taken["job_build_dir"], "worktree");
    assert_eq!(shared.slots("second").in_use(), 1);
    assert_eq!(shared.slots(&yardd).in_use(), 0);
    assert!(ask()["held"].is_string());

    let key = taken["key"].as_str().unwrap();
    let other = Holder::Role {
        key: "t-0-activation-0-2".to_string(),
        host: "second".to_string(),
    };
    assert!(free(&config, &store, &shared, other, key, None).is_err());
    claim(&config, &store, &shared, holder.clone(), key, None).unwrap();
    free(&config, &store, &shared, holder.clone(), key, None).unwrap();
    assert_eq!(shared.slots("second").in_use(), 0);
}

/// A live placed role must keep its hold when the worker cannot see its guard.
#[test]
fn placed_role_live_guard_survives_worker_listing() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, clock) = store();
    let shared = Shared::new(1);
    let host = "second";
    shared.slots(host).set_cap(1);
    let job = "t-0-activation-0-1";
    let holder = Holder::Role {
        key: job.to_string(),
        host: host.to_string(),
    };
    let taken = take(
        &config,
        &store,
        &shared,
        holder.clone(),
        job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap()
    .value;
    let key = taken["key"].as_str().unwrap();
    claim(
        &config,
        &store,
        &shared,
        holder,
        key,
        Some(std::process::id()),
    )
    .unwrap();
    store
        .keep_slot_hold(&crate::store::SlotHold {
            key: key.to_string(),
            host: host.to_string(),
            ticket: None,
            repo: String::new(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: Some(i64::MAX),
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    store
        .claim_slot_hold(key, Some(i64::from(std::process::id())))
        .unwrap();
    clock.advance(Duration::from_secs(10));
    let listed = store.now().0;
    super::super::dead_holds::drop_dead_holds(&store, &shared, &config, host, &[], (&[], listed))
        .unwrap();
    assert_eq!(
        shared.slots(host).number(key),
        Some(1),
        "a live role guard lost its slot"
    );
}

/// The reproduction of t-1224: `yard slot run -- true` from a helper
/// job an activation started with `yard job run --slot`. Its token
/// takes a slot for its own job on the host it was placed on, waits
/// while every slot there is held, and frees it; it takes none for
/// another job, for a helper started without `--slot`, or once it ended
/// (harness.md section 1).
#[test]
fn a_slot_helper_takes_waits_for_and_frees_a_slot_for_its_own_job_only() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = crate::store::testing::as_running_activation(store().0, "coordinator");
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", &host)
        .unwrap();
    let plain = store.new_helper("model-a").unwrap();
    let name = format!("helper:{}", helper.key);
    let scope = serde_json::json!({ "job": helper.key });
    let take_of = |job: &str| SlotCommand::Take {
        job: job.to_string(),
        wait_ms: None,
        run: None,
    };
    // By its token: its own job only, and only with the token's scope.
    let holder = caller(&name, Some(&scope), &take_of(&helper.key)).unwrap();
    assert_eq!(holder, Holder::Helper(helper.key.clone()));
    assert!(caller(&name, Some(&scope), &take_of(&plain.key)).is_err());
    assert!(caller(&name, None, &take_of(&helper.key)).is_err());
    // A local role's token is bound to no route and takes none.
    assert!(caller("role:coordinator", None, &take_of(&helper.key)).is_err());
    let theirs = serde_json::json!({ "job": plain.key });
    assert!(caller(&name, Some(&theirs), &take_of(&plain.key)).is_err());
    let zero = Duration::ZERO;
    // A helper without --slot takes no slot, nor one for another key.
    let plain_holder = Holder::Helper(plain.key.clone());
    assert!(
        take(
            &config,
            &store,
            &shared,
            plain_holder,
            &plain.key,
            zero,
            &mut never()
        )
        .is_err()
    );
    assert!(
        take(
            &config,
            &store,
            &shared,
            holder.clone(),
            &plain.key,
            zero,
            &mut never()
        )
        .is_err()
    );
    assert_eq!(shared.slots(&host).in_use(), 0);
    // Every slot is held by a lane: the helper waits and holds none.
    let (id, job) = lane(&store, &host);
    let first = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let lane_key = first.value["key"].as_str().unwrap().to_string();
    let held = take(
        &config,
        &store,
        &shared,
        holder.clone(),
        &helper.key,
        Duration::from_millis(50),
        &mut never(),
    )
    .unwrap();
    assert_eq!(held.value["held"], "full");
    assert_eq!(shared.slots(&host).in_use(), 1);
    // When the lane's frees, the waiting helper takes it.
    let waited = std::thread::scope(|scope| {
        scope.spawn(|| {
            shared.slots(&host).until_queued(1);
            shared.slots(&host).free_key(&lane_key);
        });
        take(
            &config,
            &store,
            &shared,
            holder.clone(),
            &helper.key,
            Duration::from_secs(30),
            &mut never(),
        )
        .unwrap()
    });
    assert_eq!(waited.value["slot"], 1);
    let key = waited.value["key"].as_str().unwrap().to_string();
    assert!(key.starts_with(&format!("{}{MARK}", helper.key)), "{key}");
    // Another helper frees it not; its own does.
    let plain_holder = Holder::Helper(plain.key.clone());
    assert!(free(&config, &store, &shared, plain_holder, &key, None).is_err());
    assert_eq!(shared.slots(&host).in_use(), 1);
    free(&config, &store, &shared, holder.clone(), &key, None).unwrap();
    assert_eq!(shared.slots(&host).in_use(), 0);
    // Once it ended it takes none.
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            (None, &crate::ports::job_runner::Usage::default()),
            None,
        )
        .unwrap();
    assert!(
        take(
            &config,
            &store,
            &shared,
            holder,
            &helper.key,
            zero,
            &mut never()
        )
        .is_err()
    );
    assert_eq!(shared.slots(&host).in_use(), 0);
}

#[test]
fn a_lane_takes_and_frees_slots_for_its_own_running_job_only() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let (other, other_job) = lane(&store, &host);
    let zero = Duration::ZERO;
    assert!(take(&config, &store, &shared, id, &other_job, zero, &mut never()).is_err());
    let taken = take(
        &config,
        &store,
        &shared,
        other,
        &other_job,
        zero,
        &mut never(),
    )
    .unwrap();
    let key = taken.value["key"].as_str().unwrap();
    assert!(free(&config, &store, &shared, id, key, None).is_err());
    assert!(free(&config, &store, &shared, id, &job, None).is_err());
    assert_eq!(shared.slots(&host).in_use(), 1);
}

#[test]
fn a_take_whose_caller_left_while_it_waited_takes_no_slot_when_one_frees() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(1);
    let (id, job) = lane(&store, &host);
    let first = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = first.value["key"].as_str().unwrap().to_string();
    let gone = std::sync::atomic::AtomicBool::new(false);
    let abandoned = std::thread::scope(|scope| {
        scope.spawn(|| {
            shared.slots(&host).until_queued(1);
            // The caller leaves, and the slot frees: the abandoned take
            // must not be the one to take it.
            gone.store(true, std::sync::atomic::Ordering::SeqCst);
            shared.slots(&host).free_key(&key);
        });
        take(
            &config,
            &store,
            &shared,
            id,
            &job,
            Duration::from_secs(30),
            &mut || gone.load(std::sync::atomic::Ordering::SeqCst),
        )
        .unwrap()
    });
    assert_eq!(abandoned.value["held"].as_str().map(|_| ()), Some(()));
    assert_eq!(shared.slots(&host).in_use(), 0, "{abandoned:?}");
}

#[test]
fn a_slot_taken_for_a_caller_that_left_before_the_answer_is_given_back() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let answered = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut || true,
    )
    .unwrap();
    assert_eq!(answered.value["held"], "gone");
    assert_eq!(shared.slots(&host).in_use(), 0);
}

#[test]
fn a_slot_no_guard_claimed_is_given_back_and_a_claimed_one_is_kept() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    shared.slots(&host).set_cap(2);
    let (id, job) = lane(&store, &host);
    let zero = Duration::ZERO;
    let kept = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let lost = take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let kept = kept.value["key"].as_str().unwrap().to_string();
    let lost = lost.value["key"].as_str().unwrap().to_string();
    claim(&config, &store, &shared, id, &kept, None).unwrap();
    // Both claims fall due: the unclaimed slot goes, the claimed stays.
    shared.slots(&host).lend(&lost, Duration::ZERO);
    let refused = claim(&config, &store, &shared, id, &lost, None).unwrap_err();
    assert!(refused.to_string().contains("given back"), "{refused}");
    assert_eq!(shared.slots(&host).in_use(), 1);
    assert!(shared.slots(&host).number(&kept).is_some());
    // Freeing what is already free is not an error: a guard's retry
    // after its first free went through must end.
    free(&config, &store, &shared, id, &kept, None).unwrap();
    free(&config, &store, &shared, id, &kept, None).unwrap();
    assert_eq!(shared.slots(&host).in_use(), 0);
}

/// t-1350: `yard slot run` takes again when a take's answer is lost. The
/// slot that answer granted is claimed by no guard, so it is held no
/// longer than its claim deadline.
#[test]
fn a_slot_granted_in_a_lost_answer_goes_to_the_next_take_past_its_claim_deadline() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let zero = Duration::ZERO;
    let again = || take(&config, &store, &shared, id, &job, zero, &mut never()).unwrap();
    let lost = again();
    let lost = lost.value["key"].as_str().unwrap();
    assert!(again().value["held"].is_string(), "held until the deadline");
    // The claim deadline falls due.
    shared.slots(&host).lend(lost, Duration::ZERO);
    let next = again();
    assert!(next.value["key"].is_string(), "{:?}", next.value);
    assert_eq!(shared.slots(&host).in_use(), 1);
}

#[test]
fn a_hold_is_kept_as_taken_and_dropped_as_freed() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(2);
    let ledger = Arc::new(Kept::default());
    shared.keep_holds(ledger.clone());
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = taken.value["key"].as_str().unwrap().to_string();
    {
        let kept = ledger.0.lock().unwrap();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!((kept[0].key.as_str(), kept[0].slot), (key.as_str(), 1));
        assert_eq!(kept[0].host, host);
        assert!(kept[0].until_ms.is_some());
        // Kept with the deadline for its guard's claim.
        assert!(kept[0].claim_by_ms.is_some());
    }
    // A claim that cannot be kept leaves the slot unclaimed.
    ledger.refuse(true);
    let refused = claim(&config, &store, &shared, id, &key, Some(7)).unwrap_err();
    assert!(refused.to_string().contains("disk is full"), "{refused}");
    assert!(shared.slots(&host).is_unclaimed(&key));
    ledger.refuse(false);
    claim(&config, &store, &shared, id, &key, Some(7)).unwrap();
    {
        let kept = ledger.0.lock().unwrap();
        assert_eq!((kept[0].claim_by_ms, kept[0].guard_pid), (None, Some(7)));
    }
    // The guard names the command's group once it runs: kept over its own.
    claim(&config, &store, &shared, id, &key, Some(9)).unwrap();
    assert_eq!(ledger.0.lock().unwrap()[0].guard_pid, Some(9));
    free(&config, &store, &shared, id, &key, None).unwrap();
    assert!(ledger.0.lock().unwrap().is_empty());
}

/// The peak memory a guard reports when it frees its slot lands on the
/// build that hold began (repos.md section 6), and the build counts as a
/// job build because the guard claimed it.
#[test]
fn a_free_with_a_peak_records_it_on_the_build_of_the_hold() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(1);
    let ledger = Arc::new(Kept::default());
    shared.keep_holds(ledger.clone());
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let key = taken.value["key"].as_str().unwrap().to_string();
    let hold = ledger.0.lock().unwrap()[0].clone();
    store.keep_slot_hold(&hold).unwrap();
    claim(&config, &store, &shared, id, &key, Some(7)).unwrap();
    // The ledger the daemon keeps writes this claim to the store.
    store.claim_slot_hold(&key, Some(7)).unwrap();
    free(&config, &store, &shared, id, &key, Some(3072)).unwrap();
    store.drop_slot_hold(&key).unwrap();

    let figures = store.repo_host_builds(&Default::default()).unwrap();
    assert_eq!(figures.len(), 1);
    assert_eq!(figures[0].job_builds, 1);
    assert_eq!(
        figures[0].peak_mem_mb,
        Some(crate::store::Pair {
            mid: 3072,
            high: 3072
        })
    );
}

#[test]
fn a_take_whose_hold_cannot_be_kept_gives_no_slot_until_it_can() {
    let config = config(Path::new("/tmp/yard-none"));
    let (store, _) = store();
    let shared = Shared::new(2);
    let ledger = Arc::new(Kept::default());
    shared.keep_holds(ledger.clone());
    let host = config.service.host.clone();
    let (id, job) = lane(&store, &host);
    ledger.refuse(true);
    let held = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(held.value["held"], "unkept");
    assert_eq!(shared.slots(&host).in_use(), 0);
    ledger.refuse(false);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    assert_eq!(taken.value["slot"], 1);
}

/// A held build ask must not slow down as unrelated open work accumulates.
#[test]
fn a_held_build_ask_ignores_unrelated_open_tickets() {
    fn measure(unrelated: usize) -> crate::store::testing::Taken {
        let config = config(Path::new("/tmp/yard-none"));
        let (mut store, _) = store();
        let shared = Shared::new(1);
        let (id, job) = lane(&store, &config.service.host);
        for n in 0..unrelated {
            ticket(&store, &format!("unrelated {n}"), &[]);
        }
        shared.slots(&config.service.host).reserve("occupied", None);
        let counted = crate::store::testing::count_operation(&mut store);
        let answer = take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some("1-1"),
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(answer.value["held"], "full");
        counted.taken()
    }
    let small = measure(20);
    let large = measure(200);
    assert_eq!(small.selects, large.selects, "{small:?} vs {large:?}");
    assert!(large.steps * 5 <= small.steps * 6, "{small:?} vs {large:?}");
}

/// Ended jobs of the same ticket must not slow a held build ask either.
#[test]
fn a_held_build_ask_ignores_ended_jobs() {
    fn measure(ended: usize) -> crate::store::testing::Taken {
        let config = config(Path::new("/tmp/yard-none"));
        let (mut store, _) = store();
        let shared = Shared::new(1);
        let (id, job) = lane(&store, &config.service.host);
        let run = store.start_run(id, &config.service.host).unwrap();
        for _ in 0..ended {
            let old = store.new_job(run, id, JobKind::Check).unwrap();
            store
                .finish_job(
                    old.id,
                    crate::ports::job_runner::JobState::Succeeded,
                    "",
                    None,
                )
                .unwrap();
        }
        shared.slots(&config.service.host).reserve("occupied", None);
        let counted = crate::store::testing::count_operation(&mut store);
        let answer = take_run(
            &config,
            &store,
            &shared,
            id,
            &job,
            Some("1-1"),
            Duration::ZERO,
            &mut never(),
        )
        .unwrap();
        assert_eq!(answer.value["held"], "full");
        counted.taken()
    }
    let small = measure(20);
    let large = measure(200);
    assert_eq!(small.selects, large.selects, "{small:?} vs {large:?}");
    assert!(large.steps * 5 <= small.steps * 6, "{small:?} vs {large:?}");
}

#[test]
fn cache_clear_is_refused_while_a_build_of_the_repo_runs_and_removes_the_cache_after() {
    let root = crate::testing::TempDir::new("slot", "cache-clear");
    let config = config(&root);
    let (store, _) = store();
    let shared = Shared::new(1);
    let host = config.service.host.clone();
    let repo = "example/widgets";
    let cache = slots::cache_of(&root, Path::new(repo));
    std::fs::create_dir_all(cache.join("slot-1/target")).unwrap();
    let (id, job) = lane(&store, &host);
    let taken = take(
        &config,
        &store,
        &shared,
        id,
        &job,
        Duration::ZERO,
        &mut never(),
    )
    .unwrap();
    let refused = clear_cache(&config, &shared, repo, None).unwrap_err();
    assert!(refused.to_string().contains("hold a slot"), "{refused}");
    assert!(cache.exists());
    free(
        &config,
        &store,
        &shared,
        id,
        taken.value["key"].as_str().unwrap(),
        None,
    )
    .unwrap();
    clear_cache(&config, &shared, repo, None).unwrap();
    assert!(!cache.exists());
}
