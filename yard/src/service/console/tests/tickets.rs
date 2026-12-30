//! `GET /api/tickets` and `GET /api/tickets/{id}` through a socket, from a
//! store seeded with the shapes of the fixtures' t-41 (flight), t-49
//! (parked), t-39 (done) and a ready ticket.

use crate::StoreConfig;
use std::time::Duration;

use super::passkey::request;
use super::*;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::{DecisionKind, Hold, NewPost, PostKind, ReviewKind};
use crate::types::{CommitSha, IssueNumber, JobId, PrNumber, ReviewId, TicketId, Timestamp};

pub(super) fn ticket(
    world: &World,
    repo: &str,
    title: &str,
    body: &str,
    issue: Option<i64>,
) -> TicketId {
    let new = NewTicket {
        github_issue: issue.map(IssueNumber),
        repo: repo.to_string(),
        title: title.to_string(),
        body: body.to_string(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// A lease long enough that no test's claim runs out unless it means to.
pub(super) const LEASE: Duration = Duration::from_secs(24 * 60 * 60);

/// Move the fake clock forward to `ms`.
pub(super) fn at(world: &World, ms: i64) {
    let gap = ms - world.store.now().0;
    world
        .clock
        .advance(Duration::from_millis(u64::try_from(gap).unwrap()));
}

/// A ticket numbered `n`: the ones before it are made and closed, so no
/// group shows them.
pub(super) fn ticket_n(
    world: &World,
    n: i64,
    repo: &str,
    title: &str,
    body: &str,
    issue: Option<i64>,
) -> TicketId {
    while i64::try_from(world.store.list_tickets().unwrap().len()).unwrap() + 1 < n {
        let filler = ticket(world, "example/filler", "Filler", "", None);
        world.store.close_ticket(filler).unwrap();
    }
    let id = ticket(world, repo, title, body, issue);
    assert_eq!(id, TicketId(n));
    id
}

pub(super) fn append(world: &World, id: TicketId, events: &[Event]) {
    for event in events {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(id, &name, &payload).unwrap();
    }
}

pub(super) fn sha(text: &str) -> CommitSha {
    CommitSha(text.repeat(40 / text.len()))
}

/// Claimed on `box`, question pass clean, built, checked, pushed, PR open.
pub(super) fn to_ci(world: &World, id: TicketId, pr: i64) {
    world.store.claim(id, &holder("box"), LEASE).unwrap();
    world.store.start_run(id, "box").unwrap();
    append(
        world,
        id,
        &[
            Event::Claimed {
                holder: holder("box"),
                worktree: Worktree {
                    path: "wt".into(),
                    branch: "lane".to_string(),
                },
            },
            Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("a"),
                node: None,
            },
            Event::Checked {
                job: JobId(3),
                commit: sha("a"),
                receipt: None,
            },
            Event::Pushed { commit: sha("a") },
            Event::PrOpened { pr: PrNumber(pr) },
        ],
    );
}

pub(super) fn json_of(world: &World, path: &str) -> Value {
    let answer = owner_get(world, path);
    assert_eq!(status(&answer), "200", "{path}: {answer}");
    assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    serde_json::from_str(body(&answer)).unwrap()
}

pub(super) fn fixture(name: &str) -> Value {
    let path = format!("{}/console/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The fixture `name` is the reply the seeded store gives. Run with
/// `YARD_WRITE_FIXTURES=1` to write it; otherwise the file must match.
pub(super) fn rebuilt(name: &str, reply: &Value) {
    if crate::testing::opt_in("YARD_WRITE_FIXTURES").is_some() {
        let path = format!("{}/console/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let text = serde_json::to_string_pretty(reply).unwrap();
        std::fs::write(path, text + "\n").unwrap();
    }
    assert_eq!(
        *reply,
        fixture(name),
        "{name} is stale: run this test with YARD_WRITE_FIXTURES=1"
    );
}

/// A ticket read's phases, as `(name, state)`.
fn phased(one: &Value) -> Vec<(String, String)> {
    one["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|phase| {
            (
                phase["name"].as_str().unwrap().to_string(),
                phase["state"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The last phase of a ticket read, and that phase's last step.
fn last(one: &Value) -> (&Value, &Value) {
    let phase = one["phases"].as_array().unwrap().last().unwrap();
    (phase, phase["steps"].as_array().unwrap().last().unwrap())
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// The review counts findings across rounds, and stays once a new head
/// clears the review the conductor judges by.
/// A ticket's milestone and labels are in its list row and in its read.
#[test]
fn a_ticket_gives_its_milestone_and_labels_in_the_list_and_the_read() {
    let world = world("ticket-milestone", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Carries things", "", None);
    world.store.set_milestone(id, Some("v0.0.2")).unwrap();
    world.store.label(id, "area:console", false).unwrap();
    world.store.label(id, "hot", false).unwrap();
    let list = json_of(&world, "/api/tickets");
    let row = list["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id.to_string())
        .unwrap();
    assert_eq!(row["milestone"], "v0.0.2");
    assert_eq!(row["labels"], json!(["area:console", "hot"]));
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["milestone"], "v0.0.2");
    assert_eq!(one["labels"], json!(["area:console", "hot"]));
}

/// A ticket's summary and visible mark are in its list row and its read;
/// one with no summary gives null, never the title (descriptions.md,
/// section 3; D-1180-1).
#[test]
fn a_ticket_gives_its_summary_and_visible_mark_in_the_list_and_the_read() {
    let world = world("ticket-summary", Duration::from_secs(5));
    let said = ticket(&world, "example/yard", "Carries a summary", "", None);
    let bare = ticket(&world, "example/yard", "Filed before summaries", "", None);
    world
        .store
        .set_summary(
            said,
            Some("The app shows what each ticket costs"),
            Some(true),
            "design",
        )
        .unwrap();
    let list = json_of(&world, "/api/tickets");
    let row = |id: TicketId| {
        list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .cloned()
            .unwrap()
    };
    for value in [row(said), json_of(&world, &format!("/api/tickets/{said}"))] {
        assert_eq!(value["summary"], "The app shows what each ticket costs");
        assert_eq!(value["visible"], true);
    }
    for value in [row(bare), json_of(&world, &format!("/api/tickets/{bare}"))] {
        assert_eq!(value["summary"], Value::Null);
        assert_eq!(value["visible"], false);
    }
}

/// A ticket's read carries its own priority, the one in effect, who set it
/// and why, the ticket it inherits from, and the `fixes_main` mark (order.md
/// O5): in the list and in the detail alike.
#[test]
fn a_ticket_read_gives_its_own_inherited_and_marked_priority() {
    use crate::types::Priority;
    let world = world("ticket-priority", Duration::from_secs(5));
    let urgent = ticket(&world, "example/yard", "Urgent itself", "", None);
    let blocker = ticket(&world, "example/yard", "Blocks it", "", None);
    let fix = ticket(&world, "example/yard", "Fixes main", "", None);
    let plain = ticket(&world, "example/yard", "Plain", "", None);
    world
        .store
        .set_priority(urgent, Priority::Urgent, "surveyor", Some("checks fail"))
        .unwrap();
    world.store.block(urgent, blocker).unwrap();
    world
        .store
        .set_fixes_main(fix, true, "flywheel", Some("main fails"))
        .unwrap();
    world.store.record_main("example/yard", true).unwrap();
    let list = json_of(&world, "/api/tickets");
    let row = |id: TicketId| {
        list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .cloned()
            .unwrap_or_else(|| json_of(&world, &format!("/api/tickets/{id}")))
    };
    let fields = |value: &Value| {
        [
            "priority",
            "priority_effective",
            "priority_by",
            "priority_why",
            "priority_from",
            "fixes_main",
            "fixes_main_by",
            "fixes_main_why",
        ]
        .map(|name| value[name].clone())
    };
    let want = [
        (
            urgent,
            json!([
                "urgent",
                "urgent",
                "surveyor",
                "checks fail",
                null,
                false,
                null,
                null
            ]),
        ),
        (
            blocker,
            json!([
                "normal",
                "urgent",
                null,
                null,
                urgent.to_string(),
                false,
                null,
                null
            ]),
        ),
        (
            fix,
            json!([
                "normal",
                "urgent",
                null,
                null,
                null,
                true,
                "flywheel",
                "main fails"
            ]),
        ),
        (
            plain,
            json!(["normal", "normal", null, null, null, false, null, null]),
        ),
    ];
    for (id, want) in want {
        assert_eq!(json!(fields(&row(id))), want, "{id} in the list");
        let one = json_of(&world, &format!("/api/tickets/{id}"));
        assert_eq!(json!(fields(&one)), want, "{id} in the detail");
    }
    // Main green: the mark adds nothing.
    world.store.record_main("example/yard", false).unwrap();
    let one = json_of(&world, &format!("/api/tickets/{fix}"));
    assert_eq!(one["priority_effective"], "normal");
    assert_eq!(one["fixes_main"], true);
}

/// The console sets no priority (order.md, Amendment 2026-12-10): no
/// `POST /api/tickets/{id}/priority`, and `GET /api/system` lists no urgent
/// or long-waiting tickets.
#[test]
fn the_console_has_no_priority_write_and_system_no_urgent_list() {
    let world = world("ticket-no-priority-write", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "A ticket", "", None);
    assert!(!routed(&format!("/api/tickets/{id}/priority")));
    assert!(
        crate::service::console::writes::Target::of(&format!("/api/tickets/{id}/priority"))
            .is_none()
    );
    let answer = request(
        world.addr,
        None,
        "POST",
        &format!("/api/tickets/{id}/priority"),
        r#"{"level": "urgent", "why": "now"}"#,
        None,
    );
    assert_eq!(status(&answer), "404", "{answer}");
    assert_eq!(
        world.store.ticket(id).unwrap().priority,
        crate::types::Priority::Normal
    );
    let system = json_of(&world, "/api/system");
    assert!(system.get("urgent").is_none());
    assert!(system.get("waited_long").is_none());
}

#[test]
fn a_review_counts_its_findings_across_fix_rounds_and_survives_a_new_head() {
    use crate::store::Cause;

    let world = world("review-counts", Duration::from_secs(5));
    let id = ticket_n(&world, 1, "example/yard", "Reviewed", "Why.\n", Some(1));
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let job = world.store.new_job(run, id, JobKind::Review).unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder: &holder("box"),
        lease: LEASE,
    };
    let findings = ["one", "two", "three"].map(|text| (text.to_string(), Cause::Implementation));
    let (review, ids) = world
        .store
        .record_review(
            held,
            ReviewKind::Code,
            &sha("a"),
            job.id,
            &findings,
            |review, ids| {
                Event::Reviewed {
                    node: None,
                    job: job.id,
                    review,
                    commit: sha("a"),
                    findings: ids.to_vec(),
                    kind: ReviewKind::Code,
                    causes: Vec::new(),
                }
                .to_row()
            },
        )
        .unwrap();
    assert_eq!(review, ReviewId(1));
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["review"]["round"], 1);
    assert_eq!(one["review"]["findings_open"], 3);
    assert_eq!(one["review"]["findings_closed"], 0);

    // A fix round settles two of them.
    let fixed = Event::Fixed {
        job: job.id,
        commit: sha("b"),
        round: 1,
        report: None,
        findings: ids[..2].to_vec(),
        unclaimed: Vec::new(),
        claims: Vec::new(),
        evidence_notes: Vec::new(),
        node: None,
    };
    let (name, payload) = fixed.to_row().unwrap();
    world
        .store
        .settle_findings(id, &ids[..2], &name, &payload)
        .unwrap();
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["review"]["round"], 2);
    assert_eq!(one["review"]["findings_open"], 1);
    assert_eq!(one["review"]["findings_closed"], 2);

    // A commit made by hand: the conductor clears its reviewed facts until
    // the new head is reviewed, and the page still shows the review.
    append(&world, id, &[Event::WorktreeMoved { commit: sha("c") }]);
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["review"]["findings_open"], 1);
    assert_eq!(one["review"]["findings_closed"], 2);
}

/// A model on a `diagnose` entry with no `display` and on the `review`
/// entry with one: the page names the reviewer by the review entry's.
#[test]
fn a_reviewer_is_named_by_its_review_entry_whatever_an_earlier_entry_says() {
    let text = crate::config::testing::full("yard.db")
        .replace(
            "diagnose = { model = \"model-a\", effort = \"high\", family = \"family-a\" }",
            "diagnose = { model = \"model-b\", family = \"family-b\" }",
        )
        .replace(
            "[models.review.normal]\nmodel = \"model-b\"\n",
            "[models.review.normal]\nmodel = \"model-b\"\ndisplay = \"Reviewer B\"\n",
        );
    assert!(text.contains("Reviewer B"));
    let world = world_from("review-display", Duration::from_secs(5), None, None, &text);
    let id = ticket_n(&world, 1, "example/yard", "Reviewed", "Why.\n", Some(1));
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let job = world.store.new_job(run, id, JobKind::Review).unwrap();
    world
        .store
        .set_job_model(
            job.id,
            &crate::ports::job_runner::JobModel::of("model-b", "family-b"),
            crate::types::Tier::Normal,
        )
        .unwrap();
    append(
        &world,
        id,
        &[Event::Reviewed {
            node: None,
            job: job.id,
            review: ReviewId(1),
            commit: sha("a"),
            findings: Vec::new(),
            kind: ReviewKind::Code,
            causes: Vec::new(),
        }],
    );
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["review"]["reviewers"], json!(["Reviewer B"]));
}

/// An entry on another tier with a display does not name a job that ran
/// under a tier whose entry has none: the page shows the recorded model id.
#[test]
fn a_reviewer_takes_no_display_from_another_tiers_entry() {
    let text = crate::config::testing::full("yard.db").replace(
        "[models.review.deep]\nmodel = \"model-b\"\n",
        "[models.review.deep]\nmodel = \"model-b\"\ndisplay = \"Deep Reviewer\"\n",
    );
    assert!(text.contains("Deep Reviewer"));
    let world = world_from(
        "review-tier-display",
        Duration::from_secs(5),
        None,
        None,
        &text,
    );
    let id = ticket_n(&world, 1, "example/yard", "Reviewed", "Why.\n", Some(1));
    to_ci(&world, id, 7);
    let run = world.store.start_run(id, "box").unwrap();
    let job = world.store.new_job(run, id, JobKind::Review).unwrap();
    world
        .store
        .set_job_model(
            job.id,
            &crate::ports::job_runner::JobModel::of("model-b", "family-b"),
            crate::types::Tier::Normal,
        )
        .unwrap();
    append(
        &world,
        id,
        &[Event::Reviewed {
            node: None,
            job: job.id,
            review: ReviewId(1),
            commit: sha("a"),
            findings: Vec::new(),
            kind: ReviewKind::Code,
            causes: Vec::new(),
        }],
    );
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["review"]["reviewers"], json!(["model-b"]));
}

#[test]
fn ticket_reads_give_each_group_with_the_fixtures_fields() {
    let world = world("tickets", Duration::from_secs(5));
    // Filed the morning before, so each Filed phase has a date.
    at(&world, 1_796_190_000_000);
    let body =
        "Why.\n\n## Done when\n\n- [ ] The notice fades after 10 s\n- [ ] docs/tui.md states it\n";

    // The tickets, numbered as the fixtures'.
    let done = ticket_n(&world, 39, "example/yard", "Base-commit check", body, None);
    let parts = "## Problem\n\nThe notice stays up.\n\n## After this\n\nThe notice fades.\n\n";
    let flight = ticket_n(
        &world,
        41,
        "example/fiber",
        "Fade the notice",
        &format!("{parts}{}", body.trim_start_matches("Why.\n\n")),
        Some(5277),
    );
    let summary = "The notice that an extension stopped working fades on its own after ten seconds";
    world.store.file_summary(flight, summary, true).unwrap();
    let parked = ticket_n(&world, 49, "example/fiber", "Renamed panes", "", Some(5290));
    let ready = ticket(&world, "example/fiber", "Copy mode", "", None);
    let blocked = NewTicket {
        github_issue: None,
        repo: "example/fiber".to_string(),
        title: "Blocked".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: vec![ready, done],
        tier: Tier::Normal,
    };
    let blocked = world.store.new_ticket(&blocked).unwrap().id;
    // Held, as t-53: not started before a date.
    let held = ticket_n(&world, 53, "example/fiber", "After the freeze", "", None);
    let until = Timestamp(1_796_601_600_000);
    world.store.hold(held, &Hold::Date { until }).unwrap();

    // Done, as t-39: reviewed by another family, merged and closed today.
    at(&world, 1_796_200_200_000);
    to_ci(&world, done, 48);
    let run = world.store.start_run(done, "box").unwrap();
    let job = world.store.new_job(run, done, JobKind::Review).unwrap();
    world
        .store
        .set_job_model(
            job.id,
            &crate::ports::job_runner::JobModel::of("a-model", "codex"),
            crate::types::Tier::Normal,
        )
        .unwrap();
    at(&world, 1_796_205_300_000);
    append(
        &world,
        done,
        &[
            Event::CiPassed { commit: sha("a") },
            Event::Reviewed {
                node: None,
                job: job.id,
                review: ReviewId(1),
                commit: sha("a"),
                findings: Vec::new(),
                kind: ReviewKind::Code,
                causes: Vec::new(),
            },
            Event::Merged {
                pr: PrNumber(48),
                commit: sha("b"),
            },
            Event::AfterMerge {
                unblocked: Vec::new(),
            },
        ],
    );
    world.store.close_ticket(done).unwrap();

    // Parked, as t-49: the question pass found a question.
    at(&world, 1_796_208_000_000);
    world.store.claim(parked, &holder("box"), LEASE).unwrap();
    append(
        &world,
        parked,
        &[
            Event::Claimed {
                holder: holder("box"),
                worktree: Worktree {
                    path: "wt".into(),
                    branch: "lane".to_string(),
                },
            },
            Event::QuestionsAsked {
                job: JobId(4),
                questions: vec!["what a renamed tab shows".to_string()],
                description: Default::default(),
                warning: None,
                node: None,
            },
            Event::Parked(ParkReport {
                step: Step::Questions,
                reason: ParkReason::Questions,
                seen: "no doc settles it".to_string(),
                logs: Vec::new(),
            }),
        ],
    );
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(parked),
            reply_to: None,
            body: "What does a renamed tab show?".to_string(),
        })
        .unwrap()
        .id;

    // Flight, as t-41: in review (the push is recorded, no review is).
    at(&world, 1_796_216_280_000);
    to_ci(&world, flight, 5302);
    world
        .store
        .record_decision(
            flight,
            DecisionKind::Team,
            "The timer restarts.",
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap();
    // Its merge waits on a measured stretch (move.md, section 3).
    world
        .store
        .set_merge_hold(flight, true, "flywheel", Some("wait for a measured week"))
        .unwrap();
    at(&world, 1_796_219_400_000);

    let list = json_of(&world, "/api/tickets");
    same_fields(&list, &fixture("tickets.json"), "tickets");
    // The open tickets, then a page of the closed ones (D-1189-1); the
    // closed fillers are left out here.
    let closed = json_of(&world, "/api/tickets?state=closed");
    let all: Vec<Value> = [&list, &closed]
        .iter()
        .flat_map(|list| list["tickets"].as_array().unwrap().clone())
        .collect();
    let rows: Vec<(String, String, String, String)> = all
        .iter()
        .filter(|row| row["repo"] != "filler")
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap_or("null").to_string();
            (
                field("id"),
                field("group"),
                field("position"),
                field("tone"),
            )
        })
        .collect();
    let row = |id: TicketId, group: &str, position: &str, tone: &str| {
        (
            id.to_string(),
            group.to_string(),
            position.to_string(),
            tone.to_string(),
        )
    };
    assert_eq!(
        rows,
        [
            row(flight, "flight", "in review", "normal"),
            row(
                parked,
                "parked",
                "parked: waiting on answers to its questions",
                "warn"
            ),
            row(ready, "ready", "ready", "normal"),
            row(held, "null", "held", "normal"),
            row(blocked, "null", &format!("blocked by {ready}"), "normal"),
            row(done, "done", "merged, PR #48", "good"),
        ]
    );
    assert_eq!(list["tickets"][0]["repo"], "fiber");
    // The fields the Tickets place filters and sorts by.
    let listed = |id: TicketId| {
        all.iter()
            .find(|row| row["id"] == id.to_string())
            .unwrap()
            .clone()
    };
    let states = [flight, parked, ready, blocked, done].map(|id| listed(id)["state"].clone());
    assert_eq!(
        states,
        [
            json!("running"),
            json!("parked"),
            json!("ready"),
            json!("blocked"),
            json!("done")
        ]
    );
    // The open PR only: a merged ticket's is gone.
    assert_eq!(listed(flight)["pr"], 5302);
    assert_eq!(listed(done)["pr"], Value::Null);
    // Its open blockers only: `done` is closed.
    assert_eq!(listed(blocked)["blocked_by"], json!([ready.to_string()]));
    assert_eq!(listed(ready)["blocked_by"], json!([]));
    assert_eq!(listed(ready)["kind"], "task");
    // Its filing time, apart from its latest event; a running ticket's host; a park's taker and
    // age.
    assert_eq!(
        listed(flight)["created_at"],
        world.store.ticket(flight).unwrap().created_at.0
    );
    assert_eq!(listed(flight)["host"], "box");
    assert_eq!(listed(ready)["host"], Value::Null);
    assert_eq!(listed(flight)["park"], Value::Null);
    let park = &listed(parked)["park"];
    assert_eq!(park["taker"], "surveyor");
    assert!(park["since"].as_i64().unwrap() > 0, "{park}");
    assert_eq!(
        listed(flight)["updated_at"],
        world.store.events(flight).unwrap().last().unwrap().at.0
    );

    let one = json_of(&world, &format!("/api/tickets/{flight}"));
    rebuilt("tickets/t-41.json", &one);
    assert_eq!(one["host"], "box");
    assert_eq!(one["pr"], 5302);
    assert_eq!(one["pr_url"], "https://github.com/example/fiber/pull/5302");
    assert_eq!(
        one["issue_url"],
        "https://github.com/example/fiber/issues/5277"
    );
    assert_eq!(
        one["done_when"],
        json!(["The notice fades after 10 s", "docs/tui.md states it"])
    );
    assert_eq!(one["has_done_when"], true);
    // Running: the PR is open and no review is recorded, so the review
    // round is open, and ends in what it does now.
    assert_eq!(
        phased(&one),
        pairs(&[
            ("Filed", "done"),
            ("Build", "done"),
            ("Review round 1", "now")
        ])
    );
    let (phase, step) = last(&one);
    assert_eq!(
        (&phase["to"], &phase["outcome"]),
        (&Value::Null, &json!("In review"))
    );
    assert_eq!(
        (&step["kind"], &step["text"]),
        (&json!("running"), &json!("In review"))
    );
    assert_eq!(one["phases"][0]["to"], phase["from"]);
    assert_eq!(one["closed_at"], Value::Null);
    assert_eq!(one["park"], Value::Null);
    assert_eq!(
        one["decisions"],
        json!([{
            "id": format!("D-{}-1", flight.0),
            "text": "The timer restarts.",
            "kind": "team",
            "decided_by": "surveyor",
            "ratified_by": "flywheel",
            "at": 1_796_216_280_000_i64,
            "replaced_by": null,
            "asked": null,
        }])
    );
    assert_eq!(one["problem"], "The notice stays up.");
    assert_eq!(one["after"], "The notice fades.");
    assert_eq!(one["review"], Value::Null);
    assert_eq!(
        one["merge_hold"],
        json!({"by": "flywheel", "why": "wait for a measured week", "since": 1_796_216_280_000_i64})
    );

    let one = json_of(&world, &format!("/api/tickets/{parked}"));
    rebuilt("tickets/t-49.json", &one);
    assert_eq!(
        phased(&one),
        pairs(&[("Filed", "done"), ("Build", "parked")])
    );
    let (phase, step) = last(&one);
    assert_eq!(
        phase["outcome"],
        "Parked: waiting on answers to its questions"
    );
    assert_eq!(phase["to"], Value::Null);
    assert_eq!(step["stands_out"], "park");
    assert_eq!(one["park"]["step"], "questions");
    assert_eq!(one["park"]["seen"], "no doc settles it");
    assert_eq!(one["question"], question);
    assert_eq!(one["done_when"], json!([]));
    assert_eq!(one["has_done_when"], false);
    assert_eq!(
        (&one["problem"], &one["after"]),
        (&Value::Null, &Value::Null)
    );

    let one = json_of(&world, &format!("/api/tickets/{done}"));
    rebuilt("tickets/t-39.json", &one);
    assert_eq!(
        one["review"],
        json!({
            "tier": "standard",
            "tier_words": "standard",
            "reviewers": ["a-model"],
            "round": 1,
            "findings_open": 0,
            "findings_closed": 0,
        })
    );
    assert_eq!(one["problem"], Value::Null);
    assert_eq!(one["intro"], "Why.");
    assert_eq!(one["issue"], Value::Null);
    // Merged: every phase is done, the last one merged, at its close.
    assert_eq!(
        phased(&one),
        pairs(&[
            ("Filed", "done"),
            ("Build", "done"),
            ("Review round 1", "done"),
            ("Merged", "merged"),
        ])
    );
    let (phase, step) = last(&one);
    assert_eq!(phase["outcome"], "PR #48");
    assert_eq!(step["text"], "Closed");
    assert_eq!(one["closed_at"], 1_796_205_300_000_i64);

    let one = json_of(&world, &format!("/api/tickets/{ready}"));
    same_fields(&one, &fixture("tickets/t-55.json"), "t-55");
    assert_eq!(phased(&one), pairs(&[("Filed", "now")]));
    assert_eq!(one["phases"][0]["outcome"], "Ready");

    // Blocked and unclaimed: in no group, but it has a detail.
    let one = json_of(&world, &format!("/api/tickets/{blocked}"));
    rebuilt("tickets/t-51.json", &one);
    assert_eq!(one["group"], Value::Null);
    // It waits on an open ticket and a closed one: open first.
    assert_eq!(
        one["blocked_by"],
        json!([
            {"ticket": ready.to_string(), "title": "Copy mode", "state": "ready"},
            {"ticket": done.to_string(), "title": "Base-commit check", "state": "done"},
        ])
    );
    assert_eq!(one["position"], format!("blocked by {ready}"));
    assert_eq!(phased(&one), pairs(&[("Filed", "now")]));
    assert_eq!(one["phases"][0]["outcome"], format!("Blocked by {ready}"));

    // Held to a date: filed, and says until when.
    let one = json_of(&world, &format!("/api/tickets/{held}"));
    rebuilt("tickets/t-53.json", &one);
    assert_eq!(one["group"], Value::Null);
    assert_eq!(phased(&one), pairs(&[("Filed", "now")]));
    assert_eq!(one["phases"][0]["outcome"], "Held until 2026-12-07");
    assert_eq!(one["phases"][0]["to"], Value::Null);
    for path in ["/api/tickets/t-999", "/api/tickets/nonsense"] {
        let answer = owner_get(&world, path);
        assert_eq!(status(&answer), "404", "{path}");
    }
}

/// D-164-1: a ticket in flight that holds a host's harness wait reads
/// "waits for a harness on <name>", and `GET /api/system` lists the wait
/// among the conditions.
#[test]
fn a_ticket_waiting_for_a_harness_says_so_and_the_system_lists_the_wait() {
    let world = world_config("tickets-harness", "\n[alerts]\nhost = \"switchyard\"\n");
    let id = ticket(&world, "example/yard", "Marked", "", None);
    to_ci(&world, id, 7);
    let name = crate::store::harness_condition("mac");
    world
        .store
        .harness_hold(&name, id, "review", crate::types::Tier::Normal, &[])
        .unwrap();

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["position"], "waits for a harness on mac");
    assert_eq!(one["tone"], "warn");
    let system = json_of(&world, "/api/system");
    let conditions = system["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:mac:harness");
    assert_eq!(conditions[0]["role"], "switchyard");
    assert_eq!(conditions[0]["detail"], format!("{id} at review"));

    world.store.condition_release(&name, id).unwrap();
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_ne!(one["position"], "waits for a harness on mac");
}

/// parks.md, "Tickets no lane works": a ticket marked `run` says so in its
/// detail as `run: true`; an unmarked one carries no `run` key.
#[test]
fn a_ticket_marked_run_says_so_in_its_detail() {
    let world = world("tickets-run-mark", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "By hand", "", None);
    let path = format!("/api/tickets/{id}");
    assert!(json_of(&world, &path).get("run").is_none());
    world.store.set_run_mark(id, false, "surveyor").unwrap();
    assert_eq!(json_of(&world, &path)["run"], true);
    world.store.set_run_mark(id, true, "surveyor").unwrap();
    assert!(json_of(&world, &path).get("run").is_none());
}

/// worker.md 6b: a ticket's detail gives its open wait row as `waiting`,
/// null once it ends.
#[test]
fn a_ticket_detail_gives_why_the_ticket_waits_now() {
    let world = world("tickets-waiting", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "Waiting", "", None);
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let since = world.store.now().0;
    let waiting = crate::store::Waiting::new(crate::store::Reason::BuildSlot)
        .on("mac")
        .cause("memory")
        .detail("available memory is short")
        .holding(true);
    world.store.wait_set(id, &waiting).unwrap();

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(
        one["waiting"],
        json!({
            "reason": "build_slot",
            "host": "mac",
            "cause": "memory",
            "detail": "available memory is short",
            "since": since,
        })
    );
    world.store.wait_end(id).unwrap();
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["waiting"], Value::Null);
}

#[test]
fn a_failed_ci_run_stands_out_in_ticket_steps() {
    let world = world("tickets-ci-failure", Duration::from_secs(5));
    let id = ticket(&world, "example/yard", "CI failed", "", None);
    append(
        &world,
        id,
        &[Event::CiFailed {
            commit: CommitSha("abc123".into()),
            checks: vec!["test".into()],
            rerun_failed: false,
            new: vec![],
            jobs: vec![],
            build_failed: vec![],
            tests: vec![],
        }],
    );

    let one = json_of(&world, &format!("/api/tickets/{id}"));
    let (_, step) = last(&one);
    assert_eq!(step["kind"], "wait_ci.failed");
    assert_eq!(step["stands_out"], "failure");
    assert_eq!(step["run"], Value::Null);
}

#[test]
fn a_spend_stop_parks_and_a_close_with_no_merge_is_done() {
    let world = world("tickets-stops", Duration::from_secs(5));
    let stopped = ticket(&world, "example/yard", "Spent", "", None);
    to_ci(&world, stopped, 7);
    world
        .store
        .append_event(
            stopped,
            "spend.stopped",
            &json!({ "tokens": 900, "median_tokens": 100 }),
        )
        .unwrap();
    // Closed today with no merge: its time is the close request's.
    let closed = ticket(&world, "example/yard", "Won't do", "", None);
    append(
        &world,
        closed,
        &[Event::CloseRequested {
            reason: "duplicate".to_string(),
            by: "surveyor".to_string(),
        }],
    );
    world.store.close_ticket(closed).unwrap();

    let list = json_of(&world, "/api/tickets");
    assert_eq!(list["tickets"][0]["group"], "parked");
    assert_eq!(list["tickets"][0]["position"], "parked: spend brake");
    assert_eq!(list["tickets"][0]["tone"], "bad");
    assert_eq!(list["tickets"].as_array().unwrap().len(), 1);
    let closed_list = json_of(&world, "/api/tickets?state=closed");
    assert_eq!(closed_list["tickets"][0]["position"], "closed: duplicate");
    let one = json_of(&world, &format!("/api/tickets/{stopped}"));
    assert_eq!(one["park"]["reason"], "Stopped by the spend brake");
    let (phase, step) = last(&one);
    assert_eq!(phase["state"], "parked");
    assert_eq!(
        (&step["text"], &step["stands_out"]),
        (&json!("Stopped by the spend brake"), &json!("park"))
    );
    assert_eq!(one["closed_at"], Value::Null);
    // The close with no merge is a phase of its own, at the close request.
    let one = json_of(&world, &format!("/api/tickets/{closed}"));
    assert_eq!(
        phased(&one),
        pairs(&[("Filed", "done"), ("Closed", "done")])
    );
    let (phase, step) = last(&one);
    assert_eq!(phase["from"], one["closed_at"]);
    assert!(one["closed_at"].is_i64());
    assert_eq!(
        (&step["stands_out"], &step["source"]),
        (&json!("action"), &json!("surveyor"))
    );
    assert_eq!(step["reason"], "duplicate");
}

/// A pass that died leaves its last record; the claim, not the record, says
/// whether the ticket is parked or in flight.
#[test]
fn the_live_claim_decides_the_group_not_the_last_record() {
    let world = world("tickets-claims", Duration::from_secs(5));
    // Parked, then its lease ran out: it is ready again.
    let lapsed = ticket(&world, "example/yard", "Lapsed", "", None);
    world
        .store
        .claim(lapsed, &holder("box"), Duration::from_secs(600))
        .unwrap();
    append(
        &world,
        lapsed,
        &[Event::Parked(ParkReport {
            step: Step::Build,
            reason: ParkReason::JobFailed,
            seen: "boom".to_string(),
            logs: Vec::new(),
        })],
    );
    // Claimed and running, then given a blocker: still in flight.
    let busy = ticket(&world, "example/yard", "Busy", "", None);
    to_ci(&world, busy, 9);
    let blocker = ticket(&world, "example/yard", "Blocker", "", None);
    world.store.block(busy, blocker).unwrap();
    world.clock.advance(Duration::from_secs(601));

    let list = json_of(&world, "/api/tickets");
    let groups: Vec<(String, String)> = list["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_str().unwrap().to_string(),
                row["group"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [
            (busy.to_string(), "flight".to_string()),
            (blocker.to_string(), "ready".to_string()),
            (lapsed.to_string(), "ready".to_string()),
        ]
    );
}

#[test]
fn flight_parked_and_ready_come_newest_first() {
    let world = world("tickets-order", Duration::from_secs(5));
    let first_ready = ticket(&world, "example/yard", "R1", "", None);
    let first_flight = ticket(&world, "example/yard", "F1", "", None);
    let second_ready = ticket(&world, "example/yard", "R2", "", None);
    let second_flight = ticket(&world, "example/yard", "F2", "", None);
    for id in [first_flight, second_flight] {
        world.store.claim(id, &holder("box"), LEASE).unwrap();
    }
    let list = json_of(&world, "/api/tickets");
    let ids: Vec<&str> = list["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    let want = [second_flight, first_flight, second_ready, first_ready].map(|id| id.to_string());
    assert_eq!(ids, want);
}

#[test]
fn closed_tickets_are_listed_on_request_as_done_newest_close_first() {
    let world = world("tickets-old", Duration::from_secs(5));
    // Merged on day 1.
    let merged = ticket(&world, "example/yard", "Merged", "", None);
    append(
        &world,
        merged,
        &[Event::AfterMerge {
            unblocked: Vec::new(),
        }],
    );
    world.store.close_ticket(merged).unwrap();
    // Closed on day 1 with no close record, then touched on day 3.
    let bare = ticket(&world, "example/yard", "Bare", "", None);
    world.store.close_ticket(bare).unwrap();
    world.clock.advance(Duration::from_secs(2 * 24 * 60 * 60));
    append(&world, bare, &[Event::Pushed { commit: sha("a") }]);
    // Merged today.
    let fresh = ticket(&world, "example/yard", "Fresh", "", None);
    append(
        &world,
        fresh,
        &[Event::AfterMerge {
            unblocked: Vec::new(),
        }],
    );
    world.store.close_ticket(fresh).unwrap();

    // With no filter the list is the open tickets: none here (D-1189-1).
    let open = json_of(&world, "/api/tickets");
    assert_eq!(open, json!({ "tickets": [] }));
    let list = json_of(&world, "/api/tickets?state=closed");
    assert_eq!(list["next_before"], Value::Null);
    let ids: Vec<&str> = list["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    // One with no close record comes last.
    assert_eq!(ids, [fresh, merged, bare].map(|id| id.to_string()));
    for row in list["tickets"].as_array().unwrap() {
        assert_eq!(
            (&row["group"], &row["state"]),
            (&json!("done"), &json!("done"))
        );
    }
    for id in [merged, bare] {
        let one = json_of(&world, &format!("/api/tickets/{id}"));
        assert_eq!(one["group"], "done");
    }
}

/// D-1189-1: closed tickets come 50 to a page, newest closed first; a page
/// names the ticket the next starts after, and the last names none. A cursor
/// that is not a closed ticket finds nothing, and another filter is refused.
#[test]
fn closed_tickets_come_in_pages_of_fifty_after_a_cursor() {
    let world = world("tickets-pages", Duration::from_secs(5));
    let mut closed = Vec::new();
    for _ in 0..52 {
        let id = ticket(&world, "example/yard", "Done", "", None);
        append(
            &world,
            id,
            &[Event::AfterMerge {
                unblocked: Vec::new(),
            }],
        );
        world.store.close_ticket(id).unwrap();
        closed.push(id.to_string());
        world.clock.advance(Duration::from_secs(60));
    }
    let open = ticket(&world, "example/yard", "Open", "", None);
    closed.reverse();
    let ids = |list: &Value| -> Vec<String> {
        list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&json_of(&world, "/api/tickets")), [open.to_string()]);
    let first = json_of(&world, "/api/tickets?state=closed");
    assert_eq!(ids(&first), closed[..50]);
    assert_eq!(first["next_before"], closed[49]);
    let second = json_of(
        &world,
        &format!("/api/tickets?state=closed&before={}", closed[49]),
    );
    assert_eq!(ids(&second), closed[50..]);
    assert_eq!(second["next_before"], Value::Null);
    for (path, want) in [
        (format!("/api/tickets?state=closed&before={open}"), "404"),
        ("/api/tickets?state=closed&before=t-999".to_string(), "404"),
        ("/api/tickets?state=closed&limit=10".to_string(), "400"),
        ("/api/tickets?state=gone".to_string(), "400"),
        (format!("/api/tickets?before={}", closed[0]), "400"),
    ] {
        assert_eq!(status(&owner_get(&world, &path)), want, "{path}");
    }
}

/// t-1706: every row names its repository in full, and `repo` leaves only that
/// repository's closed tickets, 50 to a page, though another's closes are
/// newer and between them.
#[test]
fn a_closed_page_of_one_repository_holds_only_its_tickets() {
    let world = world("tickets-repo", Duration::from_secs(5));
    let close = |repo: &str, stamped: bool| {
        let id = ticket(&world, repo, "Done", "", None);
        if stamped {
            append(
                &world,
                id,
                &[Event::AfterMerge {
                    unblocked: Vec::new(),
                }],
            );
        }
        world.store.close_ticket(id).unwrap();
        world.clock.advance(Duration::from_secs(60));
        id.to_string()
    };
    // One of each with no close record, which comes after every dated one.
    let unstamped = close("example/fiber", false);
    let other_unstamped = close("other/fiber", false);
    let mut fiber = Vec::new();
    for _ in 0..51 {
        fiber.push(close("example/fiber", true));
        close("other/fiber", true);
    }
    let open = ticket(&world, "example/fiber", "Open", "", None);
    fiber.reverse();
    fiber.push(unstamped);

    let rows = |path: &str| {
        let list = json_of(&world, path);
        let ids: Vec<String> = list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_string())
            .collect();
        (list, ids)
    };
    let (list, ids) = rows("/api/tickets");
    assert_eq!(ids, [open.to_string()]);
    assert_eq!(list["tickets"][0]["repo_full"], "example/fiber");
    assert_eq!(list["tickets"][0]["repo"], "fiber");

    let base = "/api/tickets?state=closed&repo=example/fiber";
    let (first, first_ids) = rows(base);
    assert_eq!(first_ids, fiber[..50]);
    assert_eq!(first["next_before"], fiber[49]);
    for row in first["tickets"].as_array().unwrap() {
        assert_eq!(row["repo_full"], "example/fiber");
    }
    let (second, second_ids) = rows(&format!("{base}&before={}", fiber[49]));
    assert_eq!(second_ids, fiber[50..]);
    assert_eq!(second["next_before"], Value::Null);

    // With no `repo`, both repositories are paged together.
    let (all, _) = rows("/api/tickets?state=closed");
    assert_eq!(all["tickets"][0]["repo_full"], "other/fiber");
    assert_ne!(first_ids.last(), Some(&other_unstamped));
    assert_eq!(
        rows("/api/tickets?state=closed&repo=example/none").1.len(),
        0
    );
    for path in [
        "/api/tickets?repo=example/fiber",
        "/api/tickets?state=open&repo=example/fiber",
        "/api/tickets?state=closed&repo=",
        "/api/tickets?state=closed&repo=a/b&repo=a/b",
    ] {
        assert_eq!(status(&owner_get(&world, path)), "400", "{path}");
    }
}

/// D-713-1: a held ticket is listed with its date, a bug says so, and a
/// milestone carries its rank.
#[test]
fn a_held_ticket_and_a_bug_are_listed_with_their_hold_kind_and_rank() {
    use crate::store::Hold;
    let world = world("tickets-held", Duration::from_secs(5));
    let held = ticket(&world, "example/yard", "Held", "", None);
    let until = Timestamp(world.store.now().0 + 3 * 24 * 60 * 60 * 1000);
    world.store.hold(held, &Hold::Date { until }).unwrap();
    let bug = NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: "Broken".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let bug = world.store.new_ticket(&bug).unwrap().id;
    world.store.set_milestone(held, Some("v1")).unwrap();
    world.store.set_milestone(bug, Some("v2")).unwrap();

    let list = json_of(&world, "/api/tickets");
    let rows = list["tickets"].as_array().unwrap();
    let row = |id: TicketId| rows.iter().find(|row| row["id"] == id.to_string()).unwrap();
    assert_eq!(row(held)["state"], "held");
    assert_eq!(row(held)["group"], Value::Null);
    assert_eq!(row(held)["position"], "held");
    assert_eq!(row(held)["hold_until"], until.0);
    assert_eq!(row(held)["kind"], "task");
    assert_eq!(row(bug)["state"], "ready");
    assert_eq!(row(bug)["hold_until"], Value::Null);
    assert_eq!(row(bug)["kind"], "bug");
    let (first, second) = (
        row(held)["milestone_rank"].as_i64().unwrap(),
        row(bug)["milestone_rank"].as_i64().unwrap(),
    );
    assert!(first < second, "{first} < {second}");
}

fn blocked_on(world: &World, title: &str, blocked_by: Vec<TicketId>) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by,
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// D-327-4: a ticket's read lists the tickets it waits on and those that
/// wait on it, open first then by id, each with its state as the list gives
/// it.
#[test]
fn a_ticket_read_lists_what_it_waits_on_and_what_waits_on_it() {
    let world = world("tickets-edges", Duration::from_secs(5));
    let closed = ticket(&world, "example/yard", "Closed blocker", "", None);
    let open = ticket(&world, "example/yard", "Open blocker", "", None);
    let lone = blocked_on(&world, "Lone", vec![]);
    let main = blocked_on(&world, "Main", vec![open, closed]);
    let later = blocked_on(&world, "Later", vec![main]);
    world.store.close_ticket(closed).unwrap();

    let one = json_of(&world, &format!("/api/tickets/{main}"));
    assert_eq!(
        one["blocked_by"],
        json!([
            {"ticket": open.to_string(), "title": "Open blocker", "state": "ready"},
            {"ticket": closed.to_string(), "title": "Closed blocker", "state": "done"},
        ])
    );
    assert_eq!(
        one["blocks"],
        json!([{"ticket": later.to_string(), "title": "Later", "state": null}])
    );
    let one = json_of(&world, &format!("/api/tickets/{lone}"));
    assert_eq!(
        (&one["blocked_by"], &one["blocks"]),
        (&json!([]), &json!([]))
    );
}

/// A park's `who` is its taker, the addressee of its open park topic: a
/// `job_failed` park is flywheel's, and a moved park names its new taker.
#[test]
fn a_parks_who_is_its_taker_and_follows_a_move() {
    let dir = crate::testing::TempDir::new("console-sweep", "charter");
    let charter = dir.join("charter.md");
    std::fs::write(
        &charter,
        format!("# Flywheel\n\n{}", crate::config::testing::MAY_DECIDE),
    )
    .unwrap();
    let more = crate::config::testing::authority(dir.path())
        + &format!(
            "standup_chair = \"surveyor\"\nsweep_minutes = 15\n\n[roles.flywheel]\ncharter = {:?}\nmodel = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\nmax_tokens_per_day = 1000000\n",
            charter
        );
    let world = world_config("tickets-taker", &more);
    let id = ticket(&world, "example/yard", "Parked", "", None);
    world.store.claim(id, &holder("box"), LEASE).unwrap();
    let payload = json!({"step": "build", "reason": "job_failed", "seen": "red", "logs": []});
    world.store.append_event(id, "parked", &payload).unwrap();
    let taker = world.store.open_park(id).unwrap().unwrap().addressee;
    assert_eq!(taker, "flywheel");
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["park"]["who"], "flywheel");
    assert_eq!(
        one["park"]["sweep_wait"],
        json!({"since": 1_000_000, "at": 1_800_000})
    );
    world
        .store
        .move_park(id, "surveyor", "flywheel", Some("yours now"), || Ok(()))
        .unwrap();
    let one = json_of(&world, &format!("/api/tickets/{id}"));
    assert_eq!(one["park"]["who"], "surveyor");
    assert!(one["park"]["sweep_wait"].is_null());
}

/// An external hold is in both reads and the held text, also when parked.
#[test]
fn an_external_hold_is_listed_and_said_in_the_held_text() {
    use crate::ports::github::ExternalState;
    use crate::store::NewExternalHold;

    let world = world("ticket-external", Duration::from_secs(5));
    let held = ticket(&world, "example/fiber", "Waits", "", None);
    let parked = ticket(&world, "example/fiber", "Parked", "", None);
    let new = NewExternalHold {
        repo: "other/tool".to_string(),
        number: IssueNumber(7),
        url: "https://github.com/other/tool/issues/7".to_string(),
        state: ExternalState::Open,
        checked_at: Timestamp(1_796_000_000_000),
        comment: None,
    };
    // A held ticket cannot be claimed, so the parked one is claimed first.
    world.store.claim(parked, &holder("box"), LEASE).unwrap();
    append(
        &world,
        parked,
        &[Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "no doc settles it".to_string(),
            logs: Vec::new(),
        })],
    );
    assert!(world.store.parked(parked).unwrap());
    for id in [held, parked] {
        world
            .store
            .hold_with_external(id, &[], std::slice::from_ref(&new), None)
            .unwrap();
    }

    let expected = json!([{
        "url": "https://github.com/other/tool/issues/7",
        "name": "other/tool#7",
        "state": "open",
        "checked_at": 1_796_000_000_000_i64,
    }]);
    let list = json_of(&world, "/api/tickets");
    for id in [held, parked] {
        let row = list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .unwrap();
        assert_eq!(row["external"], expected, "{row}");
        let one = json_of(&world, &format!("/api/tickets/{id}"));
        assert_eq!(one["external"], expected);
        assert!(
            one.to_string()
                .to_lowercase()
                .contains("waiting on other/tool#7"),
            "{one}"
        );
    }
}
