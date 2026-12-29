//! Migration renumbers on a merge of main (t-542), and after a job's own
//! commits on top of its merge (t-802).

use super::*;

const MIGRATIONS: &str = "src/store/migrations";

fn migrations_rule() -> Migrations {
    Migrations {
        dir: MIGRATIONS.to_string(),
        version: VersionFormat::Minute,
    }
}

/// Main holds one migration and the file `merge-check.sh` reads its
/// shared versions from; another branch then merges a migration at
/// `202612111100`. The ticket's branch, made before that, adds its own
/// at the same version, read by `src/store/search.rs`, and merges main.
fn two_branches_at_one_version() -> (Sandbox, Worktree, CommitSha, CommitSha) {
    let sandbox = Sandbox::new();
    let checks = "const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[\n];\n";
    sandbox.push_to_main("checks", "src/store/migration_checks.rs", checks);
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "CREATE TABLE base (id INTEGER);\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    let mine = format!("{MIGRATIONS}/202612111100_second.sql");
    sandbox.write(path, &mine, "CREATE TABLE second (id INTEGER);\n");
    let search = "const SQL: &str = include_str!(\"migrations/202612111100_second.sql\");\n\
                  // 202612111100_secondary is another name.\n";
    sandbox.write(path, "src/store/search.rs", search);
    let head = sandbox.git.commit(&worktree, "t-7: second").unwrap();
    let first = format!("{MIGRATIONS}/202612111100_first.sql");
    sandbox.push_to_main("first", &first, "CREATE TABLE first (id INTEGER);\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    (sandbox, worktree, head, merged)
}

/// The repo's own merge check (`scripts/merge-check.sh`) on `path`, with
/// `CARGO` a stub that logs each run to `clippy.log` in the sandbox and
/// passes: the hermetic PATH has no cargo, and the clippy recheck runs
/// whenever main has moved past the head (t-626).
fn merge_check(sandbox: &Sandbox, path: &Path) -> std::process::Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/merge-check.sh");
    let cargo = sandbox.root.join("cargo");
    fs::write(&cargo, "#!/bin/sh\necho \"$PWD $*\" >> \"$CLIPPY_LOG\"\n").unwrap();
    fs::set_permissions(&cargo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    crate::testing::command("sh")
        .env("CARGO", &cargo)
        .env("CLIPPY_LOG", sandbox.root.join("clippy.log"))
        .arg(script)
        .arg(path)
        .current_dir(path)
        .output()
        .unwrap()
}

/// The runs of the stub cargo `merge_check` logged, one line each.
fn clippy_runs(sandbox: &Sandbox) -> Vec<String> {
    fs::read_to_string(sandbox.root.join("clippy.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// t-632: a head built on main as it is gets no clippy recheck.
#[test]
fn the_merge_check_skips_the_clippy_recheck_when_main_has_not_moved() {
    let sandbox = Sandbox::new();
    let checks = "const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[\n];\n";
    sandbox.push_to_main("checks", "src/store/migration_checks.rs", checks);
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "CREATE TABLE base (id INTEGER);\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "src/feature.rs", "\n");
    sandbox.git.commit(&worktree, "t-7: feature").unwrap();

    let check = merge_check(&sandbox, &worktree.path);

    assert!(
        check.status.success(),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let said = String::from_utf8_lossy(&check.stdout);
    assert!(
        said.contains("main has not moved past the head; no clippy recheck"),
        "{said}"
    );
    assert_eq!(clippy_runs(&sandbox), Vec::<String>::new());
}

/// t-542: two branches each add a migration at one version. Once the
/// first has merged, the second's merge of main renumbers its own after
/// main's newest, in the merge commit, and the merge check passes.
#[test]
fn a_later_main_merge_renumbers_only_branch_migrations_on_top() {
    let (sandbox, worktree, _, first_merge) = two_branches_at_one_version();
    let main_file = format!("{MIGRATIONS}/202612111102_main.sql");
    sandbox.push_to_main(
        "newer main",
        &main_file,
        "CREATE TABLE main_new (id INTEGER);\n",
    );
    let MergeMain::Merged(second_merge) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a second merge");
    };

    let done = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &first_merge)
        .unwrap()
        .expect("a renumber");
    assert_eq!(done.renumbers.len(), 1);
    assert_eq!(done.renumbers[0].from, "202612111100_second.sql");
    assert_eq!(done.renumbers[0].to, "202612111103_second.sql");
    assert!(worktree.path.join(main_file).exists());
    assert_eq!(
        sandbox.git.parents(&worktree, &done.commit).unwrap(),
        [second_merge]
    );
}

#[test]
fn a_merge_of_main_renumbers_the_branchs_migration_that_shares_mains_version() {
    let (sandbox, worktree, mine, merged) = two_branches_at_one_version();
    let path = &worktree.path;
    let main = CommitSha(sandbox.remote_head("main"));
    let clash = merge_check(&sandbox, path);
    assert!(
        !clash.status.success(),
        "the clash shows before the renumber"
    );

    let done = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap()
        .expect("a renumber");

    assert_eq!(
        done.renumbers,
        [Renumber {
            from: "202612111100_second.sql".to_string(),
            to: "202612111101_second.sql".to_string(),
            files: vec![
                format!("{MIGRATIONS}/202612111101_second.sql"),
                "src/store/search.rs".to_string()
            ],
        }]
    );
    // The merge commit itself, amended: the same two parents, nothing
    // left uncommitted.
    assert_eq!(sandbox.git.head(path).unwrap(), done.commit);
    assert_ne!(done.commit, merged);
    assert_eq!(
        sandbox.git.parents(&worktree, &done.commit).unwrap(),
        [mine.clone(), main.clone()]
    );
    assert!(
        sandbox
            .git
            .is_main_merge(&worktree, &done.commit, &mine)
            .unwrap()
    );
    assert!(!sandbox.git.changed(&worktree).unwrap());
    // Main's migration keeps its name; the branch's moved; its reference
    // follows, and a longer name that only starts with it does not.
    let dir = path.join(MIGRATIONS);
    assert!(dir.join("202612111100_first.sql").exists());
    assert!(!dir.join("202612111100_second.sql").exists());
    assert_eq!(
        fs::read_to_string(dir.join("202612111101_second.sql")).unwrap(),
        "CREATE TABLE second (id INTEGER);\n"
    );
    let search = fs::read_to_string(path.join("src/store/search.rs")).unwrap();
    assert!(
        search.contains("migrations/202612111101_second.sql"),
        "{search}"
    );
    assert!(search.contains("202612111100_secondary"), "{search}");
    let check = merge_check(&sandbox, path);
    assert!(
        check.status.success(),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    // Main moved past the branch's head, so the recheck ran clippy, once,
    // in the worktree.
    let runs = clippy_runs(&sandbox);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(
        runs[0],
        format!(
            "{} clippy --locked --all-targets -- -D warnings",
            path.canonicalize().unwrap().display()
        ),
        "{runs:?}"
    );
    // A second look finds nothing more to renumber.
    let again = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &done.commit);
    assert_eq!(again.unwrap(), None);
}

/// With the job's own commit after the merge, the renumber is one commit
/// of yardd's on top, and the job's commits stay as they are (t-802).
/// The follow-up diff reads the job's commit alone.
#[test]
fn a_renumber_after_a_follow_up_commit_is_a_commit_on_top() {
    let (sandbox, worktree, _, merged) = two_branches_at_one_version();
    let path = &worktree.path;
    sandbox.write(path, "README.md", "formatted\n");
    let follow = sandbox.git.commit(&worktree, "t-7: format").unwrap();

    let shown = sandbox.git.follow_up(&worktree, &merged, &follow).unwrap();
    assert_eq!(
        shown.files,
        [Remerged {
            path: "README.md".to_string(),
            conflicted: false,
            added: 1,
            removed: 0,
        }]
    );
    assert!(shown.diff.contains("+formatted"), "{}", shown.diff);

    let done = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap()
        .expect("a renumber");
    assert_eq!(sandbox.git.head(path).unwrap(), done.commit);
    assert_eq!(
        sandbox.git.parents(&worktree, &done.commit).unwrap(),
        [follow]
    );
    let message = sandbox.run(path, &["log", "-1", "--format=%B"]);
    assert_eq!(message.trim(), RENUMBER_MESSAGE);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    assert!(
        path.join(MIGRATIONS)
            .join("202612111101_second.sql")
            .exists()
    );
}

#[test]
fn a_branch_migration_after_mains_newest_is_not_renumbered() {
    let sandbox = Sandbox::new();
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let mine = format!("{MIGRATIONS}/202612111200_mine.sql");
    sandbox.write(&worktree.path, &mine, "mine\n");
    sandbox.git.commit(&worktree, "t-7: mine").unwrap();
    let first = format!("{MIGRATIONS}/202612111100_first.sql");
    sandbox.push_to_main("first", &first, "first\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    let rule = migrations_rule();
    assert_eq!(
        sandbox
            .git
            .renumber_migrations(&worktree, &rule, &merged)
            .unwrap(),
        None
    );
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), merged);
}

/// A reference in a file that is not text cannot be rewritten: the
/// renumber is left undone and the merge stays as git made it.
#[test]
fn a_reference_in_a_file_that_is_not_text_leaves_the_renumber_undone() {
    let sandbox = Sandbox::new();
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    let mine = format!("{MIGRATIONS}/202612111100_second.sql");
    sandbox.write(path, &mine, "second\n");
    let mut blob = b"\xff\xfe 202612111100_second ".to_vec();
    blob.push(0);
    fs::write(path.join("blob.bin"), blob).unwrap();
    sandbox.git.commit(&worktree, "t-7: second").unwrap();
    let first = format!("{MIGRATIONS}/202612111100_first.sql");
    sandbox.push_to_main("first", &first, "first\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    let rule = migrations_rule();
    assert_eq!(
        sandbox
            .git
            .renumber_migrations(&worktree, &rule, &merged)
            .unwrap(),
        None
    );
    assert_eq!(sandbox.git.head(path).unwrap(), merged);
    assert!(path.join(&mine).exists());
    assert!(!sandbox.git.changed(&worktree).unwrap());
}

/// A branch with one migration at main's version, `other` committed
/// beside it, then main's first merged in.
fn clash_with(other: &str, text: &str) -> (Sandbox, Worktree, CommitSha) {
    let sandbox = Sandbox::new();
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    let mine = format!("{MIGRATIONS}/202612111100_second.sql");
    sandbox.write(path, &mine, "second\n");
    sandbox.write(path, other, text);
    sandbox.git.commit(&worktree, "t-7: second").unwrap();
    let first = format!("{MIGRATIONS}/202612111100_first.sql");
    sandbox.push_to_main("first", &first, "first\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    (sandbox, worktree, merged)
}

fn renumber_is_left_undone(sandbox: &Sandbox, worktree: &Worktree, merged: &CommitSha) {
    let done = sandbox
        .git
        .renumber_migrations(worktree, &migrations_rule(), merged)
        .unwrap();
    assert_eq!(done, None);
    assert_eq!(&sandbox.git.head(&worktree.path).unwrap(), merged);
    assert!(!sandbox.git.changed(worktree).unwrap());
}

/// Another migration's text that holds the stem is data it may act on:
/// it is not rewritten, and the renumber is not mechanical.
#[test]
fn a_renumber_does_not_rewrite_a_migrations_own_text() {
    let other = format!("{MIGRATIONS}/202612111050_audit.sql");
    let text = "INSERT INTO audit VALUES ('202612111100_second');\n";
    let (sandbox, worktree, merged) = clash_with(&other, text);
    renumber_is_left_undone(&sandbox, &worktree, &merged);
}

/// A reference by version alone cannot be found by the stem, so the
/// renumber is not mechanical.
#[test]
fn a_renumber_with_a_reference_by_version_alone_is_left_undone() {
    let (sandbox, worktree, merged) = clash_with("check.sh", "test \"$applied\" = 202612111100\n");
    renumber_is_left_undone(&sandbox, &worktree, &merged);
}

/// A version that is no date is refused whole: nothing is renamed.
#[test]
fn a_renumber_with_an_added_version_that_is_no_date_is_left_undone() {
    let sandbox = Sandbox::new();
    let base = format!("{MIGRATIONS}/202612111000_base.sql");
    sandbox.push_to_main("base", &base, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let bad = format!("{MIGRATIONS}/202602300900_bad.sql");
    sandbox.write(&worktree.path, &bad, "bad\n");
    sandbox.git.commit(&worktree, "t-7: bad").unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a merge");
    };
    renumber_is_left_undone(&sandbox, &worktree, &merged);
}

/// An interrupted rewrite is recovered without taking unrelated work.
#[test]
fn interrupted_renumber_is_retried_without_losing_other_work() {
    let (sandbox, worktree, _, merged) = two_branches_at_one_version();
    let path = &worktree.path;
    let marker = path.join(sandbox.run(path, &["rev-parse", "--git-path", "yard-renumber-stop"]));
    fs::write(&marker, "stop").unwrap();
    assert!(
        sandbox
            .git
            .renumber_migrations(&worktree, &migrations_rule(), &merged)
            .is_err()
    );
    fs::remove_file(marker).unwrap();
    sandbox.write(path, "README", "unrelated work\n");
    sandbox.write(path, "staged-note", "staged work\n");
    sandbox.run(path, &["add", "--", "staged-note"]);
    sandbox.write(path, "staged-note", "unstaged over staged work\n");
    let result = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap();
    assert!(result.is_some(), "interrupted renumber was declined");
    assert!(
        path.join(MIGRATIONS)
            .join("202612111101_second.sql")
            .exists()
    );
    assert_eq!(
        fs::read_to_string(path.join("README")).unwrap(),
        "unrelated work\n"
    );
    assert_eq!(
        fs::read_to_string(path.join("staged-note")).unwrap(),
        "unstaged over staged work\n"
    );
    assert_eq!(sandbox.run(path, &["show", ":staged-note"]), "staged work");
    assert_eq!(
        sandbox.run(path, &["diff", "--cached", "--name-only"]),
        "staged-note"
    );
    assert_eq!(
        fs::read_to_string(path.join("src/store/search.rs")).unwrap(),
        "const SQL: &str = include_str!(\"migrations/202612111101_second.sql\");\n// 202612111100_secondary is another name.\n"
    );
    assert!(
        !path
            .join(MIGRATIONS)
            .join("202612111100_second.sql")
            .exists()
    );
    assert!(!sandbox.git.renumber_record(path).unwrap().exists());
}

/// Recovery must not erase edits made after the interrupted write, even
/// when those edits are only in the index.
#[test]
fn interrupted_renumber_refuses_other_edits_in_recorded_files() {
    for staged in [false, true] {
        let (sandbox, worktree, _, merged) = two_branches_at_one_version();
        let path = &worktree.path;
        let marker =
            path.join(sandbox.run(path, &["rev-parse", "--git-path", "yard-renumber-stop"]));
        fs::write(&marker, "stop").unwrap();
        assert!(
            sandbox
                .git
                .renumber_migrations(&worktree, &migrations_rule(), &merged)
                .is_err()
        );
        fs::remove_file(marker).unwrap();
        let file = "src/store/search.rs";
        let planned = fs::read(path.join(file)).unwrap();
        sandbox.write(path, file, "somebody else's work\n");
        if staged {
            sandbox.run(path, &["add", "--", file]);
            fs::write(path.join(file), planned).unwrap();
        }
        let before = sandbox.run(path, &["diff", "HEAD"]);
        let error = sandbox
            .git
            .renumber_migrations(&worktree, &migrations_rule(), &merged)
            .unwrap_err();
        assert!(format!("{error:?}").contains(file), "{error:?}");
        assert_eq!(sandbox.run(path, &["diff", "HEAD"]), before);
        assert_eq!(sandbox.git.head(path).unwrap(), merged);
        assert!(sandbox.git.renumber_record(path).unwrap().exists());
    }
}

/// A lost reply after the commit must not leave a stale journal or make a
/// second commit, and work added after it remains untouched.
#[test]
fn interrupted_renumber_after_commit_recognizes_the_finished_commit() {
    let (sandbox, worktree, _, merged) = two_branches_at_one_version();
    let path = &worktree.path;
    let marker = path.join(sandbox.run(
        path,
        &["rev-parse", "--git-path", "yard-renumber-stop-committed"],
    ));
    fs::write(&marker, "stop").unwrap();
    assert!(
        sandbox
            .git
            .renumber_migrations(&worktree, &migrations_rule(), &merged)
            .is_err()
    );
    fs::remove_file(marker).unwrap();
    let committed = sandbox.git.head(path).unwrap();
    assert_ne!(committed, merged);
    sandbox.write(path, "README", "new work\n");
    let result = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap()
        .unwrap();
    assert_eq!(result.commit, committed);
    assert_eq!(result.renumbers[0].to, "202612111101_second.sql");
    assert_eq!(sandbox.git.head(path).unwrap(), committed);
    assert_eq!(
        fs::read_to_string(path.join("README")).unwrap(),
        "new work\n"
    );
    assert!(!sandbox.git.renumber_record(path).unwrap().exists());
}

/// A step that fails part way puts the merge back as git made it.
#[test]
fn a_renumber_that_fails_part_way_is_rolled_back() {
    let other = "src/store/search.rs";
    let (sandbox, worktree, merged) = clash_with(
        other,
        "include_str!(\"migrations/202612111100_second.sql\");\n",
    );
    let path = &worktree.path;
    // Refuse the commit after the rewrite and move have both happened.
    let hooks = sandbox.run(path, &["rev-parse", "--git-path", "hooks"]);
    let hook = path.join(hooks).join("pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let done = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged);
    assert!(done.is_err(), "{done:?}");
    assert_eq!(sandbox.git.head(path).unwrap(), merged);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    let search = fs::read_to_string(path.join(other)).unwrap();
    assert!(search.contains("202612111100_second"), "{search}");
}

/// A pass that stopped after yard's renumber commit left it as the head:
/// `undo_renumber` puts the job's own head back, and touches nothing else
/// (t-802).
#[test]
fn yards_renumber_commit_is_undone_and_a_job_commit_is_not() {
    let (sandbox, worktree, _, merged) = two_branches_at_one_version();
    let path = &worktree.path;
    sandbox.write(path, "README.md", "formatted\n");
    let follow = sandbox.git.commit(&worktree, "t-7: format").unwrap();

    // The job's own commit, and the merge: neither is yard's.
    assert_eq!(sandbox.git.undo_renumber(&worktree, &follow).unwrap(), None);
    assert_eq!(sandbox.git.undo_renumber(&worktree, &merged).unwrap(), None);
    assert_eq!(sandbox.git.head(path).unwrap(), follow);

    let done = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap()
        .expect("a renumber");
    assert_eq!(sandbox.git.head(path).unwrap(), done.commit);

    let back = sandbox.git.undo_renumber(&worktree, &done.commit).unwrap();
    assert_eq!(back, Some(follow.clone()));
    assert_eq!(sandbox.git.head(path).unwrap(), follow);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    // The renumber can be made again, the same as the first time.
    let again = sandbox
        .git
        .renumber_migrations(&worktree, &migrations_rule(), &merged)
        .unwrap()
        .expect("a renumber again");
    assert_eq!(again.renumbers, done.renumbers);
}
