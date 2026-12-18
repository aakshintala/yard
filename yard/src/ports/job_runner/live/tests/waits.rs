//! How a test waits on files, and how a wait on a job asks after its supervisor (D26).

use super::*;

/// An entry made after the watch is taken wakes it; with none, it times out.
#[test]
fn a_dir_watch_wakes_for_an_entry_made_after_it_was_taken() {
    let setup = Setup::new("dir-watch");
    let watch = DirWatch::new(&setup.root);
    assert!(!watch.wait(Duration::from_millis(20)));

    fs::write(setup.root.join("made"), "").unwrap();

    assert!(watch.wait(wait::bound()));
}

/// A file in a directory that does not exist yet is waited for too.
#[test]
fn wait_for_file_finds_a_file_in_a_directory_made_later() {
    let setup = Setup::new("wait-nested");
    let path = setup.root.join("later/deeper/file");
    let made = path.clone();
    let (ready, go) = mpsc::channel::<()>();
    let maker = thread::spawn(move || {
        go.recv().unwrap();
        fs::create_dir_all(made.parent().unwrap()).unwrap();
        fs::write(&made, "").unwrap();
    });
    ready.send(()).unwrap();
    wait_for_file(&path);
    maker.join().unwrap();
}

/// A wait asks the host whether the supervisor lives at once, then at most
/// once a second however often it polls (D26). The times are given, so
/// nothing here waits or depends on the clock.
#[test]
fn a_wait_asks_whether_the_supervisor_lives_once_a_second() {
    let mut ask = super::super::AskAlive::default();
    // A two-second wait polling every 20 ms.
    let asks = (0..=100)
        .filter(|poll| ask.due(super::super::POLL * *poll))
        .count();
    assert_eq!(asks, 3, "at 0 s, 1 s and 2 s");
    // A wait that starts later is asked at once, whatever the last wait did.
    assert!(super::super::AskAlive::default().due(Duration::ZERO));
    assert!(!ask.due(Duration::from_secs(2) + super::super::LIVENESS / 2));
}

/// A wait on a check that is held running sees it run, and asks the host
/// about its supervisor only once in a wait that polls many times: at most
/// twice even when the test thread stalls past a second mid-wait. The check
/// is released by a file, not by a time.
#[test]
fn a_wait_on_a_held_check_sees_it_run_and_asks_the_host_once() {
    let setup = Setup::new("check-held");
    let release = setup.root.join("release");
    let mut config = setup.config();
    config.check = format!("while [ ! -e {} ]; do sleep 0.01; done", release.display());
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    let before = super::super::ALIVE_ASKS.with(|asks| asks.get());
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(100)).unwrap(),
        None,
        "the check is held, so the wait ends still running"
    );
    let asks = super::super::ALIVE_ASKS.with(|asks| asks.get()) - before;
    assert!((1..=2).contains(&asks), "{asks} liveness asks in one wait");
    fs::write(&release, "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}
