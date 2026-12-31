//! A named check-machine failure starts at the ordinary rerun: a remote
//! failure alone must not stop a ticket, while a local failure still gets
//! the normal base comparison. Both runs' evidence must remain available.

use super::*;
use crate::ports::job_runner::CheckRerun;

const FAILED: &str =
    "<testsuite><testcase name=\"widgets::a\"><failure>boom</failure></testcase></testsuite>";
const PASSED: &str = "<testsuite><testcase name=\"widgets::a\"/></testsuite>";

#[test]
fn a_named_remote_failure_uses_the_local_rerun_and_base_verdict() {
    for (local_pass, base_pass) in [(true, true), (false, true), (false, false)] {
        let setup = Setup::new("machine-rerun");
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = "echo whole-check-must-not-run; exit 99".into();
        config.test_report = Some("target/junit.xml".into());
        let script = format!(
            "test \"$#\" = 1 && test \"$1\" = widgets::a || exit 98\n\
             echo local-rerun\n\
             if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n{}\nelse\n{}\nfi\n",
            write_report(if base_pass { PASSED } else { FAILED }, base_pass),
            write_report(if local_pass { PASSED } else { FAILED }, local_pass),
        );
        config.check_tests = Some(setup.script("rerun.sh", &script));
        let runner = LiveJobRunner::new(config.clone());
        // Exercise the same wrappers a real ticket pass uses. A wrapper's
        // default rerun_check would silently launch the forbidden whole check.
        let service_config =
            crate::config::Config::parse(&crate::config::testing::full("yard.db"), &setup.root)
                .unwrap();
        let live = crate::config::Live::from(service_config.clone());
        let build = |_: &crate::config::Config| -> Result<Box<dyn JobRunner>, crate::conductor::ConductorError> {
            let role = crate::ports::job_runner::role::RoleRouter {
                home: LiveJobRunner::new(config.clone()),
                send_mid_run: false,
                accounts: Default::default(),
                role_of: Box::new(|_| Ok(None)),
                remote: Box::new(|_| Ok(None)),
                workers: None,
            };
            Ok(Box::new(crate::ports::job_runner::placed::PlacedRouter {
                home: Box::new(role),
                placed: vec![],
                edits: None,
            }))
        };
        let fresh = crate::service::pass::FreshJobs::new(
            &live,
            &build,
            std::sync::Arc::new(service_config),
        )
        .unwrap();
        let store =
            crate::store::Store::in_memory(std::sync::Arc::new(crate::ports::clock::SystemClock))
                .unwrap();
        let routed = crate::ports::job_runner::remote::ReviewRouter {
            lanes: &fresh,
            review: crate::ports::job_runner::fake::FakeJobRunner::new(),
            store: &store,
        };
        let spec = JobSpec {
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let first = CheckRerun {
            log: "remote failure log".into(),
            report: FAILED.into(),
        };
        let key = "t-3-check-1-1";
        let job = routed.rerun_check(key, &spec, &first).unwrap();
        assert_eq!(
            routed.wait_for(&job, MINUTE).unwrap(),
            Some(if local_pass {
                JobState::Succeeded
            } else {
                JobState::Failed
            }),
            "rerun log: {:?}; exit: {:?}; report: {:?}",
            fs::read_to_string(runner.dir(&rerun_key(key)).join("stdout")),
            fs::read_to_string(runner.dir(&rerun_key(key)).join("exit")),
            fs::read_to_string(runner.dir(&rerun_key(key)).join("test-report.xml")),
        );
        let result = routed.result(&job).unwrap();
        let combined = fs::read_to_string(&result.log).unwrap();
        assert!(combined.contains("remote failure log"), "{combined}");
        assert!(combined.contains("local-rerun"), "{combined}");
        let JobOutput::Check {
            failed,
            failed_on_base,
            flaky,
            exit,
            ..
        } = result.output
        else {
            panic!("check output")
        };
        if local_pass {
            assert!(failed.is_empty());
            assert!(failed_on_base.is_empty());
            // These are exactly the fields local_flakes consults: neither
            // named local sightings nor the synthetic check-wide flake apply.
            assert!(flaky.is_empty());
            assert_eq!(exit, "0");
            assert_eq!(result.usage.failure, None);
            assert!(!runner.dir(&base_key(key)).join("lock").exists());
        } else {
            assert_eq!(failed, ["widgets::a"]);
            assert_eq!(
                failed_on_base,
                if base_pass {
                    Vec::<String>::new()
                } else {
                    vec!["widgets::a".into()]
                }
            );
        }
        assert_eq!(
            fs::read_to_string(runner.dir(key).join("stdout")).unwrap(),
            "remote failure log"
        );
        let local = fs::read_to_string(runner.dir(&rerun_key(key)).join("stdout")).unwrap();
        assert!(local.contains("local-rerun"), "{local}");
        assert!(!local.contains("whole-check-must-not-run"), "{local}");
        assert!(!runner.recorded_lost(&job));
    }
}

/// A machine-only build error is no stronger evidence than a test failure.
#[test]
fn a_machine_build_error_that_passes_locally_does_not_fail_the_check() {
    let setup = Setup::new("machine-build-rerun");
    let mut config = setup.config();
    config.test_report = Some("target/junit.xml".into());
    config.check = "exit 99".into();
    config.check_tests = Some(setup.script("rerun.sh", &write_report(PASSED, true)));
    let runner = LiveJobRunner::new(config);
    let first = CheckRerun {
        log: "remote build failed".into(),
        report: FAILED.replace("boom", "yard did not build: error: could not compile"),
    };
    let job = runner
        .rerun_check("t-3-check-1-1", &setup.spec(JobKind::Check), &first)
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded),
        "rerun log: {:?}; exit: {:?}; report: {:?}",
        fs::read_to_string(runner.dir(&rerun_key("t-3-check-1-1")).join("stdout")),
        fs::read_to_string(runner.dir(&rerun_key("t-3-check-1-1")).join("exit")),
        fs::read_to_string(
            runner
                .dir(&rerun_key("t-3-check-1-1"))
                .join("test-report.xml")
        ),
    );
}

fn write_report(report: &str, pass: bool) -> String {
    format!(
        "mkdir -p target\ncat > target/junit.xml <<'EOF'\n{report}\nEOF\nexit {}\n",
        if pass { 0 } else { 1 }
    )
}
