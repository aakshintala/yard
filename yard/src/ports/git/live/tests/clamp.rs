//! The clamp of the file-size ceilings after a merge of main (t-896).

use super::*;
use crate::ports::git::{CEILINGS_FILE, CLAMP_SCRIPT};

/// `count` numbered lines, `from` the first.
fn lines(from: usize, count: usize) -> String {
    (from..from + count)
        .map(|n| format!("line {n}\n"))
        .collect()
}

/// Main holds the clamp script, a 1,600-line `big.rs` with its ceiling,
/// and a stale entry of its own above `small.rs`'s size. The ticket's
/// branch grows `big.rs` to 1,700 lines at its end and raises its entry;
/// main then cuts `big.rs`'s first 300 lines and deletes its entry. The
/// union merge keeps the branch's 1,700 above the merged 1,400 lines.
fn raised_then_split() -> (Sandbox, Worktree, CommitSha) {
    let sandbox = Sandbox::new();
    let seed = sandbox.checkout("seed-main");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/file-size-clamp.sh");
    let script = fs::read_to_string(script).unwrap();
    sandbox.write(&seed, CLAMP_SCRIPT, &script);
    sandbox.write(
        &seed,
        ".gitattributes",
        &format!("{CEILINGS_FILE} merge=union\n"),
    );
    sandbox.write(&seed, "yard/src/big.rs", &lines(1, 1600));
    sandbox.write(&seed, "yard/src/small.rs", &lines(1, 10));
    let ceilings = "# t-1: big\n1600 yard/src/big.rs\n# t-2: stale\n900 yard/src/small.rs\n";
    sandbox.write(&seed, CEILINGS_FILE, ceilings);
    sandbox.run(&seed, &["add", "--all"]);
    sandbox.run(&seed, &["commit", "--quiet", "-m", "ceilings"]);
    sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "yard/src/big.rs", &lines(1, 1700));
    let raised = format!("{ceilings}# t-7: grew\n1700 yard/src/big.rs\n");
    sandbox.write(path, CEILINGS_FILE, &raised);
    sandbox.git.commit(&worktree, "t-7: grow").unwrap();
    sandbox.write(&seed, "yard/src/big.rs", &lines(301, 1300));
    sandbox.write(
        &seed,
        CEILINGS_FILE,
        "# t-2: stale\n900 yard/src/small.rs\n",
    );
    sandbox.run(&seed, &["commit", "--quiet", "--all", "-m", "split big.rs"]);
    sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a clean merge");
    };
    (sandbox, worktree, merged)
}

/// file-size.sh on the worktree as a pull request against main: success.
fn ratchet_passes(sandbox: &Sandbox, path: &Path) -> bool {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/file-size.sh");
    let main = sandbox.run(path, &["rev-parse", "origin/main"]);
    crate::testing::command("bash")
        .arg(script)
        .arg(path)
        .env("FILE_SIZE_BASE", main)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn a_merge_that_kept_a_ceiling_above_its_file_is_amended_with_it_clamped() {
    let (sandbox, worktree, merged) = raised_then_split();
    let path = &worktree.path;
    assert!(
        !ratchet_passes(&sandbox, path),
        "the union merge fails the ratchet"
    );
    let clamped = sandbox
        .git
        .clamp_ceilings(&worktree, &merged)
        .unwrap()
        .expect("a clamp");
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), clamped);
    assert_eq!(
        sandbox.git.parents(&worktree, &clamped).unwrap(),
        sandbox.git.parents(&worktree, &merged).unwrap(),
        "the merge is amended, not built on"
    );
    let text = fs::read_to_string(path.join(CEILINGS_FILE)).unwrap();
    // Main's own stale entry is main's to lower; the branch's is clamped.
    let want = "# t-2: stale\n900 yard/src/small.rs\n# t-7: grew\n1400 yard/src/big.rs\n";
    assert_eq!(text, want);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    assert!(ratchet_passes(&sandbox, path), "the clamped merge passes");
    // Nothing left above its size: a second clamp changes nothing.
    assert_eq!(
        sandbox.git.clamp_ceilings(&worktree, &clamped).unwrap(),
        None
    );
}

#[test]
fn a_merge_with_the_jobs_commit_after_it_is_clamped_in_a_commit_on_top() {
    let (sandbox, worktree, merged) = raised_then_split();
    let path = &worktree.path;
    sandbox.write(path, "notes.md", "after\n");
    let after = sandbox.git.commit(&worktree, "t-7: after").unwrap();
    let clamped = sandbox
        .git
        .clamp_ceilings(&worktree, &merged)
        .unwrap()
        .expect("a clamp");
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), clamped);
    assert_eq!(sandbox.git.parents(&worktree, &clamped).unwrap(), [after]);
    assert!(path.join("notes.md").is_file(), "the job's commit is kept");
    let text = fs::read_to_string(path.join(CEILINGS_FILE)).unwrap();
    assert!(text.contains("1400 yard/src/big.rs\n"), "{text}");
    assert!(ratchet_passes(&sandbox, path));
    assert_eq!(
        sandbox.git.clamp_ceilings(&worktree, &merged).unwrap(),
        None
    );
}

#[test]
fn a_main_entry_above_a_file_the_branch_changed_is_clamped_too() {
    let sandbox = Sandbox::new();
    let seed = sandbox.checkout("seed-main");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/file-size-clamp.sh");
    sandbox.write(&seed, CLAMP_SCRIPT, &fs::read_to_string(script).unwrap());
    sandbox.write(
        &seed,
        ".gitattributes",
        &format!("{CEILINGS_FILE} merge=union\n"),
    );
    sandbox.write(&seed, "yard/src/big.rs", &lines(1, 1600));
    sandbox.write(&seed, "yard/src/other.rs", &lines(1, 1600));
    let ceilings = "# t-1: big\n1600 yard/src/big.rs\n# t-1: other\n1600 yard/src/other.rs\n";
    sandbox.write(&seed, CEILINGS_FILE, ceilings);
    sandbox.run(&seed, &["add", "--all"]);
    sandbox.run(&seed, &["commit", "--quiet", "-m", "ceilings"]);
    sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // The branch shrinks big.rs only.
    sandbox.write(&worktree.path, "yard/src/big.rs", &lines(1, 1400));
    sandbox.git.commit(&worktree, "t-7: shrink").unwrap();
    // Main changes the ceilings file, so the merge does.
    sandbox.write(&seed, "yard/src/other.rs", &lines(1, 1590));
    sandbox.write(
        &seed,
        CEILINGS_FILE,
        &format!("{ceilings}# t-3: new\n900 yard/src/new.rs\n"),
    );
    sandbox.run(&seed, &["commit", "--quiet", "--all", "-m", "main moves"]);
    sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a clean merge");
    };

    sandbox
        .git
        .clamp_ceilings(&worktree, &merged)
        .unwrap()
        .expect("a clamp");

    let text = fs::read_to_string(worktree.path.join(CEILINGS_FILE)).unwrap();
    assert!(text.contains("1400 yard/src/big.rs\n"), "{text}");
    assert!(!text.contains("1600 yard/src/big.rs"), "{text}");
    // other.rs is main's: its entry is not the branch's to lower.
    assert!(text.contains("1600 yard/src/other.rs\n"), "{text}");
}

#[test]
fn a_merge_that_left_the_ceilings_file_alone_is_not_clamped() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "mine", "one\n");
    sandbox.git.commit(&worktree, "t-7: mine").unwrap();
    sandbox.push_to_main("other", "theirs", "two\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a clean merge");
    };
    assert_eq!(
        sandbox.git.clamp_ceilings(&worktree, &merged).unwrap(),
        None
    );
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), merged);
}
