//! `yard post` run as a sender's shell runs it (t-1896): when the redactor
//! masked part of the stored post, one line on standard error says what and
//! how many, never the value; standard output is what it was, with or
//! without `--json`.

use crate::hermetic;
use crate::roles_d;

use std::path::{Path, PathBuf};
use std::process::Output;

/// The notice for a post with two configured host names and one home path.
const NOTICE: &str = "yard: masked in the stored post: [host] x2, ~ x1. The reader sees the \
                      mask; if they need the value, tell them how to get it.";

/// A fresh directory holding the example config, its tables moved to
/// `roles.d`, with a database of its own.
fn setup(name: &str) -> PathBuf {
    let dir = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = roles_d::move_tables(&dir, include_str!("../yard.example.toml"));
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    dir
}

/// `yard post --text <text>` from `surveyor` to the owner, run directly.
fn post(dir: &Path, json: bool, text: &str) -> Output {
    let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
    command
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .arg("--direct");
    if json {
        command.arg("--json");
    }
    command
        .args([
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", text,
        ])
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .output()
        .unwrap()
}

fn lines(output: &[u8]) -> Vec<String> {
    String::from_utf8(output.to_vec())
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_masked_post_says_what_it_masked_on_standard_error_only() {
    let dir = setup("masked-post-notice");
    // 100.64.0.1 is the example config's worker_listen: a configured address.
    let text = "allow 100.64.0.1 on port 22, from /home/someone/repo, to 100.64.0.1";

    let plain = post(&dir, false, text);
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert_eq!(lines(&plain.stdout), ["1"]);
    assert!(
        lines(&plain.stderr).contains(&NOTICE.to_string()),
        "{:?}",
        lines(&plain.stderr)
    );

    let json = post(&dir, true, text);
    assert!(
        json.status.success(),
        "{}",
        String::from_utf8_lossy(&json.stderr)
    );
    // With --json, standard output is the stored post as JSON: the second
    // post of this database, its body masked.
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["id"], 2, "{value}");
    assert_eq!(
        value["body"],
        "allow [host] on port 22, from ~/repo, to [host]"
    );
    assert!(
        lines(&json.stderr).contains(&NOTICE.to_string()),
        "{:?}",
        lines(&json.stderr)
    );

    for stderr in [&plain.stderr, &json.stderr] {
        let stderr = String::from_utf8_lossy(stderr);
        assert!(
            !stderr.contains("100.64.0.1") && !stderr.contains("someone"),
            "{stderr}"
        );
    }
}

#[test]
fn a_post_with_nothing_masked_prints_no_notice() {
    let dir = setup("masked-post-none");
    let plain = post(&dir, false, "nothing to hide, and [host] typed by hand");
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert_eq!(lines(&plain.stdout), ["1"]);
    assert!(!String::from_utf8_lossy(&plain.stderr).contains("masked"));
}
