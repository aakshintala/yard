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

/// t-1151: 1000 lines moved from one file to another, beside 30 new lines,
/// read as 1000 removed and 1000 added as moves; the new lines are not
/// moves. A path git quotes is read unquoted.
#[test]
fn lines_moved_between_files_are_read_as_moved() {
    let sandbox = Sandbox::new();
    let block: String = (1..=1_000)
        .map(|n| format!("fn widget_number_{n}() -> usize {{ {n} }}\n"))
        .collect();
    sandbox.push_to_main("base", "src/a.rs", &format!("fn keep() {{}}\n{block}"));
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "src/a.rs", "fn keep() {}\n");
    let fresh: String = (1..=30)
        .map(|n| format!("fn brand_new_{n}() -> u8 {{ {n} }}\n"))
        .collect();
    sandbox.write(&worktree.path, "src/b \"c\".rs", &format!("{fresh}{block}"));
    sandbox.git.commit(&worktree, "t-7: move").unwrap();

    let mut moved = sandbox.git.moved_lines(&worktree).unwrap();
    moved.sort_by(|a, b| a.path.cmp(&b.path));
    let counts: Vec<_> = moved
        .iter()
        .map(|file| (file.path.as_str(), file.removed.len(), file.added.len()))
        .collect();
    assert_eq!(
        counts,
        [("src/a.rs", 1_000, 0), ("src/b \"c\".rs", 0, 1_000)]
    );
    assert_eq!(moved[0].removed[0], "fn widget_number_1() -> usize { 1 }");
    let size =
        crate::conductor::split::size(&sandbox.git.branch_lines(&worktree).unwrap(), &moved, &[]);
    assert_eq!((size.lines, size.moved), (1_030, 1_000));
}

/// t-1195: a block moved out of an inline `mod tests { ... }` into its own
/// file loses an indent level; git still reads it as moved, and it counts
/// once.
#[test]
fn a_block_moved_out_of_a_nested_module_is_read_as_moved() {
    let sandbox = Sandbox::new();
    let block = |indent: &str| -> String {
        (1..=200)
            .map(|n| {
                format!(
                    "{indent}fn widget_number_{n}() -> usize {{\n{indent}    {n}\n{indent}}}\n\n"
                )
            })
            .collect()
    };
    sandbox.push_to_main(
        "base",
        "src/a.rs",
        &format!("fn keep() {{}}\n\nmod tests {{\n{}}}\n", block("    ")),
    );
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "src/a.rs", "fn keep() {}\n\nmod tests;\n");
    sandbox.write(&worktree.path, "src/a/tests.rs", &block(""));
    sandbox.git.commit(&worktree, "t-7: move").unwrap();

    let moved = sandbox.git.moved_lines(&worktree).unwrap();
    let size =
        crate::conductor::split::size(&sandbox.git.branch_lines(&worktree).unwrap(), &moved, &[]);
    let total: u32 = sandbox
        .git
        .branch_lines(&worktree)
        .unwrap()
        .iter()
        .map(|file| file.added + file.deleted)
        .sum();
    // 800 lines a side; blank lines and the `mod tests` lines are not moves.
    assert!(size.moved >= 590, "{size:?}");
    assert!(size.lines <= total - 590, "{size:?}");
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
