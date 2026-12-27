//! The debug clock across real processes.
#![cfg(debug_assertions)]
#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[path = "support/test_clock.rs"]
mod test_clock;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yard::ports::clock::{Clock, SystemClock};
use yard::store::{CommitmentState, Store};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn poll(mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    while !f() {
        assert!(Instant::now() < until, "timed out");
        std::thread::park_timeout(Duration::from_millis(10));
    }
}

#[test]
fn clock_probe() {
    // hermetic: the parent supplies this switch to the probe child.
    let Ok(mode) = std::env::var("CLOCK_PROBE") else {
        return;
    };
    let clock = SystemClock;
    if mode == "skip" {
        let before = clock.now();
        let mono = clock.monotonic();
        // hermetic: the parent supplies this path to the probe child.
        std::fs::write(std::env::var_os("CLOCK_READY").unwrap(), "ready").unwrap();
        clock.sleep(Duration::from_secs(3600));
        assert!(clock.now().0 - before.0 >= 3_600_000);
        assert!(clock.monotonic() - mono >= Duration::from_secs(3600));
    } else if mode == "decrease" {
        clock.now();
        // hermetic: the parent supplies this path to the probe child.
        std::fs::write(std::env::var_os("YARD_TEST_CLOCK").unwrap(), "0").unwrap();
        clock.monotonic();
    } else if mode == "unset" {
        let real = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!((clock.now().0 - real).abs() < 1000);
        assert!(clock.monotonic() < Duration::from_secs(1));
        let start = Instant::now();
        clock.sleep(Duration::from_millis(20));
        assert!(start.elapsed() >= Duration::from_millis(20));
    } else {
        clock.now();
        clock.monotonic();
        clock.sleep(Duration::ZERO);
    }
}

#[test]
fn clock_skips_and_rejects_invalid_files() {
    let dir = hermetic::temp_path("process-clock");
    std::fs::create_dir_all(&dir).unwrap();
    let mut clock = test_clock::TestClock::new(&dir);
    let probe = || {
        let mut c = hermetic::command(std::env::current_exe().unwrap());
        c.args(["--exact", "clock_probe", "--nocapture"]);
        c
    };
    let mut unset = probe();
    assert!(
        unset
            .env_remove("YARD_TEST_CLOCK")
            .env("CLOCK_PROBE", "unset")
            .status()
            .unwrap()
            .success()
    );
    let ready = dir.join("ready");
    let mut c = probe();
    clock.command(&mut c);
    let mut child = c
        .env("CLOCK_PROBE", "skip")
        .env("CLOCK_READY", &ready)
        .spawn()
        .unwrap();
    poll(|| ready.exists());
    let mut status = None;
    poll(|| {
        clock.skip(Duration::from_secs(3600));
        status = child.try_wait().unwrap();
        status.is_some()
    });
    assert!(status.unwrap().success());
    let file = dir.join("clock");
    for (mode, contents) in [
        ("bad", None),
        ("bad", Some("garbage")),
        ("bad", Some("-1")),
        ("decrease", Some("1")),
    ] {
        let _ = std::fs::remove_file(&file);
        if let Some(contents) = contents {
            std::fs::write(&file, contents).unwrap();
        }
        let mut c = probe();
        clock.command(&mut c);
        let out = c.env("CLOCK_PROBE", mode).output().unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("YARD_TEST_CLOCK") && err.contains(&file.display().to_string()),
            "{err}"
        );
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let mut c = probe();
    clock.command(&mut c);
    let out = c.env("CLOCK_PROBE", "bad").output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("YARD_TEST_CLOCK") && err.contains(&file.display().to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn real_daemon_fires_a_commitment_after_a_skip() {
    let start = Instant::now();
    let dir = hermetic::temp_path("daemon-clock");
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = include_str!("../yard.example.toml")
        .replace("tick_secs = 30", "tick_secs = 1")
        .replace("wake_floor_secs = 2", "wake_floor_secs = 1")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let path = dir.join("yard.toml");
    std::fs::write(&path, &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    let mut clock = test_clock::TestClock::new(&dir);
    let mut cmd = hermetic::command(env!("CARGO_BIN_EXE_yardd"));
    clock.command(&mut cmd);
    let _daemon = Daemon(
        cmd.arg("--config")
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let run = |args: &[&str]| {
        let mut c = hermetic::command(env!("CARGO_BIN_EXE_yard"));
        clock.command(&mut c);
        c.arg("--config")
            .arg(&path)
            .args(args)
            .env_remove("YARD_URL")
            .env_remove("YARD_TOKEN")
            .output()
            .unwrap()
    };
    poll(|| run(&["status"]).status.success());
    let out = run(&[
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        "in:1h",
        "--then",
        "check the build",
        "--no-event",
        "check the build after an hour",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let state = || {
        store
            .commitments(
                Some("surveyor"),
                &[CommitmentState::Open, CommitmentState::Fired],
            )
            .unwrap()[0]
            .state
    };
    assert_eq!(state(), CommitmentState::Open);
    clock.skip(Duration::from_secs(3600));
    // Relative commitments round up to the next minute.
    clock.skip(Duration::from_secs(60));
    poll(|| state() == CommitmentState::Fired);
    assert!(start.elapsed() < Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(dir);
}
