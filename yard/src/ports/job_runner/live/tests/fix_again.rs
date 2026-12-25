//! The repeat fix (t-1816): a fix sent a finding that survived an earlier
//! fix reads `fix-again.md` at the start of its findings, once, after the
//! brief's static text; no other job reads it, and a repo's own `fix.md`
//! does not drop it.

use super::*;
use crate::ports::job_runner::LaneJob;

/// The words only `fix-again.md` starts with.
const METHOD: &str = "An earlier fix for a finding marked below as kept open did not hold.";

/// A runner whose config has a model for a fix.
fn config(setup: &Setup) -> LiveConfig {
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    config
}

/// A fix sent a finding a verify kept open with a quote and one it kept
/// open with none, each marked as the conductor marks it.
fn repeat_fix(setup: &Setup) -> JobSpec {
    let mut spec = setup.spec(JobKind::Fix);
    let mut quoted = spec.findings[0].clone();
    quoted.body = "QUOTED finding\n  - The verify kept it open, quoting `src/w.rs`: `x`\n    \
                   why it stands: y"
        .to_string();
    let mut unquoted = spec.findings[0].clone();
    unquoted.id = FindingId(8);
    unquoted.body = "UNQUOTED finding\n  - A verify kept it open.".to_string();
    spec.findings = vec![quoted, unquoted];
    spec.lane.fix_again = true;
    spec
}

fn prompt(config: LiveConfig, spec: &JobSpec) -> String {
    let runner = LiveJobRunner::new(config);
    runner.prepare(spec).unwrap().prompt.unwrap()
}

/// `text` holds the method once, then both marked findings.
fn assert_method_opens_the_findings(text: &str) {
    assert_eq!(text.matches(METHOD).count(), 1, "{text}");
    let method = text.find(METHOD).unwrap();
    let quoted = text.find("QUOTED finding").unwrap();
    let unquoted = text.find("UNQUOTED finding").unwrap();
    assert!(method < quoted && quoted < unquoted, "{text}");
    assert!(text.contains("The verify kept it open, quoting"), "{text}");
    assert!(text.contains("A verify kept it open."), "{text}");
}

/// The method comes once, after all of the brief's static text, at the
/// start of the findings; the brief before it is the first fix's, byte for
/// byte, and the first fix's holds none of it.
#[test]
fn a_repeat_fix_reads_the_method_at_the_start_of_its_findings() {
    let setup = Setup::new("fix-again-once");
    let again = repeat_fix(&setup);
    let mut first = again.clone();
    first.lane.fix_again = false;
    let first = prompt(config(&setup), &first);
    let again = prompt(config(&setup), &again);

    assert_method_opens_the_findings(&again);
    assert!(!first.contains(METHOD), "{first}");
    let method = again.find(METHOD).unwrap();
    assert!(method > again.find("## How to end").unwrap(), "{again}");
    assert_eq!(again[..method], first[..method]);
}

/// A repo's own `fix.md` replaces the shared one, and a `fix-again.md` of
/// its own is not read: the shipped text is still there.
#[test]
fn a_repos_own_fix_brief_still_gets_the_method() {
    let setup = Setup::new("fix-again-repo");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(
        own.join("fix.md"),
        "# OWN fix\n\n## How to end\n\nEnd it.\n\n{{docs}}\n## Ticket {{ticket}}\n\n{{brief}}\n\n\
         ## Findings\n\n{{findings}}\n",
    )
    .unwrap();
    fs::write(own.join("fix-again.md"), "OWN-METHOD\n").unwrap();
    let mut config = config(&setup);
    let shared = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&shared, Some(&own));
    let text = prompt(config, &repeat_fix(&setup));
    assert!(text.starts_with("# OWN fix"), "{text}");
    assert!(!text.contains("OWN-METHOD"), "{text}");
    assert_method_opens_the_findings(&text);
}

/// A resumed session is sent the method too, with its news.
#[test]
fn a_resumed_repeat_fix_is_sent_the_method_with_its_news() {
    let setup = Setup::new("fix-again-resumed");
    let mut spec = repeat_fix(&setup);
    spec.lane = LaneJob {
        news: Some("NEWS-1816".to_string()),
        ..spec.lane
    };
    let text = prompt(config(&setup), &spec);
    assert!(text.contains("from earlier in this session"), "{text}");
    assert!(text.contains("NEWS-1816"), "{text}");
    assert!(!text.contains("It should hold three items."), "{text}");
    assert_method_opens_the_findings(&text);
}

/// With no `fix-again.md` to read, the repeat fix fails naming it; a first
/// fix does not read it.
#[test]
fn a_repeat_fix_with_no_method_file_fails_naming_it() {
    let setup = Setup::new("fix-again-missing");
    let shipped = config(&setup).briefs.shared.clone();
    assert!(fs::metadata(shipped.join(FIX_AGAIN_BRIEF)).unwrap().len() <= 700);
    let copy = setup.root.join("briefs");
    fs::create_dir_all(&copy).unwrap();
    for entry in fs::read_dir(&shipped).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() && entry.file_name() != FIX_AGAIN_BRIEF {
            fs::copy(entry.path(), copy.join(entry.file_name())).unwrap();
        }
    }
    let mut config = config(&setup);
    config.briefs = crate::briefs::Briefs::from(copy);
    let runner = LiveJobRunner::new(config);
    let error = runner.prepare(&repeat_fix(&setup)).unwrap_err();
    assert!(error.to_string().contains(FIX_AGAIN_BRIEF), "{error}");
    runner.prepare(&setup.spec(JobKind::Fix)).unwrap();
}
