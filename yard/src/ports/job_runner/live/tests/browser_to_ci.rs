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

/// The one filter a suite-wide nextest step may carry: it skips only the
/// tests with an entry file in scripts/quarantine/yard/, so with none for the
/// viewer, it runs it.
const QUARANTINE_FILTER: &str = r#"-E "$(bash scripts/quarantine-skips.sh yard --nextest)""#;

/// Whether a workflow line is `cargo nextest run` over the whole suite: it
/// names a profile and the quarantine filter and nothing that narrows the
/// selection (another `-E`, `--skip`, `-p`, `--exact`, a name after `--`).
fn runs_the_whole_suite(line: &str) -> bool {
    let Some((_, after)) = line.split_once("cargo nextest run") else {
        return false;
    };
    let rest = after
        .replace(QUARANTINE_FILTER, "")
        .replace("${{ matrix.part }}/${{ strategy.job-total }}", "part/total");
    let mut words = rest.split_whitespace();
    while let Some(word) = words.next() {
        match word {
            "--profile" | "--archive-file" | "--extract-to" | "--partition" => {
                if words.next().is_none() {
                    return false;
                }
            }
            "--no-fail-fast" | "--extract-overwrite" => {}
            _ => return false,
        }
    }
    true
}

/// A step that filters the viewer out of the suite is not one that runs it.
#[test]
fn a_nextest_step_that_narrows_the_suite_does_not_count_as_running_it() {
    let ok = format!("run: cargo nextest run --profile ci {QUARANTINE_FILTER}");
    assert!(runs_the_whole_suite(&ok));
    for narrowed in [
        format!("{ok} -E 'not test({VIEWER_TEST})'"),
        format!("{ok} --filter-expr 'not test({VIEWER_TEST})'"),
        format!("{ok} --skip {VIEWER_TEST}"),
        format!("{ok} -- --skip {VIEWER_TEST}"),
        format!("{ok} --exact other_test"),
        format!("{ok} -p other"),
        format!("{ok} other_test"),
        "run: cargo nextest run --profile ci -E 'all()'".to_string(),
        "run: cargo test".to_string(),
    ] {
        assert!(!runs_the_whole_suite(&narrowed), "{narrowed}");
    }
}

/// CI's Linux test parts run the viewer with browsers required. While its
/// quarantine entry skips it, CI does not hold the claim: briefs/verify.md
/// says a browser test CI skips is not CI's to check, and the entry's ticket
/// restores this check when it fixes the test.
#[test]
fn the_linux_check_job_runs_the_file_viewers_browser_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = fs::read_to_string(root.join("src/service/console/tests/files.rs")).unwrap();
    assert!(files.contains(&format!("#[test]\nfn {VIEWER_TEST}()")));
    let full = format!("service::console::tests::files::{VIEWER_TEST}");
    // Git drops the folder once its last entry file is deleted.
    let quarantined = fs::read_dir(root.join("scripts/quarantine/yard"))
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .any(|name| name != "README" && full.contains(&name));
    let workflow = fs::read_to_string(root.join("../.github/workflows/yard.yml")).unwrap();
    let workflow = yaml_rust2::YamlLoader::load_from_str(&workflow)
        .unwrap()
        .remove(0);
    let tests = &workflow["jobs"]["tests"];
    assert_eq!(tests["runs-on"].as_str(), Some("ubuntu-latest"));
    let steps = tests["steps"].as_vec().unwrap();
    assert!(steps.iter().any(|step| {
        step["run"]
            .as_str()
            .unwrap_or("")
            .contains("CHROME_HEADLESS_SHELL=")
    }));
    if quarantined {
        // The entry skips it in every suite step until its ticket fixes it.
        return;
    }
    let runs_it = steps.iter().any(|step| {
        step["env"]["YARD_REQUIRE_BROWSERS"].as_str() == Some("1")
            && step["continue-on-error"].is_badvalue()
            && runs_the_whole_suite(step["run"].as_str().unwrap_or(""))
    });
    assert!(
        runs_it,
        "no `tests` step runs {full} (quarantined: {quarantined})"
    );
}
