//! The PR body (descriptions.md, section 4) through the conductor, with the
//! fakes: the newest author handoff's `changed` and `check`, the body
//! written again at every push, closing references and the redaction at the
//! GitHub port.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{Conductor, Config, Report};
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::redact::{Redacting, Redactor};
use yard::ports::github::{CheckState, GitHub, MergeMethod};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobOutput, JobState};
use yard::store::{Cause, DecisionKind, NewTicket, Store, TicketKind};
use yard::subjects::{Subject, Subjects};
use yard::templates::{PrTemplate, SHIPPED_PR};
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
    /// The repo's `pr_template`; the shipped `pr.md` unless a test sets it.
    pr_template: PrTemplate,
    /// The repo's `pr_title` and `commit_message`; the defaults unless a
    /// test sets them.
    subjects: Subjects,
    /// The repo's `merge_method`; `squash` unless a test sets it.
    merge_method: MergeMethod,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

impl World {
    /// A world whose build and fix end through `yard job end`; its store is
    /// a file, so a job's own connection can record its form.
    fn new(name: &str) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let passes = hermetic::temp_path(&format!("desc-{name}"));
        let _ = std::fs::remove_dir_all(&passes);
        std::fs::create_dir_all(&passes).unwrap();
        let jobs = FakeJobRunner::new();
        jobs.through_tool_for(&[JobKind::Build, JobKind::Fix]);
        World {
            store: Store::open(&passes.join("yard.db"), clock).unwrap(),
            passes,
            github: FakeGitHub::new(),
            jobs,
            git: FakeGit::new(),
            pr_template: PrTemplate::default(),
            subjects: Subjects::default(),
            merge_method: MergeMethod::default(),
        }
    }

    /// The next job of `kind` on `ticket` ends `done` with `form`.
    fn hands(&self, kind: JobKind, ticket: TicketId, form: serde_json::Value) {
        let path = self.passes.join("yard.db");
        self.jobs.on_start(kind, move |key| {
            let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
            store
                .end_job_with_form(ticket, Some(key), key, "done", &form.to_string())
                .unwrap();
        });
    }

    fn ticket(&self, body: &str, issue: Option<i64>) -> TicketId {
        self.ticket_titled("A full widget refuses a fourth item", body, issue)
    }

    fn ticket_titled(&self, title: &str, body: &str, issue: Option<i64>) -> TicketId {
        let new = NewTicket {
            github_issue: issue.map(IssueNumber),
            repo: REPO.to_string(),
            title: title.to_string(),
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
            fresh: None,
            store: &self.store,
            github,
            jobs: &self.jobs,
            git: &self.git,
            config: Config {
                merge_check: None,
                merge_method: self.merge_method,
                migrations: None,
                generated: Vec::new(),
                split_lines: yard::config::DEFAULT_SPLIT_LINES,
                quota: Default::default(),
                models: Default::default(),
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
                fix_cancel: Default::default(),
                receipt_days: 0,
                pipelines: Default::default(),
                merge_lock_lease: std::time::Duration::from_secs(60),
                rerun_failed_checks: true,
                pull_requests: Default::default(),
                check_timeout: std::time::Duration::from_secs(1800),
                pr_template: self.pr_template.clone(),
                subjects: self.subjects.clone(),
                briefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("briefs")
                    .into(),
                title_max: 80,
                dispatch_stop_after: 5,
                failed_test_pattern: None,
                second_review: None,
                flake: Default::default(),
                file_flake_tickets: true,
                ci_verdict: None,
                close_issue: Default::default(),
                overlap_wait: std::time::Duration::from_secs(240 * 60),
                limits: Default::default(),
            },
        };
        conductor.run(ticket).unwrap()
    }

    fn run(&self, ticket: TicketId) -> Report {
        self.run_with(&self.github, ticket)
    }

    /// The build hands over `changed` and `check`.
    fn build_says(&self, ticket: TicketId, changed: &str, check: &str) {
        self.hands(JobKind::Build, ticket, form(changed, check));
    }

    /// The PR's body once the ticket has merged.
    fn body(&self) -> String {
        self.github.body(PR).unwrap()
    }

    /// A review that finds one thing, so a fix job runs, handing over
    /// `changed` and `check`.
    fn fix_says(&self, ticket: TicketId, changed: &str, check: &str) {
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "The widget drops its fourth item.".to_string(),
                Cause::TestGap,
            )],
            notes: Vec::new(),
        };
        self.jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let mut form = form(changed, check);
        form["claims"] = serde_json::json!({
            "F-1": {"claim": "fixed", "line": "src/widget.rs:4 fourth_item_is_refused"}
        });
        self.hands(JobKind::Fix, ticket, form);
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

/// A build or fix form with `changed` and `check`.
fn form(changed: &str, check: &str) -> serde_json::Value {
    serde_json::json!({"changed": changed, "check": check, "left_out": "", "weakened": "none"})
}

const CHANGED: &str = "- A full widget refuses a fourth item with an error.";
const CHECK: &str = "- `cargo test widget_full`: 1 test passes";

#[test]
fn a_build_with_both_blocks_gives_the_body_every_part_in_order() {
    let world = World::new("both");
    let ticket = world.ticket(TICKET, None);
    world.build_says(ticket, CHANGED, CHECK);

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
fn a_ticket_with_neither_heading_shows_its_text_before_done_when() {
    let world = World::new("noheading");
    let ticket = world.ticket(
        "A full widget drops items.\n\n## Done when\n\n- [ ] a test\n",
        None,
    );
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    let body = world.body();
    assert!(
        body.starts_with("A full widget drops items.\n\n## What changed"),
        "{body}"
    );
}

#[test]
fn a_fix_with_blocks_replaces_the_builds_at_its_push_with_no_decision() {
    let world = World::new("fixblocks");
    let ticket = world.ticket(TICKET, None);
    world.build_says(ticket, CHANGED, CHECK);
    world.fix_says(
        ticket,
        "- A fourth item is refused before it is stored.",
        "- `cargo test fourth_item_is_refused`: passes",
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
fn only_the_conductors_link_line_closes_an_issue() {
    let world = World::new("closing");
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(
        ticket,
        "- This fixes #12 and closes: example/widgets#13. Also fixes #14! and Resolves #15? This fixes #16… and closes #17.",
        CHECK,
    );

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
fn the_squash_commit_closes_only_through_the_link_line() {
    let world = World::new("squash");
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(
        ticket,
        "- A full widget refuses a fourth item; fixes #12.",
        "- `cargo test widget_full`: passes, and closes #13",
    );

    world.run(ticket);

    let squashes = world.github.squashes();
    assert_eq!(squashes.len(), 1, "{squashes:?}");
    let (pr, squash) = &squashes[0];
    assert_eq!(*pr, PR);
    assert_eq!(squash.title, "A full widget refuses a fourth item (#1)");
    assert_eq!(squash.method, MergeMethod::Squash);
    assert_eq!(
        squash.message,
        "Closes #7\n\n\
         ## What changed\n\n\
         - A full widget refuses a fourth item; fixes `#12`.\n\n\
         ## How to check\n\n\
         - `cargo test widget_full`: passes, and closes `#13`"
    );
    // Neither the ticket's problem nor its Done when goes into main's log.
    assert!(
        !squash.message.contains("drops items"),
        "{}",
        squash.message
    );
    assert!(!squash.message.contains("Done when"), "{}", squash.message);
}

#[test]
fn a_merge_repo_merges_with_a_merge_commit_carrying_the_same_title_and_message() {
    let mut world = World::new("mergemethod");
    world.merge_method = MergeMethod::Merge;
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    let squashes = world.github.squashes();
    assert_eq!(squashes.len(), 1, "{squashes:?}");
    let (_, merge) = &squashes[0];
    assert_eq!(merge.method, MergeMethod::Merge);
    assert_eq!(merge.title, "A full widget refuses a fourth item (#1)");
    assert_eq!(
        merge.message,
        "Closes #7\n\n\
         ## What changed\n\n\
         - A full widget refuses a fourth item with an error.\n\n\
         ## How to check\n\n\
         - `cargo test widget_full`: 1 test passes"
    );
}

#[test]
fn a_merge_repos_branch_commits_never_close_an_issue_the_ticket_title_names() {
    let mut world = World::new("mergebranchcommit");
    world.merge_method = MergeMethod::Merge;
    let ticket = world.ticket_titled("Fixes #12 in the widget", TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    // The conductor's own commit carries the ticket's title, and under
    // `merge` it reaches main: no closing keyword stays live in it.
    let commits = world.git.commit_messages();
    assert!(!commits.is_empty(), "{commits:?}");
    for message in &commits {
        assert!(!message.contains("Fixes #12"), "{commits:?}");
    }
    assert!(
        commits
            .iter()
            .any(|message| message.contains("Fixes `#12`")),
        "{commits:?}"
    );
}

#[test]
fn with_no_subject_keys_the_pr_title_and_squash_subject_are_todays() {
    let world = World::new("subjectdefault");
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    assert_eq!(
        world.github.opened()[0].title,
        "A full widget refuses a fourth item"
    );
    let (_, squash) = &world.github.squashes()[0];
    assert_eq!(squash.title, "A full widget refuses a fourth item (#1)");
}

#[test]
fn a_repos_pr_title_and_commit_message_name_the_pr_and_the_squash() {
    let mut world = World::new("subjectcustom");
    world.subjects = Subjects {
        pr_title: Subject::parse("feat: {title} (PROJ-{issue})").unwrap(),
        commit_message: Some(Subject::parse("feat(#{issue}): {title}\n[{id}]").unwrap()),
    };
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    assert_eq!(
        world.github.opened()[0].title,
        "feat: A full widget refuses a fourth item (PROJ-7)"
    );
    let (_, shown) = world.github.titles().pop().unwrap();
    assert_eq!(shown, "feat: A full widget refuses a fourth item (PROJ-7)");
    let (_, squash) = &world.github.squashes()[0];
    assert_eq!(
        squash.title,
        format!("feat(#7): A full widget refuses a fourth item [{ticket}]")
    );
    // The body stays as the PR template gives it.
    assert!(squash.message.starts_with("Closes #7\n"), "{squash:?}");
}

#[test]
fn a_commit_message_naming_the_issue_parks_at_the_merge_on_a_ticket_with_none() {
    let mut world = World::new("subjectnoissue");
    world.subjects = Subjects {
        pr_title: Subject::default(),
        commit_message: Some(Subject::parse("PROJ-{issue}: {title}").unwrap()),
    };
    let ticket = world.ticket(TICKET, None);
    world.build_says(ticket, CHANGED, CHECK);

    let report = world.run(ticket);

    // The PR opened under the default title; the merge parks.
    assert_eq!(world.github.opened().len(), 1);
    assert!(world.github.squashes().is_empty());
    let yard::conductor::Outcome::Park(park) = report.outcome else {
        panic!("{report:?}")
    };
    assert_eq!(park.step, yard::conductor::Step::Merge);
    assert_eq!(park.reason, yard::conductor::ParkReason::NoIssue);
    assert!(park.seen.contains(&ticket.to_string()), "{}", park.seen);
    assert!(park.seen.contains("`commit_message`"), "{}", park.seen);
}

#[test]
fn a_pr_title_naming_the_issue_parks_at_the_pr_step_on_a_ticket_with_none() {
    let mut world = World::new("subjectnoissuepr");
    world.subjects = Subjects {
        pr_title: Subject::parse("#{issue} {title}").unwrap(),
        commit_message: None,
    };
    let ticket = world.ticket(TICKET, None);
    world.build_says(ticket, CHANGED, CHECK);

    let report = world.run(ticket);

    assert!(world.github.opened().is_empty());
    let yard::conductor::Outcome::Park(park) = report.outcome else {
        panic!("{report:?}")
    };
    assert_eq!(park.step, yard::conductor::Step::OpenPr);
    assert_eq!(park.reason, yard::conductor::ParkReason::NoIssue);
    assert!(park.seen.contains("`pr_title`"), "{}", park.seen);
}

#[test]
fn a_branch_commit_saying_fixes_never_reaches_the_squash_message() {
    let world = World::new("branchcommit");
    // The conductor's own commit of the build carries the ticket's title, so
    // a title with a closing keyword puts "Fixes #12" in a branch commit.
    let ticket = world.ticket_titled("Fixes #12 in the widget", TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    let commits = world.git.commit_messages();
    assert!(
        commits.iter().any(|message| message.contains("Fixes #12")),
        "{commits:?}"
    );
    let squashes = world.github.squashes();
    let (_, squash) = &squashes[0];
    assert_eq!(squash.title, "Fixes `#12` in the widget (#1)");
    assert!(squash.message.starts_with("Closes #7\n"), "{squash:?}");
    assert!(!squash.message.contains("#12"), "{squash:?}");
}

#[test]
fn the_squash_title_is_the_title_the_pr_shows_after_a_ticket_edit() {
    let world = World::new("retitle");
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);
    world.fix_says(ticket, CHANGED, CHECK);
    world.github.open_with(CheckState::Pending);

    // The first pass opens the PR and waits on the fix's head.
    world.run(ticket);
    let at = world.store.ticket(ticket).unwrap().revision;
    world
        .store
        .edit_ticket(
            ticket,
            &yard::store::TicketEdit {
                at: Some(at),
                title: Some("A full widget refuses more"),
                body: None,
                by: "owner",
                running: false,
            },
        )
        .unwrap();
    let caught_up = FakeGitHub::snapshot(&CommitSha("c2".to_string()), CheckState::Passed);
    world.github.set_pr(PR, caught_up).unwrap();
    world.run(ticket);

    let squashes = world.github.squashes();
    let (_, squash) = &squashes[0];
    assert_eq!(squash.title, "A full widget refuses more (#1)");
    let (_, shown) = world.github.titles().pop().unwrap();
    assert_eq!(shown, "A full widget refuses more");
}

#[test]
fn a_ticket_body_edit_while_ci_runs_reaches_the_pr_before_it_merges() {
    let world = World::new("rebody");
    let ticket = world.ticket(TICKET, Some(7));
    world.build_says(ticket, CHANGED, CHECK);
    world.fix_says(ticket, CHANGED, CHECK);
    world.github.open_with(CheckState::Pending);

    // The first pass opens the PR and waits on the fix's head.
    world.run(ticket);
    assert!(world.body().contains("- [ ] a test"), "{}", world.body());
    let at = world.store.ticket(ticket).unwrap().revision;
    let edited = TICKET.replace("- [ ] a test", "- [ ] a different test");
    world
        .store
        .edit_ticket(
            ticket,
            &yard::store::TicketEdit {
                at: Some(at),
                title: None,
                body: Some(&edited),
                by: "owner",
                running: false,
            },
        )
        .unwrap();
    // No push follows: the merge pass alone writes the PR again.
    let caught_up = FakeGitHub::snapshot(&CommitSha("c2".to_string()), CheckState::Passed);
    world.github.set_pr(PR, caught_up).unwrap();
    world.run(ticket);

    let body = world.body();
    assert!(body.contains("- [ ] a different test"), "{body}");
    let squashes = world.github.squashes();
    let (_, squash) = &squashes[0];
    assert!(squash.message.starts_with("Closes #7\n"), "{squash:?}");
    assert!(squash.message.contains(CHANGED), "{squash:?}");
    assert!(!squash.message.contains("different test"), "{squash:?}");
}

#[test]
fn job_written_text_reaches_github_with_no_secret_path_or_host() {
    let mut world = World::new("redact");
    // The shipped `pr.md` leaves out `## Decisions` (descriptions.md,
    // section 4); a repo's own `pr_template` may put it back, and a
    // decision there is redacted like any other part.
    world.pr_template =
        PrTemplate::parse(&format!("{SHIPPED_PR}\n## Decisions\n\n{{decisions}}\n")).unwrap();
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
    world.build_says(
        ticket,
        &format!(
            "- Used {token} and {loaded} on lane-host and LANE-HOST.\n\
             - Edited /Users/builder/yard-run/worktrees/example/widgets/t-1/src/widget.rs\n\
             - Read /home/nobody-yardd-knows/notes.txt on box.tail1234.ts.net\n\
             - yard serves example/widgets\n\
             - Also edited /opt/worker/worktrees/example/widgets/t-1/src/other.rs"
        ),
        CHECK,
    );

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
            draft: false,
            labels: Vec::new(),
            repo: REPO.to_string(),
            branch: format!("yard/{ticket}"),
            head: CommitSha("c1".to_string()),
            title: "By hand".to_string(),
            body: "An old description.".to_string(),
        })
        .unwrap();
    world.build_says(ticket, CHANGED, CHECK);

    world.run(ticket);

    let body = world.body();
    assert!(!body.contains("An old description."), "{body}");
    assert!(body.starts_with("Closes #7\n"), "{body}");
    assert!(body.contains("`cargo test widget_full`"), "{body}");
}
