//! The `every-job.md` section (`docs/design/harness.md`, section 1): every
//! model session yardd starts is told to run its commands in the foreground,
//! on every harness, whatever `carries_env` says.

use super::*;

fn section(setup: &Setup) -> String {
    let text = fs::read_to_string(setup.config().briefs.shared.join(EVERY_JOB_BRIEF)).unwrap();
    text.trim_end().to_string()
}

fn runner(setup: &Setup, carries_env: bool) -> LiveJobRunner {
    let mut config = setup.harnessed(&[]);
    for harness in config.harness.table.values_mut() {
        harness.carries_env = carries_env;
    }
    LiveJobRunner::new(config)
}

fn activation(setup: &Setup) -> JobSpec {
    JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 120_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    }
}

/// A job kind's prompt on a harness that carries the environment, one on a
/// harness that does not, and an activation's all end with the section.
#[test]
fn every_model_sessions_prompt_ends_with_the_foreground_rule() {
    let setup = Setup::new("every-job");
    let section = section(&setup);
    assert!(section.contains("in the foreground"), "{section}");
    assert!(
        section.contains("never end a turn waiting on a background task or monitor"),
        "{section}"
    );
    let build = setup.spec(JobKind::Build);
    for carries_env in [true, false] {
        let order = runner(&setup, carries_env).prepare(&build).unwrap();
        let prompt = order.prompt.unwrap();
        assert!(prompt.ends_with(&format!("{section}\n")), "{prompt}");
    }
    let order = runner(&setup, true).prepare(&activation(&setup)).unwrap();
    let prompt = order.prompt.unwrap();
    assert!(
        prompt.starts_with("## How an activation works\n\nThe brief.\n\n"),
        "{prompt}"
    );
    assert!(prompt.ends_with(&format!("{section}\n")), "{prompt}");
}

/// A repo's own `briefs` directory replaces the section, as any brief; a job
/// that runs no model gets no prompt.
#[test]
fn a_repo_may_own_the_section_and_a_check_gets_none() {
    let setup = Setup::new("every-job-own");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join(EVERY_JOB_BRIEF), "OWN RULE\n").unwrap();
    let mut config = setup.harnessed(&[]);
    let base = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&base, Some(&own));
    let repo = LiveJobRunner::new(config);
    let prompt = repo.prepare(&setup.spec(JobKind::Build)).unwrap().prompt;
    let prompt = prompt.unwrap();
    assert!(prompt.ends_with("\n\nOWN RULE\n"), "{prompt}");
    assert!(!prompt.contains(&section(&setup)), "{prompt}");
    let check = repo.prepare(&setup.spec(JobKind::Check)).unwrap();
    assert_eq!(check.prompt, None);
}
