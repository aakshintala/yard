//! Shared test guidance reaches only build and fix jobs, including repo briefs.

use super::*;

#[test]
fn guidance_is_shared_and_only_on_build_and_fix() {
    let setup = Setup::new("test-guidance");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    for name in ["build.md", "fix.md"] {
        fs::copy(setup.config().briefs.shared.join(name), own.join(name)).unwrap();
    }
    fs::write(own.join("tests.md"), "wrong guidance").unwrap();
    let mut config = setup.config();
    let shared = setup.root.join("shared-briefs");
    fs::create_dir_all(&shared).unwrap();
    for entry in fs::read_dir(&config.briefs.shared).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            fs::copy(entry.path(), shared.join(entry.file_name())).unwrap();
        }
    }
    let guidance = fs::read_to_string(shared.join("tests.md")).unwrap();
    assert!(guidance.len() <= 1400);
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let repair = JobSpec {
        repair: Some(CheckFailure {
            tests: vec![],
            log: String::new(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let merge = JobSpec {
        conflict: Some(MergeConflict {
            main: CommitSha("abc".into()),
            files: vec![],
            generated: vec![],
        }),
        ..setup.spec(JobKind::Fix)
    };
    for repo in [false, true] {
        config.briefs = crate::briefs::Briefs::new(&shared, repo.then_some(own.as_path()));
        let runner = LiveJobRunner::new(config.clone());
        for (spec, expected) in [
            (setup.spec(JobKind::Build), true),
            (setup.spec(JobKind::Fix), true),
            (repair.clone(), false),
            (merge.clone(), false),
            (setup.spec(JobKind::Review), false),
            (setup.spec(JobKind::Behaviour), false),
            (setup.spec(JobKind::Verify), false),
        ] {
            let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
            assert_eq!(
                prompt.matches(guidance.trim_end()).count(),
                usize::from(expected)
            );
            assert!(!prompt.contains("wrong guidance"));
        }
    }
    fs::remove_file(shared.join("tests.md")).unwrap();
    let error = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Build))
        .unwrap_err();
    assert!(error.to_string().contains("tests.md"));
}
