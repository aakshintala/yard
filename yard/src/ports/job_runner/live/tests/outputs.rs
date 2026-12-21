//! Helper opt-in creates a job-root output directory and collects before result.

use super::super::outputs::{MANIFEST, Manifest, OutputLimits};
use super::*;

#[test]
fn helpers_get_output_directory_and_manifest_only_when_opted_in() {
    for output in [false, true] {
        let setup = Setup::new("helper-output-env");
        let runner = setup.runner();
        setup.record("DONE", "Collected.");
        fs::write(setup.bin("hold"), "").unwrap();
        fs::write(setup.bin("claude.pre"),
            "printf '%s' \"${YARD_OUTPUT_DIR-unset}\" > \"$dir/output-dir\"\nif [ -n \"${YARD_OUTPUT_DIR-}\" ]; then printf 'data' > \"$YARD_OUTPUT_DIR/text\"; fi\n").unwrap();
        let limits = output.then_some(OutputLimits {
            files: 3,
            mb: 1,
            total_mb: 2,
        });
        let spec = JobSpec {
            kind: JobKind::Helper,
            activation: Some(crate::ports::job_runner::ActivationJob {
                outputs: limits.clone(),
                id: 9,
                model: "example/reader".into(),
                timeout_ms: 60_000,
                token: String::new(),
                compact_window_tokens: 0,
                auto_mode_settings: None,
            }),
            token: output.then(|| crate::ports::job_runner::LaneToken("yard_helper_output".into())),
            ..setup.spec(JobKind::Helper)
        };
        let order = runner.prepare(&spec).unwrap();
        assert_eq!(order.outputs, limits);
        let key = "t-0-helper-1000-1";
        let job = runner.launch(key, &order).unwrap();
        wait_for_file(&setup.bin("run-started"));
        let dir = setup.root.join("state").join(key);
        let premature = runner.result(&job);
        let collected_early = dir.join(MANIFEST).exists();
        fs::write(setup.bin("release"), "").unwrap();
        assert!(premature.is_err());
        assert!(
            !collected_early,
            "a result requested during the run must not freeze an early manifest"
        );
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        runner.result(&job).unwrap();
        let env = fs::read_to_string(setup.bin("output-dir")).unwrap();
        if output {
            assert_eq!(env, dir.join("out").to_str().unwrap());
            assert_eq!(fs::read(dir.join("out/text")).unwrap(), b"data");
            let manifest: Manifest =
                serde_json::from_slice(&fs::read(dir.join(MANIFEST)).unwrap()).unwrap();
            assert_eq!(
                manifest.kept,
                vec![super::super::outputs::Kept {
                    name: "text".into(),
                    size: 4
                }]
            );
            assert!(manifest.skipped.is_empty());
        } else {
            assert_eq!(env, "unset");
            assert!(!dir.join("out").exists());
            assert!(!dir.join(MANIFEST).exists());
        }
    }
}

#[test]
fn a_helper_removing_out_still_succeeds_with_an_empty_manifest() {
    let setup = Setup::new("helper-output-missing");
    let runner = setup.runner();
    setup.record("DONE", "Nothing written.");
    fs::write(setup.bin("claude.pre"), "rmdir \"$YARD_OUTPUT_DIR\"\n").unwrap();
    let spec = JobSpec {
        kind: JobKind::Helper,
        activation: Some(crate::ports::job_runner::ActivationJob {
            outputs: Some(OutputLimits {
                files: 1,
                mb: 1,
                total_mb: 1,
            }),
            id: 9,
            model: "example/reader".into(),
            timeout_ms: 60_000,
            token: String::new(),
            compact_window_tokens: 0,
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Helper)
    };
    let key = "t-0-helper-1000-1";
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    runner.result(&job).unwrap();
    let manifest: Manifest = serde_json::from_slice(
        &fs::read(setup.root.join("state").join(key).join(MANIFEST)).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest, Manifest::default());
}
