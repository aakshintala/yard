//! The slot's copy under `job_build_dir = "slot_copy"`, against real git
//! worktrees.

use std::fs;
use std::path::Path;

use super::*;
use crate::ports::job_runner::slots::SlotPaths;
use crate::testing::TempDir;

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A clone with a commit on `main`, and a lane worktree of it on a branch
/// with one commit more: `src/lib.rs` changed, `src/new.rs` added and
/// `src/gone.rs` removed. The
/// worktree also holds an untracked file and an ignored build directory.
fn lane(root: &Path) -> std::path::PathBuf {
    let clone = root.join("clone");
    fs::create_dir_all(clone.join("src")).unwrap();
    git_out(&clone, &["init", "--quiet", "-b", "main"]);
    git_out(&clone, &["config", "user.name", "Yard"]);
    git_out(&clone, &["config", "user.email", "yard@example.invalid"]);
    fs::write(clone.join(".gitignore"), "target/\n").unwrap();
    fs::write(clone.join("src/lib.rs"), "fn a() {}\n").unwrap();
    fs::write(clone.join("src/gone.rs"), "gone\n").unwrap();
    fs::write(clone.join("README.md"), "readme\n").unwrap();
    git_out(&clone, &["add", "."]);
    git_out(&clone, &["commit", "--quiet", "-m", "base"]);
    let lane = root.join("lanes/t-1");
    git_out(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-1",
            lane.to_str().unwrap(),
        ],
    );
    fs::write(lane.join("src/lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    fs::write(lane.join("src/new.rs"), "new\n").unwrap();
    fs::remove_file(lane.join("src/gone.rs")).unwrap();
    git_out(&lane, &["add", "--all"]);
    git_out(&lane, &["commit", "--quiet", "-m", "change"]);
    fs::write(lane.join("notes.txt"), "untracked\n").unwrap();
    fs::create_dir_all(lane.join("target")).unwrap();
    fs::write(lane.join("target/out"), "ignored\n").unwrap();
    lane
}

#[test]
fn the_copy_holds_what_git_sees_in_the_worktree_and_nothing_it_removed() {
    let root = TempDir::new("slot-copy", "sync");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let src = slot_dir.join("src");
    // Left from an earlier ticket: a file this worktree does not have, one
    // that differs, and an ignored build directory the copy keeps.
    fs::create_dir_all(src.join("old")).unwrap();
    fs::write(src.join("old/stale.rs"), "stale\n").unwrap();
    fs::write(src.join(".gitignore"), "target/\n").unwrap();
    fs::create_dir_all(src.join("target")).unwrap();
    fs::write(src.join("target/warm"), "warm\n").unwrap();
    fs::create_dir_all(src.join("src")).unwrap();
    fs::write(src.join("src/lib.rs"), "older\n").unwrap();
    fs::write(src.join("src/gone.rs"), "gone\n").unwrap();
    fs::write(src.join("README.md"), "readme\n").unwrap();
    let kept = fs::metadata(src.join("README.md"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();

    let read = |path: &str| fs::read_to_string(src.join(path)).unwrap();
    assert_eq!(read("src/lib.rs"), "fn a() {}\nfn b() {}\n");
    assert_eq!(read("src/new.rs"), "new\n");
    assert_eq!(read("notes.txt"), "untracked\n");
    assert!(!src.join("src/gone.rs").exists());
    assert!(
        !src.join("old").exists(),
        "the stale file and its empty directory go"
    );
    assert!(
        !src.join("target/out").exists(),
        "an ignored file is not copied"
    );
    assert_eq!(
        read("target/warm"),
        "warm\n",
        "the copy's ignored files stay"
    );
    // A file already the same is not written, so a build sees it unchanged.
    let after = fs::metadata(src.join("README.md"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(after, kept);
    // `.git` is a file naming the worktree's git directory, not a copy.
    let git_dir = git_out(&lane, &["rev-parse", "--absolute-git-dir"]);
    assert_eq!(read(".git"), format!("gitdir: {}\n", git_dir.trim()));
    // The caller's place below the worktree is the same place in the copy.
    assert_eq!(copy.dir_for(&lane.join("src")), src.join("src"));
    assert_eq!(copy.dir_for(&root), src);
}

#[test]
fn git_that_only_reads_works_in_the_copy() {
    let root = TempDir::new("slot-copy", "git");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    let src = slot_dir.join("src");
    let index = fs::read(lane.join(".git")).unwrap();
    let index = Path::new(
        String::from_utf8(index)
            .unwrap()
            .trim_start_matches("gitdir: ")
            .trim(),
    )
    .join("index");
    let index_before = fs::read(&index).unwrap();

    let listed = git_out(&src, &["ls-files"]);
    assert_eq!(listed, ".gitignore\nREADME.md\nsrc/lib.rs\nsrc/new.rs\n");
    let diff = git_out(&src, &["diff", "--name-only", "main...HEAD"]);
    assert_eq!(diff, "src/gone.rs\nsrc/lib.rs\nsrc/new.rs\n");
    // `git status` with optional locks off reads, and leaves the shared
    // index as it was.
    git_out(&src, &["status", "--porcelain"]);
    assert_eq!(fs::read(&index).unwrap(), index_before);
}

#[test]
fn what_the_command_changed_in_the_copy_is_copied_back() {
    let root = TempDir::new("slot-copy", "back");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    let src = slot_dir.join("src");
    // A formatter-like rewrite: write a new file and rename it over the old.
    let script = "{ cat src/lib.rs; echo '// formatted'; } > src/lib.rs.tmp \
                  && mv src/lib.rs.tmp src/lib.rs && echo made > made.rs \
                  && rm notes.txt && mkdir -p target && echo built > target/bin";
    let status = crate::testing::command("sh")
        .args(["-c", script])
        .current_dir(&src)
        .status()
        .unwrap();
    assert!(status.success());
    let untouched = fs::metadata(lane.join("README.md"))
        .unwrap()
        .modified()
        .unwrap();

    copy.copy_back().unwrap();

    let read = |path: &str| fs::read_to_string(lane.join(path)).unwrap();
    assert_eq!(read("src/lib.rs"), "fn a() {}\nfn b() {}\n// formatted\n");
    assert_eq!(read("made.rs"), "made\n");
    assert!(!lane.join("notes.txt").exists());
    assert!(
        !lane.join("target/bin").exists(),
        "ignored output stays in the copy"
    );
    assert_eq!(
        fs::metadata(lane.join("README.md"))
            .unwrap()
            .modified()
            .unwrap(),
        untouched
    );
}

#[test]
fn a_reviewer_s_copy_writes_nothing_back() {
    let root = TempDir::new("slot-copy", "reviewer");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, false).unwrap();
    let src = slot_dir.join("src");
    fs::write(src.join("src/lib.rs"), "rewritten\n").unwrap();
    fs::write(src.join("made.rs"), "made\n").unwrap();
    fs::remove_file(src.join("notes.txt")).unwrap();

    copy.copy_back().unwrap();

    assert_eq!(
        fs::read_to_string(lane.join("src/lib.rs")).unwrap(),
        "fn a() {}\nfn b() {}\n"
    );
    assert!(!lane.join("made.rs").exists());
    assert!(lane.join("notes.txt").exists());
}

#[test]
fn each_slot_has_its_own_copy_and_the_cap_counts_it() {
    let root = TempDir::new("slot-copy", "slots");
    let lane = lane(&root);
    let worktrees = root.join("worktrees");
    let mut one = SlotPaths::new(&worktrees, Path::new("o/r"), 1);
    let mut two = SlotPaths::new(&worktrees, Path::new("o/r"), 2);
    for paths in [&mut one, &mut two] {
        paths.make(None).unwrap();
        SlotCopy::prepare(&lane, &paths.slot_dir, true).unwrap();
    }
    fs::write(one.slot_dir.join("src/notes.txt"), "slot one's own\n").unwrap();
    assert_eq!(
        fs::read_to_string(two.slot_dir.join("src/notes.txt")).unwrap(),
        "untracked\n"
    );
    // The copy is the slot directory's only content: a cap of 0 GB finds it
    // over and removes it, copy and all; the next build makes it again.
    assert!(crate::ports::job_runner::slots::dir_size(&one.slot_dir) > 0);
    assert!(one.make(Some(0)).unwrap());
    assert!(!one.slot_dir.join("src").exists());
    SlotCopy::prepare(&lane, &one.slot_dir, true).unwrap();
    assert!(one.slot_dir.join("src/src/new.rs").exists());
}

/// Run `script` in the copy, as a command would.
fn run_in(dir: &Path, script: &str) {
    let status = crate::testing::command("sh")
        .args(["-c", script])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_file_that_became_a_directory_or_the_reverse_is_copied_back_whole() {
    let root = TempDir::new("slot-copy", "shapes");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    let src = slot_dir.join("src");
    run_in(
        &src,
        "rm notes.txt && mkdir notes.txt && echo child > notes.txt/child \
         && rm README.md && mkdir README.md && echo in > README.md/inner",
    );
    copy.copy_back().unwrap();
    let read = |path: &str| fs::read_to_string(lane.join(path)).unwrap();
    assert_eq!(read("notes.txt/child"), "child\n");
    assert_eq!(read("README.md/inner"), "in\n");

    // And back: a directory the command made a file again.
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    run_in(&src, "rm -r notes.txt && echo plain > notes.txt");
    copy.copy_back().unwrap();
    assert_eq!(read("notes.txt"), "plain\n");
}

#[test]
fn a_copy_back_that_fails_says_so() {
    let root = TempDir::new("slot-copy", "failing");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    let src = slot_dir.join("src");
    run_in(&src, "echo made > made.rs");
    // The worktree's place is taken by a file: nothing can be written there.
    fs::remove_dir_all(&lane).unwrap();
    fs::write(&lane, "").unwrap();
    assert!(copy.copy_back().is_err());

    let hold = Hold::default();
    hold.set(Some(copy));
    hold.copy_back(|| Ok::<_, String>(()));
    assert_eq!(
        hold.code(0),
        1,
        "a success whose changes were lost is not one"
    );
    assert_eq!(hold.code(7), 7);
}

#[test]
fn a_file_the_last_ticket_tracked_and_this_one_ignores_does_not_stay() {
    let root = TempDir::new("slot-copy", "newly-ignored");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    // The last ticket's worktree tracks `extra.txt`.
    let earlier = root.join("lanes/t-0");
    let clone = root.join("clone");
    git_out(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-0",
            earlier.to_str().unwrap(),
        ],
    );
    fs::write(earlier.join("extra.txt"), "extra\n").unwrap();
    git_out(&earlier, &["add", "extra.txt"]);
    git_out(&earlier, &["commit", "--quiet", "-m", "extra"]);
    SlotCopy::prepare(&earlier, &slot_dir, true).unwrap();
    assert!(slot_dir.join("src/extra.txt").exists());
    // This one does not have it, and ignores the name.
    fs::write(lane.join(".gitignore"), "target/\nextra.txt\n").unwrap();
    SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    assert!(!slot_dir.join("src/extra.txt").exists());
}

#[test]
fn a_file_whose_name_is_not_utf8_is_copied() {
    use std::os::unix::ffi::OsStrExt;
    let root = TempDir::new("slot-copy", "bytes");
    let lane = lane(&root);
    let name = std::ffi::OsStr::from_bytes(b"odd-\xff.txt");
    if fs::write(lane.join(name), "odd\n").is_err() {
        return; // a file system that refuses such names
    }
    let slot_dir = root.join("cache/slot-1");
    SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    assert_eq!(
        fs::read_to_string(slot_dir.join("src").join(name)).unwrap(),
        "odd\n"
    );
}

#[test]
fn a_late_copy_back_with_the_copy_moved_away_deletes_nothing() {
    let root = TempDir::new("slot-copy", "moved");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    // Expiry set the directory aside: the copy's path is gone.
    fs::rename(&slot_dir, root.join("cache/slot-1.expired")).unwrap();

    assert!(copy.copy_back().is_err());

    assert!(lane.join("src/lib.rs").exists());
    assert!(lane.join("src/new.rs").exists());
    assert!(lane.join("notes.txt").exists());
}

#[test]
fn a_copy_back_the_slot_refuses_changes_nothing_and_fails_the_command() {
    let root = TempDir::new("slot-copy", "refused");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    run_in(&slot_dir.join("src"), "echo made > made.rs && rm notes.txt");
    let hold = Hold::default();
    hold.set(Some(copy));

    hold.copy_back(|| Err::<(), _>("the slot was expired".to_string()));

    assert!(!lane.join("made.rs").exists());
    assert!(lane.join("notes.txt").exists());
    assert_eq!(hold.code(0), 1);
}

#[test]
fn a_copy_set_aside_during_the_copy_back_deletes_nothing_and_fails() {
    let root = TempDir::new("slot-copy", "cut");
    let lane = lane(&root);
    let slot_dir = root.join("cache/slot-1");
    let copy = SlotCopy::prepare(&lane, &slot_dir, true).unwrap();
    let aside = root.join("cache/slot-1.expired");
    // Expiry renames the copy after the first file's stamp was read.
    let cut = std::cell::Cell::new(false);
    let result = copy.copy_back_with(|| {
        if !cut.replace(true) {
            fs::rename(&slot_dir, &aside).unwrap();
        }
    });
    assert!(result.is_err());
    assert!(lane.join("src/lib.rs").exists());
    assert!(lane.join("notes.txt").exists());
}
