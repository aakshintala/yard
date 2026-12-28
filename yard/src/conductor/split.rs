//! A branch's size, as the split rule counts it (pipeline.md, "Splitting a big
//! ticket"): added plus deleted lines against the merge base, a moved line
//! counted once, leaving out the repo's `generated` paths and the built-in
//! lockfiles and snapshots. The PR
//! backstop counts a built branch with it; the questions job's estimate is
//! told to count the same way.

use std::collections::HashMap;

use crate::config::{Generated, Glob};
use crate::ports::git::{FileLines, MovedLines};

/// Files never counted, in every repo: lockfiles and snapshot files.
pub(crate) const UNCOUNTED: [&str; 5] = [
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "*.snap",
];

/// A branch's counted size: the line total, with each moved line counted
/// once; how many moved lines that counted once; and each counted path's
/// added plus deleted lines, moves counted on both sides, biggest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) lines: u32,
    pub(crate) moved: u32,
    pub(crate) paths: Vec<(String, u32)>,
}

impl Size {
    /// The paths as the park's `seen` names them: `a.rs (900), b.rs (300)`,
    /// at most `most`, then how many more.
    pub(crate) fn named_paths(&self, most: usize) -> String {
        let mut named: Vec<String> = self
            .paths
            .iter()
            .take(most)
            .map(|(path, lines)| format!("{path} ({lines})"))
            .collect();
        if self.paths.len() > most {
            named.push(format!("and {} more", self.paths.len() - most));
        }
        named.join(", ")
    }
}

/// Whether `path` is left out of the size: a `generated` path or a built-in one.
pub(crate) fn uncounted(path: &str, generated: &[Generated]) -> bool {
    Generated::matching(generated, path).is_some()
        || UNCOUNTED
            .iter()
            .any(|glob| Glob::parse(glob).is_ok_and(|glob| glob.matches(path)))
}

/// The size of `files`, git's per-file counts with renames already detected
/// (`Git::branch_lines`): a renamed file counts only the lines its move
/// changed. A line moved between files, which `files` counts once removed
/// and once added, counts once: `moved` (`Git::moved_lines`) gives each
/// file's moved lines, and the lesser of the counted files' moved removals
/// and moved additions is taken off the total (t-1151).
pub(crate) fn size(files: &[FileLines], moved: &[MovedLines], generated: &[Generated]) -> Size {
    let mut paths: Vec<(String, u32)> = files
        .iter()
        .filter(|file| !uncounted(&file.path, generated))
        .map(|file| (file.path.clone(), file.added.saturating_add(file.deleted)))
        .filter(|(_, lines)| *lines > 0)
        .collect();
    paths.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let lines = paths
        .iter()
        .fold(0u32, |total, (_, lines)| total.saturating_add(*lines));
    // A moved line comes off only when a counted file's removal and a
    // counted file's addition are the same text, leading whitespace
    // trimmed: the pairs are matched after the uncounted paths are left out,
    // not by totals.
    let mut removed: HashMap<&str, u32> = HashMap::new();
    for line in moved
        .iter()
        .filter(|file| !uncounted(&file.path, generated))
        .flat_map(|file| &file.removed)
        .filter_map(|line| move_key(line))
    {
        *removed.entry(line).or_default() += 1;
    }
    let mut matched = 0u32;
    for line in moved
        .iter()
        .filter(|file| !uncounted(&file.path, generated))
        .flat_map(|file| &file.added)
        .filter_map(|line| move_key(line))
    {
        if let Some(left) = removed.get_mut(line).filter(|left| **left > 0) {
            *left -= 1;
            matched = matched.saturating_add(1);
        }
    }
    let moved = matched.min(lines);
    Size {
        lines: lines - moved,
        moved,
        paths,
    }
}

/// The text a moved line is matched by: its leading whitespace trimmed, so a
/// move that changes its indent still matches; `None` for a blank line,
/// which is never matched.
fn move_key(line: &str) -> Option<&str> {
    let key = line.trim_start();
    (!key.trim_end().is_empty()).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, added: u32, deleted: u32) -> FileLines {
        FileLines {
            path: path.to_string(),
            added,
            deleted,
        }
    }

    fn generated(glob: &str) -> Generated {
        Generated {
            paths: Glob::parse(glob).unwrap(),
            regenerate: "make gen".to_string(),
        }
    }

    #[test]
    fn generated_paths_lockfiles_and_snapshots_are_not_counted() {
        let files = [
            file("src/a.rs", 300, 100),
            file("app/screens/home.png", 0, 0),
            file("app/generated/api.swift", 900, 900),
            file("Cargo.lock", 400, 12),
            file("console/package-lock.json", 2000, 0),
            file("web/yarn.lock", 10, 10),
            file("web/pnpm-lock.yaml", 10, 10),
            file("src/snapshots/a__b.snap", 700, 0),
            file("docs/b.md", 5, 0),
        ];
        let size = size(&files, &[], &[generated("app/generated/**")]);
        assert_eq!(size.lines, 405);
        assert_eq!(
            size.paths,
            vec![("src/a.rs".to_string(), 400), ("docs/b.md".to_string(), 5)]
        );
    }

    /// A pure move reads as zero lines under its new path from `branch_lines`,
    /// so it adds nothing; a move with an edit counts only the edit.
    #[test]
    fn a_pure_move_counts_nothing_and_an_edited_move_only_its_edit() {
        let files = [file("src/new.rs", 0, 0), file("src/moved.rs", 1, 1)];
        let size = size(&files, &[], &[]);
        assert_eq!(size.lines, 2);
        assert_eq!(size.paths, vec![("src/moved.rs".to_string(), 2)]);
    }

    /// Moved lines named `<block> <n>`, `n` below the counts.
    fn moved(path: &str, removed: &str, added: &str, count: u32) -> MovedLines {
        let lines = |block: &str, count| (0..count).map(|n| format!("{block} {n}")).collect();
        MovedLines {
            path: path.to_string(),
            removed: lines(removed, if removed.is_empty() { 0 } else { count }),
            added: lines(added, if added.is_empty() { 0 } else { count }),
        }
    }

    /// t-1151: 1000 lines moved from one file to another count 1000, not
    /// 2000, and the size says 1000 were moved.
    #[test]
    fn a_line_moved_between_files_counts_once() {
        let files = [file("src/old.rs", 0, 1_000), file("src/new.rs", 1_000, 0)];
        let size = size(
            &files,
            &[
                moved("src/old.rs", "x", "", 1_000),
                moved("src/new.rs", "", "x", 1_000),
            ],
            &[],
        );
        assert_eq!(size.lines, 1_000);
        assert_eq!(size.moved, 1_000);
        assert_eq!(
            size.paths,
            vec![
                ("src/new.rs".to_string(), 1_000),
                ("src/old.rs".to_string(), 1_000)
            ]
        );
    }

    /// t-1195: a block moved out of a nested module loses indent levels;
    /// it still counts once.
    #[test]
    fn a_de_indented_move_counts_once() {
        let files = [file("src/a.rs", 0, 100), file("src/a/tests.rs", 100, 0)];
        let old = MovedLines {
            path: "src/a.rs".to_string(),
            removed: (0..100).map(|n| format!("        let x{n} = 1;")).collect(),
            added: Vec::new(),
        };
        let new = MovedLines {
            path: "src/a/tests.rs".to_string(),
            removed: Vec::new(),
            added: (0..100).map(|n| format!("    let x{n} = 1;")).collect(),
        };
        let size = size(&files, &[old, new], &[]);
        assert_eq!((size.lines, size.moved), (100, 100));
    }

    /// New lines are not moves: 1000 of them count 1000.
    #[test]
    fn new_lines_count_each() {
        let size = size(&[file("src/new.rs", 1_000, 0)], &[], &[]);
        assert_eq!((size.lines, size.moved), (1_000, 0));
    }

    /// A block moved and then copied once more counts the copy: only as
    /// many lines as were both removed and added as moves come off. Moves
    /// inside an uncounted file take nothing off.
    #[test]
    fn only_matched_moves_in_counted_files_come_off() {
        let files = [
            file("src/a.rs", 0, 100),
            file("src/b.rs", 200, 0),
            file("Cargo.lock", 50, 50),
        ];
        let moves = [
            moved("src/a.rs", "x", "", 100),
            moved("src/b.rs", "", "x", 200),
            moved("Cargo.lock", "x", "x", 50),
        ];
        let size = size(&files, &moves, &[]);
        assert_eq!((size.lines, size.moved), (200, 100));
    }

    /// Distinct blocks crossing the generated boundary in opposite
    /// directions are not one move: block X leaves a counted file for a
    /// generated one, block Y leaves a generated file for a counted one.
    #[test]
    fn unrelated_moves_across_the_generated_boundary_do_not_pair() {
        let files = [
            file("src/a.rs", 0, 1_000),
            file("gen/x.rs", 1_000, 0),
            file("gen/y.rs", 0, 1_000),
            file("src/b.rs", 1_000, 0),
        ];
        let moves = [
            moved("src/a.rs", "x", "", 1_000),
            moved("gen/x.rs", "", "x", 1_000),
            moved("gen/y.rs", "y", "", 1_000),
            moved("src/b.rs", "", "y", 1_000),
        ];
        let size = size(&files, &moves, &[generated("gen/**")]);
        assert_eq!((size.lines, size.moved), (2_000, 0));
    }

    #[test]
    fn the_named_paths_stop_at_the_most_and_say_how_many_more() {
        let files = [file("a", 3, 0), file("b", 2, 0), file("c", 1, 0)];
        let size = size(&files, &[], &[]);
        assert_eq!(size.named_paths(2), "a (3), b (2), and 1 more");
        assert_eq!(size.named_paths(5), "a (3), b (2), c (1)");
    }
}
