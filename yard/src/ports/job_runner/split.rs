//! A repo's split check (`docs/design/repos.md`, section 3; ci-throughput.md
//! section 5): `check_build` ends in an archive of the test binaries at
//! `{archive}`, and `check_test` runs the tests from it. With no test slots
//! (`test_slots = 0`, the only form built so far) both run in the check's
//! build slot, one after the other, each under the check's timeout, and the
//! check passes when `check_test` passes. With test slots (`test_slots >
//! 0`), the gate runs the two as two jobs ([`CheckPhase`]): `check_build` in
//! a build slot, then `check_test` in a test slot, on the same host.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Where `check_build` writes the test binaries' archive and `check_test`
/// reads it: a file in the check's own temp dir, removed when it ends.
pub const ARCHIVE: &str = "{archive}";
/// The checkout the tests run against.
pub const SOURCE: &str = "{source}";

/// The archive's file name in the check's temp dir: nextest reads an archive
/// by its `.tar.zst` name.
pub(crate) const ARCHIVE_FILE: &str = "archive.tar.zst";

/// Which half of a split check a job runs, when the gate splits it across a
/// build slot and a test slot (ci-throughput.md section 5). Absent from an
/// order: the whole check, both halves in one slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "phase")]
pub enum CheckPhase {
    /// `check_build` alone, its archive written outside the build slot's
    /// directory ([`archive_dir`]), so the slot frees when the build ends.
    Build,
    /// `check_test` alone, in a test slot's own checkout, on the archive its
    /// build left. `threads` is the host's `test_slot_threads`, passed as
    /// `NEXTEST_TEST_THREADS`; `None` sets nothing.
    Test {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threads: Option<u32>,
    },
}

/// What a check's test job's key adds to its build's: `<check key>-test`.
pub(crate) const TEST_SUFFIX: &str = "-test";

/// The key of the test job of the check `key`.
pub(crate) fn test_key(key: &str) -> String {
    format!("{key}{TEST_SUFFIX}")
}

/// The check a run's key belongs to: `key` without a rerun's, a base run's
/// or a test job's suffix.
pub fn check_of(key: &str) -> &str {
    let key = key.strip_suffix(super::live::RERUN_SUFFIX).unwrap_or(key);
    let key = key.strip_suffix(super::live::BASE_SUFFIX).unwrap_or(key);
    key.strip_suffix(TEST_SUFFIX).unwrap_or(key)
}

/// Where a split check's archive lives between its build and its test, under
/// the host's `check_tmp`: beside the build job's own temp dir, which is
/// removed when the build ends, and outside any slot's directory, so the
/// next build in the slot cannot rewrite it. Removed when the check ends.
pub(crate) fn archive_dir(check_tmp: &Path, key: &str) -> std::path::PathBuf {
    check_tmp.join(format!("{key}-archive"))
}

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
    pub(crate) fn filled(&self, tmp: &Path, cwd: &Path) -> CheckSplit {
        self.filled_at(&tmp.join(ARCHIVE_FILE), cwd)
    }

    /// Both commands with `{archive}` the file `archive` and `{source}` the
    /// checkout `cwd`: a check split into two jobs keeps its archive where
    /// both of them reach it (`live/test_phase.rs`).
    pub(crate) fn filled_at(&self, archive: &Path, cwd: &Path) -> CheckSplit {
        let archive = quote(&archive.to_string_lossy());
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
    fn a_phase_reads_back_as_written() {
        for phase in [
            CheckPhase::Build,
            CheckPhase::Test { threads: Some(3) },
            CheckPhase::Test { threads: None },
        ] {
            let text = serde_json::to_string(&phase).unwrap();
            assert_eq!(serde_json::from_str::<CheckPhase>(&text).unwrap(), phase);
        }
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
