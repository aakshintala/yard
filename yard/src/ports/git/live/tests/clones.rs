//! Making and removing a clone, with a local repo as its origin (t-3131).

use super::*;

const NEW: &str = "example/gadgets";
const SECRET: &str = "ghs_read_only_secret";

fn origin(sandbox: &Sandbox) -> String {
    sandbox.root.join("remote.git").display().to_string()
}

/// A program to run as git: a shell script of `body`.
fn program(sandbox: &Sandbox, body: &str) -> OsString {
    let path = sandbox.root.join("fake-git");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path.into_os_string()
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn refusal(result: Result<(), PortError>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn a_clone_is_made_once_and_one_of_another_origin_is_left_alone() {
    let sandbox = Sandbox::new();
    let clone = sandbox.git.clones.join(NEW);
    sandbox.git.make_clone(NEW, &origin(&sandbox)).unwrap();
    assert_eq!(
        fs::read_to_string(clone.join("README")).unwrap(),
        "widgets\n"
    );
    fs::write(clone.join("kept"), "").unwrap();
    sandbox.git.make_clone(NEW, &origin(&sandbox)).unwrap();
    assert!(clone.join("kept").exists());

    let error = refusal(sandbox.git.make_clone(NEW, "/elsewhere.git"));
    assert!(error.contains("another origin"), "{error}");
    assert!(clone.join("kept").exists());
}

#[test]
fn a_clone_stopped_part_way_leaves_nothing_in_place_and_is_made_again() {
    let sandbox = Sandbox::new();
    let owner = sandbox.git.clones.join("example");
    // git fails having written part of the clone.
    let fails = program(
        &sandbox,
        r#"for last; do :; done; mkdir -p "$last/.git"; exit 1"#,
    );
    let made = sandbox.git.make_clone_by(&fails, NEW, &origin(&sandbox));
    assert!(made.is_err());
    assert_eq!(entries(&owner), ["widgets"]);
    // The process was killed, so nothing removed what it had written.
    fs::create_dir_all(owner.join("gadgets~making/.git")).unwrap();
    sandbox.git.make_clone(NEW, &origin(&sandbox)).unwrap();
    assert_eq!(entries(&owner), ["gadgets", "widgets"]);
    assert!(owner.join("gadgets/README").exists());
}

#[test]
fn a_clone_is_removed_unless_the_repo_has_a_worktree() {
    let sandbox = Sandbox::new();
    let clone = sandbox.git.clones.join(REPO);
    for worktree in [
        sandbox.git.worktrees.join(REPO).join("t-7"),
        sandbox.root.join("elsewhere"),
    ] {
        let path = worktree.to_str().unwrap();
        sandbox.run(&clone, &["worktree", "add", "--quiet", "--detach", path]);
        let error = refusal(sandbox.git.remove_clone(REPO));
        assert!(error.contains("has a worktree on this host"), "{error}");
        assert!(clone.join("README").exists());
        sandbox.run(&clone, &["worktree", "remove", path]);
    }
    sandbox.git.remove_clone(REPO).unwrap();
    assert_eq!(entries(clone.parent().unwrap()), [""; 0]);
    sandbox.git.remove_clone(REPO).unwrap();
}

#[test]
fn a_name_that_is_not_owner_and_name_is_refused_before_git_runs() {
    let sandbox = Sandbox::new();
    let ran = sandbox.root.join("ran");
    let records = program(&sandbox, &format!("touch {ran:?}"));
    for name in ["../widgets", "example/..", "/example/widgets", "widgets"] {
        let made = sandbox.git.make_clone_by(&records, name, &origin(&sandbox));
        assert!(made.is_err(), "{name}");
        assert!(sandbox.git.remove_clone(name).is_err(), "{name}");
    }
    assert!(!ran.exists());
    assert!(sandbox.git.clones.join(REPO).exists());
}

#[test]
fn the_token_reaches_git_in_its_environment_alone() {
    let mut sandbox = Sandbox::new();
    sandbox.git.github_token = Some(SECRET.to_string());
    let log = sandbox.root.join("git-log");
    let records = program(
        &sandbox,
        &format!(
            "echo \"$@\" >> {log:?}\n\
             [ -n \"$YARD_GIT_TOKEN\" ] && echo had-token >> {log:?}\n\
             exec git \"$@\""
        ),
    );
    sandbox
        .git
        .make_clone_by(&records, NEW, &origin(&sandbox))
        .unwrap();
    let other = refusal(sandbox.git.make_clone_by(&records, NEW, "/elsewhere.git"));
    let missing = refusal(
        sandbox
            .git
            .make_clone_by(&records, "example/none", "/elsewhere.git"),
    );
    assert!(!other.contains(SECRET) && !missing.contains(SECRET));
    let logged = fs::read_to_string(&log).unwrap();
    assert!(logged.contains("had-token"), "{logged}");
    // No file holds it: not the arguments logged, nor the clone's config,
    // nor yard's git config.
    let mut stack = vec![sandbox.root.clone()];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            stack.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else {
            let bytes = fs::read(&path).unwrap_or_default();
            let held = bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes());
            assert!(!held, "{}", path.display());
        }
    }
}
