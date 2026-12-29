//! The restart suite (t-934): a real `yardd` and real `yard slot run`
//! guards, killed with SIGKILL in the middle of work and started again on
//! the same root, and the end state checked against what the docs say must
//! hold across a restart (worker.md section 5, repos.md section 3).
//!
//! Each case puts the system in one state, kills, restarts and asserts. A
//! case for a bug not yet fixed is marked `#[should_panic]` with the
//! ticket that fixes it: it fails on main, and the fix's PR drops the mark.
//!
//! The cases with a worker (`worker_cases.rs`) run real processes: a `yardd`,
//! a `yard runner`, a `yard worker` and a `yard supervise` job, each killed with
//! SIGKILL and started again, up to the point where the restarted yardd has the
//! job's state settled (t-980, D-980-2).
//!
//! The cases that need a pass run real processes too (t-988): `pass.rs`
//! starts the fake GitHub server of `github.rs` (and `github/`) on a free
//! port, writes throwaway App keys and a repo config pointing yardd at it,
//! and a stand-in model ends each job with `yard job end`. One ticket runs
//! from pick to merge; a question pass, check or fix held while yardd, the
//! worker or both die, a ticket between pass steps and a park being written
//! when yardd dies (`passes.rs`); and a build that ends `done`, `stopped` or
//! `lost`, with or without files, while yardd or the worker is down
//! (`pass_ends.rs`). Each must merge or park with its reason, with no job
//! left running, lost without a rerun, or run twice. The in-process restart
//! cases left in `src/worker/tests/restarts.rs` test what needs no pass.
//!
//! `deploy.rs` starts a yardd in the middle of a deploy, on the same kit: it
//! must start no work and write nothing to GitHub until the updater's result
//! confirms the deploy (worker.md section 9a, t-1387). `deploy_ends.rs` ends a
//! job in that time, and then keeps the build or restores the store (t-1389);
//! in two cases a stand-in yardd refuses the job's end until then (t-2411).
//!
//! `signed_answer.rs` uses the same kit for a start-to-finish test with no
//! restart: a parked question waits for the owner's signed answer (t-2594).
//! `app_rig.rs` serves one ticket on the same kit to the app's journey test.
//!
//! `rollback.rs` uses it too, for a deploy and a rollback the real update
//! helper carries out on a stand-in host (`host.py`, Linux only, t-2596).
//!
//! Edit it for: a case for a state a restart must survive.

#[path = "restarts/app_rig.rs"]
mod app_rig;
#[path = "restarts/backup_restore.rs"]
mod backup_restore;
#[path = "restarts/deploy.rs"]
mod deploy;
#[path = "restarts/deploy_ends.rs"]
mod deploy_ends;
use crate::freer_support;
#[path = "restarts/github.rs"]
mod github;
#[path = "restarts/harness.rs"]
pub(crate) mod harness;
use crate::hermetic;
#[path = "restarts/job_refused.rs"]
mod job_refused;
#[path = "restarts/journeys.rs"]
mod journeys;
#[path = "restarts/pass.rs"]
mod pass;
#[path = "restarts/pass_ends.rs"]
mod pass_ends;
#[path = "restarts/passes.rs"]
mod passes;
#[cfg(target_os = "linux")]
#[path = "restarts/rollback.rs"]
mod rollback;
#[path = "restarts/signed_answer.rs"]
pub(crate) mod signed_answer;
#[cfg(debug_assertions)]
#[path = "restarts/stopping.rs"]
mod stopping;
#[cfg(debug_assertions)]
#[path = "restarts/waits.rs"]
mod waits;
#[path = "restarts/worker.rs"]
pub(crate) mod worker;
#[path = "restarts/worker_cases.rs"]
mod worker_cases;

use std::time::Duration;

use harness::Yard;

/// How many times one line may repeat in yardd's log after a restart,
/// within a case.
const MAX_REPEATS: usize = 20;

/// The spacing between build starts the suite's yardd keeps, in place of the
/// 30 s it keeps outside tests.
const START_SPACING: Duration = Duration::from_secs(1);

/// How long a second build is watched while the first holds the only slot:
/// well past [`START_SPACING`], so the spacing alone cannot be what keeps it
/// waiting.
const SPACING_PAST: Duration = Duration::from_secs(6);

/// Fail when any line repeats more than [`MAX_REPEATS`] times in yardd's
/// log since its last start.
fn assert_no_repeating_error(yard: &Yard) {
    let (count, line) = yard.most_repeated_since_start();
    assert!(
        count <= MAX_REPEATS,
        "yardd's log repeats a line {count} times after the restart: {line}\n{}",
        yard.log()
    );
}

/// The holds kept for the host never exceed its cap.
fn assert_within_cap(yard: &Yard, cap: usize) {
    let holds = yard.holds();
    assert!(
        holds.len() <= cap,
        "{} holds on a host with {cap} build slots: {holds:?}",
        holds.len()
    );
}

/// t-922: a build that holds the host's only slot across a yardd restart
/// keeps it; a second build waits for it to end, and the holds never exceed
/// the cap.
#[test]
fn a_live_hold_at_the_cap_is_never_given_to_a_second_build_after_a_restart() {
    let mut yard = Yard::new("cap", 1, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    let two = yard.lane();
    yard.kill();
    yard.start();
    let mut second = yard.build(&two);
    let started = yard.wait_for(
        SPACING_PAST,
        || second.started(),
        || assert_within_cap(&yard, 1),
    );
    assert!(
        !started,
        "a second build started while the first held the only slot"
    );
    first.release();
    assert_eq!(first.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(60),
            || second.started(),
            || { assert_within_cap(&yard, 1) }
        ),
        "the second build never got the freed slot:\n{}",
        yard.log()
    );
    second.release();
    assert_eq!(second.exit_within(Duration::from_secs(30)), Some(0));
    assert!(yard.wait_for(Duration::from_secs(10), || yard.holds().is_empty(), || ()));
    assert!(yard.alive());
    assert_no_repeating_error(&yard);
}

/// Start `lane`'s build and wait until its command runs and its guard has
/// recorded it.
fn started(yard: &Yard, lane: &harness::Lane) -> harness::Build {
    let build = yard.build(lane);
    assert!(
        yard.wait_for(
            Duration::from_secs(60),
            || build.started() && build.recorded(yard),
            || ()
        ),
        "the build never started:\n{}",
        yard.log()
    );
    build
}

/// A real guard hands off when the local yardd disappears, and its freer
/// stops once the socket's directory has gone too.
#[test]
fn a_guards_freer_does_not_outlive_the_socket_directory() {
    use std::io::{BufRead, Write};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct SocketServer(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
    impl Drop for SocketServer {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            if let Some(thread) = self.1.take() {
                thread.join().unwrap();
            }
        }
    }
    let yard = Yard::new("freer-socket", 1, |text| {
        text.replace("socket = \"yardd.sock\"", "socket = \"socket/yardd.sock\"")
    });
    std::fs::create_dir(yard.root.join("socket")).unwrap();
    let lane = yard.lane();
    let listener =
        std::os::unix::net::UnixListener::bind(yard.root.join("socket/yardd.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let key = format!("{}.slot.1-1", lane.job);
    let thread = std::thread::spawn(move || {
        let mut first = true;
        while !stopping.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // macOS hands the listener's non-blocking mode down to each
                    // accepted stream; Linux does not. Read the request blocking,
                    // as the other fake servers in these tests do.
                    stream.set_nonblocking(false).unwrap();
                    let mut request = String::new();
                    std::io::BufReader::new(&stream)
                        .read_line(&mut request)
                        .unwrap();
                    let value = if first {
                        first = false;
                        serde_json::json!({"key": key, "slot": 1, "repo": "example/widgets", "job_build_dir": "worktree", "timeout_secs": 0})
                    } else {
                        serde_json::json!({})
                    };
                    let answer = yard::service::server::Response::Ok(yard::cli::Output {
                        value,
                        text: String::new(),
                        code: 0,
                        raw: false,
                        notes: Vec::new(),
                    });
                    writeln!(stream, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(error) => panic!("socket accept: {error}"),
            }
        }
    });
    let server = SocketServer(stop, Some(thread));
    let mut build = yard.build_with_socket(&lane, true);
    assert!(
        yard.wait_for(
            Duration::from_secs(60),
            || build.started() && build.acked.exists(),
            || ()
        ),
        "build did not start: {}",
        build.stderr()
    );
    drop(server);
    build.release();
    assert_eq!(build.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(10),
            || !build.child.freer_pids().is_empty(),
            || ()
        ),
        "no freer was recorded"
    );
    let pids = build.child.freer_pids();
    assert!(
        pids.iter().all(|&pid| freer_support::alive(pid)),
        "freer did not survive the outage: {pids:?}"
    );
    std::fs::remove_dir_all(yard.root.join("socket")).unwrap();
    assert!(
        yard.wait_for(
            Duration::from_secs(25),
            || pids.iter().all(|&pid| !freer_support::alive(pid)),
            || ()
        ),
        "freer outlived its socket directory: {pids:?}"
    );
}

/// A URL has no local directory to check, so dropping the owner must stop
/// the guard's detached freer itself.
#[test]
fn dropping_a_build_stops_its_url_freer() {
    let mut yard = Yard::new("freer-url", 1, |text| text);
    yard.start();
    let lane = yard.lane();
    let mut build = started(&yard, &lane);
    yard.kill();
    build.release();
    assert_eq!(build.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(10),
            || !build.child.freer_pids().is_empty(),
            || ()
        ),
        "no freer was recorded"
    );
    let pids = build.child.freer_pids();
    assert!(
        pids.iter().all(|&pid| freer_support::alive(pid)),
        "freer did not survive the outage: {pids:?}"
    );
    drop(build);
    assert!(
        yard.wait_for(
            Duration::from_secs(10),
            || pids.iter().all(|&pid| !freer_support::alive(pid)),
            || ()
        ),
        "freer survived its owner: {pids:?}"
    );
}

/// A run stopped part way runs no drop, so a freer it started must end by
/// itself once the test's directory is gone, a URL's freer too.
#[test]
fn a_url_freer_ends_when_its_tests_directory_is_gone() {
    let mut yard = Yard::new("freer-gone", 1, |text| text);
    yard.start();
    let lane = yard.lane();
    let mut build = started(&yard, &lane);
    yard.kill();
    build.release();
    assert_eq!(build.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(10),
            || !build.child.freer_pids().is_empty(),
            || ()
        ),
        "no freer was recorded"
    );
    let pids = build.child.freer_pids();
    std::fs::remove_dir_all(&*yard.root).unwrap();
    let ended = yard.wait_for(
        Duration::from_secs(25),
        || pids.iter().all(|&pid| !freer_support::alive(pid)),
        || (),
    );
    // The pid file went with the directory, so the build's drop cannot find
    // the freer: kill it here, so a failure leaves none.
    for &pid in pids.iter().filter(|&&pid| freer_support::alive(pid)) {
        // SAFETY: only pids this test's guard recorded are signalled.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    assert!(ended, "freer outlived its test's directory: {pids:?}");
}

/// A run killed part way runs no drop and leaves its root behind, so its
/// freer must end once the run that started it is gone, though the root
/// remains and the config still loads.
#[test]
fn a_url_freer_ends_when_its_test_run_is_killed() {
    let mut yard = Yard::new("freer-killed", 1, |text| text);
    let mut owner = hermetic::command("sleep").arg("600").spawn().unwrap();
    yard.owner = owner.id();
    yard.start();
    let lane = yard.lane();
    let mut build = started(&yard, &lane);
    yard.kill();
    build.release();
    assert_eq!(build.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(10),
            || !build.child.freer_pids().is_empty(),
            || ()
        ),
        "no freer was recorded"
    );
    let pids = build.child.freer_pids();
    owner.kill().unwrap();
    owner.wait().unwrap();
    let ended = yard.wait_for(
        Duration::from_secs(25),
        || pids.iter().all(|&pid| !freer_support::alive(pid)),
        || (),
    );
    // The root stays, so the build's drop cannot be what ends the freer:
    // kill any left here, so a failure leaves none.
    for &pid in pids.iter().filter(|&&pid| freer_support::alive(pid)) {
        // SAFETY: only pids this test's guard recorded are signalled.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    assert!(ended, "freer outlived the run that started it: {pids:?}");
}

/// After a restart, a second build gets the host's only slot within
/// `within` (the spacing between build starts and the freer's 10 s
/// between asks fit in it), the holds never over the cap; then it ends and
/// no hold is left.
fn second_build_gets_the_slot(yard: &Yard, within: Duration) {
    let lane = yard.lane();
    let mut second = yard.build(&lane);
    assert!(
        yard.wait_for(within, || second.started(), || assert_within_cap(yard, 1)),
        "the slot was never freed for a second build: {:?}\n{}",
        yard.holds(),
        yard.log()
    );
    second.release();
    assert_eq!(second.exit_within(Duration::from_secs(30)), Some(0));
    assert!(yard.wait_for(Duration::from_secs(15), || yard.holds().is_empty(), || ()));
    assert_no_repeating_error(yard);
}

/// A build whose command ends while yardd is down: its guard hands the free
/// to a freer, which frees the slot once yardd is back (repos.md section 3:
/// a slot is freed when its command ends).
#[test]
fn a_build_that_ends_while_yardd_is_down_frees_its_slot_after_the_restart() {
    let mut yard = Yard::new("ended", 1, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    yard.kill();
    first.release();
    let code = first.exit_within(Duration::from_secs(30));
    assert_eq!(code, Some(0), "{}", first.stderr());
    yard.start();
    second_build_gets_the_slot(&yard, Duration::from_secs(60));
    assert!(yard.alive());
    assert_no_repeating_error(&yard);
}

/// A build whose caller dies while yardd is down: the guard kills the
/// command and frees the slot once yardd is back (repos.md section 3: a
/// slot is freed when its caller dies).
#[test]
fn a_build_whose_caller_dies_while_yardd_is_down_frees_its_slot_after_the_restart() {
    let mut yard = Yard::new("caller", 1, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    yard.kill();
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    yard.start();
    second_build_gets_the_slot(&yard, Duration::from_secs(60));
    assert!(yard.alive());
    assert_no_repeating_error(&yard);
}

/// A build past its check timeout while yardd is down: the guard kills it
/// at the timeout and the slot is freed once yardd is back (repos.md
/// section 3: a slot is freed after `check_timeout_secs`).
#[test]
fn a_build_past_its_timeout_while_yardd_is_down_frees_its_slot_after_the_restart() {
    let mut yard = Yard::new("timeout", 1, |text| {
        text.replace("check_timeout_secs = 1800", "check_timeout_secs = 5")
    });
    yard.start();
    let mut first = started(&yard, &yard.lane());
    yard.kill();
    let code = first.exit_within(Duration::from_secs(30));
    assert_eq!(code, Some(124), "{}", first.stderr());
    yard.start();
    second_build_gets_the_slot(&yard, Duration::from_secs(60));
    assert!(yard.alive());
    assert_no_repeating_error(&yard);
}

/// t-848: a build whose guard and command are killed while yardd is down
/// (a host's OOM kill, a `kill -9` of the process tree) leaves nothing to
/// free its slot. yardd's restart must see the guard gone and free it, not
/// hold it until the check timeout.
#[test]
fn t848_a_build_killed_while_yardd_is_down_frees_its_slot_after_the_restart() {
    let mut yard = Yard::new("killed", 1, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    let pids = first.guard_pids(&yard);
    assert!(!pids.is_empty(), "the guard wrote no guard file");
    yard.kill();
    // The guard and its command's group, as one kill of the tree.
    for pid in &pids {
        // SAFETY: SIGKILL to processes this test started.
        unsafe {
            libc::kill(*pid, libc::SIGKILL);
            libc::kill(-*pid, libc::SIGKILL);
        }
    }
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    yard.start();
    second_build_gets_the_slot(&yard, Duration::from_secs(60));
}

/// A port taken between its choice and yardd's bind does not fail the
/// start: the harness picks another and starts again (D-934-3).
#[test]
fn a_start_whose_port_is_taken_tries_another() {
    let mut yard = Yard::new("port-taken", 1, |text| text);
    let first = yard.listen().to_string();
    let _squatter = std::net::TcpListener::bind(&first).unwrap();
    yard.start();
    assert!(yard.alive());
    assert!(yard.tried.len() >= 2, "{:?}", yard.tried);
    assert_eq!(yard.tried[0], first);
    assert_ne!(yard.listen(), first, "{:?}", yard.tried);
    assert!(
        yard.log()
            .contains(&format!("console listening on {}", yard.listen())),
        "{}",
        yard.log()
    );
}

/// A build that holds one of two slots across a restart keeps its slot's
/// number: a second build gets the other slot, never the first's directory.
#[test]
fn a_live_hold_keeps_its_slot_number_across_a_restart() {
    let mut yard = Yard::new("number", 2, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    let before = yard.holds();
    assert_eq!(before.len(), 1, "{before:?}");
    yard.kill();
    yard.start();
    let mut second = started(&yard, &yard.lane());
    let after = yard.holds();
    assert_eq!(after.len(), 2, "{after:?}");
    let first_now = after.iter().find(|hold| hold.key == before[0].key);
    assert_eq!(first_now.map(|hold| hold.slot), Some(before[0].slot));
    assert_ne!(
        after[0].slot, after[1].slot,
        "two builds share a slot: {after:?}"
    );
    first.release();
    second.release();
    assert_eq!(first.exit_within(Duration::from_secs(30)), Some(0));
    assert_eq!(second.exit_within(Duration::from_secs(30)), Some(0));
    assert!(yard.wait_for(Duration::from_secs(15), || yard.holds().is_empty(), || ()));
    assert_no_repeating_error(&yard);
}

/// yardd killed again within its first tick after a restart, then started:
/// the build that held the only slot through both keeps it, a second build
/// waits for it to end, and yardd's log does not repeat an error.
#[test]
fn a_restart_during_a_restart_keeps_a_live_hold() {
    let mut yard = Yard::new("twice", 1, |text| text);
    yard.start();
    let mut first = started(&yard, &yard.lane());
    yard.kill();
    // Held before its first tick by the test's own signal: the mark file
    // says yardd is there, and it is killed there.
    let held = yard.root.join("run").join("first-tick");
    yard.start_with(&[("YARD_TEST_HOLD_FIRST_TICK", &held)]);
    assert!(
        yard.wait_for(Duration::from_secs(30), || held.exists(), || ()),
        "yardd never reached its first tick:\n{}",
        yard.log()
    );
    yard.kill();
    yard.start();
    let lane = yard.lane();
    let mut second = yard.build(&lane);
    let early = yard.wait_for(
        SPACING_PAST,
        || second.started(),
        || assert_within_cap(&yard, 1),
    );
    assert!(
        !early,
        "a second build started while the first held the only slot"
    );
    first.release();
    assert_eq!(first.exit_within(Duration::from_secs(30)), Some(0));
    assert!(
        yard.wait_for(
            Duration::from_secs(60),
            || second.started(),
            || { assert_within_cap(&yard, 1) }
        ),
        "the second build never got the freed slot:\n{}",
        yard.log()
    );
    second.release();
    assert_eq!(second.exit_within(Duration::from_secs(30)), Some(0));
    assert!(yard.alive());
    assert_no_repeating_error(&yard);
}
