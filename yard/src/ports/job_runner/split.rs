//! A repo's split check (`docs/design/repos.md`, section 3; ci-throughput.md
//! section 5): `check_build` ends in an archive of the test binaries at
//! `{archive}`, and `check_test` runs the tests from it. With no test slots
//! (`test_slots = 0`, the only form built so far) both run in the check's
//! build slot, one after the other, each under the check's timeout, and the
//! check passes when `check_test` passes.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Where `check_build` writes the test binaries' archive and `check_test`
/// reads it: a file in the check's own temp dir, removed when it ends.
pub const ARCHIVE: &str = "{archive}";
/// The checkout the tests run against.
pub const SOURCE: &str = "{source}";

/// The archive's file name in the check's temp dir: nextest reads an archive
/// by its `.tar.zst` name.
pub const ARCHIVE_FILE: &str = "archive.tar.zst";

/// A repo's `check_build` and `check_test`, as set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSplit {
    pub build: String,
    pub test: String,
}

impl CheckSplit {
    /// The two as one shell line, which stands for the split in what keys on
    /// a repo's check: the receipt's key and a reload's comparison. It opens
    /// with the build's length (`: <bytes>;`, a shell no-op), so where the
    /// build ends is part of the line: two splits that join to the same
    /// words but break in different places are two lines.
    pub fn line(&self) -> String {
        format!(": {}; {} && {}", self.build.len(), self.build, self.test)
    }

    /// Both commands with `{archive}` and `{source}` filled: the archive in
    /// `tmp`, the check's temp dir, and the source the checkout `cwd`. Each
    /// path is shell-quoted, so a command names it bare.
    pub fn filled(&self, tmp: &Path, cwd: &Path) -> CheckSplit {
        let archive = quote(&tmp.join(ARCHIVE_FILE).to_string_lossy());
        let source = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let source = quote(&source.to_string_lossy());
        let fill = |command: &str| command.replace(ARCHIVE, &archive).replace(SOURCE, &source);
        CheckSplit {
            build: fill(&self.build),
            test: fill(&self.test),
        }
    }
}

/// `text` as one shell word.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_placeholders_fill_with_quoted_paths() {
        let split = CheckSplit {
            build: "make archive --to {archive}".to_string(),
            test: "run --archive-file {archive} --remap {source}".to_string(),
        };
        let filled = split.filled(Path::new("/tmp/it's"), Path::new("/no/such/checkout"));
        assert_eq!(
            filled.build,
            "make archive --to '/tmp/it'\\''s/archive.tar.zst'"
        );
        assert_eq!(
            filled.test,
            "run --archive-file '/tmp/it'\\''s/archive.tar.zst' --remap '/no/such/checkout'"
        );
    }

    #[test]
    fn the_line_runs_the_test_only_after_the_build() {
        let split = CheckSplit {
            build: "b".to_string(),
            test: "t".to_string(),
        };
        assert_eq!(split.line(), ": 1; b && t");
    }

    /// A different break between build and test is a different line, though
    /// both join to the same words with ` && `.
    #[test]
    fn two_splits_that_join_alike_have_different_lines() {
        let one = CheckSplit {
            build: "echo x > {archive}".to_string(),
            test: "exit 0 && false {archive}".to_string(),
        };
        let other = CheckSplit {
            build: "echo x > {archive} && exit 0".to_string(),
            test: "false {archive}".to_string(),
        };
        assert_ne!(one.line(), other.line());
    }
}
