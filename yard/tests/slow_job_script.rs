//! `scripts/slow-job-warning.py` (t-1530): past 80% of its time limit a CI
//! job warns with its time and ten slowest tests, and never fails for it.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// What the script prints for a job started `ago` seconds ago under a
/// 10-minute limit; it must succeed.
fn run(ago: u64, junit: &Path) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let started = (now.as_secs() - ago).to_string();
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/slow-job-warning.py"))
        .args(["--started", &started, "--limit-minutes", "10", "--junit"])
        .arg(junit)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// A report of twelve tests, `test_n` taking `n` seconds.
fn report(name: &str) -> PathBuf {
    let cases: String = (1..=12)
        .map(|n| format!("<testcase name=\"test_{n}\" time=\"{n}.0\"/>"))
        .collect();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let text = format!("<testsuites><testsuite name=\"yard\">{cases}</testsuite></testsuites>");
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn a_job_past_80_percent_warns_with_its_ten_slowest_tests() {
    let said = run(500, &report("slow-job.xml"));
    assert!(said.starts_with("::warning title=Slow job::"), "{said}");
    assert!(
        said.contains("8m2") && said.contains("10-minute limit"),
        "{said}"
    );
    assert_eq!(said.lines().count(), 1, "one workflow command: {said}");
    let tests: Vec<&str> = said.trim().split("%0A").skip(2).collect();
    let expected: Vec<String> = (3..=12)
        .rev()
        .map(|n| format!("{n}s yard test_{n}"))
        .collect();
    assert_eq!(tests, expected);
}

#[test]
fn a_job_under_80_percent_does_not_warn() {
    let said = run(400, &report("quick-job.xml"));
    assert!(!said.contains("::warning"), "{said}");
}

/// A job cancelled during its tests has no report, and still warns.
#[test]
fn a_slow_job_with_no_report_still_warns() {
    let said = run(600, Path::new("no-such-report.xml"));
    assert!(said.starts_with("::warning"), "{said}");
    assert!(said.contains("no test report"), "{said}");
}

/// A step cannot read its job's `timeout-minutes`, so each job that warns
/// repeats it: the two must agree.
#[test]
fn each_job_that_warns_passes_its_own_time_limit() {
    let path = Path::new(CRATE).join("../.github/workflows/yard.yml");
    let workflow = std::fs::read_to_string(path).unwrap();
    let after = |text: &str, key: &str| -> Option<u64> {
        let rest = &text[text.find(key)? + key.len()..];
        rest.split_whitespace().next()?.parse().ok()
    };
    // A job's name is a line indented two spaces.
    let mut jobs: Vec<String> = Vec::new();
    for line in workflow.lines() {
        if line.starts_with("  ") && !line.starts_with("   ") && line.ends_with(':') {
            jobs.push(String::new());
        }
        if let Some(job) = jobs.last_mut() {
            job.push_str(line);
            job.push('\n');
        }
    }
    let mut warned = Vec::new();
    for job in &jobs {
        if job.contains("slow-job-warning.py") {
            assert_eq!(
                after(job, "--limit-minutes"),
                after(job, "timeout-minutes:"),
                "{job}"
            );
            warned.push(job.lines().next().unwrap().trim().to_string());
        }
    }
    assert_eq!(warned, ["check:", "check-macos:"]);
}
