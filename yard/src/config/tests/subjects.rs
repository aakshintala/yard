//! `pr_title` and `commit_message` load from `[repos."<owner>/<name>"]`
//! (repos.md section 2).

use super::*;
use crate::subjects::Subjects;

fn with_keys(keys: &str) -> String {
    testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        &format!("[repos.\"example/widgets\"]\n{keys}\n"),
        1,
    )
}

fn subjects(text: &str) -> Result<Subjects, String> {
    let config =
        Config::parse(text, &crate::testing::temp_path("subjects")).map_err(|e| e.to_string())?;
    Ok(Subjects::of(config.repos.get("example/widgets")))
}

#[test]
fn custom_pr_title_and_commit_message_load_and_absent_keys_keep_the_defaults() {
    let defaults = subjects(&testing::full("yard.db")).unwrap();
    assert_eq!(defaults, Subjects::default());
    let custom = subjects(&with_keys(
        "pr_title = \"feat: {title}\"\ncommit_message = \"PROJ-{issue}: {title}\"",
    ))
    .unwrap();
    assert_ne!(custom, defaults);
    assert_eq!(
        custom
            .pr_title
            .render(crate::types::TicketId(1), "Add x", None, 72),
        Ok("feat: Add x".to_string())
    );
    let commit = custom.commit_message.expect("commit_message loads");
    assert_eq!(
        commit.render(
            crate::types::TicketId(1),
            "Add x",
            Some(crate::types::IssueNumber(7)),
            72
        ),
        Ok("PROJ-7: Add x".to_string())
    );
}

#[test]
fn an_unknown_placeholder_in_either_key_fails_the_config_load() {
    for key in ["pr_title", "commit_message"] {
        let error = subjects(&with_keys(&format!("{key} = \"{{nope}}: {{title}}\""))).unwrap_err();
        assert!(error.contains("nope"), "{key}: {error}");
    }
}
