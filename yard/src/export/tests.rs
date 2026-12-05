use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeGitHub;
use crate::ports::github::{Issue, IssueComment};
use crate::store::testing::store;
use crate::store::{DecisionKind, NewTicket, TicketKind};

const REPO: &str = "example/widgets";

const SETTINGS: &str = r#"
[repos."example/widgets".import]
ruling_pattern = '(?m)^(D-\d+-\d+)\b'
plan_pattern = '(?m)^## Plan'

[repos."example/widgets".import.state]
"ready-for-agent" = "ready"
"needs-plan" = "ready"
"blocked" = "blocked"
"needs-triage" = { park = "surveyor" }

[repos."example/widgets".export.state]
ready = "ready-for-agent"
blocked = "blocked"
parked = "needs-triage"
"#;

fn config_with(settings: &str) -> Config {
    let text = crate::config::testing::text("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nonly_label = \"yard\"\n",
        1,
    ) + settings;
    Config::parse(&text, Path::new("etc")).unwrap()
}

fn config() -> Config {
    config_with(SETTINGS)
}

fn issue(number: i64, labels: &[&str], body: &str) -> Issue {
    let mut labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
    labels.push("yard".to_string());
    Issue {
        number: IssueNumber(number),
        title: format!("Issue {number}"),
        body: body.to_string(),
        labels,
        milestone: None,
        author: "member".to_string(),
    }
}

/// Four issues: #1 and #3 `ready-for-agent`, #2 and #4 `needs-plan`, both
/// labels mapping to ready. #1 carries a ruling and a plan; #4 a park file
/// naming its branch.
fn issues() -> FakeGitHub {
    let github = FakeGitHub::new();
    github.add_issue(issue(1, &["ready-for-agent"], "One."));
    github.add_comment(
        IssueNumber(1),
        IssueComment {
            author: "owner-login".to_string(),
            body: "D-1-1 Use the TUI crate.".to_string(),
            url: "https://github.com/example/widgets/issues/1#issuecomment-11".to_string(),
        },
    );
    github.add_comment(
        IssueNumber(1),
        IssueComment {
            author: "planner".to_string(),
            body: "## Plan\nDo it in two steps.".to_string(),
            url: "https://github.com/example/widgets/issues/1#issuecomment-12".to_string(),
        },
    );
    github.add_issue(issue(2, &["needs-plan"], "Two."));
    github.add_issue(issue(3, &["ready-for-agent"], "Three."));
    github.add_issue(issue(4, &["needs-plan"], "Four."));
    github
}

struct World {
    store: Store,
    config: Config,
    git: FakeGit,
    github: FakeGitHub,
}

fn world() -> World {
    let (store, _) = store();
    let config = config();
    let github = issues();
    let parks = vec![(
        "4.md".to_string(),
        "for: surveyor\nbranch: fix/four\n\nWaits on the vendor.".to_string(),
    )];
    crate::import::github(&store, &config, &github, REPO, &parks, false, "surveyor").unwrap();
    World {
        store,
        config,
        git: FakeGit::new(),
        github,
    }
}

impl World {
    fn id(&self, issue: i64) -> TicketId {
        self.store
            .ticket_for_issue(REPO, IssueNumber(issue))
            .unwrap()
            .unwrap()
    }

    fn save(&self, issue: i64, commit: &str) {
        self.store
            .append_event(
                self.id(issue),
                WIP_SAVED,
                &json!({ "commit": commit, "after_job": 1 }),
            )
            .unwrap();
    }

    fn export(&self) -> Result<Report, ExportError> {
        super::github(&self.store, &self.config, &self.git, &self.github, REPO)
    }

    fn comments(&self, issue: i64) -> Vec<String> {
        self.github
            .comments()
            .into_iter()
            .filter(|(n, _)| *n == IssueNumber(issue))
            .map(|(_, text)| text)
            .collect()
    }

    /// The process labels issue `issue` carries.
    fn process_labels(&self, issue: i64) -> Vec<String> {
        let repo = &self.config.repos[REPO];
        let known = process_labels(repo);
        self.github
            .labels(IssueNumber(issue))
            .into_iter()
            .filter(|label| known.contains(label.as_str()))
            .collect()
    }
}

/// The Done-when case: saved heads on branches, one comment with parks and
/// decisions, `imported_label` while the state is unchanged and the export
/// table's otherwise, for tickets from two labels that both map to ready,
/// and each edge as "blocked on #N".
#[test]
fn an_export_puts_back_heads_comments_and_process_labels() {
    let w = world();
    let (one, two, three) = (w.id(1), w.id(2), w.id(3));
    // #3 is now blocked by #2: changed from ready.
    w.store.block(three, two).unwrap();
    let yard_decision = w
        .store
        .record_decision(
            one,
            DecisionKind::Role,
            "Keep it small.",
            None,
            Some("surveyor"),
            None,
        )
        .unwrap();
    w.save(1, "c11");
    w.save(3, "c31");
    w.save(4, "c41");

    let report = w.export().unwrap();
    assert_eq!(report.written.len(), 4, "{}", report.text);

    // Saved heads on branches: yard's own, or the imported one.
    assert_eq!(
        w.git.remote_branch(&format!("yard/{one}")).unwrap().0,
        "c11"
    );
    assert_eq!(
        w.git.remote_branch(&format!("yard/{three}")).unwrap().0,
        "c31"
    );
    assert_eq!(w.git.remote_branch("fix/four").unwrap().0, "c41");
    assert_eq!(w.git.remote_branch(&format!("yard/{two}")), None);

    // Unchanged ready, from each of the two labels: the label it came with.
    assert_eq!(w.process_labels(1), ["ready-for-agent"]);
    assert_eq!(w.process_labels(2), ["needs-plan"]);
    // Changed: the export table's.
    assert_eq!(w.process_labels(3), ["blocked"]);
    assert_eq!(w.process_labels(4), ["needs-triage"]);

    for issue in 1..=4 {
        let comments = w.comments(issue);
        assert_eq!(comments.len(), 1, "#{issue}: {comments:?}");
        let ticket = w.id(issue);
        assert!(comments[0].starts_with(&marker(ticket)), "{}", comments[0]);
    }
    let first = &w.comments(1)[0];
    assert!(first.contains("\nD-1-1 Use the TUI crate.\n"), "{first}");
    assert!(
        first.contains(&format!("\n{} Keep it small.\n", yard_decision.name())),
        "{first}"
    );
    assert!(first.contains("\n## Plan\nDo it in two steps."), "{first}");
    assert!(
        w.comments(3)[0].contains("blocked on #2"),
        "{}",
        w.comments(3)[0]
    );
    let parked = &w.comments(4)[0];
    assert!(
        parked.contains("Parked (imported) for surveyor:\nWaits on the vendor."),
        "{parked}"
    );
    // The old tools find each decision and the plan by their own patterns.
    let ruling = Regex::new(r"(?m)^(D-\d+-\d+)\b").unwrap();
    let ids: Vec<&str> = ruling
        .captures_iter(first)
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    assert_eq!(ids, ["D-1-1", yard_decision.name().as_str()]);
}

/// A second run edits nothing and posts nothing: one comment per issue.
#[test]
fn a_second_export_leaves_one_unchanged_comment_per_issue() {
    let w = world();
    w.save(1, "c11");
    w.export().unwrap();
    let again = w.export().unwrap();
    assert!(
        again
            .written
            .iter()
            .all(|written| written.comment_write == CommentWrite::Unchanged && !written.pushed),
        "{}",
        again.text
    );
    for issue in 1..=4 {
        assert_eq!(w.comments(issue).len(), 1);
    }
    // A change since is edited into the same comment.
    let one = w.id(1);
    w.store.hold(one, &Hold::Sighting).unwrap();
    let third = w.export().unwrap();
    let written = third
        .written
        .iter()
        .find(|written| written.outgoing.ticket == one)
        .unwrap();
    assert_eq!(written.comment_write, CommentWrite::Edited);
    assert_eq!(w.comments(1).len(), 1);
    assert!(w.comments(1)[0].contains("held until the next sighting"));
    assert_eq!(w.process_labels(1), ["blocked"]);
}

/// A running ticket, and a state the export table does not name, refuse
/// the whole export, naming each, before anything is written.
#[test]
fn an_export_refuses_a_running_ticket_or_an_unmapped_state_and_writes_nothing() {
    let w = World {
        config: config_with(&SETTINGS.replace("parked = \"needs-triage\"\n", "")),
        ..world()
    };
    w.save(1, "c11");
    let running = w.id(2);
    w.store
        .claim(running, "host", Duration::from_secs(600))
        .unwrap();
    let error = w.export().unwrap_err().to_string();
    assert!(error.contains(&format!("{running} is running")), "{error}");
    assert!(error.contains(&format!("{} is parked", w.id(4))), "{error}");
    assert!(w.github.comments().is_empty());
    assert_eq!(w.git.remote_branch(&format!("yard/{}", w.id(1))), None);
    assert_eq!(w.github.labels(IssueNumber(1)), ["ready-for-agent", "yard"]);
}

/// A decision the repo's `ruling_pattern` does not find refuses the export.
#[test]
fn an_export_refuses_a_decision_the_ruling_pattern_misses() {
    let w = world();
    let w = World {
        config: config_with(&SETTINGS.replace(r"(D-\d+-\d+)", r"(R-\d+)")),
        ..w
    };
    let error = w.export().unwrap_err().to_string();
    assert!(error.contains("D-1-1"), "{error}");
    assert!(error.contains("ruling_pattern"), "{error}");
    assert!(w.github.comments().is_empty());
}

/// An open ticket with no issue is listed to file by hand, not refused.
#[test]
fn an_internal_ticket_is_listed_to_file_by_hand() {
    let w = world();
    let internal = w
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "A gate".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: true,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    w.store.block(w.id(1), internal).unwrap();
    let report = w.export().unwrap();
    assert_eq!(report.no_issue, [internal]);
    assert!(
        w.comments(1)[0].contains(&format!("blocked on {internal} (\"A gate\")")),
        "{}",
        w.comments(1)[0]
    );
}

/// `yard ticket return`: an export for one ticket, then the trial label
/// off and the ticket closed `returned`, its issue left open.
#[test]
fn a_return_writes_one_ticket_takes_the_trial_label_off_and_closes_it() {
    let w = world();
    let four = w.id(4);
    w.save(4, "c41");
    let report = return_ticket(
        &w.store,
        &w.config,
        &w.git,
        &w.github,
        four,
        "two ci_missing parks",
        "flywheel",
    )
    .unwrap();
    assert_eq!(report.written.len(), 1);
    assert_eq!(w.git.remote_branch("fix/four").unwrap().0, "c41");
    let comments = w.comments(4);
    assert_eq!(comments.len(), 1);
    assert!(comments[0].contains("Sent back from yard: two ci_missing parks"));
    assert_eq!(w.github.labels(IssueNumber(4)), ["needs-triage"]);
    assert_eq!(w.store.ticket(four).unwrap().state, TicketState::Closed);
    assert!(w.github.closed_issues().is_empty());
    let events = w.store.events(four).unwrap();
    let close = events
        .iter()
        .find(|event| event.name == "close.requested")
        .unwrap();
    assert_eq!(close.payload["reason"], "returned");
    assert!(!w.store.parked(four).unwrap());
    // Nothing else was touched.
    assert!(w.comments(1).is_empty());
}

/// A running ticket, a closed one and one with no issue are refused.
#[test]
fn a_return_refuses_a_running_closed_or_issueless_ticket() {
    let w = world();
    let back = |id| {
        return_ticket(
            &w.store, &w.config, &w.git, &w.github, id, "why", "flywheel",
        )
    };
    let one = w.id(1);
    w.store
        .claim(one, "host", Duration::from_secs(600))
        .unwrap();
    let error = back(one).unwrap_err().to_string();
    assert!(error.contains("running"), "{error}");
    let internal = w
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Internal".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: true,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    assert!(back(internal).unwrap_err().to_string().contains("no issue"));
    let two = w.id(2);
    back(two).unwrap();
    assert!(back(two).unwrap_err().to_string().contains("closed"));
    assert!(
        w.github
            .comments()
            .iter()
            .all(|(n, _)| *n == IssueNumber(2))
    );
}

/// With `only_label` unset there is no trial label to take off.
#[test]
fn a_return_with_no_only_label_takes_no_label_but_the_process_ones() {
    let mut w = world();
    w.config.repos.get_mut(REPO).unwrap().only_label = None;
    let one = w.id(1);
    return_ticket(
        &w.store, &w.config, &w.git, &w.github, one, "why", "flywheel",
    )
    .unwrap();
    assert_eq!(w.github.labels(IssueNumber(1)), ["ready-for-agent", "yard"]);
}
