//! `GET /api/tickets` and `GET /api/tickets/{id}` through a socket, from a
//! store seeded with the shapes of the fixtures' t-41 (flight), t-49
//! (parked), t-39 (done) and a ready ticket.

use std::time::Duration;

use super::*;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::{DecisionKind, NewPost, PostKind, ReviewKind};
use crate::types::{CommitSha, IssueNumber, JobId, PrNumber, ReviewId, TicketId};

fn ticket(world: &World, repo: &str, title: &str, body: &str, issue: Option<i64>) -> TicketId {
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

fn append(world: &World, id: TicketId, events: &[Event]) {
    for event in events {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(id, &name, &payload).unwrap();
    }
}

fn sha(text: &str) -> CommitSha {
    CommitSha(text.repeat(40 / text.len()))
}

/// Claimed on `box`, question pass clean, built, checked, pushed, PR open.
fn to_ci(world: &World, id: TicketId, pr: i64) {
    world
        .store
        .claim(id, &holder("box"), Duration::from_secs(600))
        .unwrap();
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
            },
            Event::Built {
                job: JobId(2),
                commit: sha("a"),
            },
            Event::Checked {
                job: JobId(3),
                commit: sha("a"),
            },
            Event::Pushed { commit: sha("a") },
            Event::PrOpened { pr: PrNumber(pr) },
        ],
    );
}

fn json_of(world: &World, path: &str) -> Value {
    let answer = get(world.addr, path);
    assert_eq!(status(&answer), "200", "{path}: {answer}");
    assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    serde_json::from_str(body(&answer)).unwrap()
}

fn fixture(name: &str) -> Value {
    let path = format!("{}/console/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn texts(steps: &Value) -> Vec<(String, String)> {
    steps
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            (
                step["text"].as_str().unwrap().to_string(),
                step["state"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn ticket_reads_give_each_group_with_the_fixtures_fields() {
    let world = world("tickets", Duration::from_secs(5));
    let body =
        "Why.\n\n## Done when\n\n- [ ] The notice fades after 10 s\n- [ ] docs/tui.md states it\n";

    // Flight, as t-41: waiting on CI.
    let flight = ticket(&world, "example/fiber", "Fade the notice", body, Some(5277));
    to_ci(&world, flight, 5302);
    world
        .store
        .record_decision(
            flight,
            DecisionKind::Team,
            "The timer restarts.",
            None,
            Some("flywheel"),
        )
        .unwrap();

    // Parked, as t-49: the question pass found a question.
    let parked = ticket(&world, "example/fiber", "Renamed panes", "", Some(5290));
    world
        .store
        .claim(parked, &holder("box"), Duration::from_secs(600))
        .unwrap();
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
            addressee: "owner".to_string(),
            kind: PostKind::Question,
            ticket: Some(parked),
            reply_to: None,
            body: "What does a renamed tab show?".to_string(),
        })
        .unwrap()
        .id;

    // Done, as t-39: reviewed by another family, merged and closed today.
    let done = ticket(&world, "example/yard", "Base-commit check", body, None);
    to_ci(&world, done, 48);
    let run = world.store.start_run(done, "box").unwrap();
    let job = world.store.new_job(run, done, JobKind::Review).unwrap();
    world
        .store
        .set_job_model(job.id, "a-model", "codex")
        .unwrap();
    append(
        &world,
        done,
        &[
            Event::CiPassed { commit: sha("a") },
            Event::Reviewed {
                job: job.id,
                review: ReviewId(1),
                commit: sha("a"),
                findings: Vec::new(),
                kind: ReviewKind::Code,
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

    // Ready, and one blocked by it that no group shows.
    let ready = ticket(&world, "example/fiber", "Copy mode", "", None);
    let blocked = NewTicket {
        github_issue: None,
        repo: "example/fiber".to_string(),
        title: "Blocked".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: vec![ready],
        tier: Tier::Normal,
    };
    let blocked = world.store.new_ticket(&blocked).unwrap().id;

    let list = json_of(&world, "/api/tickets");
    same_fields(&list, &fixture("tickets.json"), "tickets");
    let rows: Vec<(String, String, String, String)> = list["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap().to_string();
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
            row(flight, "flight", "waiting on CI", "normal"),
            row(
                parked,
                "parked",
                "parked: waiting on answers to its questions",
                "warn"
            ),
            row(ready, "ready", "ready", "normal"),
            row(done, "done", "merged, PR #48", "good"),
        ]
    );
    assert_eq!(list["tickets"][0]["repo"], "fiber");

    let one = json_of(&world, &format!("/api/tickets/{flight}"));
    same_fields(&one, &fixture("tickets/t-41.json"), "t-41");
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
    assert_eq!(
        texts(&one["steps"]),
        pairs(&[
            ("Claimed on box", "done"),
            ("Questions: none", "done"),
            ("Built", "done"),
            ("Checked locally", "done"),
            ("Pushed", "done"),
            ("PR #5302 opened", "done"),
            ("Waiting on CI", "now"),
            ("Code review", "todo"),
            ("Merge", "todo"),
        ])
    );
    assert_eq!(one["steps"][7]["at"], Value::Null);
    assert_eq!(one["park"], Value::Null);
    assert_eq!(
        one["decisions"],
        json!([{
            "id": format!("D-{}-1", flight.0),
            "text": "The timer restarts.",
            "kind": "team",
            "decided_by": null,
            "ratified_by": "flywheel",
        }])
    );

    let one = json_of(&world, &format!("/api/tickets/{parked}"));
    same_fields(&one, &fixture("tickets/t-49.json"), "t-49");
    assert_eq!(
        texts(&one["steps"]),
        pairs(&[
            ("Claimed on box", "done"),
            ("Questions: 1 found", "done"),
            ("Parked: waiting on answers to its questions", "bad"),
        ])
    );
    assert_eq!(one["park"]["step"], "questions");
    assert_eq!(one["park"]["seen"], "no doc settles it");
    assert_eq!(one["question"], question);
    assert_eq!(one["done_when"], json!([]));

    let one = json_of(&world, &format!("/api/tickets/{done}"));
    same_fields(&one, &fixture("tickets/t-39.json"), "t-39");
    assert_eq!(one["review"], "normal review, codex");
    assert_eq!(one["issue"], Value::Null);
    assert_eq!(
        one["steps"].as_array().unwrap().last().unwrap()["text"],
        "Closed"
    );
    assert!(
        texts(&one["steps"])
            .iter()
            .all(|(_, state)| state == "done")
    );

    let one = json_of(&world, &format!("/api/tickets/{ready}"));
    same_fields(&one, &fixture("tickets/t-55.json"), "t-55");
    assert_eq!(one["steps"], json!([]));

    for path in [
        format!("/api/tickets/{blocked}"),
        "/api/tickets/t-999".to_string(),
        "/api/tickets/nonsense".to_string(),
    ] {
        let answer = get(world.addr, &path);
        assert_eq!(status(&answer), "404", "{path}");
    }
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
    assert_eq!(list["tickets"][1]["position"], "closed: duplicate");
    let one = json_of(&world, &format!("/api/tickets/{stopped}"));
    assert_eq!(one["park"]["reason"], "Stopped by the spend brake");
    assert_eq!(
        texts(&one["steps"]).last().unwrap(),
        &("Stopped by the spend brake".to_string(), "bad".to_string())
    );
}
