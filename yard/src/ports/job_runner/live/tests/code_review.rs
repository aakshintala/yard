//! The code-review method (t-1210, D-1210-1): a first review's brief leads
//! with the shipped `code-review.md`, once; no other job's brief holds it;
//! the review's static text stays within its budget; and a repo's own
//! review brief follows the method and keeps its own severity mapping.

use super::*;

/// The method's heading, which only `code-review.md` writes.
const METHOD: &str = "# The code-review method\n";
/// The mapping the method states once.
const MAPPING: &str = "P0, P1 and P2 are `blocks`, P3 is `note`";

/// A runner whose config has a model for every job kind these tests prepare.
fn config(setup: &Setup) -> LiveConfig {
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    for kind in [JobKind::Behaviour, JobKind::Questions] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    config
}

fn merge_review(setup: &Setup) -> JobSpec {
    JobSpec {
        merge_review: Some("This branch (t-3): Widget".to_string()),
        ..setup.spec(JobKind::Review)
    }
}

/// A first review's prompt starts with the method, holds it once with its
/// severity mapping, and its own lines point at it rather than at a skill.
#[test]
fn a_first_reviews_brief_leads_with_the_code_review_method_once() {
    let setup = Setup::new("code-review-once");
    let runner = LiveJobRunner::new(config(&setup));
    let prompt = runner
        .prepare(&setup.spec(JobKind::Review))
        .unwrap()
        .prompt
        .unwrap();
    assert!(prompt.starts_with(METHOD), "{prompt}");
    assert_eq!(prompt.matches(METHOD).count(), 1, "{prompt}");
    assert_eq!(prompt.matches("- **Feature Envy**").count(), 1, "{prompt}");
    assert_eq!(prompt.matches(MAPPING).count(), 1, "{prompt}");
    assert!(prompt.contains("never runs the scoped verify"), "{prompt}");
    // The review brief follows the method and asks for no skill.
    let review = prompt.find("# Review a ticket\n").unwrap();
    assert!(review > prompt.find(MAPPING).unwrap());
    assert!(!prompt.contains("`code-review` skill"), "{prompt}");
    assert!(prompt.contains("by the code-review method at the start of this brief"));
    // The skill's own report channel is gone: the brief's form is the output.
    assert!(!prompt.contains("VERDICT standards"), "{prompt}");
    assert!(!prompt.contains("(a PR comment, for example)"), "{prompt}");
}

/// No other job's brief holds the method: the build, fix, verify,
/// behaviour, diagnose and questions briefs, the merge repair and the
/// review of a merge.
#[test]
fn no_other_jobs_brief_holds_the_code_review_method() {
    let setup = Setup::new("code-review-others");
    let runner = LiveJobRunner::new(config(&setup));
    let merge = JobSpec {
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/widget.rs".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    for (name, spec) in [
        ("build", setup.spec(JobKind::Build)),
        ("fix", setup.spec(JobKind::Fix)),
        ("verify", setup.spec(JobKind::Verify)),
        ("behaviour", setup.spec(JobKind::Behaviour)),
        ("diagnose", setup.spec(JobKind::Diagnose)),
        ("questions", setup.spec(JobKind::Questions)),
        ("merge repair", merge),
        ("merge review", merge_review(&setup)),
    ] {
        let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
        assert!(!prompt.contains(METHOD), "{name}");
        assert!(!prompt.contains("- **Feature Envy**"), "{name}");
        assert!(!prompt.contains(MAPPING), "{name}");
    }
}

/// The first review's static text, filled (the method and `review.md` up to
/// `{{docs}}`), is the prompt's prefix and within its budget.
#[test]
fn the_first_reviews_static_text_stays_within_its_budget() {
    let setup = Setup::new("code-review-budget");
    let config = config(&setup);
    let briefs = config.briefs.clone();
    let base = config.base_branch.clone();
    let runner = LiveJobRunner::new(config);
    let spec = setup.spec(JobKind::Review);
    let method = briefs.read(CODE_REVIEW_BRIEF).unwrap();
    let review = briefs.read("review.md").unwrap();
    let head = &review[..review.find("{{docs}}").unwrap()];
    let head = fill(
        &format!("{}\n\n{head}", method.trim_end()),
        &spec,
        &base,
        "",
    );
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(prompt.starts_with(&head), "{prompt}");
    assert!(
        head.len() <= REVIEW_STATIC_BUDGET,
        "{} bytes, budget {REVIEW_STATIC_BUDGET}",
        head.len()
    );
}

/// The opt-in combined brief stays byte-for-byte in sync with both shipped
/// briefs, and its filled static prompt has its own budget.
#[test]
fn combined_review_brief_tracks_shipped_text_and_budget() {
    let review = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/briefs/review.md"));
    let behaviour = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/briefs/review-behaviour.md"
    ));
    let combined = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/deploy/briefs/one-review/review.md"
    ));
    let method = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/briefs/code-review.md"
    ));
    let start = behaviour
        .find("Read the diff, then the code paths it touches.")
        .unwrap();
    let end = behaviour.find("Give each finding a severity").unwrap();
    let section = format!(
        "## The third axis: behaviour\n\nThis is the only review the change gets, so it also covers what a separate behaviour review would. Do this as a pass of its own, after the two axes above, and don't stop at the first problem.\n\n{}Before you end, go back over every changed file once more and ask what each changed line, claim and test would do if it were wrong.\n\n",
        &behaviour[start..end]
    );
    assert_eq!(
        combined,
        review.replacen("## How to end", &format!("{section}## How to end"), 1)
    );
    let setup = Setup::new("combined-review-budget");
    let config = config(&setup);
    let spec = setup.spec(JobKind::Review);
    let head = &combined[..combined.find("{{docs}}").unwrap()];
    let filled = fill(
        &format!("{}\n\n{head}", method.trim_end()),
        &spec,
        &config.base_branch,
        "",
    );
    assert!(
        filled.len() <= 17_500,
        "{} bytes, budget 17500",
        filled.len()
    );
}

/// A repo's own `review.md` with its own severity mapping, as Fiber's, and
/// its own `code-review.md`: the method still comes from the shipped
/// briefs, first, and the repo's mapping follows it, so both are there and
/// the repo's, which wins, comes last.
#[test]
fn a_repo_review_brief_follows_the_method_and_keeps_its_own_mapping() {
    let setup = Setup::new("code-review-repo");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    let repo_mapping = "Map findings P0 to P2 to `blocks` and P3 to a `note`.";
    fs::write(
        own.join("review.md"),
        format!("# OWN review\n\n{repo_mapping}\n\n## How to end\n\nEnd it.\n\n{{{{docs}}}}\n## Ticket {{{{ticket}}}}\n\n{{{{brief}}}}\n"),
    )
    .unwrap();
    fs::write(own.join("code-review.md"), "# OWN-METHOD\n").unwrap();
    let mut config = config(&setup);
    let shared = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&shared, Some(&own));
    let runner = LiveJobRunner::new(config);
    let prompt = runner
        .prepare(&setup.spec(JobKind::Review))
        .unwrap()
        .prompt
        .unwrap();
    assert!(prompt.starts_with(METHOD), "{prompt}");
    assert!(!prompt.contains("OWN-METHOD"), "{prompt}");
    let method = prompt.find(MAPPING).unwrap();
    let repo = prompt.find(repo_mapping).unwrap();
    assert!(method < repo, "{prompt}");
    assert!(prompt.find("# OWN review").unwrap() < repo);
}
