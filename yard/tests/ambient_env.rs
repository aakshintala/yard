//! No test reads a yard variable (`YARD_TOKEN`, `YARD_URL`, `YARD_CONFIG`,
//! ...) from the process environment. A local check runs with the lane
//! token as `YARD_TOKEN` on purpose (identities.md §2), and CI runs with
//! none, so a test that reads it passes in one and fails in the other.
//! Give the code under test its value as an argument instead.

use std::path::{Path, PathBuf};

/// Opt-in test switches: unset, the test skips or compares; set, it does
/// more. Neither is a value a check or a lane sets.
const SWITCHES: &[&str] = &["YARD_TEST_LANE_USER", "YARD_WRITE_FIXTURES"];

/// The lines of `text` that read a yard variable other than a switch from
/// the process environment, in its test code: all of it when `all_test` is
/// set, else from the first `#[cfg(test)]` on.
fn ambient_reads(text: &str, all_test: bool) -> Vec<(usize, String)> {
    let mut in_test = all_test;
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            in_test = true;
        }
        if !in_test {
            continue;
        }
        for read in ["var(\"YARD_", "var_os(\"YARD_"] {
            let Some(at) = line.find(read) else { continue };
            let name: String = line[at + read.len() - "YARD_".len()..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            if !SWITCHES.contains(&name.as_str()) {
                found.push((index + 1, line.trim().to_string()));
            }
        }
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_test_reads_a_yard_variable_from_the_process_environment() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    assert!(files.len() > 10, "found only {files:?}");
    let this = root.join("tests").join("ambient_env.rs");
    let mut offenders = Vec::new();
    for file in files.iter().filter(|file| **file != this) {
        let relative = file.strip_prefix(root).unwrap();
        let all_test = relative
            .components()
            .any(|part| part.as_os_str() == "tests")
            || file.file_name().is_some_and(|name| name == "tests.rs");
        let text = std::fs::read_to_string(file).unwrap();
        for (line, code) in ambient_reads(&text, all_test) {
            offenders.push(format!("{}:{line}: {code}", relative.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "tests read a yard variable from the process environment; pass it in:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_check_finds_a_test_that_reads_yard_token() {
    let source = "fn token() -> Option<String> {\n    std::env::var(\"YARD_TOKEN\").ok()\n}\n\
                  #[cfg(test)]\nmod tests {\n    fn t() {\n        let _ = std::env::var(\"YARD_TOKEN\");\n        \
                  let _ = std::env::var_os(\"YARD_URL\");\n        \
                  let _ = std::env::var(\"YARD_WRITE_FIXTURES\");\n    }\n}\n";
    let found = ambient_reads(source, false);
    let lines: Vec<usize> = found.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [7, 8], "{found:?}");
    assert_eq!(ambient_reads(source, true).len(), 3);
}
