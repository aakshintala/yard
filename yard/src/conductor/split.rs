//! A branch's size, as the split rule counts it (pipeline.md, "Splitting a big
//! ticket"): added plus deleted lines against the merge base, leaving out the
//! repo's `generated` paths and the built-in lockfiles and snapshots. The PR
//! backstop counts a built branch with it; the questions job's estimate is
//! told to count the same way.

use crate::config::{Generated, Glob};
use crate::ports::git::FileLines;

/// Files never counted, in every repo: lockfiles and snapshot files.
pub const UNCOUNTED: [&str; 5] = [
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "*.snap",
];

/// A branch's counted size: the line total and each counted path's lines,
/// biggest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Size {
    pub lines: u32,
    pub paths: Vec<(String, u32)>,
}

impl Size {
    /// The paths as the park's `seen` names them: `a.rs (900), b.rs (300)`,
    /// at most `most`, then how many more.
    pub fn named_paths(&self, most: usize) -> String {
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
pub fn uncounted(path: &str, generated: &[Generated]) -> bool {
    Generated::matching(generated, path).is_some()
        || UNCOUNTED
            .iter()
            .any(|glob| Glob::parse(glob).is_ok_and(|glob| glob.matches(path)))
}

/// The size of `files`, git's per-file counts with renames already detected
/// (`GitPort::branch_lines`): a renamed file counts only the lines its move
/// changed.
pub fn size(files: &[FileLines], generated: &[Generated]) -> Size {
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
    Size { lines, paths }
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
        let size = size(&files, &[generated("app/generated/**")]);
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
        let size = size(&files, &[]);
        assert_eq!(size.lines, 2);
        assert_eq!(size.paths, vec![("src/moved.rs".to_string(), 2)]);
    }

    #[test]
    fn the_named_paths_stop_at_the_most_and_say_how_many_more() {
        let files = [file("a", 3, 0), file("b", 2, 0), file("c", 1, 0)];
        let size = size(&files, &[]);
        assert_eq!(size.named_paths(2), "a (3), b (2), and 1 more");
        assert_eq!(size.named_paths(5), "a (3), b (2), c (1)");
    }
}
