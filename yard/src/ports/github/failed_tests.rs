//! Failed-test names and patterns read from CI logs.
//! Edit this module when failed-test log parsing or its patterns change.

use serde::{Deserialize, Serialize};

use super::{is_log_timestamp, without_colour};

/// The tests a CI job log names as failed: with the repo's
/// `failed_test_pattern` when it has one, else the libtest line. GitHub puts
/// a timestamp before each line; a pattern is matched against the line
/// without it. Colour codes (SGR, `ESC [ … m`) are removed from each line
/// first, as a runner under `CARGO_TERM_COLOR=always` puts them inside names.
pub(crate) fn log_failed_tests(pattern: Option<&FailedTestPattern>, log: &str) -> Vec<String> {
    let Some(pattern) = pattern else {
        let plain: Vec<String> = log.lines().map(without_colour).collect();
        return failed_tests(&plain.join("\n"));
    };
    let plain: Vec<String> = log
        .lines()
        .map(|line| {
            let line = without_colour(line);
            match line.split_once(' ') {
                Some((stamp, rest)) if is_log_timestamp(stamp) => rest.to_string(),
                _ => line,
            }
        })
        .collect();
    pattern.failed_tests(&plain.join("\n"))
}

/// The tests a test log says failed, in the order it names them, each once.
/// Reads the libtest line `test <name> ... FAILED`, with or without the
/// timestamp prefix GitHub puts on each line of a job log.
pub(crate) fn failed_tests(log: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(start) = line.find("test ") else {
            continue;
        };
        let Some(name) = line[start + 5..].trim_end().strip_suffix(" ... FAILED") else {
            continue;
        };
        // libtest names have no space; a line that has one is not a test.
        if !name.trim().contains(' ') {
            push_name(&mut names, name);
        }
    }
    names
}

fn push_name(names: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if !name.is_empty() && !names.iter().any(|known| known == name) {
        names.push(name.to_string());
    }
}

/// A repo's `failed_test_pattern`: one regex, or a list of them, whose
/// first group is a failed test's name, as the config gives it. One is kept
/// as a string on the wire, so a worker that predates lists still reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TestPatterns {
    One(String),
    Many(Vec<String>),
}

impl TestPatterns {
    /// The regexes, in the order given.
    pub(crate) fn list(&self) -> &[String] {
        match self {
            TestPatterns::One(one) => std::slice::from_ref(one),
            TestPatterns::Many(many) => many,
        }
    }

    /// The patterns compiled, refused as [`FailedTestPattern::new`] refuses
    /// one, and refused when the list is empty.
    pub(crate) fn compile(&self) -> Result<FailedTestPattern, String> {
        FailedTestPattern::all(self.list())
    }

    /// As [`TestPatterns::compile`], with config key `key` named in an error.
    pub(crate) fn compile_for(&self, key: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed(key, self.list())
    }
}

/// A repo's `failed_test_pattern` or `running_test_pattern`: regexes whose
/// first group is a test's name, each matched against each line of a check's
/// log.
#[derive(Debug, Clone)]
pub(crate) struct FailedTestPattern(Vec<regex::Regex>);

/// The default `running_test_pattern`: libtest's line for a test still
/// running after 60 seconds.
pub(crate) const RUNNING_TEST_PATTERN: &str = r"test (\S+) has been running for over 60 seconds";

impl FailedTestPattern {
    /// The pattern, refused when it does not compile or has no group.
    #[cfg(test)]
    pub(crate) fn new(pattern: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::for_key("failed_test_pattern", pattern)
    }

    /// The pattern of config key `key`, refused as [`FailedTestPattern::new`]
    /// refuses one, with `key` named in the error.
    pub(crate) fn for_key(key: &str, pattern: &str) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed(key, std::slice::from_ref(&pattern.to_string()))
    }

    /// Every pattern of `patterns`, each refused as [`FailedTestPattern::new`]
    /// refuses one; an empty list is refused too.
    pub(crate) fn all(patterns: &[String]) -> Result<FailedTestPattern, String> {
        FailedTestPattern::keyed("failed_test_pattern", patterns)
    }

    fn keyed(key: &str, patterns: &[String]) -> Result<FailedTestPattern, String> {
        if patterns.is_empty() {
            return Err(format!("{key} is an empty list"));
        }
        let mut compiled = Vec::new();
        for pattern in patterns {
            let regex = regex::Regex::new(pattern).map_err(|error| format!("{key}: {error}"))?;
            if regex.captures_len() < 2 {
                return Err(format!("{key} {pattern:?} has no group"));
            }
            compiled.push(regex);
        }
        Ok(FailedTestPattern(compiled))
    }

    /// The tests `log` names as failed, in order, each once. A line is read
    /// by the first pattern that matches it.
    pub(crate) fn failed_tests(&self, log: &str) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for line in log.lines() {
            let found = self
                .0
                .iter()
                .find_map(|regex| regex.captures(line).and_then(|found| found.get(1)));
            if let Some(name) = found {
                push_name(&mut names, name.as_str());
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_tests_are_read_from_libtest_lines_once_each() {
        let log = "2026-12-01T10:00:00.0Z test store::a ... ok\n\
                   2026-12-01T10:00:00.1Z test store::b ... FAILED\n\
                   test conductor::c ... FAILED\n\
                   test result: FAILED. 1 passed; 2 failed\n\
                   test store::b ... FAILED\n";
        assert_eq!(failed_tests(log), ["store::b", "conductor::c"]);
        assert!(failed_tests("error: could not compile").is_empty());
    }

    #[test]
    fn a_pattern_for_another_runner_names_its_failed_tests() {
        // nextest's line: `        FAIL [   0.004s] crate::module::test`.
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        let log = "        PASS [   0.003s] widgets store::a\n\
                   \x20       FAIL [   0.004s] widgets store::b\n\
                   test store::c ... FAILED\n";
        assert_eq!(pattern.failed_tests(log), ["store::b"]);
    }

    #[test]
    fn a_coloured_nextest_line_in_a_ci_log_names_the_plain_test() {
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        // nextest under `CARGO_TERM_COLOR=always`.
        let log = "2026-12-01T10:00:00.1Z \x1b[31;1m        FAIL\x1b[0m [   0.004s] \
                   \x1b[35;1mwidgets\x1b[0m \x1b[36mstore\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1mb\x1b[0m\n";
        assert_eq!(log_failed_tests(Some(&pattern), log), ["store::b"]);
    }

    #[test]
    fn a_colon_separated_colour_in_a_ci_log_names_the_plain_test() {
        let pattern = FailedTestPattern::new(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$").unwrap();
        let log = "2026-12-01T10:00:00.1Z \x1b[1;38:2::255:0:0m        FAIL\x1b[0m [   0.004s] \
                   widgets \x1b[38:5:6mstore\x1b[0m::\x1b[38:2::255:0:0mb\x1b[0m\n";
        assert_eq!(log_failed_tests(Some(&pattern), log), ["store::b"]);
    }

    #[test]
    fn a_coloured_libtest_line_in_a_ci_log_names_the_plain_test() {
        let log = "2026-12-01T10:00:00.1Z test \x1b[36mstore::b\x1b[0m ... \x1b[31mFAILED\x1b[0m\n";
        assert_eq!(log_failed_tests(None, log), ["store::b"]);
    }

    #[test]
    fn colour_codes_are_removed_but_other_escapes_are_kept() {
        assert_eq!(without_colour("\x1b[31;1mred\x1b[0m plain"), "red plain");
        assert_eq!(without_colour("no codes here"), "no codes here");
        assert_eq!(without_colour("\x1b[2Kkept\x1b[x"), "\x1b[2Kkept\x1b[x");
    }

    #[test]
    fn a_pattern_keeps_a_test_name_with_spaces() {
        let pattern = FailedTestPattern::new(r"^FAIL (.+)$").unwrap();
        let log = "FAIL tests/test_widget.py::test_label[hello world]\nFAIL adds two numbers\n";
        assert_eq!(
            pattern.failed_tests(log),
            [
                "tests/test_widget.py::test_label[hello world]",
                "adds two numbers"
            ]
        );
    }

    /// One repo can read several runners: each line is read by the first
    /// pattern that matches it. Yard's own console check is one.
    #[test]
    fn a_list_of_patterns_reads_each_runner() {
        let patterns: TestPatterns = serde_json::from_value(serde_json::json!([
            r"^test (\S+) \.\.\. FAILED$",
            r"^app\.test\.js: FAIL (.+)$",
            r"^FAIL (headless Chrome):",
        ]))
        .unwrap();
        let log = "test store::a ... FAILED\n\
                   app.test.js: FAIL the role sheet shows a day\n\
                   \x20 expected 1\n\
                   FAIL headless Chrome: timed out waiting for the bar\n";
        assert_eq!(
            patterns.compile().unwrap().failed_tests(log),
            ["store::a", "the role sheet shows a day", "headless Chrome"]
        );
        let one: TestPatterns = serde_json::from_value(serde_json::json!("^FAIL (.+)$")).unwrap();
        assert_eq!(serde_json::to_value(&one).unwrap(), "^FAIL (.+)$");
        let empty = TestPatterns::Many(Vec::new());
        assert!(empty.compile().is_err());
        let bad = TestPatterns::Many(vec!["^ok (.+)$".to_string(), "FAIL .*".to_string()]);
        assert!(bad.compile().unwrap_err().contains("no group"));
    }

    #[test]
    fn the_default_running_pattern_names_libtests_slow_tests() {
        let pattern =
            FailedTestPattern::for_key("running_test_pattern", RUNNING_TEST_PATTERN).unwrap();
        let log = "test worker::a has been running for over 60 seconds\n\
                   test worker::b ... FAILED\n\
                   test worker::c has been running for over 60 seconds\n";
        assert_eq!(pattern.failed_tests(log), ["worker::a", "worker::c"]);
        let error = FailedTestPattern::for_key("running_test_pattern", "x").unwrap_err();
        assert!(error.starts_with("running_test_pattern"), "{error}");
    }

    #[test]
    fn a_pattern_that_does_not_compile_or_has_no_group_is_refused() {
        assert!(FailedTestPattern::new("(").is_err());
        let error = FailedTestPattern::new("FAIL .*").unwrap_err();
        assert!(error.contains("no group"), "{error}");
    }
}
