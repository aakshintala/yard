//! A check run's machine-readable test report: the JUnit XML file a repo's
//! `test_report` names (cargo-nextest's, say), from the checkout's root
//! (repos.md section 2). When a repo sets one, the job runner reads a run's
//! failed and passed tests from it in place of its log, so a line in a
//! test's own output that looks like a result changes nothing.
//!
//! The supervisor removes the file before the run starts, so one left by an
//! earlier run is never read as this run's, and copies it into the job dir
//! as [`FILE`] once the run ends, since the rerun and the base run use the
//! same checkout. A report missing, empty or that does not parse names no
//! test at all: there is no guessing from the log.

use std::fs;
use std::io;
use std::path::Path;

/// The copy of a run's report in its job dir.
pub(crate) const FILE: &str = "test-report.xml";

/// What a run's report says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Report {
    /// The tests it records as failed (a `<failure>` or `<error>`) and as
    /// passed (neither, nor `<skipped>`), each once, in report order.
    Read {
        failed: Vec<String>,
        passed: Vec<String>,
        build_failed: Vec<String>,
    },
    /// The run left no report.
    Missing,
    /// The run left one that is empty or does not parse: why.
    Unreadable(String),
}

impl Report {
    /// The report the run whose job dir is `dir` left.
    pub(crate) fn of_dir(dir: &Path) -> Report {
        let text = match fs::read(dir.join(FILE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Report::Missing,
            Err(error) => return Report::Unreadable(error.to_string()),
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => return Report::Unreadable("not UTF-8".to_string()),
            },
        };
        match parse_with_build_failures(&text) {
            Ok((failed, passed, build_failed)) => Report::Read {
                failed,
                passed,
                build_failed,
            },
            Err(reason) => Report::Unreadable(reason),
        }
    }

    /// The tests it records as failed; none when it could not be read.
    pub(crate) fn failed(&self) -> Vec<String> {
        match self {
            Report::Read { failed, .. } => failed.clone(),
            _ => Vec::new(),
        }
    }

    /// Failed cases whose own output reports that their build failed.
    pub(crate) fn build_failed(&self) -> Vec<String> {
        match self {
            Report::Read { build_failed, .. } => build_failed.clone(),
            _ => Vec::new(),
        }
    }

    /// Whether it records `test` as passed; never when it could not be read.
    pub(crate) fn passes(&self, test: &str) -> bool {
        match self {
            Report::Read { failed, passed, .. } => {
                passed.iter().any(|t| t == test) && !failed.iter().any(|t| t == test)
            }
            _ => false,
        }
    }

    /// What the check's result records when it could not be read.
    pub(crate) fn problem(&self) -> Option<String> {
        match self {
            Report::Read { .. } => None,
            Report::Missing => Some("test report missing".to_string()),
            Report::Unreadable(reason) => Some(format!("test report unreadable: {reason}")),
        }
    }
}

/// Remove a report left at `cwd/path` before a run, so the run's own is the
/// only one read. A directory there is left alone.
pub(crate) fn clear(cwd: &Path, path: &str) -> io::Result<()> {
    let report = cwd.join(path);
    if !inside(cwd, report.parent().unwrap_or(cwd))? {
        return Err(outside());
    }
    match fs::symlink_metadata(&report) {
        Ok(meta) if !meta.is_dir() => fs::remove_file(&report),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether `path`, with its symlinks resolved, is within `cwd`; a path that
/// does not exist is, so there is nothing to follow out of the checkout.
fn inside(cwd: &Path, path: &Path) -> io::Result<bool> {
    let real = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        real => real?,
    };
    Ok(real.starts_with(fs::canonicalize(cwd)?))
}

fn outside() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the path leaves the checkout through a symlink",
    )
}

/// Copy the report a run left at `cwd/path` into its job dir `dir`; nothing
/// when it left none.
pub(crate) fn keep(cwd: &Path, path: &str, dir: &Path) -> io::Result<()> {
    let report = cwd.join(path);
    if !inside(cwd, &report)? {
        return Err(outside());
    }
    match fs::copy(report, dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        copied => copied.map(|_| ()),
    }
}

/// The failed and passed tests a JUnit XML report records: each
/// `<testcase>`'s `name`, failed when it has a `<failure>` or `<error>`
/// child, passed when it has neither nor a `<skipped>` one. Text, CDATA
/// (a test's captured output) and comments are skipped whole, so output that
/// looks like a result is never read as one. Err when the text is not
/// well-formed XML, its root is not `<testsuites>` or `<testsuite>`, or a
/// testcase has no name.
#[cfg(test)]
pub(crate) fn parse(xml: &str) -> Result<(Vec<String>, Vec<String>), String> {
    parse_with_build_failures(xml).map(|(failed, passed, _)| (failed, passed))
}

/// Failed, passed, and build-caused failed test names.
type ParsedCases = (Vec<String>, Vec<String>, Vec<String>);

fn parse_with_build_failures(xml: &str) -> Result<ParsedCases, String> {
    let mut failed: Vec<String> = Vec::new();
    let mut build_failed: Vec<String> = Vec::new();
    let mut passed: Vec<String> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut root = false;
    // The open testcase: its name, depth, and whether it failed or skipped.
    let mut case: Option<(String, usize, bool, bool)> = None;
    let mut case_start = None;
    let mut rest = xml;
    'next: while let Some(at) = rest.find('<') {
        text(&rest[..at], !stack.is_empty())?;
        rest = &rest[at..];
        for (open, close) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
            if let Some(body) = rest.strip_prefix(open) {
                let end = body
                    .find(close)
                    .ok_or_else(|| format!("unterminated {open}"))?;
                rest = &body[end + close.len()..];
                continue 'next;
            }
        }
        if let Some(body) = rest.strip_prefix("<!") {
            let end = body.find('>').ok_or("unterminated <!")?;
            rest = &body[end + 1..];
            continue;
        }
        if let Some(body) = rest.strip_prefix("</") {
            let end = body.find('>').ok_or("unterminated end tag")?;
            let name = body[..end].trim();
            match stack.pop() {
                Some(open) if open == name => {}
                _ => return Err(format!("unexpected </{name}>")),
            }
            if let Some((test, depth, failure, skipped)) = case.take() {
                if depth == stack.len() {
                    if failure
                        && case_start.take().is_some_and(|start| {
                            build_failed_output(&xml[start..xml.len() - rest.len()])
                        })
                    {
                        build_failed.push(test.clone());
                    }
                    record(&mut failed, &mut passed, test, failure, skipped);
                } else {
                    case = Some((test, depth, failure, skipped));
                }
            }
            rest = &body[end + 1..];
            continue;
        }
        let start = xml.len() - rest.len();
        let (name, attrs, empty, after) = tag(&rest[1..])?;
        rest = after;
        if stack.is_empty() {
            if root {
                return Err("more than one root element".to_string());
            }
            if name != "testsuites" && name != "testsuite" {
                return Err(format!("not a JUnit report: its root is <{name}>"));
            }
            root = true;
        }
        if let Some((_, depth, failure, skipped)) = &mut case
            && stack.len() == *depth + 1
        {
            *failure |= name == "failure" || name == "error";
            *skipped |= name == "skipped";
        }
        if name == "testcase" && case.is_none() {
            let test = attrs
                .into_iter()
                .find_map(|(key, value)| (key == "name").then_some(value))
                .ok_or("a testcase has no name")?;
            match empty {
                true => record(&mut failed, &mut passed, test, false, false),
                false => {
                    case_start = Some(start);
                    case = Some((test, stack.len(), false, false));
                }
            }
        }
        if !empty {
            stack.push(name);
        }
    }
    if !root {
        return Err(match xml.trim().is_empty() {
            true => "empty file".to_string(),
            false => "no root element".to_string(),
        });
    }
    if let Some(open) = stack.last() {
        return Err(format!("<{open}> is never closed"));
    }
    text(rest, false)?;
    Ok((failed, passed, build_failed))
}

/// Whether captured output explicitly reports a failed build.
pub(crate) fn build_failed_output(output: &str) -> bool {
    output.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("error: could not compile")
            || lower.contains("did not build:")
            || lower.contains("build failed")
    })
}

/// Text between tags: only white space outside the root element, and valid
/// references inside it.
fn text(text: &str, in_root: bool) -> Result<(), String> {
    match in_root {
        true => unescape(text).map(|_| ()),
        false if text.trim().is_empty() => Ok(()),
        false => Err("text outside the root element".to_string()),
    }
}

/// Note a finished testcase once in `failed` or `passed`.
fn record(
    failed: &mut Vec<String>,
    passed: &mut Vec<String>,
    test: String,
    failure: bool,
    skipped: bool,
) {
    let list = match (failure, skipped) {
        (true, _) => failed,
        (false, false) => passed,
        (false, true) => return,
    };
    if !list.contains(&test) {
        list.push(test);
    }
}

/// An attribute list.
type Attrs = Vec<(String, String)>;

/// A start tag after its `<`: its name, attributes, whether it is empty
/// (`/>`), and the text after it.
fn tag(text: &str) -> Result<(String, Attrs, bool, &str), String> {
    let end = text
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .ok_or("unterminated tag")?;
    let name = &text[..end];
    if name.is_empty() {
        return Err("a tag with no name".to_string());
    }
    let mut attrs = Vec::new();
    let mut rest = &text[end..];
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            return Ok((name.to_string(), attrs, true, after));
        }
        if let Some(after) = rest.strip_prefix('>') {
            return Ok((name.to_string(), attrs, false, after));
        }
        let eq = rest
            .find('=')
            .ok_or_else(|| format!("<{name}>: an attribute with no value"))?;
        let key = rest[..eq].trim();
        let value = rest[eq + 1..].trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or_else(|| format!("<{name}>: attribute {key} is not quoted"))?;
        let value = &value[1..];
        let close = value
            .find(quote)
            .ok_or_else(|| format!("<{name}>: attribute {key} is not closed"))?;
        attrs.push((key.to_string(), unescape(&value[..close])?));
        rest = &value[close + 1..];
    }
}

/// An attribute value with its entity and character references replaced.
fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = rest[at..]
            .find(';')
            .ok_or("an unterminated entity reference")?;
        let entity = &rest[at + 1..at + end];
        let c = match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let (digits, radix) = match entity.strip_prefix("#x") {
                    Some(hex) => (hex, 16),
                    None => (entity.strip_prefix('#').unwrap_or(""), 10),
                };
                let code = digits
                    .chars()
                    .all(|c| c.is_digit(radix))
                    .then(|| u32::from_str_radix(digits, radix).ok())
                    .flatten();
                // XML's Char production: no NUL or other forbidden controls.
                code.and_then(char::from_u32)
                    .filter(|c| matches!(*c, '\t' | '\n' | '\r' | ' '..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..))
                    .ok_or_else(|| format!("unknown entity &{entity};"))?
            }
        };
        out.push(c);
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A report as nextest writes it: a test's captured output (text and
    /// CDATA) prints lines that look like results, which count for nothing.
    const REPORT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="4" failures="1" errors="0">
  <!-- <testcase name="commented::out"><failure/></testcase> -->
  <testsuite name="widgets::bin/widgets" tests="4">
    <testcase name="widgets::a" classname="widgets::bin/widgets" time="0.01">
      <system-out><![CDATA[test widgets::b ... ok
<testcase name="widgets::fake"><failure/></testcase>]]></system-out>
    </testcase>
    <testcase name="widgets::b" classname="widgets::bin/widgets">
      <failure message="assertion failed" type="test failure">test widgets::a ... FAILED &lt;failure&gt;</failure>
      <system-out>test widgets::b ... ok</system-out>
    </testcase>
    <testcase name="widgets::&quot;c&quot;" classname="widgets::bin/widgets"/>
    <testcase name="widgets::d"><skipped/></testcase>
    <testcase name="widgets::e"><flakyFailure message="once"/></testcase>
  </testsuite>
</testsuites>
"#;

    #[test]
    fn a_report_names_its_failed_and_passed_tests_and_not_its_outputs_lookalikes() {
        let (failed, passed) = parse(REPORT).unwrap();
        assert_eq!(failed, ["widgets::b"]);
        assert_eq!(passed, ["widgets::a", "widgets::\"c\"", "widgets::e"]);
    }

    #[test]
    fn a_report_that_is_empty_or_not_junit_is_unreadable() {
        for (text, reason) in [
            ("", "empty file"),
            ("  \n", "empty file"),
            ("test a ... ok", "no root element"),
            (
                "<testsuite><testcase name=\"a\"/></testsuite>garbage",
                "text outside the root element",
            ),
            (
                "<testsuite><testcase name=\"a\">&#0;</testcase></testsuite>",
                "unknown entity &#0;",
            ),
            (
                "<testsuite><testcase name=\"a\">&#x1;&#+65;</testcase></testsuite>",
                "unknown entity &#x1;",
            ),
            (
                "<testsuite><testcase name=\"x\">&bogus;</testcase></testsuite>",
                "unknown entity &bogus;",
            ),
            ("<html></html>", "not a JUnit report: its root is <html>"),
            ("<testsuites><testsuite>", "<testsuite> is never closed"),
            ("<testsuites></testsuite>", "unexpected </testsuite>"),
            (
                "<testsuites><testcase/></testsuites>",
                "a testcase has no name",
            ),
            (
                "<testsuites><![CDATA[x</testsuites>",
                "unterminated <![CDATA[",
            ),
        ] {
            assert_eq!(parse(text), Err(reason.to_string()), "{text:?}");
        }
    }

    #[test]
    fn a_job_dirs_report_is_read_missing_or_unreadable() {
        let dir = crate::testing::TempDir::new("test-report", "job-dir");
        let checkout = dir.join("checkout");
        fs::create_dir_all(checkout.join("target")).unwrap();
        assert_eq!(Report::of_dir(&dir), Report::Missing);
        assert_eq!(
            Report::Missing.problem().as_deref(),
            Some("test report missing")
        );
        // A run that leaves none copies none; one that leaves one is kept.
        keep(&checkout, "target/junit.xml", &dir).unwrap();
        assert_eq!(Report::of_dir(&dir), Report::Missing);
        fs::write(checkout.join("target/junit.xml"), REPORT).unwrap();
        keep(&checkout, "target/junit.xml", &dir).unwrap();
        let report = Report::of_dir(&dir);
        assert_eq!(report.failed(), ["widgets::b"]);
        assert!(report.passes("widgets::a") && !report.passes("widgets::b"));
        assert_eq!(report.problem(), None);
        // The next run's start removes what the last one left.
        clear(&checkout, "target/junit.xml").unwrap();
        assert!(!checkout.join("target/junit.xml").exists());
        clear(&checkout, "target/junit.xml").unwrap();
        fs::write(dir.join(FILE), "").unwrap();
        let empty = Report::of_dir(&dir);
        assert!(empty.failed().is_empty() && !empty.passes("widgets::a"));
        assert_eq!(
            empty.problem().as_deref(),
            Some("test report unreadable: empty file")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_a_symlink_out_of_the_checkout_is_neither_cleared_nor_kept() {
        let dir = crate::testing::TempDir::new("test-report", "symlink");
        let (checkout, outside_dir) = (dir.join("checkout"), dir.join("elsewhere"));
        fs::create_dir_all(&checkout).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("junit.xml"), REPORT).unwrap();
        std::os::unix::fs::symlink(&outside_dir, checkout.join("reports")).unwrap();
        assert!(clear(&checkout, "reports/junit.xml").is_err());
        assert!(outside_dir.join("junit.xml").exists());
        assert!(keep(&checkout, "reports/junit.xml", &dir).is_err());
        assert_eq!(Report::of_dir(&dir), Report::Missing);
    }
}
