//! Ticket 25's fixture check (t-309): every file under `yard/console/fixtures/` is either read
//! by the app's own code or tests, by `fixture!("<path>")` or a quoted `fixtures/<path>`, or is
//! in [`LEFT_OUT`] with the reason the app does not read it. A new console fixture the app
//! neither reads nor lists fails here, and so does a listed one that is gone or has since been
//! read. That the fixtures match the server's reads is `yard/tests/console_contract.rs` and
//! `yard/console/check.sh` (P-4552).

use std::fs;
use std::path::{Path, PathBuf};

/// Fixtures the app does not read, each with its reason.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "activity.json",
        "the app has no read of GET /api/activity: a ticket's steps come from its own read",
    ),
    (
        "activity-all.json",
        "the app has no read of GET /api/activity: a ticket's steps come from its own read",
    ),
    (
        "status.json",
        "the app has no read of GET /api/status: its health dot reads GET /api/system",
    ),
    (
        "skills.json",
        "the app does not read GET /api/skills yet: the composer's `/` is the next slice after t-3264",
    ),
    (
        "roles/flywheel/activations.json",
        "the app does not draw a role's usage per day",
    ),
    (
        "roles/surveyor/activations.json",
        "the app does not draw a role's usage per day",
    ),
    (
        "roles/switchyard/activations.json",
        "the app does not draw a role's usage per day",
    ),
    (
        "files/1",
        "the app draws a file's bytes unread: its tests serve their own",
    ),
    (
        "files/3",
        "the app draws a file's bytes unread: its tests serve their own",
    ),
    (
        "files/5",
        "the app draws a file's bytes unread: its tests serve their own",
    ),
    (
        "pages.json",
        "the app does not read live pages yet: their screen is the next slice of t-3341",
    ),
    (
        "pages/cost.json",
        "the app does not read live pages yet: their screen is the next slice of t-3341",
    ),
    (
        "pages/old-counts.json",
        "the app does not read live pages yet: their screen is the next slice of t-3341",
    ),
    (
        "topics/1.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/2.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/95.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/100.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/101.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/102.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
    (
        "topics/103.json",
        "the page reads a thread from threads/<id>.json (app.js); the app does the same",
    ),
];

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard/console/fixtures")
}

/// Every file under `dir`, as a path relative to it with `/`.
fn files(dir: &Path, below: &str, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{below}{}", entry.file_name().to_string_lossy());
        if entry.file_type().unwrap().is_dir() {
            files(&entry.path(), &format!("{name}/"), out);
        } else {
            out.push(name);
        }
    }
}

/// The source of every file under `src/` but this one.
fn sources() -> String {
    fn walk(dir: &Path, out: &mut String) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("fixture_audit.rs")
            {
                out.push_str(&fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut out = String::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    out
}

fn read_in(source: &str, path: &str) -> bool {
    source.contains(&format!("fixture!(\"{path}\")"))
        || source.contains(&format!("fixtures/{path}\""))
}

/// What is wrong: a fixture neither read nor listed, a listed one that is gone, one that is
/// read as well, and one with no reason.
fn problems(files: &[String], source: &str, left_out: &[(&str, &str)]) -> Vec<String> {
    let mut found = Vec::new();
    for f in files {
        if !read_in(source, f) && !left_out.iter().any(|(p, _)| p == f) {
            found.push(format!(
                "{f}: the app neither reads it nor lists it as left out"
            ));
        }
    }
    for (p, why) in left_out {
        if !files.iter().any(|f| f == p) {
            found.push(format!(
                "{p}: listed as left out, but there is no such fixture"
            ));
        } else if read_in(source, p) {
            found.push(format!("{p}: listed as left out, but the app reads it"));
        }
        if why.trim().is_empty() {
            found.push(format!("{p}: listed with no reason"));
        }
    }
    found
}

#[test]
fn every_console_fixture_is_read_by_the_app_or_left_out_with_its_reason() {
    let mut all = Vec::new();
    files(&fixtures_dir(), "", &mut all);
    all.sort();
    assert!(all.len() > 90, "the fixtures were found: {}", all.len());
    let found = problems(&all, &sources(), LEFT_OUT);
    assert!(
        found.is_empty(),
        "unchecked fixtures:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_reports_a_fixture_nobody_reads_one_listed_in_vain_and_one_with_no_reason() {
    let source = r#"fixture!("a.json") include_str!("/../yard/console/fixtures/b/c.json")"#;
    let all = ["a.json", "b/c.json", "d.json", "e.json"].map(String::from);
    assert!(problems(&all, source, &[("d.json", "why"), ("e.json", "why")]).is_empty());
    // A new fixture: neither read nor listed.
    assert_eq!(
        problems(&all, source, &[("d.json", "why")]),
        ["e.json: the app neither reads it nor lists it as left out"]
    );
    // A listed one that was deleted, one the app now reads, and one with no reason.
    let found = problems(
        &all,
        source,
        &[
            ("d.json", ""),
            ("e.json", "why"),
            ("gone.json", "why"),
            ("a.json", "why"),
        ],
    );
    assert_eq!(
        found,
        [
            "d.json: listed with no reason",
            "gone.json: listed as left out, but there is no such fixture",
            "a.json: listed as left out, but the app reads it",
        ]
    );
}
