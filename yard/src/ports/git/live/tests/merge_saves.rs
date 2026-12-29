//! Moving unfinished repairs must neither restore stale main nor lose work.

use super::worktree::elsewhere;
use super::*;

fn conflicted(s: &Sandbox) -> Worktree {
    let w = s.git.worktree(REPO, TICKET).unwrap();
    s.write(&w.path, "README", "branch\n");
    s.write(&w.path, "other", "branch\n");
    s.git.commit(&w, "branch work").unwrap();
    s.git.push(&w, None).unwrap();
    s.push_to_main("first", "README", "main one\n");
    s.push_to_main("second", "other", "main one\n");
    assert!(matches!(
        s.git.merge_main(&w).unwrap(),
        MergeMain::Conflict { .. }
    ));
    w
}

fn moved(s: &Sandbox, w: &Worktree) -> Worktree {
    let clone = s.git.clones.join(REPO);
    s.run(
        &clone,
        &["worktree", "remove", "--force", w.path.to_str().unwrap()],
    );
    s.run(&clone, &["branch", "-D", "yard/t-7"]);
    let located = s
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { worktree, .. } = located else {
        panic!("{located:?}")
    };
    worktree
}

#[test]
fn untouched_conflicts_take_new_main_even_when_one_or_all_clear() {
    // Losing a new main edit or restoring old markers silently corrupts repair work.
    for clear in 0..=2 {
        let s = Sandbox::new();
        let w = conflicted(&s);
        s.run(&w.path, &["config", "merge.conflictStyle", "diff3"]);
        s.write(&w.path, "job-work", "saved by the job\n");
        let save = s.git.save_wip(&w).unwrap();
        let message = s.run(&w.path, &["log", "-1", "--format=%B", &save.0]);
        assert!(message.contains("Yard-Merge-Main: "), "{message}");
        assert_eq!(
            s.run(&w.path, &["rev-list", "--parents", "-n1", &save.0])
                .split_whitespace()
                .count(),
            2
        );
        s.push_to_main(
            "new-main",
            "README",
            if clear > 0 { "branch\n" } else { "main two\n" },
        );
        if clear == 2 {
            s.push_to_main("clear-other", "other", "branch\n");
        }
        let w = moved(&s, &w);
        let merge = s.git.merge_main(&w).unwrap();
        assert_eq!(matches!(merge, MergeMain::Conflict { .. }), clear < 2);
        let fresh = fs::read(w.path.join("README")).unwrap();
        s.git.restore_saved(&w).unwrap();
        assert_eq!(fs::read(w.path.join("README")).unwrap(), fresh);
        assert!(!w.path.join("README.yard-saved").exists());
        assert!(!w.path.join("other.yard-saved").exists());
        assert_eq!(
            fs::read_to_string(w.path.join("job-work")).unwrap(),
            "saved by the job\n"
        );
    }
}

#[test]
fn saving_a_pending_merge_save_does_not_turn_old_main_into_job_work() {
    let s = Sandbox::new();
    let w = conflicted(&s);
    s.write(&w.path, "job-work", "saved by the job\n");
    s.git.save_wip(&w).unwrap();
    s.push_to_main("new-main", "README", "main two\n");
    let w = moved(&s, &w);
    assert!(matches!(
        s.git.merge_main(&w).unwrap(),
        MergeMain::Conflict { .. }
    ));
    // No restore: moving again must include the still-pending job work.
    s.git.save_wip(&w).unwrap();
    let w = moved(&s, &w);
    assert!(matches!(
        s.git.merge_main(&w).unwrap(),
        MergeMain::Conflict { .. }
    ));
    let fresh = fs::read(w.path.join("README")).unwrap();
    s.git.restore_saved(&w).unwrap();
    assert_eq!(fs::read(w.path.join("README")).unwrap(), fresh);
    assert!(!w.path.join("README.yard-saved").exists());
    assert_eq!(
        fs::read_to_string(w.path.join("job-work")).unwrap(),
        "saved by the job\n"
    );
}

#[test]
fn overlapping_work_survives_another_move_and_only_unchanged_owned_copies_are_set_aside() {
    let s = Sandbox::new();
    let w = conflicted(&s);
    s.write(&w.path, "README", "half resolved\n");
    s.git.save_wip(&w).unwrap();
    s.push_to_main("new-main", "README", "main two\n");
    let w = moved(&s, &w);
    s.git.merge_main(&w).unwrap();
    s.git.restore_saved(&w).unwrap();
    assert_eq!(
        fs::read_to_string(w.path.join("README.yard-saved")).unwrap(),
        "half resolved\n"
    );
    s.git.save_wip(&w).unwrap();
    let w = moved(&s, &w);
    s.git.merge_main(&w).unwrap();
    s.git.restore_saved(&w).unwrap();
    assert_eq!(
        fs::read_to_string(w.path.join("README.yard-saved")).unwrap(),
        "half resolved\n"
    );
    // Resolve in place, leaving yard's copy alone, as the old brief instructed.
    s.write(&w.path, "README", "resolved\n");
    s.write(&w.path, "other", "resolved\n");
    s.run(&w.path, &["add", "README", "other"]);
    s.run(&w.path, &["commit", "--quiet", "--no-edit"]);
    assert!(s.git.changed(&w).unwrap());
    s.git.set_aside_saved_copies(&w).unwrap();
    assert!(!s.git.changed(&w).unwrap());
    let root = s
        .git
        .kept_save(&w.path)
        .unwrap()
        .with_file_name("yard-set-aside");
    let kept = fs::read_dir(root)
        .unwrap()
        .find_map(|entry| {
            let path = entry.unwrap().path().join("README.yard-saved");
            fs::read_to_string(path).ok()
        })
        .unwrap();
    assert_eq!(kept, "half resolved\n");
}

#[test]
fn a_save_without_a_merge_trailer_keeps_the_conservative_copy() {
    let s = Sandbox::new();
    let w = conflicted(&s);
    let saved = s.git.save_wip(&w).unwrap();
    let tree = s.run(&w.path, &["rev-parse", &format!("{}^{{tree}}", saved.0)]);
    let parent = s.run(&w.path, &["rev-parse", &format!("{}^", saved.0)]);
    let message = s.run(&w.path, &["log", "-1", "--format=%B", &saved.0]);
    let legacy_message = message
        .lines()
        .filter(|line| !line.starts_with("Yard-Merge-Main: "))
        .collect::<Vec<_>>()
        .join("\n");
    let legacy = s.run(
        &w.path,
        &["commit-tree", &tree, "-p", &parent, "-m", &legacy_message],
    );
    s.run(
        &w.path,
        &[
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("{legacy}:refs/yard/wip/yard/t-7"),
        ],
    );
    s.push_to_main("new-main", "README", "main two\n");
    let w = moved(&s, &w);
    s.git.merge_main(&w).unwrap();
    s.git.restore_saved(&w).unwrap();
    let copy = fs::read_to_string(w.path.join("README.yard-saved")).unwrap();
    assert!(copy.contains("main one"), "{copy}");
}

#[test]
fn edited_copies_and_user_suffix_files_remain_changes() {
    let s = Sandbox::new();
    let w = conflicted(&s);
    s.write(&w.path, "README", "half resolved\n");
    s.git.save_wip(&w).unwrap();
    s.push_to_main("new-main", "README", "main two\n");
    let w = moved(&s, &w);
    s.git.merge_main(&w).unwrap();
    s.git.restore_saved(&w).unwrap();
    s.write(&w.path, "README", "resolved\n");
    s.write(&w.path, "other", "resolved\n");
    s.run(&w.path, &["add", "README", "other"]);
    s.run(&w.path, &["commit", "--quiet", "--no-edit"]);
    s.write(&w.path, "README.yard-saved", "edited work\n");
    s.write(&w.path, "x.yard-saved", "user work\n");
    s.git.set_aside_saved_copies(&w).unwrap();
    assert_eq!(
        fs::read_to_string(w.path.join("README.yard-saved")).unwrap(),
        "edited work\n"
    );
    assert_eq!(
        fs::read_to_string(w.path.join("x.yard-saved")).unwrap(),
        "user work\n"
    );
    assert!(s.git.changed(&w).unwrap());
}
