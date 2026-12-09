//! The PR body (descriptions.md, section 4) through the conductor, with the
//! fakes: the job's `CHANGED:` and `CHECK:` blocks, the body written again
//! at every push, closing references and the redaction at the GitHub port.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{Conductor, Config, Report};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::redact::{Redacting, Redactor};
use yard::ports::github::{CheckState, GitHub};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::{Cause, DecisionKind, NewTicket, Store, TicketKind};
use yard::types::{CommitSha, IssueNumber, PrNumber, TicketId, Tier, Timestamp};

const REPO: &str = "example/widgets";
const PR: PrNumber = PrNumber(1);
const TICKET: &str = "## Problem\n\nA full widget drops items.\n\n## After this\n\n\
                      A full widget refuses a fourth item.\n\n## Done when\n\n- [ ] a test\n";

struct World {
    passes: std::path::PathBuf,
    store: Store,
    github: FakeGitHub,
    jobs: FakeJobRunner,
    git: FakeGit,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

impl World {
    fn new(name: &str) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let passes = std::env::temp_dir().join(format!("yard-desc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&passes);
        World {
            passes,
            store: Store::in_memory(clock).unwrap(),
            github: FakeGitHub::new(),
            jobs: FakeJobRunner::new(),
            git: FakeGit::new(),
        }
    }

    fn ticket(&self, body: &str, issue: Option<i64>) -> TicketId {
        let new = NewTicket {
            github_issue: issue.map(IssueNumber),
            repo: REPO.to_string(),
            title: "A full widget refuses a fourth item".to_string(),
            body: body.to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    fn run_with(&self, github: &dyn GitHub, ticket: TicketId) -> Report {
        let conductor = Conductor {
            store: &self.store,
            github,
            jobs: &self.jobs,
            git: &self.git,
            config: Config {
                quota: Default::default(),
                holder: "lane-a".to_string(),
                host: "test-host".to_string(),
                lease: Duration::from_secs(600),
                passes: self.passes.clone(),
                deep_paths: Vec::new(),
                ci_start: Duration::from_secs(900),
                required_checks: Vec::new(),
                main_checks: Vec::new(),
                waits: Default::default(),
                environment_hints: Vec::new(),
                docs: Default::default(),
                merge: Default::default(),
                receipt_days: 0,
                check_timeout: std::time::Duration::from_secs(1800),
            },
        };
        conductor.run(ticket).unwrap()
    }

    fn run(&self, ticket: TicketId) -> Report {
        self.run_with(&self.github, ticket)
    }

    fn build_says(&self, text: &str) {
        let (ok, none) = (JobState::Succeeded, JobOutput::None);
        self.jobs.script_text(JobKind::Build, ok, none, text);
    }

    /// The PR's body once the ticket has merged.
    fn body(&self) -> String {
        self.github.body(PR).unwrap()
    }

    /// A review that finds one thing, so a fix job runs, saying `text`.
    fn fix_says(&self, text: &str) {
        let review = JobOutput::Review {
            findings: vec![(
                "The widget drops its fourth item.".to_string(),
                Cause::TestGap,
            )],
        };
        self.jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let (ok, none) = (JobState::Succeeded, JobOutput::None);
        self.jobs.script_text(JobKind::Fix, ok, none, text);
    }

    /// Run a ticket whose review asked for a fix: the first pass waits on
    /// the fix's head, GitHub catches up, and the second merges.
    fn run_through_fix(&self, ticket: TicketId) {
        self.run(ticket);
        let caught_up = FakeGitHub::snapshot(&CommitSha("c2".to_string()), CheckState::Passed);
        self.github.set_pr(PR, caught_up).unwrap();
        self.run(ticket);
    }
}

const BOTH: &str = "Done.\n\nCHANGED:\n- A full widget refuses a fourth item with an error.\n\
                    CHECK:\n- `cargo test widget_full`: 1 test passes\n\nSTATUS: DONE\n";

#[test]
fn a_build_with_both_blocks_gives_the_body_every_part_in_order() {
    let world = World::new("both");
    let ticket = world.ticket(TICKET, None);
    world.build_says(BOTH);

    world.run(ticket);

    let body = world.body();
    let order = [
        "## Problem\n\nA full widget drops items.",
        "## After this\n\nA full widget refuses a fourth item.",
        "## What changed\n\n- A full widget refuses a fourth item with an error.",
        "## How to check\n\n- `cargo test widget_full`: 1 test passes",
        "## Done when\n\n- [ ] a test",
    ];
    let at: Vec<usize> = order
        .iter()
        .map(|part| body.find(part).expect(part))
        .collect();
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{body}");
}

#[test]
fn a_build_with_no_blocks_leaves_the_two_parts_out_and_is_not_failed() {
    let world = World::new("none");
    let ticket = world.ticket(TICKET, None);
    world.build_says("Done.\n\nSTATUS: DONE\n");

    let report = world.run(ticket);

    assert_eq!(report.outcome, yard::conductor::Outcome::Done, "{report:?}");
    let body = world.body();
    assert!(!body.contains("## What changed"), "{body}");
    assert!(!body.contains("## How to check"), "{body}");
    assert!(body.contains("## Problem"), "{body}");
}

#[test]
fn a_ticket_with_neither_heading_shows_its_text_before_done_when() {
    let world = World::new("noheading");
    let ticket = world.ticket(
        "A full widget drops items.\n\n## Done when\n\n- [ ] a test\n",
        None,
    );

    world.run(ticket);

    let body = world.body();
    assert!(
        body.starts_with("A full widget drops items.\n\n## Done when"),
        "{body}"
    );
}

#[test]
fn a_fix_with_blocks_replaces_the_builds_at_its_push_with_no_decision() {
    let world = World::new("fixblocks");
    let ticket = world.ticket(TICKET, None);
    world.build_says(BOTH);
    world.fix_says(
        "F-1: FIXED src/widget.rs:4 fourth_item_is_refused\n\nCHANGED:\n\
         - A fourth item is refused before it is stored.\nCHECK:\n\
         - `cargo test fourth_item_is_refused`: passes\n\nSTATUS: DONE\n",
    );

    world.run(ticket);
    // The fix's push wrote the body again, though the ticket has no decision.
    let body = world.body();
    assert!(
        body.contains("- A fourth item is refused before it is stored."),
        "{body}"
    );
    assert!(
        body.contains("`cargo test fourth_item_is_refused`: passes"),
        "{body}"
    );
    assert!(!body.contains("with an error"), "{body}");
    assert!(!body.contains("widget_full"), "{body}");
    world.run_through_fix(ticket);
}

#[test]
fn a_fix_with_no_blocks_keeps_the_builds() {
    let world = World::new("fixnone");
    let ticket = world.ticket(TICKET, None);
    world.build_says(BOTH);
    world.fix_says("F-1: FIXED src/widget.rs:4 fourth_item_is_refused\nSTATUS: DONE\n");

    world.run_through_fix(ticket);

    let body = world.body();
    assert!(
        body.contains("- A full widget refuses a fourth item with an error."),
        "{body}"
    );
    assert!(body.contains("`cargo test widget_full`"), "{body}");
}

#[test]
fn a_fix_with_only_changed_keeps_the_builds_check_on_a_ticket_with_no_handoffs() {
    // A record from before handoffs: the build's blocks are in its text, and
    // no handoff row holds them. The store is a file so the row can go.
    let passes = std::env::temp_dir().join(format!("yard-desc-legacy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&passes);
    std::fs::create_dir_all(&passes).unwrap();
    let path = passes.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let world = World {
        passes: passes.clone(),
        store: Store::open(&path, clock).unwrap(),
        github: FakeGitHub::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
    };
    let ticket = world.ticket(TICKET, None);
    world.build_says(BOTH);
    world.fix_says(
        "F-1: FIXED src/widget.rs:4 fourth_item_is_refused\n\nCHANGED:\n\
         - A fourth item is refused before it is stored.\n\nSTATUS: DONE\n",
    );
    world.jobs.on_start(JobKind::Fix, move |_| {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("DELETE FROM handoffs", []).unwrap();
    });

    world.run_through_fix(ticket);

    let body = world.body();
    assert!(
        body.contains("- A fourth item is refused before it is stored."),
        "{body}"
    );
    assert!(
        body.contains("## How to check\n\n- `cargo test widget_full`: 1 test passes"),
        "{body}"
    );
}

#[test]
fn only_the_conductors_link_line_closes_an_issue() {
    let world = World::new("closing");
    let ticket = world.ticket(TICKET, Some(7));
    world
        .build_says("CHANGED:\n- This fixes #12 and closes: example/widgets#13. Also fixes #14! and Resolves #15? This fixes #16… and closes #17.\n\nSTATUS: DONE\n");

    world.run(ticket);

    let body = world.body();
    assert!(body.starts_with("Closes #7\n"), "{body}");
    assert_eq!(
        world.github.closing_references(PR),
        [IssueNumber(7)],
        "{body}"
    );
}

#[test]
fn job_written_text_reaches_github_with_no_secret_path_or_host() {
    let world = World::new("redact");
    let token = "yard_worker_abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnop";
    let loaded = "ghs_aLoadedInstallationToken";
    let redactor = Redactor::new(
        vec![loaded.to_string()],
        Box::new(move |word| word == token),
        Some(Path::new("/Users/builder/yard-run/worktrees")),
        vec!["lane-host".to_string()],
    );
    let github = Redacting {
        github: &world.github,
        redactor: &redactor,
    };
    let ticket = world.ticket(TICKET, None);
    world
        .store
        .record_decision(
            ticket,
            DecisionKind::Role,
            "Logs go under /home/surveyor/logs",
            None,
            Some("surveyor"),
            None,
        )
        .unwrap();
    world.build_says(&format!(
        "CHANGED:\n- Used {token} and {loaded} on lane-host and LANE-HOST.\n\
         - Edited /Users/builder/yard-run/worktrees/example/widgets/t-1/src/widget.rs\n\
         - Read /home/nobody-yardd-knows/notes.txt on box.tail1234.ts.net\n\
         - yard serves example/widgets\n\
         - Also edited /opt/worker/worktrees/example/widgets/t-1/src/other.rs\n\nSTATUS: DONE\n"
    ));

    world.run_with(&github, ticket);

    let body = world.body();
    for gone in [
        token,
        loaded,
        "lane-host",
        "LANE-HOST",
        "/Users/",
        "/home/",
        "ts.net",
        "/opt/worker",
    ] {
        assert!(!body.contains(gone), "{gone} in {body}");
    }
    assert!(body.contains("- Edited src/widget.rs"), "{body}");
    assert!(body.contains("- Read ~/notes.txt on [host]"), "{body}");
    assert!(body.contains("on [host] and [host]."), "{body}");
    assert!(body.contains("Logs go under ~/logs"), "{body}");
    assert!(body.contains("- Also edited src/other.rs"), "{body}");
    assert!(body.contains("- yard serves example/widgets"), "{body}");
}

#[test]
fn a_pr_opened_by_hand_gets_the_conductors_body_when_the_ticket_has_no_decision() {
    let world = World::new("byhand");
    let ticket = world.ticket(TICKET, Some(7));
    world
        .github
        .open_pr(&yard::ports::github::OpenPr {
            repo: REPO.to_string(),
            branch: format!("yard/{ticket}"),
            head: CommitSha("c1".to_string()),
            title: "By hand".to_string(),
            body: "An old description.".to_string(),
        })
        .unwrap();
    world.build_says(BOTH);

    world.run(ticket);

    let body = world.body();
    assert!(!body.contains("An old description."), "{body}");
    assert!(body.starts_with("Closes #7\n"), "{body}");
    assert!(body.contains("`cargo test widget_full`"), "{body}");
}
