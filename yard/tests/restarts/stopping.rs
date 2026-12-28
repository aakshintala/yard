//! Start-to-finish stopping controls: spending stops at a lane stop and a
//! global pause holds new passes while already running work finishes.

use std::fs;
use std::time::Duration;

use yard::ports::job_runner::{JobKind, JobState};

use super::hermetic;
use super::pass::{Held, Model, Pass};
#[allow(dead_code)]
#[path = "../support/test_clock.rs"]
mod test_clock;
use test_clock::TestClock;

struct ChildCleanup(i32);

impl Drop for ChildCleanup {
    fn drop(&mut self) {
        // SAFETY: the pid is the test model's child, created in this test.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

fn run(pass: &Pass, args: &[&str]) -> String {
    let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("YARD_CONFIG", pass.rig.yard.root.join("yard.toml"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "yard {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn start(pass: &mut Pass) -> TestClock {
    let clock = TestClock::new(pass.rig.yard.root.path());
    let path = pass.rig.yard.root.join("clock");
    pass.rig.yard.start_with(&[("YARD_TEST_CLOCK", &path)]);
    pass.rig.start_runner();
    pass.rig.start_worker();
    pass.rig.wait_registered();
    clock
}

fn tick(pass: &Pass, clock: &mut TestClock) {
    let db = rusqlite::Connection::open(&pass.rig.yard.config.database).unwrap();
    let seen = || -> i64 {
        db.query_row(
            "SELECT last_seen_at FROM yardd_runs ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let before = seen();
    clock.skip(Duration::from_secs(3));
    assert!(
        pass.rig
            .yard
            .wait_for(Duration::from_secs(10), || seen() > before + 1000, || {}),
        "yardd did not tick: {}",
        pass.logs()
    );
}

#[test]
fn stopping_a_lane_ends_its_job_and_child_and_fences_new_work() {
    let mut pass = Pass::new("stop-journey", Held::Questions, Model::default());
    // Give the held model a long-lived child, with its pid visible to the test.
    let claude = pass.rig.yard.root.join("claude");
    let text = fs::read_to_string(&claude).unwrap();
    let marker = "trap 'touch ";
    assert!(text.contains(marker));
    let text = text.replacen(
        marker,
        &format!(
            "sleep 300 & echo $! > {:?}\n  {marker}",
            pass.go.with_extension("child")
        ),
        1,
    );
    fs::write(&claude, text).unwrap();
    let mut clock = start(&mut pass);
    let ticket = pass.ticket();
    let key = pass.held(ticket, JobKind::Questions);
    let child: i32 = fs::read_to_string(pass.go.with_extension("child"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _cleanup = ChildCleanup(child);
    let parent = pass.gate_pid();
    // A PID that has exited but has not yet been reaped is no longer running.
    let running = |pid: i32| {
        let out = hermetic::command("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&out.stdout);
        out.status.success() && !state.trim().is_empty() && !state.trim().starts_with('Z')
    };
    assert!(running(parent) && running(child));
    run(
        &pass,
        &[
            "lane",
            "stop",
            &ticket.to_string(),
            "--why",
            "stop spending",
        ],
    );
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(15),
            || !running(parent)
                && !running(child)
                && pass.rig.jobs_of(ticket).iter().all(|j| j.state.is_some()),
            || {}
        ),
        "job or child still alive: {}",
        pass.report(ticket)
    );
    assert_eq!(pass.standing(ticket).as_deref(), Some("parked"));
    assert!(
        pass.rig
            .jobs_of(ticket)
            .iter()
            .any(|j| j.key == key && j.state != Some(JobState::Succeeded))
    );
    let jobs = pass.rig.jobs_of(ticket).len();
    tick(&pass, &mut clock);
    tick(&pass, &mut clock);
    assert_eq!(
        pass.rig.jobs_of(ticket).len(),
        jobs,
        "{}",
        pass.report(ticket)
    );
}

#[test]
fn pause_holds_new_passes_until_resume_but_running_job_finishes() {
    let mut pass = Pass::new("pause-journey", Held::Questions, Model::default());
    let mut clock = start(&mut pass);
    let first = pass.ticket();
    let key = pass.held(first, JobKind::Questions);
    run(&pass, &["pause", "--reason", "hold new work"]);
    let second = pass.ticket();
    pass.open();
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(20),
            || pass
                .rig
                .jobs_of(first)
                .iter()
                .any(|j| j.key == key && j.state == Some(JobState::Succeeded)),
            || {}
        ),
        "running job did not finish: {}",
        pass.report(first)
    );
    let started = || {
        pass.rig
            .jobs_of(first)
            .iter()
            .filter(|j| j.handle.is_some())
            .count()
    };
    assert_eq!(started(), 1, "{}", pass.report(first));
    tick(&pass, &mut clock);
    tick(&pass, &mut clock);
    assert_eq!(started(), 1, "{}", pass.report(first));
    assert!(
        pass.rig.jobs_of(second).is_empty(),
        "{}",
        pass.report(second)
    );
    run(&pass, &["resume"]);
    assert!(
        pass.rig.yard.wait_for(
            Duration::from_secs(30),
            || pass
                .jobs(first, JobKind::Build)
                .iter()
                .any(|job| job.handle.is_some())
                && !pass.rig.jobs_of(second).is_empty(),
            || {}
        ),
        "resume did not start work: {}",
        pass.report(second)
    );
}
