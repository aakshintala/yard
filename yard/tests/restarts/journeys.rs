//! Start-to-finish journeys for adding a repo and changing a setting.
//! The daemon and CLI are real; only GitHub is a stand-in.

use std::process::Output;

use super::harness::{REPO, Yard};
use super::hermetic;
use super::pass::{Held, Model, Pass};

fn cli(yard: &Yard, args: &[&str]) -> Output {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(yard.root.join("yard.toml"))
        .args(args)
        .current_dir(yard.root.path())
        .output()
        .unwrap()
}

fn succeeds(yard: &Yard, args: &[&str]) -> String {
    let output = cli(yard, args);
    assert!(
        output.status.success(),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        yard.log()
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn adding_a_repo_imports_each_issue_once_even_when_repeated() {
    let started = std::time::Instant::now();
    let mut pass = Pass::new("journey-import", Held::Nothing, Model::default());
    let mut repo_table = String::new();
    pass.rig.yard.edit_config(|text| {
        let start = text.find("[repos.\"example/widgets\"]").unwrap();
        let end = start + text[start..].find("\n\n").unwrap() + 2;
        repo_table = text[start..end].to_string();
        text.replace(&repo_table, "[repos]\n\n")
    });
    pass.rig.yard.start();
    succeeds(&pass.rig.yard, &["pause", "--reason", "import the repo"]);
    let first = pass.code_host.file_issue("First widget", "First issue");
    let second = pass.code_host.file_issue("Second widget", "Second issue");
    pass.rig.yard.kill();
    pass.rig
        .yard
        .edit_config(|text| text.replacen("[repos]\n\n", &repo_table, 1));
    pass.rig.yard.start();
    let check = || {
        let tickets = pass.rig.yard.store().list_tickets().unwrap();
        let mut found: Vec<_> = tickets
            .iter()
            .filter(|t| t.repo == REPO)
            .map(|t| (t.github_issue.unwrap().0, t.title.clone()))
            .collect();
        found.sort();
        assert_eq!(
            found,
            vec![
                (first, "First widget".into()),
                (second, "Second widget".into())
            ]
        );
    };
    succeeds(&pass.rig.yard, &["import", "github", REPO]);
    check();
    succeeds(&pass.rig.yard, &["import", "github", REPO]);
    check();
    eprintln!("repo import journey: {:?}", started.elapsed());
}

#[test]
fn setting_an_upload_limit_applies_now_and_after_a_restart() {
    let started = std::time::Instant::now();
    let mut yard = Yard::new("journey-setting", 1, |text| text);
    yard.start();
    let upload = ["file", "begin", "--name", "example.txt", "--size", "2048"];
    succeeds(&yard, &upload);
    succeeds(
        &yard,
        &[
            "set",
            "console.file_max_bytes",
            "1024",
            "--why",
            "limit uploads",
        ],
    );
    let refused = |yard: &Yard| {
        let output = cli(yard, &upload);
        assert!(!output.status.success(), "oversized upload was accepted");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("the most is 1 KB"),
            "unexpected refusal: {error}"
        );
    };
    refused(&yard);
    yard.kill();
    yard.start();
    refused(&yard);
    eprintln!("settings journey: {:?}", started.elapsed());
}
