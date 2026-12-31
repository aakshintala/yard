//! How a deploy reads, ends and repeats its rehearsal, with scripts in place
//! of the staged `yardd`.
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::testing::TempDir;

const SHORT: Limits = Limits {
    whole: Duration::from_secs(60),
    ending: Duration::from_secs(60),
    busy: Duration::from_secs(60),
    again: Duration::from_millis(1),
};

/// A `yardd` that runs `script` in `dir`.
fn yardd(dir: &TempDir, script: &str) -> PathBuf {
    let path = dir.path().join("yardd");
    let text = format!("#!/bin/sh\ncd '{}'\n{script}\n", dir.path().display());
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn ran(dir: &TempDir, script: &str, limits: &Limits, cancelled: &AtomicBool) -> State {
    run(
        &yardd(dir, script),
        Path::new("the.toml"),
        limits,
        cancelled,
    )
}

const BACKUP: &str = r#""backup":{"name":"copy.db.zst","age_ms":2460000}"#;

/// The command gets the config at the lowest priority, and each answer it can
/// give is told apart. A reason or step this build does not know is read too.
#[test]
fn each_answer_of_the_command_is_read_and_said_in_one_line() {
    let cases = [
        (
            format!(
                r#"[ "$*" = "rehearse --config the.toml" ] && [ "$(nice)" = 19 ] || exit 7
                echo '{{"passed":true,"total_ms":21100,"migration_ms":13900,"steps":[{{"step":"new","ms":1}}],{BACKUP}}}'"#
            ),
            "Rehearsal passed: total 21.1 s, migration 13.9 s, copy.db.zst, 41 min old",
        ),
        (
            format!(
                r#"echo '{{"passed":false,"failure":{{"reason":"new-kind","detail":"it broke"}},"total_ms":900,"migration_ms":null,"steps":[],{BACKUP}}}'; exit 1"#
            ),
            "Rehearsal failed: new-kind: it broke (total 0.9 s, no migration, copy.db.zst, 41 min old)",
        ),
        (
            "echo 'unexpected argument' >&2; exit 2".to_string(),
            "not rehearsed: this build cannot",
        ),
        (
            "echo 'out of luck' >&2; exit 1".to_string(),
            "Rehearsal failed: no-answer: it ended without a report (exit status: 1): out of luck",
        ),
    ];
    for (script, line) in cases {
        let dir = TempDir::new("rehearsal", "answers");
        let state = ran(&dir, &script, &SHORT, &AtomicBool::new(false));
        assert_eq!(describe(&state), line);
    }
    let missing = run(
        Path::new("/nonexistent/yardd"),
        Path::new("the.toml"),
        &SHORT,
        &AtomicBool::new(false),
    );
    assert!(
        describe(&missing).contains("it did not start"),
        "{missing:?}"
    );
}

#[test]
fn a_rehearsal_waits_for_one_that_still_cleans_up() {
    let dir = TempDir::new("rehearsal", "busy");
    let script = r#"if mkdir tried 2>/dev/null; then
        echo '{"passed":false,"failure":{"reason":"busy","detail":"one runs"},"total_ms":1,"migration_ms":null,"backup":null}'
        exit 1
    fi
    echo '{"passed":true,"total_ms":1,"migration_ms":null,"backup":null}'"#;
    let state = ran(&dir, script, &SHORT, &AtomicBool::new(false));
    assert!(matches!(state, State::Passed(_)), "{state:?}");
}

/// A stop asks the command to end, so it cleans up after itself; one over the
/// limit that does not listen is killed.
#[test]
fn a_stopped_rehearsal_is_told_to_end_and_a_deaf_one_is_killed() {
    let dir = TempDir::new("rehearsal", "stopped");
    let path = yardd(
        &dir,
        "trap 'echo x > cleaned; exit 1' TERM; echo x > began; while :; do sleep 0.05; done",
    );
    let (done, ended) = mpsc::channel();
    let database = dir.path().join("yard.db");
    let task = Task::start(
        &database,
        7,
        path,
        Arc::new(move |yardd: &Path, cancelled: &AtomicBool| {
            let state = run(yardd, Path::new("the.toml"), &SHORT, cancelled);
            done.send(state.clone()).unwrap();
            state
        }),
    )
    .unwrap();
    crate::testing::wait::wait_until("the rehearsal to begin", || {
        dir.path().join("began").exists()
    });
    assert_eq!(shown(&database, 7, false), Some(State::Running));
    assert_eq!(shown(&database, 8, false), None, "another deploy's");
    assert!(!dir.path().join("cleaned").exists());
    drop(task);
    let state = ended.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(state, State::Stopped);
    assert!(dir.path().join("cleaned").exists());
    assert_eq!(shown(&database, 7, true), Some(State::Stopped));

    let limits = Limits {
        whole: Duration::ZERO,
        ending: Duration::from_millis(200),
        ..SHORT
    };
    let deaf = "trap '' TERM; exec sleep 600";
    let state = ran(&dir, deaf, &limits, &AtomicBool::new(false));
    assert!(
        describe(&state).contains("did not end by itself"),
        "{state:?}"
    );
}

/// A yardd that dies takes the command with it: the signal comes as the
/// thread that started the command ends, however it ends.
#[cfg(target_os = "linux")]
#[test]
fn the_command_ends_with_the_yardd_that_started_it() {
    let dir = TempDir::new("rehearsal", "orphan");
    let path = yardd(
        &dir,
        "trap 'echo x > cleaned; exit 1' TERM; echo x > began; while :; do sleep 0.05; done",
    );
    let began = dir.path().join("began");
    let mut child = std::thread::spawn(move || {
        let child = spawn(&path, Path::new("the.toml")).unwrap();
        crate::testing::wait::wait_until("the command to begin", || began.exists());
        child
    })
    .join()
    .unwrap();
    child.wait().unwrap();
    assert!(dir.path().join("cleaned").exists());
}
