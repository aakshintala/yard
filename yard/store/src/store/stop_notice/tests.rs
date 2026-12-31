#[cfg(test)]
use crate::store::testing::StoreTestEnd;
use serde_json::{Value, json};

use super::*;
use crate::store::cards::tests::assert_budget;
use crate::store::cards::{park_card, park_controls, stop_headline};
use crate::store::handoffs::validate;
use crate::store::testing::{store, ticket};
use crate::store::{OWNER, Post, TEMPLATE_HEADLINE_CHARS, fit_template};
use crate::values::ids::Timestamp;
use crate::values::runner::JobKind;

const BRANCH: &str = r#""changed": "x", "check": "x", "left_out": "", "weakened": "none""#;

fn blocked(summary: Option<&str>) -> Value {
    let mut form = json!({"blocked": {"kind": "environment", "details": "cargo was killed."}});
    if let Some(summary) = summary {
        form["summary"] = json!(summary);
    }
    form
}

fn question(summary: Option<&str>) -> Value {
    let mut form = json!({"question": "A or B?", "kind": "design", "checked": "docs/a.md"});
    if let Some(summary) = summary {
        form["summary"] = json!(summary);
    }
    form
}

#[test]
fn job_end_takes_a_summary_on_blocked_and_question_and_refuses_a_bad_one_with_the_rule() {
    for node in ["build", "fix", "diagnose", "questions", "merge"] {
        assert!(
            validate(
                node,
                "blocked",
                &blocked(Some("the box was overloaded")).to_string()
            )
            .is_ok()
        );
        assert!(
            validate(
                node,
                "question",
                &question(Some("which of two fields")).to_string()
            )
            .is_ok()
        );
    }
    let long = "x".repeat(SUMMARY_MAX_BYTES + 1);
    let cases = [
        (None, "`summary`: required with outcome"),
        (
            Some("  "),
            "`summary`: is blank; it must be one line of at most 80 bytes",
        ),
        (
            Some("two\nlines"),
            "`summary`: holds a newline; it must be one line of at most 80 bytes",
        ),
        (
            Some(long.as_str()),
            "`summary`: is 81 bytes; it must be one line of at most 80 bytes",
        ),
    ];
    for (summary, fault) in cases {
        for (outcome, form) in [
            ("blocked", blocked(summary)),
            ("question", question(summary)),
        ] {
            let faults = validate("build", outcome, &form.to_string()).unwrap_err();
            assert!(
                faults.iter().any(|line| line.starts_with(fault)),
                "{outcome} {summary:?}: {faults:?}"
            );
        }
    }
    // Exactly 80 bytes passes; a `done` needs none.
    let full = "y".repeat(SUMMARY_MAX_BYTES);
    assert!(validate("build", "blocked", &blocked(Some(&full)).to_string()).is_ok());
    assert!(validate("build", "done", &format!("{{{BRANCH}}}")).is_ok());
}

/// A ticket whose build job ended `blocked` with `form`, then parked in
/// build with `reason`.
fn parked_after_job(store: &Store, title: &str, form: &Value, reason: &str) -> TicketId {
    let id = ticket(store, title, &[]).id;
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store
        .end_job_with_form(id, Some(&job.key), &job.key, "blocked", &form.to_string())
        .unwrap();
    park(store, id, reason, "seen text");
    id
}

fn park(store: &Store, id: TicketId, reason: &str, seen: &str) {
    let payload = json!({"step": "build", "reason": reason, "seen": seen, "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
}

fn notice(store: &Store, id: TicketId) -> Post {
    store.open_park(id).unwrap().expect("an open park")
}

#[test]
fn an_environment_park_leads_with_the_job_s_summary_and_keeps_the_whole_title_in_the_detail() {
    let (store, _) = store();
    let title = format!(
        "Make the widget refuse a fourth item {}",
        "and more ".repeat(20)
    );
    let form = json!({
        "blocked": {"kind": "environment", "details": "The box load was above 100. cargo test was killed."},
        "summary": "the box was overloaded",
    });
    let id = parked_after_job(&store, &title, &form, "environment");
    let post = notice(&store, id);
    let head = format!("{id} stopped in build: the box was overloaded");
    assert_eq!(Some(post.headline().as_str()), Some(head.as_str()));
    assert_eq!(
        post.body,
        format!(
            "{head}\n\nThe box load was above 100. cargo test was killed.\n\n\
             Next: unpark when the host is fixed or quieter (yard unpark {id})."
        )
    );
    assert_budget("environment park", &post.body);
    let detail = post.detail.clone().unwrap_or_default();
    assert!(
        detail.starts_with(&format!("Ticket: {}\n\n", title.trim())),
        "{detail}"
    );
    assert_ne!(post.addressee, OWNER, "a role takes an environment park");
    assert!(!post.body.contains("waits on") && !post.body.contains("has it"));
}

/// t-819: an `environment` park a verify's finding raised has no stopping
/// job; its notice names the command that failed and its last error line.
#[test]
fn an_environment_park_from_a_verify_names_the_failed_command() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(
        &store,
        id,
        "environment",
        "environment for switchyard: [3] the widget test fails\n  \
         failed: `cargo test widget`: signal: 9, SIGKILL: kill\nhost: the box",
    );
    let post = notice(&store, id);
    // Longer than 70 characters: cut to 69 and an ellipsis.
    let head = fit_template(&format!(
        "{id} stopped in build: the host or a tool failed: `cargo test widget`: signal: 9, SIGKILL: kill"
    ));
    assert_eq!(head.chars().count(), TEMPLATE_HEADLINE_CHARS);
    assert_eq!(Some(post.headline().as_str()), Some(head.as_str()));
    assert!(
        post.body.contains(
            "The verify says the host or a tool failed, not the change:\n\
             `cargo test widget`: signal: 9, SIGKILL: kill"
        ),
        "{}",
        post.body
    );
}

#[test]
fn a_merge_conflict_park_names_the_first_file_and_how_many_more() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(
        &store,
        id,
        "merge_conflict",
        "merging main abc1234 conflicts in src/a.rs, src/b.rs, src/c.rs, and the repair failed",
    );
    let post = notice(&store, id);
    assert_eq!(
        Some(post.headline().as_str()),
        Some(
            format!("{id} stopped in build: conflicts with main in src/a.rs and 2 more files")
                .as_str()
        )
    );
    let paragraphs: Vec<&str> = post.body.split("\n\n").collect();
    assert_eq!(
        &paragraphs[1..],
        [
            "Merging main conflicts in src/a.rs, src/b.rs, src/c.rs.",
            &format!(
                "Next: repair the conflict, or unpark to let a fix job try (yard unpark {id})."
            ),
        ]
    );
    assert_budget("merge conflict park", &post.body);
    assert!(post.detail.unwrap().starts_with("Ticket: Fix it\n\n"));
}

#[test]
fn an_unknown_reason_leads_with_the_reason_s_headline() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    park(&store, id, "something_new", "it happened");
    let post = notice(&store, id);
    let head = format!("{id} stopped in build: Work stopped and needs a decision");
    assert_eq!(Some(post.headline().as_str()), Some(head.as_str()));
    assert_eq!(
        post.body,
        format!("{head}\n\nNext: read the detail, then unpark or close (yard unpark {id}).")
    );
    assert_budget("unknown park", &post.body);
}

#[test]
fn a_summary_from_an_earlier_job_is_not_the_cause_of_a_later_stop() {
    let (store, _) = store();
    let form = blocked(Some("the box was overloaded"));
    let id = parked_after_job(&store, "Fix it", &form, "environment");
    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store
        .append_event(id, "job.started", &json!({"job": job.id.0, "revision": 1}))
        .unwrap();
    park(&store, id, "job_failed", "it crashed");
    let post = notice(&store, id);
    assert_eq!(
        Some(post.headline().as_str()),
        Some(format!("{id} stopped in build: The build job failed").as_str())
    );
}

#[test]
fn a_stop_moved_to_the_owner_gives_next_and_folds_the_two_controls_and_the_title() {
    let (store, _) = store();
    let form = json!({
        "blocked": {"kind": "environment", "details": "The box load was above 100."},
        "summary": "the box was overloaded",
    });
    let id = parked_after_job(&store, "Fix it", &form, "environment");
    store
        .move_park(id, OWNER, "switchyard", Some("the box is yours"), || Ok(()))
        .unwrap();
    let post = notice(&store, id);
    assert_eq!(post.addressee, OWNER);
    let head = format!("{id} stopped in build: the box was overloaded");
    assert_eq!(Some(post.headline().as_str()), Some(head.as_str()));
    let paragraphs: Vec<&str> = post.body.split("\n\n").collect();
    let [_, happened, moved, next] = paragraphs[..] else {
        panic!("{}", post.body);
    };
    assert_eq!(happened, "The box load was above 100.");
    assert!(
        moved.starts_with("Switchyard handed it to you at "),
        "{moved}"
    );
    assert!(moved.ends_with(": the box is yours"), "{moved}");
    assert_eq!(next, "Next: unpark when the host is fixed or quieter.");
    assert!(!post.body.contains("(yard "), "{}", post.body);
    assert_budget("moved park", &post.body);
    let detail = post.detail.clone().unwrap_or_default();
    let controls = crate::store::cards::park_controls();
    assert!(
        detail.starts_with(&format!(
            "{}\n{}\n\nTicket: Fix it\n\nNext: unpark when the host is fixed or quieter (yard unpark {id}).\n\n",
            controls[0], controls[1]
        )),
        "{detail}"
    );
    assert!(!post.body.contains("waits on"), "{}", post.body);
}

#[test]
fn what_happened_is_cut_at_a_sentence_end_within_400_bytes() {
    let sentence = "The box load was above one hundred for an hour. ";
    let long = sentence.repeat(20);
    let cut = to_sentence_end(long.trim(), 400);
    assert!(cut.len() <= 400 && cut.ends_with('.'), "{cut}");
    let words = "word ".repeat(200);
    let cut = to_sentence_end(words.trim(), 400);
    assert!(cut.len() <= 400 && cut.ends_with('…'), "{cut}");
}

/// A `ci_failed` stop of t-5 in the ci step, as a notice holds it.
fn stop() -> Stop {
    Stop {
        id: TicketId(5),
        title: "Fix it".into(),
        step: Some("ci".into()),
        cause: "ci-tests failed after a fix".into(),
        happened: String::new(),
        next: next_line("ci_failed", TicketId(5)),
    }
}

#[test]
fn a_stop_to_the_owner_as_taker_gives_next_and_folds_both_controls_and_the_title() {
    let stop = Stop {
        happened: "The check ci-tests failed on the fix's head.".into(),
        ..stop()
    };
    let card = park_card(
        &stop,
        OWNER,
        None,
        None,
        Timestamp(0),
        String::new(),
        &Default::default(),
    );
    assert_eq!(card.means, "The check ci-tests failed on the fix's head.");
    let bare = "Next: read the failing check, then unpark with a ruling.";
    assert_eq!(card.act, vec![bare.to_string()]);
    assert_eq!(card.controls, park_controls().to_vec());
    let body = card.body();
    assert!(
        !body.contains("waits on") && !body.contains("(yard "),
        "{body}"
    );
    assert!(body.ends_with(&format!("\n\n{bare}")), "{body}");
    assert_budget("park to the owner", &body);
    assert_eq!(
        card.detail,
        Some(format!("Ticket: Fix it\n\n{}", stop.next))
    );
}

#[test]
fn a_stop_to_a_role_names_no_one_it_waits_on_and_folds_the_whole_title() {
    let title = format!("A very long title {}", "word ".repeat(40));
    let stop = Stop {
        title: title.clone(),
        ..stop()
    };
    let card = park_card(
        &stop,
        "switchyard",
        None,
        None,
        Timestamp(0),
        String::new(),
        &Default::default(),
    );
    assert_eq!(card.first, "t-5 stopped in ci: ci-tests failed after a fix");
    assert_eq!(card.means, "");
    assert_eq!(card.act, vec![stop.next.clone()]);
    assert!(card.controls.is_empty(), "a role gets no buttons");
    assert_eq!(card.detail, Some(format!("Ticket: {}", title.trim())));
    let body = card.body();
    assert_budget("park to a role", &body);
    assert!(
        !body.contains("waits on") && !body.contains("has it"),
        "{body}"
    );
    assert!(!body.contains("Nothing is needed"), "{body}");
}

#[test]
fn a_stop_headline_names_the_step_and_cuts_only_the_cause() {
    let at = |step: Option<&str>| {
        stop_headline(&Stop {
            step: step.map(str::to_string),
            cause: "the box was overloaded".into(),
            ..stop()
        })
    };
    assert_eq!(
        at(Some("diagnose")),
        "t-5 stopped in diagnose: the box was overloaded"
    );
    assert_eq!(
        at(Some("merge")),
        "t-5 stopped before merge: the box was overloaded"
    );
    assert_eq!(at(None), "t-5 stopped: the box was overloaded");
    let long = stop_headline(&Stop {
        cause: "é".repeat(200),
        ..stop()
    });
    assert_eq!(long.chars().count(), TEMPLATE_HEADLINE_CHARS, "{long}");
    assert!(
        long.starts_with("t-5 stopped in ci: é") && long.ends_with('…'),
        "{long}"
    );
}

#[test]
fn what_happened_holds_at_most_three_sentences() {
    let four = "One failed. Two failed. Three failed. Four failed.";
    assert_eq!(
        to_sentence_end(four, 400),
        "One failed. Two failed. Three failed."
    );
    assert_eq!(to_sentence_end("One. Two.", 400), "One. Two.");
}

#[test]
fn the_parks_no_job_wrote_get_the_cause_the_console_api_table_gives() {
    let cases = [
        (
            "ci_failed",
            "CI failed on lint, test; rerun refused: x",
            "lint failed after a fix",
        ),
        (
            "ci_missing",
            "no check started on abc1234 in 31 minutes",
            "no check started on abc1234",
        ),
        (
            "merge_refused",
            "Required review missing.\nmore",
            "GitHub refused the merge: Required review missing",
        ),
        (
            "finding_stuck",
            "the cast is wrong\nmore",
            "still open after two fixes: the cast is wrong",
        ),
        (
            "workflow_edit",
            "The push of abc edits .github/ci.yml. Push it.",
            "it edits .github/ci.yml",
        ),
        (
            "pass_failed",
            "3 passes in a row ended in an error; the last: disk full",
            "yard failed three times on this: disk full",
        ),
        (
            "too_big",
            "the branch changes 2000 lines, over 1600 (twice split_lines)\npaths: a.rs (2000)",
            "the change is 2000 lines: split it or rule it whole",
        ),
    ];
    for (reason, seen, cause) in cases {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, reason, seen);
        let post = notice(&store, id);
        assert_eq!(
            Some(post.headline().as_str()),
            Some(fit_template(&format!("{id} stopped in build: {cause}")).as_str()),
            "{reason}"
        );
        assert_budget(reason, &post.body);
        assert!(
            post.body.contains(seen.lines().next().unwrap()),
            "{reason}: {}",
            post.body
        );
    }
}

#[test]
fn the_next_lines_are_commands_the_cli_accepts() {
    let id = TicketId(5);
    for reason in [
        "ci_failed",
        "round_limit",
        "nothing_built",
        "finding_stuck",
        "spec_gap",
        "too_big",
    ] {
        let next = next_line(reason, id);
        assert!(next.contains("--ruling <text>"), "{reason}: {next}");
    }
    let workflow = next_line("workflow_edit", id);
    assert!(workflow.contains("workflows grant holder"));
    assert!(workflow.contains("yard unpark t-5"));
    assert!(!workflow.contains("owner approves"));
    assert!(!next_line("spec_gap", id).contains("yard answer"));
    assert!(next_line("questions", id).contains("yard answer t-5 --text <text>"));
}

#[test]
fn a_spend_stop_and_a_round_limit_park_lead_with_their_cause_from_the_real_records() {
    let (store, _) = store();
    let id = ticket(&store, "Fix it", &[]).id;
    let payload = json!({"measure": "cost", "tokens": 9, "median_tokens": 1,
        "cost_usd": 40.0, "median_cost_usd": 2.0});
    store.append_event(id, "spend.stopped", &payload).unwrap();
    let post = notice(&store, id);
    assert_eq!(
        Some(post.headline().as_str()),
        Some(format!("{id} stopped: reached its spending limit of $16.00").as_str())
    );
    assert!(post.body.contains("It has spent $40.00"), "{}", post.body);

    let other = ticket(&store, "Round it", &[]).id;
    park(&store, other, "round_limit", "");
    let post = notice(&store, other);
    assert_eq!(
        Some(post.headline().as_str()),
        Some(format!("{other} stopped in build: 6 rounds without progress").as_str())
    );

    let moved = ticket(&store, "Moved", &[]).id;
    park(&store, moved, "head_moved", "GitHub shows head abc");
    let post = notice(&store, moved);
    assert!(post.headline().contains("someone else pushed to"));
    assert!(post.body.contains("GitHub shows head abc"));
}

/// D-304-10: the Parked row on `GET /api/system` and the notice read one
/// function, so for every reason the notice handles, from real stop records, the
/// row's cause is the notice's.
#[test]
fn a_parked_row_names_the_cause_its_notice_names_for_every_reason() {
    let conflict = "merging main abc1234 conflicts in a.rs, b.rs, and the repair failed";
    let cases = [
        (
            "merge_conflict",
            conflict,
            "conflicts with main in a.rs and 1 more file",
        ),
        ("ci_failed", "failed checks: ci", "ci failed after a fix"),
        (
            "ci_missing",
            "no workflow run was created for abc1234; no check started on abc1234 in 31 minutes, and the PR conflicts with main",
            "no check started on abc1234: the PR conflicts with main",
        ),
        (
            "merge_refused",
            "Required review missing.\nmore",
            "GitHub refused the merge: Required review missing",
        ),
        (
            "head_moved",
            "GitHub shows head abc",
            "someone else pushed to",
        ),
        (
            "finding_stuck",
            "the cast\nmore",
            "still open after two fixes: the cast",
        ),
        ("round_limit", "", "6 rounds without progress"),
        ("no_progress", "", "6 rounds without progress"),
        (
            "no_progress",
            "the last 3 events are the same: fix.done {}",
            "3 rounds without progress",
        ),
        ("nothing_built", "", "the builder made no change"),
        (
            "pr_closed",
            "",
            "its pull request was closed without merging",
        ),
        (
            "workflow_edit",
            "The push of abc edits a.yml. Push it.",
            "it edits a.yml",
        ),
        (
            "pass_failed",
            "3 passes in a row ended in an error; the last: disk full",
            "yard failed three times on this: disk full",
        ),
        (
            "host_lost",
            "lost box at 10:00: no word from it",
            "lost box at 10:00: no word from it",
        ),
        (
            "too_big",
            "the branch changes 2000 lines, over 1600 (twice split_lines)",
            "the change is 2000 lines",
        ),
        ("spend.stopped", "", "reached its spending limit of $16.00"),
        ("stopped", "", "stopped by flywheel: not now"),
        (
            "something_new",
            "it happened",
            "Work stopped and needs a decision",
        ),
    ];
    for (reason, seen, cause) in cases {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        match reason {
            "spend.stopped" => {
                let payload = json!({"measure": "cost", "tokens": 9, "median_tokens": 1,
                    "cost_usd": 40.0, "median_cost_usd": 2.0});
                store.append_event(id, "spend.stopped", &payload).unwrap();
            }
            "stopped" => {
                let said = json!({"by": "flywheel", "why": "not now\nmore"});
                store.append_event(id, "job.stopped", &said).unwrap();
                park(&store, id, reason, seen);
            }
            _ => park(&store, id, reason, seen),
        }
        let row = stop_row(&store, id);
        let notice_cause = store
            .stop_notice(&row, reason, &Default::default())
            .unwrap()
            .cause;
        let parked = store.parks().unwrap();
        let listed = parked.iter().find(|park| park.ticket == id).unwrap();
        assert_eq!(listed.cause, notice_cause, "{reason}");
        assert!(notice_cause.starts_with(cause), "{reason}: {notice_cause}");
    }
}

/// A job-written park: the row names the stopping job's summary, and the notice's
/// later-job rule holds for it: a later job that stopped without a summary does
/// not borrow an earlier job's.
#[test]
fn a_parked_row_takes_the_summary_of_the_job_that_stopped_and_no_earlier_one() {
    let (store, _) = store();
    let id = parked_after_job(
        &store,
        "Fix it",
        &blocked(Some("the box was overloaded")),
        "environment",
    );
    let row = stop_row(&store, id);
    assert_eq!(store.parks().unwrap()[0].cause, "the box was overloaded");
    assert_eq!(
        store
            .stop_notice(&row, "environment", &Default::default())
            .unwrap()
            .cause,
        "the box was overloaded"
    );

    store
        .append_event(id, "unparked", &json!({"by": "flywheel"}))
        .unwrap();
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    store
        .append_event(id, "job.started", &json!({"job": job.id.0, "revision": 1}))
        .unwrap();
    park(&store, id, "job_failed", "it crashed");
    let row = stop_row(&store, id);
    let expected = store
        .stop_notice(&row, "job_failed", &Default::default())
        .unwrap()
        .cause;
    assert_eq!(expected, "The build job failed");
    assert_eq!(store.parks().unwrap()[0].cause, expected);
}

/// The newest stop event of `id`.
fn stop_row(store: &Store, id: TicketId) -> EventRow {
    store
        .events(id)
        .unwrap()
        .into_iter()
        .rfind(|event| crate::store::parks::is_stop_event(&event.name))
        .expect("a stop event")
}

#[test]
fn every_command_goes_from_the_owners_next_line_not_only_the_last() {
    let stop = Stop {
        next: next_line("finding_stuck", TicketId(5)),
        ..stop()
    };
    let card = park_card(
        &stop,
        OWNER,
        None,
        None,
        Timestamp(0),
        String::new(),
        &Default::default(),
    );
    assert_eq!(
        card.act,
        vec!["Next: settle the finding or unpark with a ruling.".to_string()]
    );
    assert!(!card.body().contains("(yard "), "{}", card.body());
    assert!(card.detail.unwrap().contains("yard settle t-5"));
}
