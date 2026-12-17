//! The branch's lines per file against main (pipeline.md, "Splitting a big
//! ticket").

use super::*;

#[test]
fn a_renamed_file_counts_only_the_lines_its_move_changed() {
    let sandbox = Sandbox::new();
    let body: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    sandbox.push_to_main("base", "src/old.rs", &body);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.run(&worktree.path, &["mv", "src/old.rs", "src/new.rs"]);
    sandbox.write(
        &worktree.path,
        "src/new.rs",
        &body.replace("line 7\n", "seven\n"),
    );
    // A path git quotes without `-z`.
    sandbox.write(&worktree.path, "docs/caf\u{e9}.md", "one\ntwo\n");
    sandbox.git.commit(&worktree, "t-7: move").unwrap();

    let mut lines = sandbox.git.branch_lines(&worktree).unwrap();
    lines.sort_by(|a, b| a.path.cmp(&b.path));

    let file = |path: &str, added, deleted| FileLines {
        path: path.to_string(),
        added,
        deleted,
    };
    assert_eq!(
        lines,
        [file("docs/caf\u{e9}.md", 2, 0), file("src/new.rs", 1, 1)]
    );
}

#[test]
fn numstat_reads_renames_under_their_new_path_and_binaries_as_none() {
    let stdout = "3\t1\ta.rs\0-\t-\timage.png\0\
                  2\t2\t\0old/b.rs\0new/b.rs\0";
    let read: Vec<_> = numstat_lines(stdout)
        .into_iter()
        .map(|file| (file.path, file.added, file.deleted))
        .collect();
    assert_eq!(
        read,
        [
            ("a.rs".to_string(), 3, 1),
            ("image.png".to_string(), 0, 0),
            ("new/b.rs".to_string(), 2, 2),
        ]
    );
}
