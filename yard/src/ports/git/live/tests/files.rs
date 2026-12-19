//! Files and paths at a commit, and the worktree diff.

use super::*;

#[test]
fn has_line_finds_a_trimmed_line_of_a_file_at_the_commit_only() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        "src/a.rs",
        "fn f() {\n    let n = s.split(',');\n}\n",
    );
    let first = sandbox.git.commit(&worktree, "t-7: split").unwrap();
    sandbox.write(
        &worktree.path,
        "src/a.rs",
        "fn f() {\n    let n = parse(s);\n}\n",
    );
    let second = sandbox.git.commit(&worktree, "t-7: parse").unwrap();
    let has = |commit: &CommitSha, path: &str, line: &str| {
        sandbox.git.has_line(&worktree, commit, path, line).unwrap()
    };
    // Compared after trimming whitespace at both ends.
    assert!(has(&first, "src/a.rs", "let n = s.split(',');  "));
    assert!(has(&first, "./src//a.rs", "\tlet n = s.split(',');"));
    // The fix replaced the line: the commit it verified no longer holds it.
    assert!(!has(&second, "src/a.rs", "let n = s.split(',');"));
    assert!(has(&second, "src/a.rs", "let n = parse(s);"));
    // Part of a line, an empty quote, a missing file and a directory hold none.
    assert!(!has(&second, "src/a.rs", "parse(s)"));
    assert!(!has(&second, "src/a.rs", "  "));
    assert!(!has(&second, "src/gone.rs", "let n = parse(s);"));
    assert!(!has(&second, "src", "let n = parse(s);"));
    // A path with `..` is not the file it normalizes to.
    assert!(!has(&second, "src/../src/a.rs", "let n = parse(s);"));
    assert!(!has(&second, "src/b/../a.rs", "let n = parse(s);"));
    // A commit the worktree cannot read is an error, not a missing line.
    let unknown = CommitSha("0".repeat(40));
    assert!(
        sandbox
            .git
            .has_line(&worktree, &unknown, "src/a.rs", "x")
            .is_err()
    );
}

/// D-506-1: main holds a citation when the file is at `origin/<main>`
/// and holds every quote anywhere in its text; the branch's own copy
/// does not count.
#[test]
fn main_holds_reads_the_file_at_main_not_the_branch() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("other", "src/a.rs", "fn f() {\n    let n = parse(s);\n}\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        "src/a.rs",
        "fn f() {\n    let n = s.split(',');\n}\n",
    );
    sandbox.write(&worktree.path, "src/b.rs", "branch only\n");
    sandbox.git.commit(&worktree, "t-7: split").unwrap();
    let holds = |path: &str, quotes: &[&str]| {
        let quotes: Vec<String> = quotes.iter().map(|q| q.to_string()).collect();
        sandbox.git.main_holds(&worktree, path, &quotes).unwrap()
    };
    assert!(holds("src/a.rs", &[]));
    assert!(holds("src/a.rs", &[" parse(s) ", "fn f()"]));
    assert!(!holds("src/a.rs", &["s.split(',')"]));
    assert!(!holds("src/a.rs", &["parse(s)", "s.split(',')"]));
    assert!(!holds("src/b.rs", &[]));
    assert!(!holds("src", &[]));
}

/// t-1024: the merge-base holds a citation when the file is there with
/// every quote, and no cited line of the commit's copy is one the branch
/// added or changed; a file only the branch has is not held.
#[test]
fn base_holds_reads_the_merge_base_and_the_branch_s_added_lines() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("other", "src/a.rs", "fn f() {\n    let n = parse(s);\n}\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        "src/a.rs",
        "fn f() {\n    check(s);\n    let n = parse(s);\n}\n",
    );
    sandbox.write(&worktree.path, "src/b.rs", "branch only\n");
    let head = sandbox.git.commit(&worktree, "t-7: check").unwrap();
    let holds = |path: &str, lines: &[u32], quotes: &[&str]| {
        let quotes: Vec<String> = quotes.iter().map(|q| q.to_string()).collect();
        let git = &sandbox.git;
        git.base_holds(&worktree, &head, path, lines, &quotes)
            .unwrap()
    };
    assert!(holds("src/a.rs", &[], &[]));
    assert!(holds("src/a.rs", &[1, 3, 4], &["parse(s)"]));
    assert!(!holds("src/a.rs", &[2], &[]));
    // Lines past the end of the file are no code the base holds.
    assert!(!holds("src/a.rs", &[40], &[]));
    assert!(!holds("src/a.rs", &[3, 4, 5], &[]));
    assert!(!holds("src/a.rs", &[1, 2], &[]));
    assert!(!holds("src/a.rs", &[], &["check(s)"]));
    assert!(!holds("src/b.rs", &[], &[]));
    assert!(!holds("src/b.rs", &[1], &[]));
}

/// t-1024: `base_holds` reads main as it is now: a branch that merged a
/// newer main while the lane's `origin/main` ref is stale has that main as
/// its base, so main's new line is not the branch's.
#[test]
fn base_holds_fetches_main_before_it_finds_the_base() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "src/a.rs", "one\ntwo\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    let stale = sandbox.run(path, &["rev-parse", "refs/remotes/origin/main"]);
    sandbox.push_to_main("second", "src/a.rs", "one\ntwo\nthree\n");
    sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
    sandbox.run(path, &["merge", "--quiet", "--no-edit", "FETCH_HEAD"]);
    sandbox.run(
        path,
        &["update-ref", "refs/remotes/origin/main", stale.trim()],
    );
    let head = CommitSha(sandbox.run(path, &["rev-parse", "HEAD"]).trim().to_string());
    assert!(
        sandbox
            .git
            .base_holds(&worktree, &head, "src/a.rs", &[3], &[])
            .unwrap()
    );
}

/// D-506-1: main is read as it is when asked, not as the lane last
/// fetched it: code main removed since, or a file it added since, is
/// judged on what main has now.
#[test]
fn main_holds_reads_main_as_it_is_now() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "src/a.rs", "fn f() {\n    let n = parse(s);\n}\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // Main moves after the lane was made: a line goes, a file arrives.
    sandbox.push_to_main("second", "src/a.rs", "fn f() {\n    let n = read(s);\n}\n");
    sandbox.push_to_main("third", "src/new.rs", "fn g() {}\n");
    let holds = |path: &str, quotes: &[&str]| {
        let quotes: Vec<String> = quotes.iter().map(|q| q.to_string()).collect();
        sandbox.git.main_holds(&worktree, path, &quotes).unwrap()
    };
    assert!(!holds("src/a.rs", &["parse(s)"]));
    assert!(holds("src/a.rs", &["read(s)"]));
    assert!(holds("src/new.rs", &["fn g()"]));
}

/// t-978: `main_dir` reads main's directory as it is now, not the branch's
/// nor main as the lane last fetched it; `dir_at` reads the branch's commit.
/// Only the regular files directly in the directory are read.
#[test]
fn main_dir_reads_main_as_it_is_now_and_dir_at_reads_the_commit() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "scripts/q/a::one", "t-1\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "scripts/q/b::two", "t-2\n");
    let head = sandbox.git.commit(&worktree, "t-7: entry").unwrap();
    // The branch moves on after the sighting: `head` still reads as it was.
    sandbox.write(&worktree.path, "scripts/q/c::three", "t-5\n");
    let later = sandbox.git.commit(&worktree, "t-7: entry again").unwrap();
    sandbox.push_to_main("second", "scripts/q/d::four", "t-3\nwhy\n");
    sandbox.push_to_main("nested", "scripts/q/sub/deep", "t-9\n");
    let entry = |name: &str, text: &str| (name.to_string(), text.to_string());
    let main = |dir: &str| sandbox.git.main_dir(&worktree, dir).unwrap();
    assert_eq!(
        main("scripts/q"),
        [entry("a::one", "t-1\n"), entry("d::four", "t-3\nwhy\n")]
    );
    assert!(main("scripts/gone").is_empty());
    let dir = |commit: &CommitSha| sandbox.git.dir_at(&worktree, commit, "scripts/q").unwrap();
    assert_eq!(
        dir(&head),
        [entry("a::one", "t-1\n"), entry("b::two", "t-2\n")]
    );
    assert_eq!(
        dir(&later),
        [
            entry("a::one", "t-1\n"),
            entry("b::two", "t-2\n"),
            entry("c::three", "t-5\n")
        ]
    );
    let unknown = CommitSha("0".repeat(40));
    assert!(
        sandbox
            .git
            .dir_at(&worktree, &unknown, "scripts/q")
            .is_err()
    );
}

#[test]
fn on_main_keeps_only_the_paths_main_has_whatever_the_branch_holds() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("other", "docs/workflow.md", "rules\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // A file only the branch has is not at the base head.
    sandbox.write(&worktree.path, "AGENTS.md", "branch only\n");
    sandbox.git.commit(&worktree, "t-7: add a doc").unwrap();

    let paths = ["AGENTS.md", "docs/workflow.md", "docs/gone.md"].map(str::to_string);
    assert_eq!(
        sandbox.git.on_main(&worktree, &paths).unwrap(),
        ["docs/workflow.md"]
    );
    assert!(sandbox.git.on_main(&worktree, &[]).unwrap().is_empty());
}

/// A file pushed to main after the clone last fetched is found: the
/// read fetches first. A file only on a lane's branch, a directory and
/// a missing path are not.
#[test]
fn exists_on_base_fetches_and_finds_only_files_on_main() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "docs/branch.md", "branch only\n");
    sandbox.git.commit(&worktree, "t-7: add a doc").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.push_to_main("other", "docs/units.md", "seconds\n");

    let on_base = |path: &str| sandbox.git.exists_on_base(REPO, path).unwrap();
    assert!(on_base("docs/units.md"));
    assert!(!on_base("docs/branch.md"));
    assert!(!on_base("docs"));
    assert!(!on_base("docs/gone.md"));
}

/// Git names `docs/units.md` however the caller spells it, and a symlink
/// is no document even though git lists it as a blob.
#[test]
fn exists_on_base_takes_any_spelling_of_a_path_and_refuses_a_symlink() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("other", "docs/units.md", "seconds\n");
    let other = sandbox.checkout("linker");
    std::os::unix::fs::symlink("gone.md", other.join("docs-link.md")).unwrap();
    sandbox.run(&other, &["add", "docs-link.md"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "dangling link"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);

    let on_base = |path: &str| sandbox.git.exists_on_base(REPO, path).unwrap();
    assert!(on_base("./docs/units.md"));
    assert!(on_base("docs//units.md"));
    assert!(!on_base("docs-link.md"));
    assert!(!on_base("./"));
}

#[test]
fn on_main_fails_when_the_base_ref_cannot_be_read() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let clone = worktree.path.clone();
    sandbox.run(&clone, &["update-ref", "-d", "refs/remotes/origin/main"]);

    let paths = ["docs/workflow.md".to_string()];
    let error = sandbox.git.on_main(&worktree, &paths).unwrap_err();
    // Git's own error, not an empty list that calls every doc absent.
    let shown = error.to_string();
    assert!(
        shown.contains("ls-tree") && shown.contains("origin/main"),
        "{shown}"
    );
}

#[test]
fn changed_paths_names_both_sides_of_a_rename_and_paths_git_would_quote() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("other", "yard/src/store/old.rs", "old\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = worktree.path.clone();
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::create_dir_all(path.join("yard/src/store")).unwrap();
    sandbox.write(&path, "yard/src/store/caf\u{e9}.rs", "x\n");
    sandbox.write(&path, "yard/src/store/tab\tname.rs", "x\n");
    // Last: git mv prunes the directory it empties.
    sandbox.run(&path, &["mv", "yard/src/store/old.rs", "docs/old.rs"]);
    sandbox.run(&path, &["add", "-A"]);
    sandbox.run(&path, &["commit", "--quiet", "-m", "move and add"]);

    let paths = sandbox.git.changed_paths(&worktree).unwrap();
    for expected in [
        "yard/src/store/old.rs",
        "docs/old.rs",
        "yard/src/store/caf\u{e9}.rs",
        "yard/src/store/tab\tname.rs",
    ] {
        assert!(
            paths.contains(&expected.to_string()),
            "{expected} not in {paths:?}"
        );
    }
}

/// `pushed_paths` reads the commits of the source it is given, one by
/// one: an edit a later commit reverts is still in the push, a commit
/// that is not the worktree's head is read as itself, and a source git
/// cannot read is an error, not an empty list.
#[test]
fn pushed_paths_reads_the_commits_of_the_source() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = worktree.path.clone();
    sandbox.write(&path, "src/lib.rs", "one\n");
    sandbox.git.commit(&worktree, "t-7: code").unwrap();
    let code = sandbox.git.current_head(&worktree).unwrap();
    sandbox.write(&path, ".github/workflows/ci.yml", "on: push\n");
    sandbox.git.commit(&worktree, "t-7: ci").unwrap();
    let workflow = sandbox.git.current_head(&worktree).unwrap();
    sandbox.run(&path, &["rm", "--quiet", ".github/workflows/ci.yml"]);
    sandbox.git.commit(&worktree, "t-7: revert ci").unwrap();

    // At the head the net diff holds no workflow; the commits do.
    let net = sandbox.git.changed_paths(&worktree).unwrap();
    assert!(
        !net.iter().any(|path| path.starts_with(".github")),
        "{net:?}"
    );
    let head = sandbox.git.pushed_paths(&worktree, "HEAD").unwrap();
    assert!(
        head.contains(&".github/workflows/ci.yml".to_string()),
        "{head:?}"
    );
    // A source that is not the head is read as itself.
    let earlier = sandbox.git.pushed_paths(&worktree, &code.0).unwrap();
    assert_eq!(earlier, vec!["src/lib.rs".to_string()]);
    let named = sandbox.git.pushed_paths(&worktree, &workflow.0).unwrap();
    assert!(
        named.contains(&".github/workflows/ci.yml".to_string()),
        "{named:?}"
    );
    // One git cannot read is an error.
    for bad in [
        "0123456789abcdef0123456789abcdef01234567",
        "no-such-ref",
        "--all",
        "",
    ] {
        assert!(sandbox.git.pushed_paths(&worktree, bad).is_err(), "{bad}");
    }
}

/// A commit another ticket pushed (one this clone has not fetched) is read
/// by `pushed_paths` from this ticket's worktree, as the overlap check does.
#[test]
fn pushed_paths_reads_a_commit_another_ticket_pushed() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let other = sandbox.checkout("other-ticket");
    sandbox.write(&other, "src/other.rs", "x\n");
    sandbox.run(&other, &["add", "src/other.rs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "t-8: code"]);
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/yard/t-8"],
    );
    let pushed = sandbox.run(&other, &["rev-parse", "HEAD"]);
    let paths = sandbox.git.pushed_paths(&worktree, pushed.trim()).unwrap();
    assert_eq!(paths, vec!["src/other.rs".to_string()]);
}

/// t-1103: a ticket that merged main has not changed what main brought
/// in. Ticket A changes `src/a.rs`, then merges main, where main changed
/// `src/f.rs`. Ticket B edited `src/f.rs`, so its merge of main conflicts
/// there. The overlap gate (`overlap_ahead`) keeps the conflicted files that
/// A's pushed paths hold: none, so B does not wait for A.
#[test]
fn a_merge_of_main_does_not_count_as_the_ticket_changing_what_main_did() {
    let sandbox = Sandbox::new();
    let a = sandbox.git.worktree(REPO, TICKET).unwrap();
    let b = sandbox.git.worktree(REPO, TicketId(8)).unwrap();
    sandbox.write(&a.path, "src/a.rs", "a\n");
    sandbox.git.commit(&a, "t-7: a").unwrap();
    sandbox.write(&b.path, "src/f.rs", "b\n");
    sandbox.git.commit(&b, "t-8: f").unwrap();
    sandbox.push_to_main("other", "src/f.rs", "main\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&a).unwrap() else {
        panic!("expected a merge");
    };
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&b).unwrap() else {
        panic!("expected a conflict");
    };
    assert_eq!(paths, vec!["src/f.rs".to_string()]);

    let changed = sandbox.git.pushed_paths(&b, &merged.0).unwrap();
    assert_eq!(changed, vec!["src/a.rs".to_string()]);
    let overlap: Vec<String> = paths
        .iter()
        .filter(|file| changed.contains(file))
        .cloned()
        .collect();
    assert!(overlap.is_empty(), "{overlap:?}");
}

/// t-1103: a conflict A resolved in a merge of main counts as A changing
/// the file, and B, conflicting on it, waits for A.
#[test]
fn a_conflict_resolution_in_a_merge_of_main_counts_as_the_ticket_changing_the_file() {
    let sandbox = Sandbox::new();
    let a = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&a.path, "src/f.rs", "a\n");
    sandbox.git.commit(&a, "t-7: f").unwrap();
    sandbox.push_to_main("other", "src/f.rs", "main\n");
    sandbox.push_to_main("another", "src/g.rs", "main\n");
    let MergeMain::Conflict { .. } = sandbox.git.merge_main(&a).unwrap() else {
        panic!("expected a conflict");
    };
    sandbox.write(&a.path, "src/f.rs", "resolved\n");
    sandbox.run(&a.path, &["add", "src/f.rs"]);
    sandbox.run(&a.path, &["commit", "--quiet", "--no-edit"]);
    let head = sandbox.git.current_head(&a).unwrap();
    let changed = sandbox.git.pushed_paths(&a, &head.0).unwrap();
    assert!(changed.contains(&"src/f.rs".to_string()), "{changed:?}");
    assert!(!changed.contains(&"src/g.rs".to_string()), "{changed:?}");
}

/// t-1103: an octopus merge's own edit counts too; remerge alone omits it.
#[test]
fn an_octopus_merge_edit_counts_as_the_ticket_changing_the_file() {
    let sandbox = Sandbox::new();
    let a = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = a.path.clone();
    sandbox.write(&path, "src/a.rs", "a\n");
    let base = sandbox.git.commit(&a, "t-7: a").unwrap();
    for (branch, file) in [("side-x", "src/x.rs"), ("side-y", "src/y.rs")] {
        sandbox.run(&path, &["switch", "--quiet", "-c", branch, base.0.as_str()]);
        sandbox.write(&path, file, "side\n");
        sandbox.run(&path, &["add", file]);
        sandbox.run(&path, &["commit", "--quiet", "-m", branch]);
    }
    sandbox.run(
        &path,
        &["switch", "--quiet", "-c", "side-m", base.0.as_str()],
    );
    sandbox.write(&path, "src/m.rs", "m\n");
    sandbox.run(&path, &["add", "src/m.rs"]);
    sandbox.run(&path, &["commit", "--quiet", "-m", "m"]);
    sandbox.run(&path, &["merge", "--no-commit", "side-x", "side-y"]);
    sandbox.write(&path, "src/f.rs", "evil\n");
    sandbox.run(&path, &["add", "src/f.rs"]);
    sandbox.run(&path, &["commit", "--quiet", "--no-edit"]);
    let head = sandbox.git.current_head(&a).unwrap();
    let changed = sandbox.git.pushed_paths(&a, &head.0).unwrap();
    assert!(changed.contains(&"src/f.rs".to_string()), "{changed:?}");
}

/// t-1103: an evil merge's own edit still counts. Ticket A merges main,
/// where main changed `src/f.rs`, and the merge commit itself edits
/// `src/f.rs` past what either side had: A changed `src/f.rs`.
#[test]
fn an_evil_merge_edit_counts_as_the_ticket_changing_the_file() {
    let sandbox = Sandbox::new();
    let a = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = a.path.clone();
    sandbox.write(&path, "src/a.rs", "a\n");
    sandbox.git.commit(&a, "t-7: a").unwrap();
    sandbox.push_to_main("other", "src/f.rs", "main\n");
    sandbox.push_to_main("another", "src/g.rs", "main\n");
    sandbox.run(&path, &["fetch", "--quiet", "origin"]);
    sandbox.run(&path, &["merge", "--no-commit", "--no-ff", "origin/main"]);
    sandbox.write(&path, "src/f.rs", "main, then evil\n");
    sandbox.run(&path, &["add", "src/f.rs"]);
    sandbox.run(&path, &["commit", "--quiet", "--no-edit"]);
    let head = sandbox.git.current_head(&a).unwrap();

    let changed = sandbox.git.pushed_paths(&a, &head.0).unwrap();
    assert!(changed.contains(&"src/f.rs".to_string()), "{changed:?}");
    assert!(changed.contains(&"src/a.rs".to_string()), "{changed:?}");
    // What main brought in untouched is still not A's.
    assert!(!changed.contains(&"src/g.rs".to_string()), "{changed:?}");
}

/// A binary file already dirty that changes again shows in the diff: the
/// patch's `index` line carries the file's new hash, so a command that
/// rewrites it is seen (F-2734).
#[test]
fn the_worktree_diff_differs_when_a_dirty_binary_file_changes_again() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "a.bin", "\0one");
    sandbox.git.commit(&worktree, "t-7: bin").unwrap();
    sandbox.write(&worktree.path, "a.bin", "\0two");
    let before = sandbox.git.worktree_diff(&worktree).unwrap();
    assert!(before.contains("Binary files"), "{before}");
    sandbox.write(&worktree.path, "a.bin", "\0three");
    let after = sandbox.git.worktree_diff(&worktree).unwrap();
    assert!(after.contains("Binary files"), "{after}");
    assert_ne!(before, after);
}

/// Two reads of one worktree at once each get the whole diff.
#[test]
fn concurrent_worktree_diffs_of_one_worktree_each_see_the_new_file() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "lib.rs", "fn one() {}\n");
    sandbox.git.commit(&worktree, "t-7: lib").unwrap();
    sandbox.write(&worktree.path, "new.rs", "fn new() {}\n");
    std::thread::scope(|scope| {
        let reads: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| sandbox.git.worktree_diff(&worktree)))
            .collect();
        for read in reads {
            let diff = read.join().unwrap().unwrap();
            assert!(diff.contains("+++ b/new.rs"), "{diff}");
        }
    });
}

/// review-rounds.md section 2e: the worktree's diff against its head
/// holds a change to a tracked file and a new untracked file whole, and
/// is empty with nothing changed. Reading it leaves the head and the
/// files where they were.
#[test]
fn the_worktree_diff_holds_an_untracked_new_file() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "lib.rs", "fn one() {}\n");
    let head = sandbox.git.commit(&worktree, "t-7: lib").unwrap();
    assert_eq!(sandbox.git.worktree_diff(&worktree).unwrap(), "");

    sandbox.write(&worktree.path, "tests/drops.rs", "#[test]\nfn drops() {}\n");
    let diff = sandbox.git.worktree_diff(&worktree).unwrap();
    assert!(diff.contains("new file mode"), "{diff}");
    assert!(diff.contains("+++ b/tests/drops.rs"), "{diff}");
    assert!(diff.contains("+fn drops() {}"), "{diff}");
    assert!(diff.ends_with('\n'), "{diff:?}");

    sandbox.write(&worktree.path, "lib.rs", "fn one() {}\nfn two() {}\n");
    let diff = sandbox.git.worktree_diff(&worktree).unwrap();
    assert!(diff.contains("+fn two() {}"), "{diff}");
    assert!(diff.contains("+++ b/tests/drops.rs"), "{diff}");
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
    // The read leaves the real index as it was: no intent-to-add entry.
    let staged = sandbox.run(&worktree.path, &["ls-files", "--", "tests/drops.rs"]);
    assert_eq!(staged, "", "the real index was changed");
    // A save after the read holds the new file.
    let saved = sandbox.git.save_wip(&worktree).unwrap();
    let file = format!("{}:tests/drops.rs", saved.0);
    assert!(
        sandbox
            .run(&worktree.path, &["show", &file])
            .contains("fn drops()")
    );
}

/// t-841: a same-size rewrite in the stat tick of the commit's add is
/// invisible to the diff, because the index copy is newer than the entry.
#[test]
fn the_worktree_diff_sees_a_same_size_rewrite_in_the_same_tick_t841() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "a.bin", "\0one");
    sandbox.git.commit(&worktree, "t-7: bin").unwrap();
    // The rewrite below changes the file's ctime; with it trusted, git would
    // hash the file whatever the index says. Only a content check can pass.
    sandbox.run(&worktree.path, &["config", "core.trustctime", "false"]);
    let path = worktree.path.join("a.bin");
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    for _ in 0..20 {
        sandbox.write(&worktree.path, "a.bin", "\0two");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let diff = sandbox.git.worktree_diff(&worktree).unwrap();
        assert!(diff.contains("Binary files"), "{diff:?}");
    }
}
