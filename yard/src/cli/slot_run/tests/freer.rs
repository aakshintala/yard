//! Slot runner freer tests; edit when freer behavior changes.

use super::*;

/// A free that fails is handed to the freer, once; one that works is not.
#[test]
fn a_failed_free_is_handed_to_the_freer() {
    let handed = std::cell::Cell::new(0);
    free_or_hand_off(|| false, || handed.set(handed.get() + 1));
    assert_eq!(handed.get(), 1);
    free_or_hand_off(|| true, || handed.set(handed.get() + 1));
    assert_eq!(handed.get(), 1);
}

/// A build freed by the detached freer, after yardd was out of reach for
/// the quick tries, still carries its peak memory to `yard slot free`.
#[test]
fn the_detached_freer_carries_the_peak_memory() {
    let config = std::ffi::OsStr::new("yard.toml");
    for peak in [None, Some(4096)] {
        let args = freer_args("job.slot.1-1", config, peak);
        let (key, read, carried) = freer_of(&args).unwrap();
        assert_eq!(
            (key.as_str(), read, carried),
            ("job.slot.1-1", config, peak)
        );
        // What the freer asks yardd is what the quick tries ask.
        let mut free = vec!["yard".to_string(), "slot".into(), "free".into(), key];
        free.extend(peak_args(carried));
        let parsed = <crate::cli::Cli as clap::Parser>::try_parse_from(&free).unwrap();
        let Command::Build(BuildCommand::Slot {
            command: SlotCommand::Free { peak_mem_mb, .. },
        }) = parsed.command
        else {
            panic!("not a slot free: {free:?}");
        };
        assert_eq!(peak_mem_mb, peak);
    }
    assert!(freer_of(&["--free".into(), "key".into()]).is_none());
}

#[test]
fn a_freer_stops_when_its_config_is_missing() {
    let dir = crate::testing::TempDir::new("freer", "missing-config");
    for config in [
        std::path::Path::new(file!()).join("missing.toml"),
        dir.join("missing.toml"),
    ] {
        let mut calls = 0;
        let error = freer_retry(
            Duration::from_secs(30),
            Duration::ZERO,
            || Duration::ZERO,
            |_| {},
            || {
                calls += 1;
                slot_call(config.as_os_str(), "free", "missing-key", &[])
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1, "{config:?} was retried");
        assert!(
            error.contains("No such file") || error.contains("Not a directory"),
            "{error}"
        );
    }
    assert!(permanent_free_error(&CliError::Usage(
        "name the config with --config or YARD_CONFIG, or the network API with YARD_URL".into()
    )));
}

#[test]
fn a_freer_stops_on_real_permanent_slot_refusals() {
    for message in [
        "key is not a slot run's key",
        "key is not lane:build's: a lane frees only its own slot",
        "key is not helper:build's: a helper job frees only its own slot",
        "reviewer:build may not take a build slot for another job: a reviewer's or a helper job's token runs its own job's builds only",
        "unauthorized",
    ] {
        let mut calls = 0;
        let error = freer_retry(
            Duration::from_secs(30),
            Duration::ZERO,
            || Duration::ZERO,
            |_| {},
            || {
                calls += 1;
                Err(CliError::Service(message.into()))
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1, "{message}");
        assert_eq!(error, message);
    }
}

#[test]
fn the_detached_freer_outlasts_an_outage_but_not_its_age_limit() {
    let elapsed = std::cell::Cell::new(Duration::ZERO);
    let mut calls = 0;
    let freed = freer_retry(
        Duration::from_secs(30),
        Duration::from_secs(10),
        || elapsed.get(),
        |pause| elapsed.set(elapsed.get() + pause),
        || {
            calls += 1;
            if calls == 3 {
                Ok(())
            } else {
                Err(CliError::Unreachable("yardd is out of reach".into()))
            }
        },
    );
    assert!(freed.is_ok());
    assert_eq!(calls, 3);
    elapsed.set(Duration::ZERO);
    calls = 0;
    let error = freer_retry(
        Duration::from_secs(30),
        Duration::from_secs(10),
        || elapsed.get(),
        |pause| elapsed.set(elapsed.get() + pause),
        || {
            calls += 1;
            Err(CliError::Unreachable("yardd is out of reach".into()))
        },
    )
    .unwrap_err();
    assert_eq!(calls, 3);
    assert_eq!(elapsed.get(), Duration::from_secs(30));
    assert!(error.contains("yardd is out of reach"));
}

#[test]
fn a_freer_gives_up_even_if_yardd_never_answers() {
    let root = crate::testing::TempDir::new("freer", "silent-yardd");
    let socket = root.join("yardd.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let config = root.join("yard.toml");
    let text = crate::config::testing::full("yard.db")
        .replace("socket = \"yardd.sock\"", &format!("socket = {:?}", socket));
    std::fs::write(&config, text).unwrap();
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let thread = std::thread::spawn(move || {
        run_freer(
            "test.slot.1".into(),
            config.as_os_str(),
            None,
            Duration::from_secs(2),
            |key, error| {
                tx.send((key.to_string(), error.to_string())).unwrap();
            },
        )
    });
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "freer never reached the socket: {:?}",
                    rx.try_recv()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept: {error}"),
        }
    };
    let (key, error) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("freer exceeded its bound");
    assert_eq!(key, "test.slot.1");
    assert!(
        error.contains("age limit") && error.contains("did not answer"),
        "{error}"
    );
    assert_eq!(thread.join().unwrap(), 1);
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(stream);
}

#[test]
fn a_freer_stops_when_yardd_says_the_key_is_unknown_or_freed() {
    let root = crate::testing::TempDir::new("freer", "real-free");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), root.path())
            .unwrap();
    let (store, _) = crate::store::testing::store();
    let shared = crate::service::Shared::new(1);
    let holder = crate::service::slot::Holder::Helper("job".into());
    let mut calls = 0;
    let error = freer_retry(
        Duration::from_secs(30),
        Duration::ZERO,
        || Duration::ZERO,
        |_| {},
        || {
            calls += 1;
            crate::service::slot::free(&config, &store, &shared, holder.clone(), "bad-key", None)
                .map(|_| ())
        },
    )
    .unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(error, "bad-key is not a slot run's key");
    calls = 0;
    let result = freer_retry(
        Duration::from_secs(30),
        Duration::ZERO,
        || Duration::ZERO,
        |_| {},
        || {
            calls += 1;
            crate::service::slot::free(&config, &store, &shared, holder.clone(), "job.slot.1", None)
                .map(|_| ())
        },
    );
    assert!(result.is_ok());
    assert_eq!(calls, 1);
}

#[test]
fn a_freer_does_not_outlive_yardds_directory() {
    use std::os::unix::net::UnixListener;
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = crate::testing::TempDir::new("freer", "yardd-dir");
    let server = root.join("server");
    std::fs::create_dir(&server).unwrap();
    let socket = server.join("yardd.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = root.join("yard.toml");
    let text = crate::config::testing::full("yard.db")
        .replace("socket = \"yardd.sock\"", &format!("socket = {:?}", socket));
    std::fs::write(&config, text).unwrap();
    let mut child = Child(
        crate::testing::command(crate::testing::yard_binary())
            .env("HOME", root.path())
            .args(["slot-guard", "--free", "test.slot.1"])
            .arg(&config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    crate::testing::wait::wait_until("freer reaches yardd", || match listener.accept() {
        Ok((stream, _)) => {
            drop(stream);
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
        Err(error) => panic!("accept: {error}"),
    });
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "the freer did not retry an outage"
    );
    drop(listener);
    std::fs::remove_dir_all(&server).unwrap();
    crate::testing::wait::wait_until("freer exits after yardd's directory is removed", || {
        child.0.try_wait().unwrap().is_some()
    });
    let log = std::fs::read_to_string(root.join(".yard/slot-freer.log")).unwrap();
    assert!(log.contains("test.slot.1"), "{log}");
    assert!(log.contains("directory missing"), "{log}");
    let mut stderr = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(
        stderr.contains("test.slot.1") && stderr.contains("directory missing"),
        "{stderr}"
    );
}

#[test]
fn a_free_that_cannot_reach_yardd_is_tried_again_until_it_does() {
    let mut refusals = 2;
    let mut asked = 0;
    let freed = retried(5, Duration::ZERO, || {
        asked += 1;
        match refusals {
            0 => Ok(()),
            _ => {
                refusals -= 1;
                Err(CliError::Service("yardd is not reachable".to_string()))
            }
        }
    });
    assert!(freed);
    assert_eq!(asked, 3);
    // Out of tries it says so, for the freer that goes on asking.
    let freed = retried(2, Duration::ZERO, || {
        Err(CliError::Service("yardd is not reachable".to_string()))
    });
    assert!(!freed);
}
