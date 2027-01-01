use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::store::testing::TicketEvents;

mod kept;
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeCodeHost;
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
    let text = crate::config::testing::full("yard.db").replacen(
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
fn issues() -> FakeCodeHost {
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, &["ready-for-agent"], "One."));
    github.add_comment(
        IssueNumber(1),
        IssueComment {
            author: "owner-login".to_string(),
            body: "D-1-1 Use the TUI crate.".to_string(),
            url: "https://github.com/example/widgets/issues/1#issuecomment-11".to_string(),
            created_at: crate::types::Timestamp(0),
        },
    );
    github.add_comment(
        IssueNumber(1),
        IssueComment {
            author: "planner".to_string(),
            body: "## Plan\nDo it in two steps.".to_string(),
            url: "https://github.com/example/widgets/issues/1#issuecomment-12".to_string(),
            created_at: crate::types::Timestamp(0),
        },
    );
    github.add_issue(issue(2, &["needs-plan"], "Two."));
    github.add_issue(issue(3, &["ready-for-agent"], "Three."));
    github.add_issue(issue(4, &["needs-plan"], "Four."));
    github
}

struct World {
    clock: Arc<FakeClock>,
    store: Store,
    config: Config,
    git: FakeGit,
    code_host: FakeCodeHost,
}

fn world() -> World {
    let (store, clock) = store();
    let config = config();
    let github = issues();
    let parks = vec![(
        "4.md".to_string(),
        "for: surveyor\nbranch: fix/four\n\nWaits on the vendor.".to_string(),
    )];
    crate::import::github(&store, &config, &github, REPO, &parks, false, "surveyor").unwrap();
    World {
        clock,
        store,
        config,
        git: FakeGit::new(),
        code_host: github,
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
        super::github(&self.store, &self.config, &self.git, &self.code_host, REPO)
    }

    fn comments(&self, issue: i64) -> Vec<String> {
        self.code_host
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
        self.code_host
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
    assert!(w.code_host.comments().is_empty());
    assert_eq!(w.git.remote_branch(&format!("yard/{}", w.id(1))), None);
    assert_eq!(
        w.code_host.labels(IssueNumber(1)),
        ["ready-for-agent", "yard"]
    );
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
    assert!(w.code_host.comments().is_empty());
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
        &w.code_host,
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
    assert_eq!(w.code_host.labels(IssueNumber(4)), ["needs-triage"]);
    assert_eq!(w.store.ticket(four).unwrap().state, TicketState::Closed);
    assert!(w.code_host.closed_issues().is_empty());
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
            &w.store,
            &w.config,
            &w.git,
            &w.code_host,
            id,
            "why",
            "flywheel",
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
        w.code_host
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
        &w.store,
        &w.config,
        &w.git,
        &w.code_host,
        one,
        "why",
        "flywheel",
    )
    .unwrap();
    assert_eq!(
        w.code_host.labels(IssueNumber(1)),
        ["ready-for-agent", "yard"]
    );
}

/// A decision found only in the fragment, not in the comment as posted (its
/// marker line first), refuses the export: `^` with no `(?m)` anchors at
/// the marker, and so does a plan pattern anchored the same way.
#[test]
fn a_pattern_is_checked_against_the_comment_as_posted() {
    let w = world();
    let anchored = World {
        config: config_with(&SETTINGS.replace("(?m)^(D-", "^(D-")),
        ..world()
    };
    let error = anchored.export().unwrap_err().to_string();
    assert!(error.contains("D-1-1"), "{error}");
    assert!(error.contains("ruling_pattern"), "{error}");
    assert!(anchored.code_host.comments().is_empty());
    let anchored = World {
        config: config_with(&SETTINGS.replace("(?m)^## Plan", "^## Plan")),
        ..world()
    };
    let error = anchored.export().unwrap_err().to_string();
    assert!(error.contains("plan_pattern"), "{error}");
    assert!(anchored.code_host.comments().is_empty());
    // The multi-line forms find both in the posted comment.
    w.export().unwrap();
}

/// A park moved to another taker is exported for that taker.
#[test]
fn an_exported_park_names_its_current_taker() {
    let w = world();
    let four = w.id(4);
    w.store
        .move_park(four, "owner", "flywheel", Some("the owner decides"), || {
            Ok(())
        })
        .unwrap();
    w.export().unwrap();
    let parked = &w.comments(4)[0];
    assert!(parked.contains("Parked (imported) for owner:"), "{parked}");
    assert!(!parked.contains("for surveyor"), "{parked}");
}

/// A state the `export` table does not name refuses whatever the issue's
/// imported label: #1 is ready, unchanged, from `ready-for-agent`.
#[test]
fn an_unchanged_imported_label_does_not_skip_the_export_table() {
    let w = World {
        config: config_with(&SETTINGS.replace("ready = \"ready-for-agent\"\n", "")),
        ..world()
    };
    let error = w.export().unwrap_err().to_string();
    for issue in [1, 2, 3] {
        assert!(
            error.contains(&format!("{} is ready", w.id(issue))),
            "{error}"
        );
    }
    assert!(w.code_host.comments().is_empty());
    assert_eq!(
        w.code_host.labels(IssueNumber(1)),
        ["ready-for-agent", "yard"]
    );
}

/// A ticket's latest wip save having failed after an earlier one held
/// refuses: the older commit is not its saved head.
#[test]
fn a_failed_latest_save_refuses_an_export_and_a_return() {
    let mut w = world();
    w.save(1, "c11");
    w.store
        .append_event(
            w.id(1),
            crate::store::WIP_FAILED,
            &json!({ "error": "disk full", "after_job": 2 }),
        )
        .unwrap();
    for _ in 0..200 {
        w.store
            .append_event(w.id(1), "padding", &json!({}))
            .unwrap();
    }
    let work = crate::store::testing::count_operation(&mut w.store);
    let error = w.export().unwrap_err().to_string();
    assert!(work.taken().event_rows < 100, "{:?}", work.taken());
    drop(work);
    assert!(error.contains("latest wip save failed"), "{error}");
    assert!(error.contains("disk full"), "{error}");
    assert!(w.code_host.comments().is_empty());
    assert_eq!(w.git.remote_branch(&format!("yard/{}", w.id(1))), None);
    let error = return_ticket(
        &w.store,
        &w.config,
        &w.git,
        &w.code_host,
        w.id(1),
        "why",
        "flywheel",
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("latest wip save failed"), "{error}");
    assert_eq!(w.store.ticket(w.id(1)).unwrap().state, TicketState::Open);
    // A save after it holds again.
    w.save(1, "c12");
    w.export().unwrap();
    assert_eq!(
        w.git.remote_branch(&format!("yard/{}", w.id(1))).unwrap().0,
        "c12"
    );
}

/// What an import reads from an exported comment: every decision, not the
/// first.
#[test]
fn an_import_reads_every_decision_of_an_exported_comment() {
    let w = world();
    let one = w.id(1);
    let second = w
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
    w.export().unwrap();
    let posted = w.comments(1)[0].clone();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, &["ready-for-agent"], "One."));
    github.add_comment(
        IssueNumber(1),
        IssueComment {
            author: "owner-login".to_string(),
            body: posted,
            url: "https://github.com/example/widgets/issues/1#issuecomment-99".to_string(),
            created_at: crate::types::Timestamp(0),
        },
    );
    let (store, _) = store();
    crate::import::github(&store, &w.config, &github, REPO, &[], false, "surveyor").unwrap();
    let ticket = store
        .ticket_for_issue(REPO, IssueNumber(1))
        .unwrap()
        .unwrap();
    let references: Vec<String> = store
        .decisions(ticket)
        .unwrap()
        .into_iter()
        .filter_map(|decision| decision.reference)
        .collect();
    assert_eq!(references, ["D-1-1".to_string(), second.name()]);
}

/// Nothing starts on a ticket while its record goes back: a claim tried at
/// each push fails, and the claim is gone when the export ends.
#[test]
fn a_ticket_cannot_be_claimed_while_an_export_or_a_return_writes() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let w = world();
    w.save(1, "c11");
    w.save(3, "c31");
    let store = Rc::new(w.store);
    let tried: Rc<RefCell<Vec<bool>>> = Rc::default();
    {
        let (store, tried) = (store.clone(), tried.clone());
        let tickets: Vec<TicketId> = [1, 3]
            .iter()
            .map(|n| {
                store
                    .ticket_for_issue(REPO, IssueNumber(*n))
                    .unwrap()
                    .unwrap()
            })
            .collect();
        w.git.on_push_saved(move |_| {
            for ticket in &tickets {
                let refused = matches!(
                    store.claim(*ticket, "dispatcher", Duration::from_secs(60)),
                    Err(crate::store::StoreError::AlreadyClaimed { .. })
                );
                tried.borrow_mut().push(refused);
            }
        });
    }
    super::github(&store, &w.config, &w.git, &w.code_host, REPO).unwrap();
    assert_eq!(*tried.borrow(), [true, true, true, true]);
    let (one, three) = (
        store
            .ticket_for_issue(REPO, IssueNumber(1))
            .unwrap()
            .unwrap(),
        store
            .ticket_for_issue(REPO, IssueNumber(3))
            .unwrap()
            .unwrap(),
    );
    // Released with the export: the dispatcher claims again.
    store
        .claim(one, "dispatcher", Duration::from_secs(60))
        .unwrap();
    store.release_claim(one, "dispatcher").unwrap();

    tried.borrow_mut().clear();
    return_ticket(
        &store,
        &w.config,
        &w.git,
        &w.code_host,
        three,
        "why",
        "flywheel",
    )
    .unwrap();
    // Only the ticket sent back is fenced.
    assert_eq!(*tried.borrow(), [false, true]);
    assert_eq!(store.ticket(three).unwrap().state, TicketState::Closed);
}

/// A return closes the ticket in yard before the trial label comes off:
/// when that removal fails the ticket is closed, the issue still carries
/// the trial label, and nothing is open to both.
#[test]
fn a_return_closes_the_ticket_before_it_takes_the_trial_label_off() {
    let w = world();
    let one = w.id(1);
    w.code_host.fail_remove_label(true);
    let error = return_ticket(
        &w.store,
        &w.config,
        &w.git,
        &w.code_host,
        one,
        "why",
        "flywheel",
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("closed and returned"), "{error}");
    assert!(error.contains("#1"), "{error}");
    assert_eq!(w.store.ticket(one).unwrap().state, TicketState::Closed);
    assert_eq!(
        w.code_host.labels(IssueNumber(1)),
        ["ready-for-agent", "yard"]
    );
}

/// A claim that lapses and is taken mid-handoff stops the run before the
/// next write: nothing more goes to GitHub, the ticket stays open and the
/// other holder keeps its claim (D-166-2).
#[test]
fn a_return_stops_when_its_claim_is_taken_mid_handoff() {
    use std::rc::Rc;

    let w = world();
    w.save(1, "c11");
    let one = w.id(1);
    let (store, clock) = (Rc::new(w.store), w.clock.clone());
    {
        let store = store.clone();
        w.git.on_push_saved(move |_| {
            clock.advance(Duration::from_secs(601));
            store
                .claim(one, "dispatcher", Duration::from_secs(60))
                .unwrap();
        });
    }
    let error = return_ticket(
        &store,
        &w.config,
        &w.git,
        &w.code_host,
        one,
        "why",
        "flywheel",
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("stopped before any further write"),
        "{error}"
    );
    assert_eq!(w.code_host.comments(), []);
    assert_eq!(store.ticket(one).unwrap().state, TicketState::Open);
    assert_eq!(
        store.live_holder(one).unwrap().as_deref(),
        Some("dispatcher")
    );
}

/// An export stops the same way, and writes no comment for the ticket it lost.
#[test]
fn an_export_stops_when_a_claim_is_taken_mid_handoff() {
    use std::rc::Rc;

    let w = world();
    w.save(1, "c11");
    let one = w.id(1);
    let (store, clock) = (Rc::new(w.store), w.clock.clone());
    {
        let store = store.clone();
        w.git.on_push_saved(move |_| {
            clock.advance(Duration::from_secs(601));
            let _ = store.claim(one, "dispatcher", Duration::from_secs(60));
        });
    }
    let error = super::github(&store, &w.config, &w.git, &w.code_host, REPO)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("stopped before any further write"),
        "{error}"
    );
    assert!(
        w.code_host
            .comments()
            .iter()
            .all(|(n, _)| *n != IssueNumber(1))
    );
    assert_eq!(
        store.live_holder(one).unwrap().as_deref(),
        Some("dispatcher")
    );
}

/// Each step renews the claim: a handoff longer than one lease finishes when
/// no step waits that long.
#[test]
fn each_step_renews_the_claim() {
    let w = world();
    w.save(1, "c11");
    w.save(3, "c31");
    let clock = w.clock.clone();
    w.git
        .on_push_saved(move |_| clock.advance(Duration::from_secs(590)));
    w.export().unwrap();
    assert_eq!(w.comments(1).len(), 1);
    assert_eq!(w.comments(3).len(), 1);
}

/// The close deletes only the return's own claim, matched on holder and
/// generation, and refuses when another holder has the ticket.
#[test]
fn a_close_never_deletes_another_holders_claim() {
    let w = world();
    let one = w.id(1);
    let lease = Duration::from_secs(60);
    let stale = w.store.claim_for_close(one, "export", lease).unwrap();
    w.clock.advance(lease);
    let other = w.store.claim_for_close(one, "export", lease).unwrap();
    assert_ne!(stale.generation, other.generation);
    let error = w
        .store
        .close_returned(one, &stale, "flywheel", "why", "ready-for-agent")
        .unwrap_err();
    assert!(matches!(error, StoreError::ClaimLost { .. }), "{error:?}");
    assert_eq!(w.store.ticket(one).unwrap().state, TicketState::Open);
    assert!(w.store.renew_own_claim(&other, lease).unwrap());
    w.store
        .close_returned(one, &other, "flywheel", "why", "ready-for-agent")
        .unwrap();
    assert_eq!(w.store.ticket(one).unwrap().state, TicketState::Closed);
    assert_eq!(w.store.live_holder(one).unwrap(), None);
}

/// t-1188: a return is a close with no merge, so the questions to the owner
/// still waiting on the ticket are withdrawn in its transaction with the
/// return's reason; another ticket's question stays.
#[test]
fn a_return_withdraws_the_owners_waiting_questions_on_the_ticket() {
    use crate::store::{NewPost, PostKind};

    let w = world();
    let (one, three) = (w.id(1), w.id(3));
    let ask = |ticket: TicketId| {
        w.store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(ticket),
                reply_to: None,
                body: "Test the buttons".to_string(),
            })
            .unwrap()
            .id
    };
    let (asked, other) = (ask(one), ask(three));
    let claim = w
        .store
        .claim_for_close(one, "export", Duration::from_secs(60))
        .unwrap();
    w.store
        .close_returned(
            one,
            &claim,
            "flywheel",
            "Back to the old tools",
            "ready-for-agent",
        )
        .unwrap();

    let topic = w.store.topic(asked).unwrap();
    assert!(!topic.open);
    let last = topic.replies.last().unwrap();
    assert_eq!(last.sender, "yardd");
    assert_eq!(
        last.body,
        format!("Withdrawn: {one} closed: Back to the old tools")
    );
    assert!(
        topic
            .replies
            .iter()
            .all(|post| post.kind != PostKind::Answer)
    );
    assert!(w.store.topic(other).unwrap().open);
}

/// t-1188 (D-1188-1): a ticket that merged but stayed open, its after-merge
/// step unfinished, keeps the owner's waiting questions when it is returned,
/// so its post-merge checks survive.
#[test]
fn a_return_of_a_merged_ticket_keeps_the_owners_waiting_questions() {
    use crate::store::{NewPost, PostKind};

    let w = world();
    let one = w.id(1);
    let asked = w
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(one),
            reply_to: None,
            body: "Test the buttons".to_string(),
        })
        .unwrap()
        .id;
    w.store
        .append_event(one, "merge.done", &json!({ "pr": 1, "commit": "c" }))
        .unwrap();
    let claim = w
        .store
        .claim_for_close(one, "export", Duration::from_secs(60))
        .unwrap();
    w.store
        .close_returned(one, &claim, "flywheel", "Back", "ready-for-agent")
        .unwrap();

    assert_eq!(w.store.ticket(one).unwrap().state, TicketState::Closed);
    assert!(w.store.topic(asked).unwrap().open);
}
