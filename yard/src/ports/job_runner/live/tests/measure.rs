//! A check's result carries what its runs measured (`docs/design/repos.md`
//! section 6).

use super::*;
use crate::ports::job_runner::BuildMeasure;

mod check_end;

fn measure_of(setup: &Setup, key: &str) -> BuildMeasure {
    let text = fs::read_to_string(setup.root.join("state").join(key).join("measure")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// A failed check whose own run, rerun and base run each really run and
/// outlast the sampler's first sample, which the runner asks for at 50 ms
/// rather than a second: the supervisor measures each, and
/// the result gives the own run's peak and time, the rerun's peak and the
/// base run's peak and time, each from its own run (repos.md section 6).
/// Nothing here is injected: the `measure` files are what the supervisors
/// wrote.
#[test]
fn a_check_result_gives_each_runs_measure_apart() {
    let setup = Setup::new("check-measure");
    let lane = setup.repo();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    // Long enough to be sampled at least once, so a peak is read.
    config.check = setup.script(
        "check.sh",
        "sleep 0.3\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config).with_sample_every(Duration::from_millis(50));
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );

    let (own, rerun, base) = (
        measure_of(&setup, key),
        measure_of(&setup, &rerun_key(key)),
        measure_of(&setup, &base_key(key)),
    );
    // Each run was sampled and timed by its own supervisor.
    assert!(own.peak_mem_mb.is_some() && rerun.peak_mem_mb.is_some() && base.peak_mem_mb.is_some());
    assert!(own.run_ms.is_some_and(|ms| ms >= 300));
    assert!(base.run_ms.is_some_and(|ms| ms >= 300));

    let build = runner.result(&job).unwrap().usage.build;
    assert_eq!(build.peak_mem_mb, own.peak_mem_mb);
    assert_eq!(build.run_ms, own.run_ms);
    assert_eq!(build.rerun_peak_mem_mb, rerun.peak_mem_mb);
    assert_eq!(build.base_peak_mem_mb, base.peak_mem_mb);
    assert_eq!(build.base_ms, base.run_ms);
}

/// A split check's result gives its test job's peak memory and the size of
/// its test slot's checkout (ci-throughput.md section 7, measure 7), each
/// read from the test job's own files.
#[test]
fn a_split_check_measures_its_test_slot() {
    let setup = Setup::new("test-slot-measure");
    let runner = LiveJobRunner::new(setup.config());
    let key = "t-4-check-1-1";
    let test = crate::ports::job_runner::split::test_key(key);
    let dir = setup.root.join("state").join(&test);
    let checkout = setup.root.join("test-1");
    fs::create_dir_all(&checkout).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(checkout.join("big"), vec![0u8; 3 * 1024 * 1024]).unwrap();
    fs::write(dir.join("checkout"), checkout.to_str().unwrap()).unwrap();
    fs::write(dir.join("measure"), r#"{"peak_mem_mb": 4321, "run_ms": 9}"#).unwrap();

    let measure = runner.check_measure(key);
    assert_eq!(measure.test_peak_mem_mb, Some(4321));
    assert_eq!(measure.test_disk_mb, Some(3));
    // A check that never split measures no test slot.
    let none = runner.check_measure("t-5-check-1-1");
    assert_eq!((none.test_peak_mem_mb, none.test_disk_mb), (None, None));
}
