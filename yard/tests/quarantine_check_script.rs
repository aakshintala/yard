//! `scripts/quarantine-check.sh` (t-897, t-969, t-983, t-3394): a branch fails
//! when it has a quarantine entry file, in either workspace's folder, whose
//! path main's history deleted, unless the entry names a `t-<n>` ticket that
//! no version of it in main's history named.

use crate::hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const DIR: &str = "yard/scripts/quarantine/yard";

fn git(root: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn head(root: &Path) -> String {
    let output = hermetic::command("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim()[..12].to_string()
}

fn add(root: &Path, name: &str, ticket: &str) {
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), format!("{ticket}\n")).unwrap();
}

fn remove(root: &Path, name: &str) {
    std::fs::remove_file(root.join(DIR).join(name)).unwrap();
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

/// A repo whose main has entries `a::b` and `c::d`.
fn repo(name: &str) -> PathBuf {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    add(&root, "a::b", "t-1");
    add(&root, "c::d", "t-2");
    std::fs::write(root.join("yard/scripts/quarantine/README"), "the rule\n").unwrap();
    commit(&root, "base");
    root
}

fn check(root: &Path, env: (&str, &str)) -> (bool, String) {
    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(root)
        .env(env.0, env.1)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

#[test]
fn a_branch_that_recreates_an_entry_main_deleted_fails() {
    let root = repo("quarantine-check-bring-back");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    let removed_by = head(&root);
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    add(&root, "a::b", "t-1");
    commit(&root, "branch recreates a::b");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(!ok, "should fail: {text}");
    assert!(
        text.contains(&format!("{DIR}/a::b")),
        "names the entry: {text}"
    );
    assert!(
        text.contains(&removed_by),
        "names the deleting commit {removed_by}: {text}"
    );
}

#[test]
fn a_branch_adding_a_brand_new_entry_passes() {
    let root = repo("quarantine-check-new-entry");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "e::f", "t-3");
    commit(&root, "branch adds e::f");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(ok, "should pass: {text}");
}

#[test]
fn a_branch_cut_before_a_removal_that_merges_it_passes() {
    let root = repo("quarantine-check-merges-removal");
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "e::f", "t-3");
    commit(&root, "branch adds e::f");
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    assert!(!root.join(DIR).join("a::b").exists());

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(ok, "should pass: {text}");
}

#[test]
fn on_main_a_brought_back_entry_only_warns() {
    let root = repo("quarantine-check-main-warns");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    let removed_by = head(&root);
    add(&root, "a::b", "t-1");
    commit(&root, "a squash brings a::b back");

    let (ok, text) = check(&root, ("QUARANTINE_MODE", "main"));
    assert!(ok, "should only warn: {text}");
    assert!(
        text.contains("warning") && text.contains("a::b") && text.contains(&removed_by),
        "{text}"
    );
}

#[test]
fn an_app_entry_main_deleted_that_comes_back_fails() {
    let root = repo("quarantine-check-app-bring-back");
    let app = root.join("yard/scripts/quarantine/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("ui::x"), "t-4\n").unwrap();
    commit(&root, "main adds ui::x");
    std::fs::remove_file(app.join("ui::x")).unwrap();
    commit(&root, "main removes ui::x");
    git(&root, &["checkout", "-qb", "branch"]);
    std::fs::write(app.join("ui::x"), "t-4\n").unwrap();
    commit(&root, "branch recreates ui::x");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(!ok, "should fail: {text}");
    assert!(
        text.contains("yard/scripts/quarantine/app/ui::x"),
        "names the entry: {text}"
    );
}

/// F-4429: main deleted the entry when entries were files straight in
/// `quarantine/`, before the workspace folders; moving it into a folder does
/// not hide that.
#[test]
fn an_entry_main_deleted_at_its_old_place_and_a_branch_adds_in_a_folder_fails() {
    let root = repo("quarantine-check-old-place");
    let old = root.join("yard/scripts/quarantine/old::tests::fixed");
    std::fs::write(&old, "t-6\n").unwrap();
    commit(&root, "main has an entry at the old place");
    std::fs::remove_file(&old).unwrap();
    commit(&root, "main deletes it");
    let removed_by = head(&root);
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "old::tests::fixed", "t-6");
    commit(&root, "branch adds it in the yard folder");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(!ok, "should fail: {text}");
    assert!(
        text.contains(&format!("{DIR}/old::tests::fixed")) && text.contains(&removed_by),
        "{text}"
    );
}

/// t-3394: a deleted entry comes back under a ticket main never named for it.
#[test]
fn a_brought_back_entry_under_a_new_ticket_passes() {
    let root = repo("quarantine-check-new-ticket");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    add(&root, "a::b", "t-9");
    commit(&root, "branch brings a::b back under t-9");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(ok, "should pass: {text}");
}

/// t-3394: main repointed a::b from t-1 to t-5 before deleting it, so a branch
/// that brings it back under either ticket fails.
#[test]
fn a_brought_back_entry_under_a_ticket_main_named_for_it_fails() {
    let root = repo("quarantine-check-repointed");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    add(&root, "a::b", "t-5");
    commit(&root, "main repoints a::b to t-5");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);

    for ticket in ["t-1", "t-5"] {
        add(&root, "a::b", ticket);
        let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
        assert!(
            !ok,
            "{ticket} was named for a::b on main, should fail: {text}"
        );
    }
}

/// t-3394: a brought-back entry must open with a ticket.
#[test]
fn a_brought_back_entry_whose_first_line_is_not_a_ticket_fails() {
    let root = repo("quarantine-check-not-ticket");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);

    for first in ["", "fix the flake"] {
        add(&root, "a::b", first);
        let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
        assert!(
            !ok,
            "first line {first:?} is not a ticket, should fail: {text}"
        );
    }
}

/// t-3394: a history that cannot be read fails the entry; it is not read as
/// "no old ticket". The blob of main's old version is removed from the object
/// store, so the check cannot see which ticket main named.
#[test]
fn a_brought_back_entry_whose_history_cannot_be_read_fails() {
    let root = repo("quarantine-check-unreadable");
    git(&root, &["checkout", "-qb", "branch"]);
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(&root, &["checkout", "-q", "branch"]);
    git(&root, &["merge", "-q", "main", "-m", "merge main"]);
    add(&root, "a::b", "t-9");
    commit(&root, "branch brings a::b back under t-9");
    let blob = rev(&root, &format!("main~1:{DIR}/a::b"));
    std::fs::remove_file(root.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(!ok, "should fail: {text}");
    assert!(text.contains("cannot read"), "{text}");
}

/// F-9970: a side branch repointed a::b to t-5, then main merged it keeping
/// main's deletion. The side's version sits only behind the merge's second
/// parent, so a history walk that follows first parents never reads t-5; a
/// branch that brings a::b back under t-5 must still fail.
#[test]
fn a_brought_back_entry_under_a_ticket_a_merged_side_named_fails() {
    let root = repo("quarantine-check-merged-side");
    git(&root, &["checkout", "-qb", "side"]);
    add(&root, "a::b", "t-5");
    commit(&root, "side repoints a::b to t-5");
    git(&root, &["checkout", "-q", "main"]);
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    git(
        &root,
        &[
            "merge",
            "-q",
            "-s",
            "ours",
            "side",
            "-m",
            "merge side, keep the deletion",
        ],
    );
    assert!(!root.join(DIR).join("a::b").exists());
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "a::b", "t-5");

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(
        !ok,
        "t-5 was named for a::b on a merged side, should fail: {text}"
    );
}

/// F-9971: a shallow base hides history older than its boundary, so a
/// brought-back entry cannot be checked against it and fails.
#[test]
fn a_brought_back_entry_on_a_shallow_base_fails() {
    let root = repo("quarantine-check-shallow");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    let base = rev(&root, "main");
    git(&root, &["checkout", "-qb", "branch"]);
    add(&root, "a::b", "t-9");
    commit(&root, "branch brings a::b back under t-9");
    std::fs::write(root.join(".git/shallow"), format!("{base}\n")).unwrap();

    let (ok, text) = check(&root, ("QUARANTINE_BASE", "main"));
    assert!(!ok, "a shallow base should fail: {text}");
    assert!(text.contains("shallow"), "{text}");
}

/// F-9972: on main an entry whose old version cannot be read is an error, not
/// a warning, so the check exits non-zero.
#[test]
fn on_main_an_unreadable_history_fails() {
    let root = repo("quarantine-check-main-unreadable");
    remove(&root, "a::b");
    commit(&root, "main removes a::b");
    add(&root, "a::b", "t-9");
    commit(&root, "main brings a::b back under t-9");
    let blob = rev(&root, &format!("HEAD~2:{DIR}/a::b"));
    std::fs::remove_file(root.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();

    let (ok, text) = check(&root, ("QUARANTINE_MODE", "main"));
    assert!(!ok, "unreadable history on main should fail: {text}");
    assert!(text.contains("cannot read"), "{text}");
}

fn rev(root: &Path, spec: &str) -> String {
    let output = hermetic::command("git")
        .args(["rev-parse", spec])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git rev-parse {spec}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}
