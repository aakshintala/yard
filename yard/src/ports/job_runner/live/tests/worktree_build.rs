//! A model job's end reports the build output its worktree holds when the
//! repo's builds belong in a slot (repos.md section 6, `worktree_build_gb`).

use super::*;

/// A worktree holding a `target` build directory of 3 MiB plus a source
/// file outside it.
fn with_build_output(setup: &Setup) {
    let worktree = setup.root.join("worktree");
    let target = worktree.join("target/debug");
    fs::create_dir_all(&target).unwrap();
    fs::write(worktree.join("target/CACHEDIR.TAG"), "").unwrap();
    fs::write(target.join("widgets"), vec![0u8; 3 << 20]).unwrap();
    fs::write(worktree.join("lib.rs"), vec![b'x'; 4 << 20]).unwrap();
}

fn ended(setup: &Setup, measure: bool) -> Option<u32> {
    let mut config = setup.config();
    config.measure_build = measure;
    let runner = LiveJobRunner::new(config);
    setup.record("DONE", "Done.");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert!(runner.wait_for(&job, wait::bound()).unwrap().is_some());
    runner.result(&job).unwrap().usage.worktree_build_mb
}

#[test]
fn a_job_end_reports_the_build_output_its_worktree_holds() {
    let setup = Setup::new("worktree-build");
    with_build_output(&setup);
    // The `target` tree counts, rounded up past the tag file's 0 bytes;
    // the source file beside it does not.
    assert_eq!(ended(&setup, true), Some(3));
}

#[test]
fn a_repo_that_builds_in_its_worktree_reports_none() {
    let setup = Setup::new("worktree-build-off");
    with_build_output(&setup);
    assert_eq!(ended(&setup, false), None);
}

#[test]
fn a_target_without_a_cachedir_tag_is_not_build_output() {
    let setup = Setup::new("worktree-build-untagged");
    let dir = setup.root.join("worktree/target");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("notes"), vec![0u8; 1 << 20]).unwrap();
    assert_eq!(
        super::super::worktree_build::build_bytes(&setup.root.join("worktree")),
        0
    );
}

/// Build output that is not Cargo's (`build/`, named in the ignore file) is
/// counted, and a tagged `target` that is also ignored counts once.
#[test]
fn ignored_build_output_of_any_tool_counts_once() {
    let setup = Setup::new("worktree-build-ignored");
    let worktree = setup.root.join("worktree");
    fs::create_dir_all(worktree.join("build")).unwrap();
    fs::write(worktree.join("build/bundle"), vec![0u8; 2 << 20]).unwrap();
    fs::write(worktree.join(".gitignore"), "build/\ntarget/\n").unwrap();
    assert!(
        crate::testing::command(crate::testing::git())
            .arg("-C")
            .arg(&worktree)
            .arg("init")
            .arg("-q")
            .status()
            .unwrap()
            .success()
    );
    with_build_output(&setup);
    let bytes = super::super::worktree_build::build_bytes(&worktree);
    assert_eq!(bytes, (2 << 20) + (3 << 20));
}
