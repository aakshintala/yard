//! Merges of main and their resolutions.

use super::*;

#[test]
fn merge_main_resumes_an_open_merge_with_staged_resolution() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "shared", "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "shared", "branch\n");
    sandbox.git.commit(&worktree, "branch change").unwrap();
    sandbox.push_to_main("change", "shared", "main\n");
    let first = sandbox.git.merge_main(&worktree);
    assert!(matches!(first, Ok(MergeMain::Conflict { .. })), "{first:?}");
    let main = sandbox.run(&worktree.path, &["rev-parse", "MERGE_HEAD"]);
    let unresolved = fs::read_to_string(worktree.path.join("shared")).unwrap();
    let again = sandbox.git.merge_main(&worktree).unwrap();
    assert_eq!(
        again,
        MergeMain::Conflict {
            main: CommitSha(main.clone()),
            paths: vec![]
        }
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("shared")).unwrap(),
        unresolved
    );
    sandbox.write(&worktree.path, "shared", "resolved work\n");
    sandbox.run(&worktree.path, &["add", "shared"]);
    sandbox.write(&worktree.path, "unsaved", "keep me\n");
    sandbox.push_to_main("later", "another", "newer main\n");
    let resumed = sandbox.git.merge_main(&worktree);
    assert!(
        matches!(resumed, Ok(MergeMain::Conflict { .. })),
        "{resumed:?}"
    );
    assert_eq!(
        resumed.unwrap(),
        MergeMain::Conflict {
            main: CommitSha(main),
            paths: vec![]
        }
    );
    assert_eq!(
        sandbox.run(&worktree.path, &["show", ":shared"]),
        "resolved work"
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("shared")).unwrap(),
        "resolved work\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("unsaved")).unwrap(),
        "keep me\n"
    );
}

#[test]
fn conflict_probe_fetches_main_without_changing_the_branch_or_worktree() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "shared", "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "shared", "branch\n");
    let head = sandbox.git.commit(&worktree, "branch").unwrap();
    assert!(!sandbox.git.conflicts_with_main(&worktree, &head).unwrap());
    sandbox.push_to_main("main", "shared", "main\n");
    sandbox.write(&worktree.path, "uncommitted", "keep\n");
    assert!(sandbox.git.conflicts_with_main(&worktree, &head).unwrap());
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
    assert_eq!(
        fs::read_to_string(worktree.path.join("uncommitted")).unwrap(),
        "keep\n"
    );
}

#[test]
fn saved_dirty_worktree_merges_separate_main_edits() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "shared", "top\nmiddle\nbottom\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "shared", "top\nmiddle\nwork\n");
    sandbox.git.save_wip(&worktree).unwrap();
    sandbox.push_to_main("main-change", "shared", "main\nmiddle\nbottom\n");
    let result = sandbox.git.merge_main(&worktree);
    assert!(matches!(result, Ok(MergeMain::Merged(_))), "{result:?}");
}

/// A branch with uncommitted, saved edits to two tracked files and a new
/// one, and main changed in both tracked files: at `top` or `bottom`.
fn saved_work_under_moved_main(work: &str) -> (Sandbox, Worktree) {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "one", "top\nmiddle\nbottom\n");
    sandbox.push_to_main("base-two", "two", "top\nmiddle\nbottom\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "one", work);
    sandbox.write(&worktree.path, "two", work);
    sandbox.write(&worktree.path, "new", "new\n");
    sandbox.git.save_wip(&worktree).unwrap();
    sandbox.push_to_main("main-one", "one", "main\nmiddle\nbottom\n");
    sandbox.push_to_main("main-two", "two", "main\nmiddle\nbottom\n");
    (sandbox, worktree)
}

#[test]
fn saved_work_in_several_files_is_laid_back_uncommitted_on_the_merge() {
    let (sandbox, worktree) = saved_work_under_moved_main("top\nmiddle\nwork\n");
    let Ok(MergeMain::Merged(merged)) = sandbox.git.merge_main(&worktree) else {
        panic!("no merge");
    };
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), merged);
    for file in ["one", "two"] {
        let text = fs::read_to_string(worktree.path.join(file)).unwrap();
        assert_eq!(text, "main\nmiddle\nwork\n");
    }
    assert!(worktree.path.join("new").exists());
    assert!(sandbox.git.changed(&worktree).unwrap());
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_none());
}

#[test]
fn saved_work_that_conflicts_with_main_is_a_merge_conflict_over_its_commit() {
    let (sandbox, worktree) = saved_work_under_moved_main("work\nmiddle\nbottom\n");
    let result = sandbox.git.merge_main(&worktree);
    let Ok(MergeMain::Conflict { paths, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(paths, ["one", "two"]);
    let work = sandbox.run(&worktree.path, &["show", "HEAD:one"]);
    assert_eq!(work, "work\nmiddle\nbottom");
    assert_eq!(sandbox.run(&worktree.path, &["show", "HEAD:new"]), "new");
}

/// The worktree as a merge over its saved work leaves it when the process
/// stops after `done`, its git commands.
fn stopped_over_work(sandbox: &Sandbox, worktree: &Worktree, done: &[&[&str]]) {
    let path = &worktree.path;
    let work = sandbox.git.save_wip(worktree).unwrap().0;
    let before = sandbox.git.head(path).unwrap().0;
    let dir = PathBuf::from(sandbox.run(path, &["rev-parse", "--absolute-git-dir"]));
    fs::write(dir.join("yard-merging-work"), format!("{work} {before}\n")).unwrap();
    fs::write(dir.join("yard-kept-save"), format!("{work}\n")).unwrap();
    sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
    for args in done {
        sandbox.run(path, args);
    }
}

const RESET: &[&str] = &["reset", "--quiet", "--hard"];
const CLEAN: &[&str] = &["clean", "--quiet", "-fd"];
const MERGE: &[&str] = &["merge", "--quiet", "--no-edit", "origin/main"];

#[test]
fn a_stop_after_main_merged_still_ends_in_the_conflict() {
    let (sandbox, worktree) = saved_work_under_moved_main("work\nmiddle\nbottom\n");
    stopped_over_work(&sandbox, &worktree, &[RESET, CLEAN, MERGE]);
    let result = sandbox.git.merge_main(&worktree);
    let Ok(MergeMain::Conflict { paths, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(paths, ["one", "two"]);
    assert_eq!(sandbox.run(&worktree.path, &["show", "HEAD:new"]), "new");
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_none());
}

#[test]
fn a_stop_between_reset_and_clean_finishes_the_merge_over_the_work() {
    let (sandbox, worktree) = saved_work_under_moved_main("top\nmiddle\nwork\n");
    // Main adds the file the work left untracked, with the same text.
    sandbox.push_to_main("main-new", "new", "new\n");
    stopped_over_work(&sandbox, &worktree, &[RESET]);
    let result = sandbox.git.merge_main(&worktree);
    assert!(matches!(result, Ok(MergeMain::Merged(_))), "{result:?}");
    let text = fs::read_to_string(worktree.path.join("one")).unwrap();
    assert_eq!(text, "main\nmiddle\nwork\n");
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_none());
}

#[test]
fn merge_main_is_up_to_date_when_main_has_not_moved() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(
        sandbox.git.merge_main(&worktree).unwrap(),
        MergeMain::UpToDate
    );
}

#[test]
fn merge_main_merges_without_rebasing() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");

    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    let path = &worktree.path;
    assert_eq!(sandbox.git.head(path).unwrap(), merged);
    let parents = sandbox.run(path, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    let main = sandbox.remote_head("main");
    assert_eq!(parents, format!("{} {} {main}", merged.0, mine.0));
    assert!(path.join("upstream").exists());
}

#[test]
fn a_merge_git_refuses_for_a_stray_file_is_not_reported_as_the_diff_failing() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.push_to_main("other", "shared", "from main\n");
    // An untracked file main also adds: git refused the merge before it
    // reaches a conflict, so there is no unmerged path to list.
    sandbox.write(&worktree.path, "shared", "stray\n");
    let PortError::MergeBlocked { message, .. } = sandbox.git.merge_main(&worktree).unwrap_err()
    else {
        panic!("expected MergeBlocked");
    };
    assert!(message.contains("shared"), "{message}");
    assert!(!message.contains("git diff"), "{message}");
}

/// t-762: the ticket's case, an uncommitted change to a tracked file main
/// also changed. The refusal is the typed error the conductor parks on,
/// and carries the files git lists.
#[test]
fn a_merge_git_refuses_for_a_tracked_local_change_is_merge_blocked_naming_the_file() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "app/Cargo.toml", "one\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.push_to_main("second", "app/Cargo.toml", "two\n");
    sandbox.write(&worktree.path, "app/Cargo.toml", "local edit\n");
    let PortError::MergeBlocked { port, message } = sandbox.git.merge_main(&worktree).unwrap_err()
    else {
        panic!("expected MergeBlocked");
    };
    assert_eq!(port, "git");
    assert!(
        message.starts_with("git refused to merge main: "),
        "{message}"
    );
    assert!(message.contains("Your local changes"), "{message}");
    assert!(message.contains("app/Cargo.toml"), "{message}");
    // Nothing was cleaned or reset: the edit is still there.
    assert_eq!(
        fs::read_to_string(worktree.path.join("app/Cargo.toml")).unwrap(),
        "local edit\n"
    );
}

#[test]
fn a_merge_of_main_by_hand_is_a_main_merge_and_a_plain_commit_is_not() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "work", "one\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
    sandbox.run(path, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let merged = sandbox.git.head(path).unwrap();

    let git = &sandbox.git;
    assert!(git.is_main_merge(&worktree, &merged, &mine).unwrap());
    // Onto another commit than its first parent: not this branch's merge.
    let base = CommitSha(sandbox.run(path, &["rev-parse", "HEAD^2^"]));
    assert!(!git.is_main_merge(&worktree, &merged, &base).unwrap());

    sandbox.write(path, "work", "two\n");
    let by_hand = git.commit(&worktree, "by hand").unwrap();
    assert!(!git.is_main_merge(&worktree, &by_hand, &merged).unwrap());

    // A merge by hand of a branch that is not main is not a main merge.
    sandbox.run(path, &["switch", "--quiet", "-c", "side", mine.0.as_str()]);
    sandbox.write(path, "side", "side\n");
    let side = git.commit(&worktree, "side").unwrap();
    sandbox.run(path, &["switch", "--quiet", "yard/t-7"]);
    sandbox.run(path, &["merge", "--quiet", "--no-edit", side.0.as_str()]);
    let side_merge = git.head(path).unwrap();
    assert!(!git.is_main_merge(&worktree, &side_merge, &by_hand).unwrap());
}

#[test]
fn a_merge_git_makes_is_reproduced_and_one_changed_by_hand_is_not() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "work", "one\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    let git = &sandbox.git;
    assert!(git.reproduces_merge(&worktree, &merged).unwrap());
    // A plain commit is no merge.
    assert!(!git.reproduces_merge(&worktree, &mine).unwrap());

    // The same merge with a file changed before its commit, as a
    // conflict resolved by hand leaves it.
    sandbox.run(path, &["reset", "--quiet", "--hard", mine.0.as_str()]);
    sandbox.run(path, &["merge", "--quiet", "--no-commit", "origin/main"]);
    sandbox.write(path, "work", "by hand\n");
    sandbox.run(path, &["add", "work"]);
    sandbox.run(path, &["commit", "--quiet", "--no-edit"]);
    let by_hand = git.head(path).unwrap();
    assert_eq!(git.parents(&worktree, &by_hand).unwrap().len(), 2);
    assert!(!git.reproduces_merge(&worktree, &by_hand).unwrap());
}

#[test]
fn a_clean_merge_of_main_has_no_resolution() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    let git = &sandbox.git;
    let parents = git.parents(&worktree, &merged).unwrap();
    let tree = git.merge_tree(&worktree, &parents[0], &parents[1]).unwrap();
    assert!(tree.conflicted.is_empty());
    let own = sandbox.run(&worktree.path, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(tree.tree, own);
    assert_eq!(git.resolution(&worktree, &merged).unwrap(), None);
    // A commit with one parent is no merge to review.
    assert_eq!(git.resolution(&worktree, &mine).unwrap(), None);
}

/// A branch and main that both rewrote `file` from `base`, merged with the
/// conflict resolved as `resolved` and `also` written into the branch's
/// own `work` file before the commit, when given.
fn conflict_resolved(resolved: &str, also: Option<&str>) -> (Sandbox, Worktree, CommitSha) {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "file", "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.write(&worktree.path, "file", "mine\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "file", "theirs\n");
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    assert_eq!(paths, ["file"]);
    // The worktree is the merge in progress, as the merge-repair job finds it.
    sandbox.write(&worktree.path, "file", resolved);
    if let Some(also) = also {
        sandbox.write(&worktree.path, "work", also);
    }
    // `commit` sees no change when the resolution is the branch's own
    // version: commit the merge as the job would.
    sandbox.run(&worktree.path, &["add", "--all"]);
    sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
    let merge = sandbox.git.head(&worktree.path).unwrap();
    (sandbox, worktree, merge)
}

#[test]
fn a_resolved_conflict_names_its_file_and_the_base_branch_commits_that_touched_it() {
    let (sandbox, worktree, merge) = conflict_resolved("mine\ntheirs\n", None);
    let git = &sandbox.git;
    let parents = git.parents(&worktree, &merge).unwrap();
    assert_eq!(parents.len(), 2);
    let tree = git.merge_tree(&worktree, &parents[0], &parents[1]).unwrap();
    assert_eq!(tree.conflicted, ["file"]);
    let resolution = git.resolution(&worktree, &merge).unwrap().unwrap();
    assert_eq!(resolution.conflicted, ["file"]);
    assert_eq!(resolution.differs, ["file"]);
    assert_eq!(
        resolution.subjects,
        [("file".to_string(), vec!["main moves".to_string()])]
    );
    // Only the files the resolution names are in its diff.
    assert!(resolution.diff.contains("+mine"), "{}", resolution.diff);
    assert!(!resolution.diff.contains("work"), "{}", resolution.diff);
}

#[test]
fn a_hand_edit_to_a_file_that_did_not_conflict_is_in_the_resolution_diff() {
    let (sandbox, worktree, merge) = conflict_resolved("mine\ntheirs\n", Some("by hand\n"));
    let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
    assert_eq!(resolution.conflicted, ["file"]);
    assert_eq!(resolution.differs, ["file", "work"]);
    assert!(resolution.diff.contains("+by hand"), "{}", resolution.diff);

    // A clean merge with only the edit: still not git's own merge.
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
    sandbox.run(path, &["merge", "--quiet", "--no-commit", "origin/main"]);
    sandbox.write(path, "work", "by hand\n");
    let merge = sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
    let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
    assert!(resolution.conflicted.is_empty());
    assert_eq!(resolution.differs, ["work"]);
    assert!(resolution.diff.contains("-one"), "{}", resolution.diff);
    assert!(resolution.diff.contains("+by hand"), "{}", resolution.diff);
    assert!(!resolution.diff.contains("upstream"), "{}", resolution.diff);
}

/// `file` at `base` on main, rewritten as `mine` on the branch and as
/// `theirs` on main by a commit with `subject`, then merged with the
/// conflict resolved as `resolved`, and `extra` files written into the
/// merge commit as they are.
fn resolved_as(
    base: &[u8],
    mine: &[u8],
    theirs: &[u8],
    subject: &str,
    resolved: &[u8],
    extra: &[(&str, &str)],
) -> Resolution {
    resolved_in(
        "file",
        &[],
        base,
        mine,
        &[theirs],
        &[subject],
        resolved,
        extra,
    )
}

/// [`resolved_as`] for the file `name`, with `config` set in the repo
/// and one commit on main per entry of `theirs`, each with the subject
/// at the same place in `subjects`.
#[allow(clippy::too_many_arguments)]
fn resolved_in(
    name: &str,
    config: &[(&str, &str)],
    base: &[u8],
    mine: &[u8],
    theirs: &[&[u8]],
    subjects: &[&str],
    resolved: &[u8],
    extra: &[(&str, &str)],
) -> Resolution {
    let sandbox = Sandbox::new();
    let seed = sandbox.checkout("base");
    fs::write(seed.join(name), base).unwrap();
    sandbox.write(&seed, "work", "one\n");
    sandbox.run(&seed, &["add", "--all"]);
    sandbox.run(&seed, &["commit", "--quiet", "-m", "base"]);
    sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    for (key, value) in config {
        sandbox.run(&worktree.path, &["config", key, value]);
    }
    fs::write(worktree.path.join(name), mine).unwrap();
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let other = sandbox.checkout("other");
    for (text, subject) in theirs.iter().zip(subjects) {
        fs::write(other.join(name), text).unwrap();
        sandbox.run(&other, &["commit", "--quiet", "-am", subject]);
    }
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
    let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    fs::write(worktree.path.join(name), resolved).unwrap();
    for (file, text) in extra {
        sandbox.write(&worktree.path, file, text);
    }
    sandbox.run(&worktree.path, &["add", "--all"]);
    sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
    let merge = sandbox.git.head(&worktree.path).unwrap();
    sandbox.git.resolution(&worktree, &merge).unwrap().unwrap()
}

fn lines(prefix: &str, count: usize) -> String {
    (0..count).map(|n| format!("{prefix} {n}\n")).collect()
}

fn counts(resolution: &Resolution) -> Vec<(String, bool, u32, u32)> {
    resolution
        .remerged
        .iter()
        .map(|file| (file.path.clone(), file.conflicted, file.added, file.removed))
        .collect()
}

#[test]
fn keeping_both_sides_of_a_long_conflict_adds_and_removes_nothing_but_markers() {
    let (mine, theirs) = (lines("mine", 300), lines("theirs", 300));
    let both = format!("{mine}{theirs}");
    let resolution = resolved_as(
        b"base\n",
        mine.as_bytes(),
        theirs.as_bytes(),
        "main moves",
        both.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
    assert!(resolution.binary.is_empty());
    assert!(resolution.undone.is_empty(), "{:?}", resolution.undone);
}

#[test]
fn a_resolution_that_writes_or_drops_lines_counts_them_and_an_edit_elsewhere_shows_unconflicted() {
    let (mine, theirs) = (lines("mine", 5), lines("theirs", 101));
    let more = format!("{mine}{theirs}{}", lines("new", 101));
    let resolution = resolved_as(
        b"base\n",
        mine.as_bytes(),
        theirs.as_bytes(),
        "main moves",
        more.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 101, 0)]);

    let resolution = resolved_as(
        b"base\n",
        mine.as_bytes(),
        theirs.as_bytes(),
        "main moves",
        mine.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 101)]);

    let both = format!("{mine}{theirs}");
    let extra = [("work", "by hand\n")];
    let resolution = resolved_as(
        b"base\n",
        mine.as_bytes(),
        theirs.as_bytes(),
        "main moves",
        both.as_bytes(),
        &extra,
    );
    assert_eq!(
        counts(&resolution),
        [
            ("file".to_string(), true, 0, 0),
            ("work".to_string(), false, 1, 1)
        ]
    );
}

#[test]
fn a_conflicted_file_with_a_quoted_name_is_measured_by_its_own_path() {
    let (mine, theirs) = (lines("mine", 5), lines("theirs", 5));
    let more = format!("{mine}{theirs}{}", lines("new", 101));
    let resolution = resolved_in(
        "caf\u{e9}.rs",
        &[],
        b"base\n",
        mine.as_bytes(),
        &[theirs.as_bytes()],
        &["main moves"],
        more.as_bytes(),
        &[],
    );
    assert_eq!(resolution.conflicted, ["caf\u{e9}.rs"]);
    assert_eq!(
        counts(&resolution),
        [("caf\u{e9}.rs".to_string(), true, 101, 0)]
    );
}

#[test]
fn header_paths_are_unquoted() {
    assert_eq!(
        header_path("\"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"").as_deref(),
        Some("caf\u{e9}.rs")
    );
    assert_eq!(
        header_path("\"a/a\\tb\\\"c\" \"b/a\\tb\\\"c\"").as_deref(),
        Some("a\tb\"c")
    );
    assert_eq!(header_path("a/x y b/x y").as_deref(), Some("x y"));
}

#[test]
fn lines_that_look_like_markers_outside_a_conflict_region_are_counted() {
    // 101 separator lines the resolution drops from the file's own text.
    let rule = "=========\n".repeat(100) + "======= note\n";
    let (mine, theirs) = (format!("{rule}mine\n"), "theirs\n".to_string());
    let resolution = resolved_as(
        format!("{rule}base\n").as_bytes(),
        mine.as_bytes(),
        theirs.as_bytes(),
        "main moves",
        b"mine\n",
        &[],
    );
    // The 101 rule lines and main's `theirs`.
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 102)]);
}

#[test]
fn seven_equals_lines_inside_a_conflict_region_are_counted_but_the_separator() {
    // 101 Markdown rules the branch wrote in the conflicted lines, which
    // the resolution drops: only the one real separator is a marker.
    let mine = "=======\n".repeat(101) + "mine\n";
    let resolution = resolved_as(
        b"base\n",
        mine.as_bytes(),
        b"theirs\n",
        "main moves",
        b"mine\n",
        &[],
    );
    // The 101 rules and main's `theirs`.
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 102)]);
}

#[test]
fn removed_lines_of_seven_pipes_are_the_files_own_and_counted() {
    // 101 `|||||||` content lines the branch wrote, which the resolution
    // drops, whatever conflict style the user set.
    let mine = "|||||||\n".repeat(101) + "mine\n";
    for style in ["merge", "diff3", "zdiff3"] {
        let resolution = resolved_in(
            "file",
            &[("merge.conflictStyle", style)],
            b"base\n",
            mine.as_bytes(),
            &[b"theirs\n"],
            &["main moves"],
            b"mine\n",
            &[],
        );
        // The 101 pipe lines and main's `theirs`.
        assert_eq!(
            counts(&resolution),
            [("file".to_string(), true, 0, 102)],
            "{style}"
        );
    }
}

#[test]
fn one_dropped_pipe_line_is_a_changed_line_for_an_always_full_file() {
    // `merge_always_full` fires on `added + removed > 0` in the file.
    let resolution = resolved_in(
        "file",
        &[],
        b"base\n",
        b"|||||||\nmine\n",
        &[b"theirs\n"],
        &["main moves"],
        b"mine\ntheirs\n",
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 1)]);
}

#[test]
fn a_bare_opening_marker_line_dropped_after_a_resolved_conflict_is_counted() {
    // Git labels every marker it writes, so a bare `<<<<<<<` is the
    // file's own: it opens no region, and dropping it is a changed line
    // (`merge_always_full` fires on `added + removed > 0`).
    let context = lines("context", 9);
    let base = format!("base\n{context}<<<<<<<\n");
    let mine = format!("mine\n{context}<<<<<<<\n");
    let theirs = format!("theirs\n{context}<<<<<<<\n");
    let resolved = format!("mine\ntheirs\n{context}");
    let resolution = resolved_in(
        "file",
        &[],
        base.as_bytes(),
        mine.as_bytes(),
        &[theirs.as_bytes()],
        &["main moves"],
        resolved.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 1)]);
}

#[test]
fn a_user_zdiff3_style_does_not_change_the_count() {
    let (base, mine, theirs) = (lines("base", 50), lines("mine", 50), lines("theirs", 50));
    let both = format!("{mine}{theirs}");
    let resolution = resolved_in(
        "file",
        &[("merge.conflictStyle", "zdiff3")],
        base.as_bytes(),
        mine.as_bytes(),
        &[theirs.as_bytes()],
        &["main moves"],
        both.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
}

#[test]
fn the_diff3_base_section_is_not_a_dropped_line() {
    let (base, mine, theirs) = (lines("base", 50), lines("mine", 50), lines("theirs", 50));
    let both = format!("{mine}{theirs}");
    let resolution = resolved_in(
        "file",
        &[("merge.conflictStyle", "diff3")],
        base.as_bytes(),
        mine.as_bytes(),
        &[theirs.as_bytes()],
        &["main moves"],
        both.as_bytes(),
        &[],
    );
    assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
}

#[test]
fn a_dropped_or_restored_blank_line_is_undone() {
    let resolution = resolved_as(
        b"a\nb\nc\n",
        b"a\nB\nc\n",
        b"a\n\nc\n",
        "main writes a blank",
        b"a\nB\nc\n",
        &[],
    );
    assert_eq!(
        resolution.undone,
        [undone("file", false, Some("main writes a blank"), "")]
    );
    let resolution = resolved_as(
        b"a\n\nc\nd\n",
        b"a\n\nC\nd\n",
        b"a\nT\nc\nd\n",
        "main drops the blank",
        b"a\n\nC\nT\nd\n",
        &[],
    );
    assert!(
        resolution
            .undone
            .contains(&undone("file", true, Some("main drops the blank"), "")),
        "{:?}",
        resolution.undone
    );
}

#[test]
fn a_restored_line_names_the_commit_that_deleted_it_not_the_last_to_change_its_count() {
    // Main deletes the first `x`, then the second; the resolution brings
    // back only the first.
    let resolution = resolved_in(
        "file",
        &[],
        b"a\nx\nb\nx\nc\n",
        b"a\nX\nb\nx\nc\n",
        &[b"a\nb\nx\nc\n", b"a\nb\nc\n"],
        &["main drops the first x", "main drops the second x"],
        b"a\nx\nb\nc\n",
        &[],
    );
    assert!(
        resolution
            .undone
            .contains(&undone("file", true, Some("main drops the first x"), "x")),
        "{:?}",
        resolution.undone
    );
}

#[test]
fn a_binary_conflicted_file_is_named_binary() {
    let resolution = resolved_as(
        b"\0base",
        b"\0mine",
        b"\0theirs",
        "main moves",
        b"\0mine",
        &[],
    );
    assert_eq!(resolution.binary, ["file"]);
    assert!(resolution.undone.is_empty());
}

fn undone(file: &str, restored: bool, main: Option<&str>, line: &str) -> Undone {
    Undone {
        file: file.to_string(),
        restored,
        main: main.map(str::to_string),
        line: line.to_string(),
    }
}

#[test]
fn a_resolution_that_drops_a_line_main_added_names_the_main_commit() {
    let resolution = resolved_as(
        b"a\nb\nc\n",
        b"a\nB\nc\n",
        b"a\nT\nc\n",
        "main writes T",
        b"a\nB\nc\n",
        &[],
    );
    assert_eq!(
        resolution.undone,
        [undone("file", false, Some("main writes T"), "T")]
    );
}

#[test]
fn a_resolution_that_restores_a_line_main_deleted_names_the_main_commit() {
    let resolution = resolved_as(
        b"a\nb\nc\nd\n",
        b"a\nB\nc\nd\n",
        b"a\nT\nc\n",
        "main drops d",
        b"a\nB\nT\nc\nd\n",
        &[],
    );
    assert_eq!(
        resolution.undone,
        [undone("file", true, Some("main drops d"), "d")]
    );
}

#[test]
fn a_resolution_that_drops_a_line_the_ticket_added_names_the_branch() {
    let resolution = resolved_as(
        b"a\nb\nc\n",
        b"a\nB\nc\n",
        b"a\nT\nc\n",
        "main writes T",
        b"a\nT\nc\n",
        &[],
    );
    assert_eq!(resolution.undone, [undone("file", false, None, "B")]);
}

#[test]
fn a_conflict_resolved_as_one_parents_version_shows_against_the_other() {
    // This branch's version kept: main's change is dropped.
    let (sandbox, worktree, merge) = conflict_resolved("mine\n", None);
    let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
    assert_eq!(resolution.conflicted, ["file"]);
    let (_, against_base) = resolution
        .diff
        .split_once("against the base branch")
        .unwrap();
    assert!(against_base.contains("-theirs"), "{}", resolution.diff);
    assert!(against_base.contains("+mine"), "{}", resolution.diff);
}

#[test]
fn take_main_resolves_conflicted_paths_to_mains_copy_and_drops_those_main_deleted() {
    let sandbox = Sandbox::new();
    let base = sandbox.checkout("base");
    sandbox.write(&base, "screens/a.txt", "base a\n");
    sandbox.write(&base, "screens/b.txt", "base b\n");
    sandbox.run(&base, &["add", "--all"]);
    sandbox.run(&base, &["commit", "--quiet", "-m", "screens"]);
    sandbox.run(&base, &["push", "--quiet", "origin", "main"]);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "screens/a.txt", "mine a\n");
    sandbox.write(&worktree.path, "screens/b.txt", "mine b\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let other = sandbox.checkout("other");
    sandbox.write(&other, "screens/a.txt", "theirs a\n");
    sandbox.run(&other, &["rm", "--quiet", "screens/b.txt"]);
    sandbox.run(&other, &["commit", "--quiet", "-am", "main moves"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    assert_eq!(paths, ["screens/a.txt", "screens/b.txt"]);

    sandbox.git.take_main(&worktree, &paths).unwrap();

    let a = fs::read_to_string(worktree.path.join("screens/a.txt")).unwrap();
    assert_eq!(a, "theirs a\n");
    assert!(!worktree.path.join("screens/b.txt").exists());
    // Nothing is left unmerged, so the merge commits as it stands.
    let unmerged = sandbox.run(&worktree.path, &["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(unmerged, "");
    sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
    let merge = sandbox.git.head(&worktree.path).unwrap();
    assert_eq!(sandbox.git.parents(&worktree, &merge).unwrap().len(), 2);
}

#[test]
fn take_main_of_no_paths_does_nothing() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.git.take_main(&worktree, &[]).unwrap();
}

#[test]
fn take_main_twice_succeeds_when_a_gone_path_was_already_removed() {
    let sandbox = Sandbox::new();
    let base = sandbox.checkout("base");
    sandbox.write(&base, "screens/a.txt", "base a\n");
    sandbox.write(&base, "screens/b.txt", "base b\n");
    sandbox.run(&base, &["add", "--all"]);
    sandbox.run(&base, &["commit", "--quiet", "-m", "screens"]);
    sandbox.run(&base, &["push", "--quiet", "origin", "main"]);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "screens/a.txt", "mine a\n");
    sandbox.write(&worktree.path, "screens/b.txt", "mine b\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let other = sandbox.checkout("other");
    sandbox.write(&other, "screens/a.txt", "theirs a\n");
    sandbox.run(&other, &["rm", "--quiet", "screens/b.txt"]);
    sandbox.run(&other, &["commit", "--quiet", "-am", "main moves"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };

    sandbox.git.take_main(&worktree, &paths).unwrap();
    let once = sandbox.run(&worktree.path, &["write-tree"]);
    sandbox.git.take_main(&worktree, &paths).unwrap();
    let twice = sandbox.run(&worktree.path, &["write-tree"]);

    assert_eq!(once, twice);
    assert!(!worktree.path.join("screens/b.txt").exists());
    let a = std::fs::read_to_string(worktree.path.join("screens/a.txt")).unwrap();
    assert_eq!(a, "theirs a\n");
}
