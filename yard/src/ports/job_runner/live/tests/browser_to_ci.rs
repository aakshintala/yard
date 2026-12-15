//! t-662: a verify on a host whose browser will not start leaves the
//! browser part of a claim to CI, and CI's `check` job does run the file
//! viewer's browser test.

use std::fs;
use std::path::Path;

/// The file viewer's browser test, in console/tests/files.rs.
const VIEWER_TEST: &str = "an_html_file_runs_in_the_viewer_and_reaches_nothing";

/// The verify brief tells a verify that a browser the host cannot start
/// leaves the browser part to CI, keeps the other tests local, gives no
/// `environment` cause for it, and says so in the finding's quote.
#[test]
fn the_verify_brief_leaves_a_browser_the_host_cannot_start_to_ci() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let brief = fs::read_to_string(root.join("briefs/verify.md")).unwrap();
    for line in [
        "A browser test this host cannot run, because the browser fails to start or is killed before it reports, is CI's to check only when you have established that the pull request's CI runs it",
        "A browser test CI does not run, or skips, is not CI's: its claim stays unverified here.",
        "A finding that stays open keeps the quote of the remaining defect from the rule above",
        "Leave the browser part of a claim to CI and judge the rest here, running every test of the claim that needs no browser; those must still pass.",
        "A browser that will not start is not the cause `environment`: do not give it for that.",
        "`why` that its browser part is left to CI because the browser does not start on this host, with the CI step.",
    ] {
        assert!(brief.contains(line), "briefs/verify.md lacks: {line}");
    }
    // It comes before the pasted findings and ticket, with the causes.
    assert!(brief.find(VIEWER_TEST).is_none());
    let at = brief.find("is CI's to check").unwrap();
    assert!(at < brief.find("{{findings}}").unwrap());
}

/// CI really holds the claim: the Linux `check` job runs the viewer's
/// browser test with `YARD_REQUIRE_BROWSERS=1`, which fails it when a
/// browser is missing. While quarantine.txt skips it as a flake (t-749), a
/// step of its own runs it by name; once the line is gone, the full
/// `cargo test` step runs it.
#[test]
fn the_linux_check_job_runs_the_file_viewers_browser_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = fs::read_to_string(root.join("src/service/console/tests/files.rs")).unwrap();
    assert!(files.contains(&format!("#[test]\nfn {VIEWER_TEST}()")));
    let full = format!("service::console::tests::files::{VIEWER_TEST}");
    let quarantined = fs::read_to_string(root.join("scripts/quarantine.txt"))
        .unwrap()
        .lines()
        .any(|line| {
            !line.trim_start().starts_with('#')
                && full.contains(line.split_whitespace().next().unwrap_or("\0"))
        });
    let workflow = fs::read_to_string(root.join("../.github/workflows/yard.yml")).unwrap();
    let check = workflow
        .split("\n  check:\n")
        .nth(1)
        .expect("a `check` job")
        .split("\n  check-macos:\n")
        .next()
        .unwrap();
    assert!(check.contains("runs-on: ubuntu-latest"));
    assert!(check.contains("CHROME_HEADLESS_SHELL="));
    let runs_it = check.split("\n      - ").any(|step| {
        step.contains("YARD_REQUIRE_BROWSERS: \"1\"")
            && !step.contains("continue-on-error")
            && match quarantined {
                true => step.contains(&full) && step.contains("cargo test"),
                false => step.contains("cargo test --no-fail-fast"),
            }
    });
    assert!(
        runs_it,
        "no `check` step runs {full} (quarantined: {quarantined})"
    );
}
