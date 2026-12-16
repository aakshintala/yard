//! `scripts/quarantine-check.sh` (t-897): a branch fails when its
//! quarantine.txt has a line main's history removed.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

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

fn write(root: &Path, text: &str) {
    let full = root.join("yard/scripts/quarantine.txt");
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, text).unwrap();
}

#[test]
fn a_branch_that_brings_back_a_line_main_removed_fails() {
    let root = hermetic::temp_path("quarantine-check-bring-back");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    git(&root, &["checkout", "-qb", "branch"]);
    write(&root, "a::b t-1\nc::d t-2\ne::f t-3\n");
    git(&root, &["commit", "-qam", "branch adds"]);
    git(&root, &["checkout", "-q", "main"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    let removed_by = head(&root);
    git(&root, &["checkout", "-q", "branch"]);
    git(
        &root,
        &[
            "merge",
            "-q",
            "-s",
            "ours",
            "main",
            "-m",
            "merge main, keep ours",
        ],
    );

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_BASE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "should fail: {text}");
    assert!(text.contains("a::b t-1"), "names the line: {text}");
    assert!(
        text.contains(&removed_by),
        "names the removing commit {removed_by}: {text}"
    );
}

#[test]
fn a_branch_adding_a_brand_new_line_passes() {
    let root = hermetic::temp_path("quarantine-check-new-line");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    git(&root, &["checkout", "-qb", "branch"]);
    write(&root, "c::d t-2\ne::f t-3\n");
    git(&root, &["commit", "-qam", "branch adds e::f"]);

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_BASE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "should pass: {text}");
}

#[test]
fn on_main_a_brought_back_line_only_warns() {
    let root = hermetic::temp_path("quarantine-check-main-warns");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    write(&root, "c::d t-2\n");
    git(&root, &["commit", "-qam", "main removes a::b"]);
    let removed_by = head(&root);
    write(&root, "a::b t-1\nc::d t-2\n");
    git(&root, &["commit", "-qam", "a squash brings a::b back"]);

    let out = hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/quarantine-check.sh"))
        .arg(&root)
        .env("FILE_SIZE_MODE", "main")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "should only warn: {text}");
    assert!(
        text.contains("warning") && text.contains("a::b t-1") && text.contains(&removed_by),
        "{text}"
    );
}
