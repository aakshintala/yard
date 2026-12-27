//! The facts pack's merges, running tickets, repeats, role actions, park
//! marks and byte limit.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::conductor::refused_for_workflows;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobKind;
use crate::store::testing::{execute, store, ticket};
use crate::store::{Activating, DecisionKind};

const REPO: &str = "example/widgets";
const ROLE: &str = "flywheel";

fn activating() -> (Store, Arc<FakeClock>) {
    let (store, clock) = store();
    clock.step(Timestamp(10 * DAY_MS));
    let mut routing = crate::store::testing::routing();
    routing.activating.insert(
        ROLE.to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_minutes: 60,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    (store.with_routing(routing), clock)
}

/// The pack of a note started now, and its activation.
fn pack(store: &Store) -> (String, i64) {
    let activation = super::tests::note_now(store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    (pack, activation)
}

fn settle(store: &Store, activation: i64) {
    execute(
        store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
        [activation],
    );
}

fn event(store: &Store, id: TicketId, name: &str, payload: serde_json::Value) {
    store.append_event(id, name, &payload).unwrap();
}

/// The text of the pack's section `title`.
fn part<'a>(pack: &'a str, title: &str) -> &'a str {
    let from = pack.split_once(&format!("### {title}")).expect(title).1;
    let from = from.split_once("\n\n").unwrap().1;
    from.split("\n\n### ").next().unwrap().trim_end()
}

/// A review of `id` with one finding, and the finding's id.
fn finding(store: &Store, id: TicketId, body: &str) -> i64 {
    let run = store.start_run(id, "test").unwrap();
    let job = store.new_job(run, id, JobKind::Review).unwrap().id;
    execute(
        store,
        "INSERT INTO reviews (ticket_id, kind, commit_id, job_id, at)
         VALUES (?1, 'code', 'abc', ?2, 0)",
        rusqlite::params![id.0, job.0],
    );
    execute(
        store,
        "INSERT INTO findings (review_id, body, state) VALUES (last_insert_rowid(), ?1, 'open')",
        [body],
    );
    store
        .conn
        .query_row("SELECT MAX(id) FROM findings", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_non_visible_merge_is_listed_after_the_visible_ones_and_makes_a_note_due() {
    let (store, clock) = activating();
    let quiet = ticket(&store, "Rename a helper", &[]).id;
    let shown = ticket(&store, "Show the cost", &[]).id;
    execute(
        &store,
        "UPDATE tickets SET visible = 1, summary = 'Cost shows on the card' WHERE id = ?1",
        [shown.0],
    );
    clock.step(Timestamp(10 * DAY_MS + HOUR_MS));
    event(&store, quiet, "merge.done", json!({}));
    assert!(store.status_activity(REPO, Through::default()).unwrap());
    assert_eq!(store.queue_due_status(4).unwrap().len(), 1);
    event(&store, shown, "merge.done", json!({}));
    let note = store.status_note(1).unwrap();
    let pack = store.status_facts(&note).unwrap();
    assert_eq!(
        part(&pack, "Merged since the last note"),
        format!("- {shown} (visible): Cost shows on the card\n- {quiet}: Rename a helper"),
    );
}

#[test]
fn a_running_ticket_counts_its_failed_rounds_past_a_merge_of_main() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    store
        .claim(id, "run@test", Duration::from_secs(24 * 3600))
        .unwrap();
    let found = finding(&store, id, "The path is not quoted.\nMore detail.");
    event(
        &store,
        id,
        "check.failed",
        json!({"job": 1, "commit": "a", "tests": ["paths::spaces"], "log": ""}),
    );
    event(&store, id, "wait_ci.merged_main", json!({"commit": "b"}));
    event(
        &store,
        id,
        "review.done",
        json!({"job": 1, "review": 1, "commit": "b", "findings": [found]}),
    );
    // Neither is a round.
    event(&store, id, "wip.failed", json!({"error": "disk"}));
    event(
        &store,
        id,
        "review.done",
        json!({"job": 1, "review": 1, "commit": "b", "findings": []}),
    );
    clock.step(Timestamp(10 * DAY_MS + 2 * HOUR_MS));
    let (text, _) = pack(&store);
    let running = part(&text, "Running now");
    assert!(
        running.starts_with(&format!("- {id} Fix the socket path: ")),
        "{running}"
    );
    assert!(
        running.contains(", for 2h 0m; failed rounds: 2\n"),
        "{running}"
    );
    assert!(
        running.ends_with("  - local check: paths::spaces\n  - review: The path is not quoted."),
        "{running}"
    );
}

#[test]
fn a_reopened_tickets_rounds_count_from_its_last_merge() {
    let (store, _) = activating();
    let id = ticket(&store, "Again", &[]).id;
    store
        .claim(id, "run@test", Duration::from_secs(3600))
        .unwrap();
    event(&store, id, "ci.tests_failed", json!({"tests": ["old"]}));
    event(&store, id, "merge.done", json!({}));
    event(&store, id, "ticket.reopened", json!({}));
    event(&store, id, "wait_ci.failed", json!({"checks": []}));
    let (text, _) = pack(&store);
    let running = part(&text, "Running now");
    assert!(running.contains("failed rounds: 1\n"), "{running}");
    assert!(running.ends_with("  - CI: no reason recorded"), "{running}");
}

#[test]
fn each_repeat_carries_the_reasons_of_its_newest_three() {
    let (store, _) = activating();
    let id = ticket(&store, "Repeated", &[]).id;
    for test in ["first", "second", "third", "fourth"] {
        event(&store, id, "ci.tests_failed", json!({"tests": [test]}));
    }
    for _ in 0..2 {
        event(&store, id, "spend.stopped", json!({}));
    }
    let (text, _) = pack(&store);
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!(
            "- {id} Repeated: ci.tests_failed 4 times\n  - fourth\n  - third\n  - second\n\
             - {id} Repeated: spend.stopped 2 times\n  - no reason recorded\n  \
             - no reason recorded"
        ),
    );
}

#[test]
fn a_failed_check_with_no_test_gives_what_its_log_names() {
    let (store, _) = activating();
    let id = ticket(&store, "Does not build", &[]).id;
    store
        .claim(id, "run@test", Duration::from_secs(3600))
        .unwrap();
    let log = crate::testing::temp_path("pack-check.log");
    std::fs::write(
        &log,
        "error[E0425]: cannot find value `x` in this scope\nerror: could not compile `yard`\n",
    )
    .unwrap();
    for _ in 0..2 {
        event(
            &store,
            id,
            "check.failed",
            json!({"job": 1, "commit": "a", "tests": [], "log": log}),
        );
    }
    let (text, _) = pack(&store);
    std::fs::remove_file(&log).unwrap();
    let named = "error:cannot find value `x` in this scope";
    assert!(
        part(&text, "Running now").ends_with(&format!("  - local check: {named}")),
        "{text}"
    );
    assert!(
        part(&text, "Stopped or failed").ends_with(&format!("  - {named}\n  - {named}")),
        "{text}"
    );
}

#[test]
fn a_save_refused_for_the_workflows_permission_is_not_a_repeat() {
    let (store, _) = activating();
    let id = ticket(&store, "Edits the workflow", &[]).id;
    let refused = "git push failed: remote: refusing to allow a GitHub App to create or \
         update workflow `.github/workflows/ci.yml` without `workflows` permission";
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": refused, "after_job": 1}),
        );
    }
    let (text, _) = pack(&store);
    assert!(
        !part(&text, "Stopped or failed").contains("Edits the workflow"),
        "{text}"
    );
}

#[test]
fn the_count_leaves_out_exactly_the_saves_refused_for_workflows_names() {
    let refusal = "refusing to allow a GitHub App to create or update workflow";
    // (title, error, left out of the count)
    let cases = [
        (
            "Full refusal",
            format!(
                "git push failed: remote: {refusal} `.github/workflows/ci.yml` without `workflows` permission"
            ),
            true,
        ),
        (
            "Open path",
            format!("git push failed: remote: {refusal} `.github/workflows/ci.yml"),
            true,
        ),
        (
            "No path named",
            format!("git push failed: remote: {refusal} without `workflows` permission"),
            true,
        ),
        (
            "Only the refusal",
            "git push failed: remote: refusing to allow a GitHub App to push".to_string(),
            false,
        ),
        (
            "Only the workflow",
            "git push failed: create or update workflow for a GitHub App".to_string(),
            false,
        ),
    ];
    let (store, _) = activating();
    for (title, error, _) in &cases {
        let id = ticket(&store, title, &[]).id;
        for _ in 0..2 {
            event(
                &store,
                id,
                "wip.failed",
                json!({"error": error, "after_job": 1}),
            );
        }
    }
    let (text, _) = pack(&store);
    let section = part(&text, "Stopped or failed");
    for (title, error, left_out) in &cases {
        assert_eq!(
            refused_for_workflows(error).is_some(),
            *left_out,
            "{title}: {error}"
        );
        assert_eq!(section.contains(title), !left_out, "{title}: {section}");
    }
}

#[test]
fn a_refused_save_beside_other_saves_is_left_out_of_their_count() {
    let (store, _) = activating();
    let id = ticket(&store, "Mixed saves", &[]).id;
    let refused = "git push failed: remote: refusing to allow a GitHub App to create or \
         update workflow `.github/workflows/ci.yml` without `workflows` permission";
    event(
        &store,
        id,
        "wip.failed",
        json!({"error": refused, "after_job": 1}),
    );
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": "git push failed: non-fast-forward", "after_job": 1}),
        );
    }
    let other = ticket(&store, "One of each", &[]).id;
    event(
        &store,
        other,
        "wip.failed",
        json!({"error": refused, "after_job": 1}),
    );
    event(
        &store,
        other,
        "wip.failed",
        json!({"error": "git push failed: non-fast-forward", "after_job": 1}),
    );
    let (text, _) = pack(&store);
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!(
            "- {id} Mixed saves: wip.failed 2 times\n  - non-fast-forward\n  - non-fast-forward"
        ),
    );
}

#[test]
fn a_save_failed_another_way_gives_git_s_cause_not_its_command() {
    let (store, _) = activating();
    let id = ticket(&store, "Cannot log", &[]).id;
    let error = "git: git push --quiet origin \
         +0123456789abcdef0123456789abcdef01234567:refs/yard/wip/yard/t-1 failed: yard: github: \
         a token was issued for a/b but its calls cannot be logged, so it is withheld: \
         sqlite: database is locked";
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": error, "after_job": 1}),
        );
    }
    let (text, _) = pack(&store);
    let cause = "yard: github: a token was issued for a/b but its calls cannot be logged, \
         so it is withheld: sqlite: database is locked";
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!("- {id} Cannot log: wip.failed 2 times\n  - {cause}\n  - {cause}"),
    );
}

#[test]
fn a_save_failed_with_git_s_push_report_gives_the_line_after_it() {
    let (store, _) = activating();
    let id = ticket(&store, "Rejected", &[]).id;
    let error = "git: git push --quiet origin \
         +0123456789abcdef0123456789abcdef01234567:refs/yard/wip/yard/t-1 failed: To origin\n \
         ! [rejected] main -> main (fetch first)";
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": error, "after_job": 1}),
        );
    }
    let (text, _) = pack(&store);
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!(
            "- {id} Rejected: wip.failed 2 times\n  - ! [rejected] main -> main (fetch first)\n  - ! [rejected] main -> main (fetch first)"
        ),
    );
}

#[test]
fn a_save_whose_cause_is_only_git_s_remote_line_gives_no_reason() {
    let (store, _) = activating();
    let id = ticket(&store, "Only remote", &[]).id;
    let error = "git: git push --quiet origin \
         +0123456789abcdef0123456789abcdef01234567:refs/yard/wip/yard/t-1 failed: To origin";
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": error, "after_job": 1}),
        );
    }
    let (text, _) = pack(&store);
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!(
            "- {id} Only remote: wip.failed 2 times\n  - no reason recorded\n  - no reason recorded"
        ),
    );
}

#[test]
fn a_save_error_with_no_failed_delimiter_is_given_whole() {
    let (store, _) = activating();
    let id = ticket(&store, "Disk", &[]).id;
    for _ in 0..2 {
        event(
            &store,
            id,
            "wip.failed",
            json!({"error": "disk full", "after_job": 1}),
        );
    }
    let (text, _) = pack(&store);
    assert_eq!(
        part(&text, "Stopped or failed"),
        format!("- {id} Disk: wip.failed 2 times\n  - disk full\n  - disk full"),
    );
}

#[test]
fn a_repeated_park_carries_the_owner_marks() {
    let (store, _) = activating();
    let stopped = ticket(&store, "Stopped twice", &[]).id;
    let ruled = ticket(&store, "Ruled on", &[]).id;
    let parked = |id, reason: &str, by: &str| {
        event(
            &store,
            id,
            "parked",
            json!({"step": "build", "reason": reason, "seen": "x", "logs": [], "stopped_by": by}),
        );
    };
    for _ in 0..2 {
        parked(stopped, "stopped", OWNER);
        parked(ruled, "ci_failed", "yardd");
    }
    // A later park for another reason does not take the stop's mark.
    parked(stopped, "ci_failed", "yardd");
    store
        .record_decision(
            ruled,
            DecisionKind::Owner,
            "Leave it parked.",
            None,
            None,
            None,
        )
        .unwrap();
    let (text, _) = pack(&store);
    let repeats = part(&text, "Stopped or failed");
    assert!(
        repeats.contains(&format!(
            "- {stopped} Stopped twice: parked `stopped` 2 times [stopped by the owner]\n"
        )),
        "{repeats}"
    );
    assert!(
        repeats.contains(&format!(
            "- {ruled} Ruled on: parked `ci_failed` 2 times [owner's decision since: Leave it parked.]\n"
        )),
        "{repeats}"
    );
}

#[test]
fn a_record_for_its_recorder_alone_gives_another_role_no_words() {
    let (store, _) = activating();
    let id = ticket(&store, "Rotate a key", &[]).id;
    event(
        &store,
        id,
        "parked",
        json!({"step": "build", "reason": "question", "seen": "x", "logs": []}),
    );
    let said = crate::store::OwnerSaid {
        ticket: Some(id),
        topic: None,
        text: "Yes, the ZEBRA key.",
        recorded_by: "surveyor",
        said_at: Timestamp(10 * DAY_MS),
    };
    let decision = store
        .record_owner_answer(&said, |_| Ok(Vec::new()), |_| Vec::new())
        .unwrap();
    execute(
        &store,
        "UPDATE decisions SET recorder_only = 1 WHERE ticket_id = ?1",
        [id.0],
    );
    let (text, _) = pack(&store);
    assert!(!text.contains("ZEBRA"), "{text}");
    let mark = format!(
        "[owner's decision since: {}, for surveyor only]",
        decision.name()
    );
    assert!(text.contains(&mark), "{text}");
}

#[test]
fn the_pack_lists_what_the_role_did_since_the_last_note() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    event(
        &store,
        id,
        "unparked",
        json!({"by": ROLE, "why": "told before"}),
    );
    let (_, first) = pack(&store);
    settle(&store, first);
    clock.step(Timestamp(10 * DAY_MS + HOUR_MS));
    // As `yard answer` records it: the answer's events carry no ruling.
    let answer = |text: &str, unpark: bool| {
        event(
            &store,
            id,
            "parked",
            json!({"step": "build", "reason": "question", "seen": "x", "logs": []}),
        );
        store
            .record_answer(
                id,
                DecisionKind::Role,
                ROLE,
                text,
                |_| Ok(Vec::new()),
                |_| {
                    let by = ("question.answered".to_string(), json!({"by": ROLE}));
                    let unparked = ("unparked".to_string(), json!({"by": ROLE}));
                    std::iter::once(by)
                        .chain(unpark.then_some(unparked))
                        .collect()
                },
            )
            .unwrap();
    };
    answer("Quote the path and go on.", true);
    answer("Keep the old name.", false);
    // Another's unpark is not the role's.
    event(
        &store,
        id,
        "unparked",
        json!({"by": "owner", "why": "mine"}),
    );
    event(
        &store,
        id,
        "close.requested",
        json!({"by": ROLE, "reason": "done elsewhere"}),
    );
    let (text, activation) = pack(&store);
    let did = part(&text, "What flywheel did since the last note");
    assert_eq!(
        did,
        format!(
            "- {id} answered and unparked: Quote the path and go on.\n\
             - {id} answered: Keep the old name.\n\
             - {id} closed: done elsewhere"
        ),
    );
    // Its journal lines follow its actions.
    execute(
        &store,
        "INSERT INTO journal (role, activation, session_id, ticket, text, at)
         VALUES (?1, ?2, 's', ?3, 'Widened the check.', ?4)",
        rusqlite::params![ROLE, activation, id.0, 10 * DAY_MS + HOUR_MS],
    );
    settle(&store, first);
    let note = store.status_note(2).unwrap();
    let text = store.status_facts(&note).unwrap();
    assert!(
        part(&text, "What flywheel did").ends_with(&format!(", {id}: Widened the check.")),
        "{text}"
    );
}

#[test]
fn a_park_the_owner_stopped_and_one_with_a_later_decision_are_marked() {
    let (store, _) = activating();
    let stopped = ticket(&store, "Stopped by hand", &[]).id;
    let ruled = ticket(&store, "Ruled on", &[]).id;
    let role = ticket(&store, "Stopped by a role", &[]).id;
    let parked = |id, reason: &str, by: &str| {
        event(
            &store,
            id,
            "parked",
            json!({"step": "build", "reason": reason, "seen": "x", "logs": [], "stopped_by": by}),
        );
    };
    let decide = |id, text| {
        store
            .record_decision(id, DecisionKind::Owner, text, None, None, None)
            .unwrap();
    };
    decide(role, "An older word.");
    parked(stopped, "stopped", OWNER);
    parked(ruled, "ci_failed", "yardd");
    parked(role, "stopped", ROLE);
    decide(ruled, "Leave it parked.\nUntil the release.");
    let (text, _) = pack(&store);
    let line = |id: TicketId| {
        text.lines()
            .find(|line| line.starts_with(&format!("- {id} ")))
            .unwrap_or_else(|| panic!("{id}\n{text}"))
            .to_string()
    };
    assert!(line(stopped).ends_with("[stopped by the owner]"), "{text}");
    assert!(
        line(ruled).ends_with("[owner's decision since: Leave it parked.]"),
        "{text}"
    );
    assert!(!line(role).contains('['), "{text}");
}

#[test]
fn an_oversized_pack_cuts_in_order_and_each_only_as_far_as_needed() {
    let line = |kind, name: &str| Line::new(kind, format!("{name} {}", "x".repeat(150)));
    let with_reason = |name: &str, reason: &str| {
        let mut line = line(Kind::Other, name);
        line.reasons = vec![trim::Reason {
            at: (1, 1),
            text: format!("{reason} {}", "x".repeat(150)),
        }];
        line
    };
    let sections = vec![
        Section::new("Owed", Why::None, vec![line(Kind::Owed, "owed")]),
        Section::new("Running", Why::Rounds, vec![with_reason("run", "round")]),
        Section::new(
            "Repeats",
            Why::Repeats,
            vec![with_reason("again", "repeat")],
        ),
        Section::new(
            "Merged",
            Why::None,
            vec![line(Kind::Visible, "visible"), line(Kind::Merged, "quiet")],
        ),
        Section::new(
            "Role",
            Why::None,
            vec![line(Kind::Action, "action"), line(Kind::Journal, "journal")],
        ),
        Section::plain("Parked", vec![line(Kind::Other, "parked").text; 3]),
    ];
    // Each name with the filler's first letter, which no left-out count holds.
    let names = [
        "quiet x",
        "journal x",
        "action x",
        "round x",
        "repeat x",
        "visible x",
        "parked x",
    ];
    let full = fit("", sections.clone(), usize::MAX);
    let mut gone: Vec<&str> = Vec::new();
    for limit in (0..full.len()).rev() {
        let out = fit("", sections.clone(), limit);
        for name in names {
            if !gone.contains(&name) && !out.contains(name) {
                gone.push(name);
            }
        }
        assert!(out.contains("owed x"), "{out}");
    }
    assert_eq!(gone, names);
    let least = fit("", sections.clone(), 0);
    for said in [
        "- 1 merged tickets without `visible` left out.",
        "- 1 journal lines left out.",
        "- 1 other actions of the role left out.",
        "- 1 reasons of failed rounds left out.",
        "- 1 reasons of repeats left out.",
        "- 1 `visible` merged tickets left out.",
        "- 3 lines left out.",
    ] {
        assert!(least.contains(said), "{said}\n{least}");
    }
    // One byte over leaves out one line, the first kind in the order.
    let out = fit("", sections, full.len() - 1);
    assert!(
        !out.contains("quiet x") && out.contains("journal x"),
        "{out}"
    );
}

#[test]
fn a_long_pack_stays_in_its_limit_and_keeps_what_the_owner_is_owed() {
    let (store, _) = activating();
    let long = "word ".repeat(60);
    let owed = |count: usize| {
        for n in 0..count {
            let id = ticket(&store, &format!("Card {n}"), &[]).id;
            let post = crate::store::NewPost {
                sender: ROLE.to_string(),
                addressee: Some(OWNER.to_string()),
                kind: crate::store::PostKind::Alert,
                ticket: Some(id),
                reply_to: None,
                body: format!("Owed {n}. {long}"),
            };
            store.new_post(&post).unwrap();
        }
    };
    owed(1);
    for n in 0..200 {
        let id = ticket(&store, &format!("Merged {n} {long}"), &[]).id;
        event(&store, id, "merge.done", json!({}));
    }
    let (text, activation) = pack(&store);
    settle(&store, activation);
    assert!(
        text.len() <= crate::status_note::PACK_MAX_BYTES,
        "{}",
        text.len()
    );
    assert!(text.contains("Owed 0."), "{text}");
    assert!(
        text.contains("merged tickets without `visible` left out."),
        "{text}"
    );
    owed(120);
    let (text, _) = pack(&store);
    assert!(text.len() > crate::status_note::PACK_MAX_BYTES);
    for n in 0..120 {
        assert!(text.contains(&format!("Owed {n}. ")), "{n}");
    }
}
