//! A check's result carries what its runs measured (`docs/design/repos.md`
//! section 6).

use super::*;
use crate::ports::job_runner::BuildMeasure;

/// A check's result carries what its runs measured (repos.md section 6): the
/// supervisor writes the check's own run time, and the rerun's and base
/// run's `measure` files give their peaks apart, none folded into another.
#[test]
fn a_check_result_gives_each_runs_measure_apart() {
    let setup = Setup::new("check-measure");
    let mut config = setup.config();
    config.check = "exit 3".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let state = setup.root.join("state");
    // The supervisor measured the check's own run.
    let own: BuildMeasure =
        serde_json::from_str(&fs::read_to_string(state.join(key).join("measure")).unwrap())
            .unwrap();
    assert!(own.run_ms.is_some());

    let put = |key: String, measure: &BuildMeasure| {
        fs::create_dir_all(state.join(&key)).unwrap();
        fs::write(
            state.join(&key).join("measure"),
            serde_json::to_string(measure).unwrap(),
        )
        .unwrap();
    };
    put(
        rerun_key(key),
        &BuildMeasure {
            peak_mem_mb: Some(2048),
            run_ms: Some(7),
            ..BuildMeasure::default()
        },
    );
    put(
        base_key(key),
        &BuildMeasure {
            peak_mem_mb: Some(3072),
            run_ms: Some(90_000),
            ..BuildMeasure::default()
        },
    );
    let build = runner.result(&job).unwrap().usage.build;
    assert_eq!(build.peak_mem_mb, own.peak_mem_mb);
    assert_eq!(build.run_ms, own.run_ms);
    assert_eq!(build.rerun_peak_mem_mb, Some(2048));
    assert_eq!(build.base_peak_mem_mb, Some(3072));
    assert_eq!(build.base_ms, Some(90_000));
}
