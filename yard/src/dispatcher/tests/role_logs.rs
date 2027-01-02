//! Missing role logs must not hide work, duplicate it on retry, or stop
//! dispatch while a runner is unavailable.
use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::worker::runner::Runner;
use std::time::Instant;

fn wait(dispatcher: &Dispatcher, store: &Store, keys: &[&str]) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        dispatcher.keep_session_log();
        if keys.iter().all(|key| store.session_log_whole(key).unwrap()) {
            break;
        }
        assert!(Instant::now() < until, "logs never became whole");
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Some(task) = dispatcher.role_logs.borrow_mut().take() {
        task.join().unwrap();
    }
}

#[test]
fn unchanged_empty_runner_mark_is_not_retried() {
    let (config, _dir) = config("empty-runner-mark");
    let local = config.jobs.state.join("t-0-activation-1000-1");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("runner"), "").unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    dispatcher.keep_session_log();
    if let Some(task) = dispatcher.role_logs.borrow_mut().take() {
        task.join().unwrap();
        panic!("unchanged empty runner mark was retried");
    }
}

/// Sends the dispatcher's mark reports to a list the test can read.
fn capture_reports(dispatcher: &mut Dispatcher) -> Arc<std::sync::Mutex<Vec<String>>> {
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = lines.clone();
    Arc::get_mut(&mut dispatcher.unreadable_marks).unwrap().sink =
        Box::new(move |line| sink.lock().unwrap().push(line.to_owned()));
    lines
}

/// How many reports name this key in the captured lines.
fn reports_of(lines: &std::sync::Mutex<Vec<String>>, key: &str) -> usize {
    let prefix = format!("yardd: reading the runner mark of {key}: ");
    lines
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with(&prefix))
        .count()
}

#[test]
fn an_empty_runner_mark_beside_a_good_run_is_reported_once() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("empty-mark-beside-good");
    std::fs::create_dir_all(&config.jobs.state).unwrap();
    let good = config.jobs.state.join("good.sock");
    let listener = UnixListener::bind(&good).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let empty = "t-0-activation-1000-1";
    let ok = "t-0-activation-1000-2";
    let empty_dir = config.jobs.state.join(empty);
    std::fs::create_dir_all(&empty_dir).unwrap();
    std::fs::write(empty_dir.join("runner"), "").unwrap();
    let ok_dir = config.jobs.state.join(ok);
    std::fs::create_dir_all(&ok_dir).unwrap();
    std::fs::write(
        ok_dir.join("runner"),
        serde_json::json!({"account":account,"socket":good}).to_string(),
    )
    .unwrap();
    std::fs::write(ok_dir.join("exit"), "ended").unwrap();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let call: serde_json::Value = serde_json::from_str(&line).unwrap();
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})).unwrap();
    });
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let lines = capture_reports(&mut dispatcher);
    // First pass: the empty mark is reported once and the good run is stored.
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    serving.join().unwrap();
    assert!(store.session_log_whole(ok).unwrap());
    assert!(!store.session_log_whole(empty).unwrap());
    assert_eq!(reports_of(&lines, empty), 1);
    // Second pass: the unchanged empty mark is skipped, so nothing is reported again.
    dispatcher.keep_session_log();
    assert!(dispatcher.role_logs.borrow().is_none());
    assert_eq!(reports_of(&lines, empty), 1);
}

#[test]
fn a_mark_rewritten_in_place_with_its_old_time_is_read_again() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("mark-rewritten-same-size");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let socket = config.jobs.state.join("same-size.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let valid = serde_json::json!({"account":account,"socket":socket}).to_string();
    // Same length as the valid mark, so only the bytes differ.
    let broken = format!("{} ", &valid[..valid.len() - 1]);
    let runner = local.join("runner");
    std::fs::write(&runner, &broken).unwrap();
    std::fs::write(local.join("exit"), "ended").unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let lines = capture_reports(&mut dispatcher);
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    assert!(!store.session_log_whole(key).unwrap());
    assert_eq!(reports_of(&lines, key), 1);
    // Rewrite the mark as a valid one of the same size, then restore its old write time.
    let saved = std::fs::metadata(&runner).unwrap().modified().unwrap();
    std::fs::write(&runner, &valid).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&runner)
        .unwrap()
        .set_modified(saved)
        .unwrap();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let call: serde_json::Value = serde_json::from_str(&line).unwrap();
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})).unwrap();
    });
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    serving.join().unwrap();
    assert!(store.session_log_whole(key).unwrap());
    assert_eq!(reports_of(&lines, key), 1);
}

#[test]
fn a_mark_that_cannot_be_read_is_tried_again_on_the_next_pass() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("mark-unreadable");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let socket = config.jobs.state.join("unreadable.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let runner = local.join("runner");
    std::fs::write(
        &runner,
        serde_json::json!({"account":account,"socket":socket}).to_string(),
    )
    .unwrap();
    std::fs::write(local.join("exit"), "ended").unwrap();
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(
        std::fs::read(&runner).is_err(),
        "the test needs a mark it cannot read"
    );
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    let lines = capture_reports(&mut dispatcher);
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    assert!(!store.session_log_whole(key).unwrap());
    // The mark is readable again, so the next pass must read it.
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o644)).unwrap();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let call: serde_json::Value = serde_json::from_str(&line).unwrap();
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})).unwrap();
    });
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    serving.join().unwrap();
    assert!(store.session_log_whole(key).unwrap());
    // A read that fails is printed by the I/O path, not reported through the sink.
    assert_eq!(lines.lock().unwrap().len(), 0);
}

#[test]
fn a_real_role_runner_recovers_sessions_helpers_and_empty_ended_logs_after_an_outage() {
    let (config, dir) = config("role-log-recovery");
    let home = dir.path().join("role-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut worker = crate::worker::tests::worker_config(&home, "127.0.0.1:1", "unused");
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    worker.role = Some(crate::worker::runner::RoleRunner {
        uid,
        store: home.join("no-store"),
        app_keys: vec![],
        worker_tokens: vec![],
        target: None,
    });
    let keys = [
        "t-0-activation-1000-1",
        "t-0-helper-1000-2",
        "t-0-activation-1000-3",
    ];
    for key in keys {
        let local = config.jobs.state.join(key);
        let remote = worker.state.join(key);
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::write(
            local.join("runner"),
            serde_json::json!({
                "account": crate::accounts::user_name(uid).unwrap(), "socket": worker.runner,
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(local.join("exit"), "ended").unwrap();
        // No end event: reaching the ended job's EOF is what makes it whole.
        let events = if key.ends_with("-3") {
            ""
        } else {
            "{\"kind\":\"said\",\"at\":1000,\"text\":\"recovered work\"}\n"
        };
        std::fs::write(remote.join("events.jsonl"), events).unwrap();
    }
    let clock = Arc::new(FakeClock::new(Timestamp(2_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    for key in keys {
        if key.contains("-activation-") {
            let id = crate::store::testing::ended_activation(
                &store,
                "switchyard",
                (1000, 2000),
                [None; 5],
                "h",
            );
            crate::store::testing::execute(
                &store,
                "UPDATE activations SET key = ?1 WHERE id = ?2",
                rusqlite::params![key, id],
            );
        } else {
            crate::store::testing::execute(
                &store,
                "INSERT INTO jobs(kind, key, started_at, ended_at, caller) VALUES ('helper', ?1, 1000, 2000, 'switchyard')",
                [key],
            );
        }
    }
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    for key in keys {
        assert!(!store.session_log_whole(key).unwrap());
    }

    let runner = Arc::new(Runner::new(worker.clone()).confined(true));
    let listener = runner.bind().unwrap();
    let serving = runner.clone();
    let server = std::thread::spawn(move || serving.serve(listener).unwrap());
    wait(&dispatcher, &store, &keys);
    drop(dispatcher);
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    // Even with the runner now gone, completed logs need no more requests.
    runner.stop();
    server.join().unwrap();
    wait(&dispatcher, &store, &keys);
    for key in &keys[..2] {
        let run = store.session_run(key).unwrap().unwrap();
        let events = store.session_events(run.id).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].text, "recovered work");
    }
    assert_eq!(store.session_run(keys[2]).unwrap().unwrap().events, 0);
    // These are the reads behind `yard session list --role` and `show`.
    let runs = store
        .list_session_runs(&crate::store::RunFilter {
            role: Some("switchyard".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(runs.len(), 3);
    for run in runs {
        let (_, events) = store.show_session_run(run.id, 0, None).unwrap().unwrap();
        if run.job == keys[2] {
            assert!(events.is_empty());
        } else {
            assert_eq!(events[0].text, "recovered work");
        }
    }
}

#[test]
fn a_runner_waiting_for_an_answer_does_not_hold_the_tick() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("role-log-blocked");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let socket = config.jobs.state.join("blocked.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    std::fs::write(
        local.join("runner"),
        serde_json::json!({"account":account,"socket":socket}).to_string(),
    )
    .unwrap();
    let (started, seen) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
    });
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let mut dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    seen.recv_timeout(Duration::from_secs(10)).unwrap();
    // No timing assertion: the server cannot finish until after tick returns.
    dispatcher.tick().unwrap();
    assert!(
        !dispatcher
            .role_logs
            .borrow()
            .as_ref()
            .unwrap()
            .is_finished()
    );
    release.send(()).unwrap();
    server.join().unwrap();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    dispatcher.settle();
}

/// The last lines must survive a job ending during a read and both sides
/// restarting after only part of the stream has reached the store.
#[test]
fn ending_during_a_read_then_restarting_keeps_the_tail_without_duplicates() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    fn request(listener: &UnixListener) -> (UnixStream, serde_json::Value) {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        (stream, serde_json::from_str(&line).unwrap())
    }
    let (config, _dir) = config("role-log-tail");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let socket = config.jobs.state.join("tail.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    std::fs::write(
        local.join("runner"),
        serde_json::json!({"account":account,"socket":socket}).to_string(),
    )
    .unwrap();
    let ended = local.join("exit");
    let server = std::thread::spawn(move || {
        // Answer the end lookup and the event read in either order, so this
        // catches certifying EOF by an end observed only after that read.
        for _ in 0..2 {
            let (mut stream, call) = request(&listener);
            let ok = if call["type"] == "events" {
                assert_eq!(call["from"], 0);
                std::fs::write(&ended, "ended").unwrap();
                serde_json::json!({"lines":[{"kind":"said","at":1000,"text":"first"}],"eof":true})
            } else {
                assert_eq!(call["type"], "result");
                serde_json::Value::Null
            };
            writeln!(
                stream,
                "{}",
                serde_json::json!({"type":"reply","id":call["id"],"ok":ok})
            )
            .unwrap();
        }
    });
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    server.join().unwrap();
    assert!(!store.session_log_whole(key).unwrap());
    assert_eq!(store.session_run(key).unwrap().unwrap().events, 1);
    drop(dispatcher);
    std::fs::remove_file(&socket).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, call) = request(&listener);
        assert_eq!(call["type"], "events");
        assert_eq!(call["from"], 1, "restart must use the durable event cursor");
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[{"kind":"said","at":1001,"text":"last"}],"eof":true}})).unwrap();
    });
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    wait(&dispatcher, &store, &[key]);
    server.join().unwrap();
    let run = store.session_run(key).unwrap().unwrap();
    let texts: Vec<_> = store
        .session_events(run.id)
        .unwrap()
        .into_iter()
        .map(|event| event.text)
        .collect();
    assert_eq!(texts, ["first", "last"]);
}

#[test]
fn startup_completes_local_role_logs_before_checking_alerts() {
    let (config, _dir) = config("local-role-log-first-sweep");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("exit"), "ended").unwrap();
    std::fs::write(
        local.join("events.jsonl"),
        "{\"kind\":\"said\",\"at\":1000,\"text\":\"local work\"}\n",
    )
    .unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(2_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id =
        crate::store::testing::ended_activation(&store, "switchyard", (1000, 2000), [None; 5], "h");
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET key = ?1 WHERE id = ?2",
        rusqlite::params![key, id],
    );
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    assert!(store.session_log_whole(key).unwrap());
    assert!(store.open_conditions().unwrap().is_empty());
}

#[test]
fn startup_waits_for_the_first_sweep_before_alerting() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("role-log-first-sweep");
    let key = "t-0-activation-1000-1";
    let local = config.jobs.state.join(key);
    std::fs::create_dir_all(&local).unwrap();
    let socket = config.jobs.state.join("first.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    std::fs::write(
        local.join("runner"),
        serde_json::json!({"account":account,"socket":socket}).to_string(),
    )
    .unwrap();
    std::fs::write(local.join("exit"), "ended").unwrap();
    let (started, seen) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let call: serde_json::Value = serde_json::from_str(&line).unwrap();
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})).unwrap();
    });
    let clock = Arc::new(FakeClock::new(Timestamp(2_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id =
        crate::store::testing::ended_activation(&store, "switchyard", (1000, 2000), [None; 5], "h");
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET key = ?1 WHERE id = ?2",
        rusqlite::params![key, id],
    );
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    seen.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    release.send(()).unwrap();
    server.join().unwrap();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    assert!(store.session_log_whole(key).unwrap());
    assert!(store.open_conditions().unwrap().is_empty());
}

#[test]
fn a_failed_runner_is_tried_once_per_sweep_without_starving_another() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("role-log-failed-socket");
    std::fs::create_dir_all(&config.jobs.state).unwrap();
    let bad = config.jobs.state.join("bad.sock");
    let good = config.jobs.state.join("good.sock");
    let bad_listener = UnixListener::bind(&bad).unwrap();
    let good_listener = UnixListener::bind(&good).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let keys = [
        "t-0-activation-1000-1",
        "t-0-activation-1000-2",
        "t-0-activation-1000-3",
    ];
    for (key, socket) in [(keys[0], &bad), (keys[1], &bad), (keys[2], &good)] {
        let local = config.jobs.state.join(key);
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(
            local.join("runner"),
            serde_json::json!({"account":account,"socket":socket}).to_string(),
        )
        .unwrap();
        std::fs::write(local.join("exit"), "ended").unwrap();
    }
    let failing = std::thread::spawn(move || {
        let (stream, _) = bad_listener.accept().unwrap();
        drop(stream);
        bad_listener.set_nonblocking(true).unwrap();
        bad_listener
    });
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = good_listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let call: serde_json::Value = serde_json::from_str(&line).unwrap();
        writeln!(stream, "{}", serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})).unwrap();
    });
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    serving.join().unwrap();
    let listener = failing.join().unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(!store.session_log_whole(keys[0]).unwrap());
    assert!(!store.session_log_whole(keys[1]).unwrap());
    assert!(store.session_log_whole(keys[2]).unwrap());
}

#[test]
fn a_job_error_does_not_starve_another_job_on_the_same_runner() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let (config, _dir) = config("role-log-job-error");
    std::fs::create_dir_all(&config.jobs.state).unwrap();
    let socket = config.jobs.state.join("runner.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    // SAFETY: geteuid has no preconditions.
    let account = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let keys = ["t-0-activation-1000-1", "t-0-activation-1000-2"];
    for key in keys {
        let dir = config.jobs.state.join(key);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("runner"),
            serde_json::json!({"account":account,"socket":socket}).to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("exit"), "ended").unwrap();
    }
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(10);
        let mut calls = 0;
        while calls < 2 && Instant::now() < until {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            // The listener is non-blocking; an accepted stream may inherit that (macOS), so reads would fail with WouldBlock.
            stream.set_nonblocking(false).unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let call: serde_json::Value = serde_json::from_str(&line).unwrap();
            let answer = if calls == 0 {
                serde_json::json!({"type":"error","id":call["id"],"error":{"kind":"failed","message":"no job under key"}})
            } else {
                serde_json::json!({"type":"reply","id":call["id"],"ok":{"lines":[],"eof":true,"partial":false}})
            };
            writeln!(stream, "{answer}").unwrap();
            calls += 1;
        }
    });
    let clock = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(1))).unwrap();
    dispatcher.keep_session_log();
    dispatcher
        .role_logs
        .borrow_mut()
        .take()
        .unwrap()
        .join()
        .unwrap();
    server.join().unwrap();
    let complete = keys
        .iter()
        .filter(|key| store.session_log_whole(key).unwrap())
        .count();
    assert_eq!(
        complete, 1,
        "the healthy job must complete despite the other job's error"
    );
}
