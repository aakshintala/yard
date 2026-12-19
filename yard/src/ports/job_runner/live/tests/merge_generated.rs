//! t-838: a merge repair whose merge took generated files from main's copy
//! is told which, and the command that writes them again (repos.md
//! section 2, `generated`).

use super::*;
use crate::ports::job_runner::Regenerate;

fn merge_prompt(setup: &Setup, generated: Vec<Regenerate>) -> String {
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["app/src/ui.rs".to_string()],
            generated,
        }),
        ..setup.spec(JobKind::Fix)
    };
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    LiveJobRunner::new(config)
        .prepare(&spec)
        .unwrap()
        .prompt
        .unwrap()
}

#[test]
fn a_merge_that_took_generated_files_names_them_and_their_command() {
    let setup = Setup::new("merge-generated");
    let prompt = merge_prompt(
        &setup,
        vec![Regenerate {
            glob: "app/screens/*.txt".to_string(),
            paths: vec![
                "app/screens/home.txt".to_string(),
                "app/screens/thread.txt".to_string(),
            ],
            command: "cd app && UPDATE_SCREENS=1 cargo test -q".to_string(),
        }],
    );
    let conflicted = "Conflicted files:\n\n- `app/src/ui.rs`\n\n";
    let at = prompt.find(conflicted).expect(&prompt);
    let after = &prompt[at + conflicted.len()..];
    assert!(
        after.starts_with("## The generated files\n\nThese generated files conflicted too."),
        "{prompt}"
    );
    // Its rules are static text before the ticket, not after the list.
    assert!(
        prompt.find("## Generated files in the merge") < prompt.find("## The conflict"),
        "{prompt}"
    );
    assert!(prompt.contains(
        "- `app/screens/*.txt`, written by `cd app && UPDATE_SCREENS=1 cargo test -q`:\n  \
         - `app/screens/home.txt`\n  - `app/screens/thread.txt`\n"
    ));
    assert!(prompt.contains("`yard slot run -- sh -c '<command>'`"));
    assert!(!prompt.contains("{{"), "{prompt}");
}

#[test]
fn a_merge_with_no_generated_files_says_nothing_of_them() {
    let setup = Setup::new("merge-no-generated");
    let prompt = merge_prompt(&setup, Vec::new());
    assert!(
        prompt.contains("Conflicted files:\n\n- `app/src/ui.rs`\n\n## Ticket t-3\n"),
        "{prompt}"
    );
    assert!(!prompt.contains("generated"), "{prompt}");
    assert!(!prompt.contains("{{"), "{prompt}");
}
