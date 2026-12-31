//! `console/contract.sh`, the console's fixture contract run alone (t-709):
//! with no page, no node and no Chrome it fails on a fixture that lacks a
//! field `console-api.md` names, and with `--if-changed <ref>` it runs only
//! when the contract, `app.md` or the fixtures changed against the merge base.

use crate::hermetic;

use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A copy of the parts of this crate the contract reads, at `<dir>/yard`:
/// `console/contract.sh`, `console/fixtures/`, the two design indexes and
/// their parts. The
/// page (app.js, app.css, index.html) and the browser tests are left out.
fn crate_copy(dir: &Path) -> PathBuf {
    let yard = dir.join("yard");
    std::fs::create_dir_all(yard.join("console")).unwrap();
    std::fs::create_dir_all(yard.join("docs/design")).unwrap();
    for file in [
        "console/contract.sh",
        "docs/design/console-api.md",
        "docs/design/app.md",
    ] {
        std::fs::copy(Path::new(CRATE).join(file), yard.join(file)).unwrap();
    }
    for folder in [
        "console/fixtures",
        "docs/design/console-api",
        "docs/design/app",
    ] {
        let cp = hermetic::command("cp")
            .arg("-R")
            .arg(Path::new(CRATE).join(folder))
            .arg(yard.join(folder))
            .status()
            .unwrap();
        assert!(cp.success());
    }
    yard
}

fn contract(yard: &Path, args: &[&str]) -> (Output, String) {
    let output = hermetic::command("bash")
        .arg(yard.join("console/contract.sh"))
        .args(args)
        .current_dir(yard)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output, text)
}

/// Drops `builds_busy` from the first host in `fixtures/system.json`, a
/// field the contract's `GET /api/system` table names (`hosts[].builds_busy`)
/// and its self-test leaves alone.
fn drop_a_named_field(yard: &Path) {
    let file = yard.join("console/fixtures/system.json");
    let mut system: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    system["hosts"][0]
        .as_object_mut()
        .unwrap()
        .remove("builds_busy")
        .expect("system.json's first host has builds_busy");
    std::fs::write(&file, serde_json::to_string_pretty(&system).unwrap()).unwrap();
}

fn git(yard: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(args)
        .current_dir(yard)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A git repo at `<dir>` holding the copy, committed on `main`, with a
/// branch `work` checked out at the same commit.
fn repo(dir: &Path) -> PathBuf {
    let yard = crate_copy(dir);
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "base"]);
    git(dir, &["checkout", "-q", "-b", "work"]);
    yard
}

#[test]
fn a_fixture_missing_a_field_the_contract_names_fails_the_fixture_check_alone() {
    let dir = hermetic::TempDir::new("console-contract", "missing-field");
    let yard = crate_copy(&dir);
    drop_a_named_field(&yard);
    let (output, text) = contract(&yard, &[]);
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains("contract.sh: fixtures/system.json: missing hosts[].builds_busy"),
        "{text}"
    );
    // The last line names the scan for yardd (t-1531).
    assert!(
        text.contains("contract.sh: failed: scan:contract\n"),
        "{text}"
    );
}

#[test]
fn if_changed_skips_when_neither_the_contract_nor_the_fixtures_changed() {
    let dir = hermetic::TempDir::new("console-contract", "unchanged");
    let yard = repo(&dir);
    // A change elsewhere in the crate is not the contract's.
    std::fs::write(yard.join("docs/design/other.md"), "# other\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "other"]);
    let (output, text) = contract(&yard, &["--if-changed", "main"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("unchanged against main; skipped"), "{text}");
}

#[test]
fn if_changed_runs_on_a_committed_fixture_change_and_fails_it() {
    let dir = hermetic::TempDir::new("console-contract", "fixture-changed");
    let yard = repo(&dir);
    drop_a_named_field(&yard);
    git(&dir, &["commit", "-q", "-am", "drop a field"]);
    let (output, text) = contract(&yard, &["--if-changed", "main"]);
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains("system.json: missing hosts[].builds_busy"),
        "{text}"
    );
}

#[test]
fn if_changed_runs_when_app_md_or_a_new_fixture_changed() {
    let dir = hermetic::TempDir::new("console-contract", "app-md-changed");
    let yard = repo(&dir);
    let app = yard.join("docs/design/app.md");
    let mut text = std::fs::read_to_string(&app).unwrap();
    text.push_str("\nA new line.\n");
    std::fs::write(&app, text).unwrap();
    let (_, out) = contract(&yard, &["--if-changed", "main"]);
    assert!(!out.contains("skipped"), "{out}");

    git(&dir, &["checkout", "-q", "--", "."]);
    let (_, out) = contract(&yard, &["--if-changed", "main"]);
    assert!(out.contains("skipped"), "{out}");

    // A fixture not yet added to git counts too.
    std::fs::write(yard.join("console/fixtures/new.json"), "{}\n").unwrap();
    let (_, out) = contract(&yard, &["--if-changed", "main"]);
    assert!(!out.contains("skipped"), "{out}");
}

#[test]
fn if_changed_runs_for_each_design_part() {
    let dir = hermetic::TempDir::new("console-contract", "design-parts");
    let yard = repo(&dir);
    for part in [
        "docs/design/console-api/rules.md",
        "docs/design/app/toolkit.md",
    ] {
        let path = yard.join(part);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("\nA new line.\n");
        std::fs::write(path, text).unwrap();
        let (output, out) = contract(&yard, &["--if-changed", "main"]);
        assert!(output.status.success(), "{part}: {out}");
        assert!(out.contains("fixtures match the contract"), "{part}: {out}");
        git(&dir, &["checkout", "-q", "--", "."]);
    }
}

#[test]
fn if_changed_with_a_ref_git_cannot_find_checks_anyway() {
    let dir = hermetic::TempDir::new("console-contract", "no-ref");
    let yard = repo(&dir);
    drop_a_named_field(&yard);
    git(&dir, &["commit", "-q", "-am", "drop a field"]);
    let (output, text) = contract(&yard, &["--if-changed", "no-such-ref"]);
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains("no merge base with no-such-ref; checking anyway"),
        "{text}"
    );
    assert!(
        text.contains("system.json: missing hosts[].builds_busy"),
        "{text}"
    );
}

#[test]
fn if_changed_runs_when_console_api_md_alone_changed() {
    let dir = hermetic::TempDir::new("console-contract", "api-md-changed");
    let yard = repo(&dir);
    let api = yard.join("docs/design/console-api.md");
    let mut text = std::fs::read_to_string(&api).unwrap();
    text.push_str("\nA new line.\n");
    std::fs::write(&api, text).unwrap();
    git(&dir, &["commit", "-q", "-am", "api"]);
    let (_, out) = contract(&yard, &["--if-changed", "main"]);
    assert!(!out.contains("skipped"), "{out}");
}

#[test]
fn a_malformed_fixture_no_section_globs_fails_the_fixture_check() {
    let dir = hermetic::TempDir::new("console-contract", "malformed");
    let yard = repo(&dir);
    std::fs::write(yard.join("console/fixtures/stray-extra.json"), "{not json").unwrap();
    let (output, text) = contract(&yard, &[]);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("fixtures/stray-extra.json:"), "{text}");
}
