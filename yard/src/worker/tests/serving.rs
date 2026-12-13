//! Starting a test's worker in a thread of its own, so a worker that fails
//! fails the test at once with its error, and the test of
//! that.

use super::*;

thread_local! {
    /// The error of a worker this test's thread started with
    /// [`serve_in_thread`] that failed.
    static SETUP_FAILED: Arc<Mutex<Option<String>>> = Arc::default();
}

/// Serve `worker` once in a thread of its own, as [`Worker::connect_once`]
/// does. A connection that ends in an error is printed and
/// kept for this test's thread, so the test's next [`wait_until`], a wait for
/// the worker to connect among them, fails at once with the error, not at the
/// wait bound with no cause.
pub(super) fn serve_in_thread(worker: Arc<Worker>) -> std::thread::JoinHandle<()> {
    serve_and(move || worker.connect_once(), drop)
}

/// [`serve_in_thread`], where the connection must also end `Ok` after it
/// registered: the thread panics otherwise, for the test that joins it.
pub(super) fn serve_in_thread_ok(worker: Arc<Worker>) -> std::thread::JoinHandle<()> {
    serve_and(move || worker.connect_once(), |served| served.unwrap())
}

fn serve_and(
    connect: impl FnOnce() -> Result<(), WorkerError> + Send + 'static,
    then: impl FnOnce(Result<(), WorkerError>) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    let failed = SETUP_FAILED.with(Arc::clone);
    std::thread::spawn(move || {
        let served = connect();
        if let Err(error) = &served {
            eprintln!("the worker failed: {error}");
            *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(error.to_string());
            return;
        }
        then(served)
    })
}

/// Fail the test at once if a worker it started with [`serve_in_thread`]
/// failed.
fn no_setup_failure() {
    let failed = SETUP_FAILED.with(|failed| {
        failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    });
    if let Some(error) = failed {
        panic!("the worker failed: {error}");
    }
}

/// [`wait::wait_until`], failing at once when a worker this test started
/// with [`serve_in_thread`] failed.
pub(super) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    wait::wait_until(what, || {
        no_setup_failure();
        done()
    });
}

/// A worker whose setup fails, here on a tools dir the split runner can
/// write, fails the test's next wait at once, with the worker's error in the
/// panic, and not at the wait bound with no cause.
#[test]
fn a_worker_that_fails_to_start_fails_the_tests_wait_at_once_with_its_error() {
    let dir = temp_dir("setup-fails");
    let (_, addr) = listen(&dir, Arc::new(Shared::new(1)));
    let mut config = worker_config(&dir, &addr, RIGHT);
    let tools = dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    config.tools = Some(tools.clone());
    let worker = Worker::new(config).unwrap();
    worker.pretend_split.store(true, Ordering::SeqCst);
    let worker = Arc::new(worker);
    let started = Instant::now();
    serve_in_thread(worker.clone());
    let waited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait_until("the worker to register", || {
            worker.live.load(Ordering::SeqCst) != 0
        })
    }));
    let panic = waited.expect_err("the worker registered");
    let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let named = fs::canonicalize(&tools).unwrap().display().to_string();
    assert!(
        message.starts_with("the worker failed: ") && message.contains(&named),
        "{message}"
    );
}

/// A connection that ends in an error after the worker registered fails the
/// test's next wait too, with that error.
#[test]
fn a_connection_that_errs_after_registering_fails_the_tests_wait_with_its_error() {
    serve_and(
        || {
            Err(WorkerError::ToolsWritable(PathBuf::from(
                "after-registering",
            )))
        },
        drop,
    );
    let waited = std::panic::catch_unwind(|| wait_until("never", || false));
    let message = waited
        .expect_err("the wait passed")
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(message.contains("after-registering"), "{message}");
}
