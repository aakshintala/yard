//! A diagnosis, a question pass and a `blocked` job ending through `yard
//! job end` (`docs/design/pipeline.md`, P3): a diagnosis's handoff and the
//! test it wrote (review-rounds.md section 2e), a question pass, a question
//! parking for the role its kind names and the answer running the node
//! again, and `blocked` raising today's parks.
//!
//! Edit it for: a test of a diagnosis, a question or a `blocked` form.

use std::sync::Arc;
use yard::{StoreConfig, StoreForms};

use serde_json::json;
use yard::conductor::{Event, Outcome, ParkReason, Report, Step};
use yard::config::Questions;
use yard::ports::git::{Git, Worktree};
use yard::ports::job_runner::{Diagnosis, JobKind, JobOutput, JobState};
use yard::store::{ParkRouting, Store, TicketKind};
use yard::types::TicketId;

use super::world::*;

/// P3: a diagnosis ends through the tool. Its verdict is the form's, and
/// the build is sent its cause, reproduction and symptoms.
#[test]
fn a_diagnosis_ends_through_the_tool_and_the_build_reads_its_handoff() {
    let world = World::new("diagnose");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    let form = json!({
        "verdict": "confirmed",
        "symptoms": "A full widget drops its fourth item.",
        "cause": "push ignores the capacity check.",
        "file": "src/widget.rs",
        "line": 42,
        "reproduce": {"test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null},
        "traps": "the old test hid it",
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", form.to_string());
    // No `yard-diagnosis` block in its text: none is read.
    world.jobs.script_text(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::None,
        "Found it.\n",
    );
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let events = world.store.events(ticket).unwrap();
    let row = events
        .iter()
        .find(|row| row.name == "diagnose.done")
        .unwrap();
    let Event::Diagnosed { verdict, .. } = Event::from_row(row).unwrap() else {
        panic!("{row:?}");
    };
    assert_eq!(
        verdict,
        Some(Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_fourth_item".to_string()),
            command: None,
            local: true,
            ci_job: None,
            host: None,
            written: false,
            test_patch: None,
        })
    );
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    for part in [
        "Cause: `src/widget.rs:42`",
        "Reproduction, a test: `widget::drops_fourth_item`",
        "Symptoms: A full widget drops its fourth item.",
        "Cause: push ignores the capacity check.",
    ] {
        assert!(build.brief.contains(part), "{part}: {}", build.brief);
    }
    assert!(!build.brief.contains("Found it."), "{}", build.brief);
}

/// A confirmed diagnosis form that names `widget::drops_fourth_item`;
/// `written` says the job wrote that test.
fn confirmed_form(written: bool) -> String {
    let mut form = json!({
        "verdict": "confirmed",
        "symptoms": "A full widget drops its fourth item.",
        "cause": "push ignores the capacity check.",
        "file": "src/widget.rs",
        "line": 42,
        "reproduce": {"test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null},
    });
    if written {
        form["reproduce"]["written"] = json!(true);
    }
    form.to_string()
}

/// A diff that adds one test to `src/widget.rs`.
const ONE_TEST: &str = "diff --git a/src/widget.rs b/src/widget.rs
--- a/src/widget.rs
+++ b/src/widget.rs
@@ -50,0 +51,5 @@
+#[test]
+fn drops_fourth_item() {
+    let widget = Widget::full();
+    assert_eq!(widget.push(4), Err(Full));
+}
";

/// A bug ticket whose diagnosis ends with `form` and whose worktree then
/// holds `diff`; the build and the reviews end well after it.
fn diagnosed(name: &str, form: String, diff: &str) -> (World, TicketId, Report) {
    let world = World::new(name);
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(diff);
    world.ends_with(JobKind::Diagnose, ticket, "done", form);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let report = world.run(ticket);
    (world, ticket, report)
}

/// review-rounds.md section 2e: a diagnosis that wrote its test records the
/// worktree's diff as `test_patch`, its job's wip save follows it, and the
/// build brief quotes the patch with the line that says to keep it. A new
/// file shows in the diff the same way (`worktree_diff` in the live git).
#[test]
fn a_diagnosis_that_wrote_its_test_records_the_patch_and_saves_the_wip() {
    let (world, ticket, report) = diagnosed("written", confirmed_form(true), ONE_TEST);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["written"], true);
    assert_eq!(done[0]["test_patch"], ONE_TEST);
    let job = done[0]["job"].as_i64().unwrap();
    let saved = world.named(ticket, "wip.saved");
    assert!(
        saved.iter().any(|wip| wip["after_job"] == job),
        "no wip.saved after the diagnose job {job}: {saved:?}"
    );
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    for part in [
        "The diagnosis wrote this test and saw it fail. Keep it and make it pass; do not weaken it.",
        "+fn drops_fourth_item() {",
    ] {
        assert!(build.brief.contains(part), "{part}: {}", build.brief);
    }
}

/// Section 2e: a diagnosis that says it wrote a test and left an empty
/// diff, or one over 200 lines, fails: it parks `job_failed` with no
/// `diagnose.done` and no build.
#[test]
fn a_written_test_with_an_empty_or_long_diff_fails_the_diagnosis() {
    let long: String = (0..201).map(|n| format!("+line {n}\n")).collect();
    for (name, diff, said) in [
        (
            "written-empty",
            String::new(),
            "the worktree's diff is empty",
        ),
        (
            "written-long",
            long,
            "the worktree's diff is 201 lines, more than 200",
        ),
    ] {
        let (world, ticket, report) = diagnosed(name, confirmed_form(true), &diff);

        let Outcome::Park(park) = report.outcome else {
            panic!("{name}: expected a park: {report:?}");
        };
        assert_eq!(park.reason, ParkReason::JobFailed, "{name}");
        assert_eq!(park.step, Step::Diagnose, "{name}");
        assert!(park.seen.contains(said), "{name}: {}", park.seen);
        assert!(world.named(ticket, "diagnose.done").is_empty(), "{name}");
        let started = world.jobs.started();
        assert!(!started.iter().any(|s| s.kind == JobKind::Build), "{name}");
    }
}

/// Section 2e: the diagnose job's wip save must reach the wip ref. When the
/// save fails, the diagnosis fails with no `diagnose.done` and no build,
/// since a build on another host would start without the test.
#[test]
fn a_written_test_whose_wip_save_fails_fails_the_diagnosis() {
    let world = World::new("written-wip-fails");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(ONE_TEST);
    world.git.fail_next_wip_saves(100);
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert_eq!(park.step, Step::Diagnose);
    assert!(
        park.seen.contains("saving the worktree failed"),
        "{}",
        park.seen
    );
    assert!(world.named(ticket, "diagnose.done").is_empty());
    assert!(!world.named(ticket, "wip.failed").is_empty());
    let started = world.jobs.started();
    assert!(!started.iter().any(|s| s.kind == JobKind::Build));
}

/// Section 2e, the case the section calls common: the test is a new
/// untracked file. A real worktree holds it when the diagnose job ends; the
/// conductor records its diff as `test_patch`, and the wip ref on the remote
/// holds the file, so a worktree made on another host starts with it.
#[test]
fn a_written_test_in_a_new_untracked_file_is_recorded_and_saved() {
    let world = World::new("written-untracked");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    let (checkout, remote) = real_worktree(&world);
    let file = checkout.clone();
    world.jobs.on_start(JobKind::Diagnose, move |_| {
        std::fs::create_dir_all(file.join("tests")).unwrap();
        let test = "#[test]\nfn drops_fourth_item() {\n    assert!(false);\n}\n";
        std::fs::write(file.join("tests/drops.rs"), test).unwrap();
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    let patch = done[0]["test_patch"].as_str().expect("a test_patch");
    assert!(patch.contains("new file mode"), "{patch}");
    assert!(patch.contains("+++ b/tests/drops.rs"), "{patch}");
    assert!(patch.contains("+fn drops_fourth_item() {"), "{patch}");
    let job = done[0]["job"].as_i64().unwrap();
    let saved = world.named(ticket, "wip.saved");
    let after = saved
        .iter()
        .find(|wip| wip["after_job"] == job)
        .unwrap_or_else(|| panic!("no wip.saved after the diagnose job: {saved:?}"));
    let wip = after["commit"].as_str().unwrap();
    // Later jobs move the ref on; the commit the diagnose job saved is in
    // the remote because the save pushed it.
    let content = git_in(&remote, &["show", &format!("{wip}:tests/drops.rs")]);
    assert!(content.contains("fn drops_fourth_item()"), "{content}");
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        build.brief.contains("+fn drops_fourth_item() {"),
        "{}",
        build.brief
    );
}

/// Section 2e: a diff of exactly 200 lines is one test's.
#[test]
fn a_written_test_of_200_lines_is_recorded() {
    let diff: String = (0..200).map(|n| format!("+line {n}\n")).collect();
    let (world, ticket, report) = diagnosed("written-200", confirmed_form(true), &diff);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.named(ticket, "diagnose.done")[0]["test_patch"], diff);
}

/// Section 2e: a verdict without `written` reads no diff and records no
/// patch, whatever the worktree holds, and the build brief is as before.
#[test]
fn a_verdict_without_written_records_no_patch() {
    let (world, ticket, report) = diagnosed("not-written", confirmed_form(false), ONE_TEST);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let done = world.named(ticket, "diagnose.done");
    assert!(done[0].get("written").is_none(), "{:?}", done[0]);
    assert!(done[0].get("test_patch").is_none(), "{:?}", done[0]);
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    assert!(
        !build.brief.contains("The diagnosis wrote this test"),
        "{}",
        build.brief
    );
}

/// Section 2e: `yard job end` refuses a `written` test with a non-null
/// `command`, naming the field, and records no diagnosis.
#[test]
fn a_written_test_with_a_command_is_refused() {
    let world = World::new("written-command");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    let mut form: serde_json::Value = serde_json::from_str(&confirmed_form(true)).unwrap();
    form["reproduce"]["command"] = json!("cargo test widget");
    let form = form.to_string();
    let refused = Arc::new(std::sync::Mutex::new(None));
    let (open, seen) = (world.opener(), refused.clone());
    world.jobs.on_start(JobKind::Diagnose, move |key| {
        let error = open()
            .end_job_with_form(ticket, Some(key), key, "done", &form)
            .unwrap_err();
        *seen.lock().unwrap() = Some(error.to_string());
    });

    world.run(ticket);

    let refused = refused.lock().unwrap().clone().expect("the job ended");
    assert!(
        refused.contains("`reproduce.command`: must be null with `written`"),
        "{refused}"
    );
    assert!(world.named(ticket, "diagnose.done").is_empty());
}

/// P3: a diagnosis that found no cause ends `done` with what it ruled out,
/// and parks `cause_not_found` as before.
#[test]
fn a_diagnosis_that_found_no_cause_parks_cause_not_found() {
    let world = World::new("notfound");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    let form = json!({
        "verdict": "not_found",
        "symptoms": "A full widget drops its fourth item.",
        "ruled_out": ["the parser: widget::parses_full_list passes"],
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::CauseNotFound);
    assert!(park.seen.contains("the parser"), "{}", park.seen);

    // A ruling may send this diagnosis on to build. With no reproduction
    // test, that author must save its new failing test before the fix too.
    world
        .store
        .append_event(
            ticket,
            "unparked",
            &json!({
                "by": "surveyor", "ruling": "D-1-1"
            }),
        )
        .unwrap();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let report = world.run(ticket);
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert!(build.brief.contains("commit it alone"), "{}", build.brief);
}

/// A diagnosis that found the cause and made nothing fail.
fn unreproduced_form() -> String {
    json!({
        "verdict": "unreproduced",
        "symptoms": "A full widget drops its fourth item.",
        "cause": "push ignores the capacity check.",
        "file": "src/widget.rs",
        "line": 42,
        "explains": "The check's result is dropped, so a full widget overwrites.",
        "tried": ["four pushes in a row: all kept", "two threads: all kept"],
    })
    .to_string()
}

/// Sections 2a and 2e: a cause found and not reproduced goes to the build
/// with no park. The build is told so and names the test it saw fail, and
/// the PR says the bug was never reproduced.
#[test]
fn a_cause_not_reproduced_goes_to_the_build_and_the_pr_says_so() {
    let world = World::new("unreproduced");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Diagnose, ticket, "done", unreproduced_form());
    let refused = Arc::new(std::sync::Mutex::new(String::new()));
    let (open, seen) = (world.opener(), refused.clone());
    world.jobs.on_start(JobKind::Build, move |key| {
        let end = |form: &str| open().end_job_with_form(ticket, Some(key), key, "done", form);
        let form = done_form("- The fix.");
        *seen.lock().unwrap() = end(&form).unwrap_err().to_string();
        let mut form: serde_json::Value = serde_json::from_str(&form).unwrap();
        form["failing_test"] = json!("widget::drops_fourth_item");
        form["failure_line"] = json!("left: 3, right: 4");
        end(&form.to_string()).unwrap();
    });

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(world.named(ticket, "parked").is_empty());
    let refused = refused.lock().unwrap().clone();
    assert!(refused.contains("`failing_test`: required"), "{refused}");
    let started = world.jobs.started();
    let build = started.iter().find(|s| s.kind == JobKind::Build).unwrap();
    for part in [
        "This bug was never reproduced",
        "Cause: `src/widget.rs:42`: push ignores the capacity check.",
        "The check's result is dropped, so a full widget overwrites.",
        "- four pushes in a row: all kept\n- two threads: all kept",
        "commit it alone",
        "make no fix and end `blocked`",
    ] {
        assert!(build.brief.contains(part), "{part}: {}", build.brief);
    }
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    for part in [
        "### `verdict`\n\ncause found, not reproduced",
        "### `failing_test`\n\nwidget::drops_fourth_item",
    ] {
        assert!(review.brief.contains(part), "{part}: {}", review.brief);
    }
    let body = world.code_host.body(PR).unwrap();
    assert!(
        body.contains(
            "## Never reproduced\n\nThis bug was never reproduced. The cause was found by \
             reading `src/widget.rs:42`.\n\nThis test failed before the fix: \
             widget::drops_fourth_item\n\nIt failed with: left: 3, right: 4"
        ),
        "{body}"
    );
}

/// Section 2e: a build that can make no test fail ends `blocked`, and the
/// ticket parks for a role with no fix made.
#[test]
fn a_build_that_cannot_make_the_bug_fail_parks_with_no_fix() {
    let world = World::new("unreproduced-blocked");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.ends_with(JobKind::Diagnose, ticket, "done", unreproduced_form());
    let form = json!({
        "blocked": {"kind": "other", "details": "The new test passes before the fix."},
        "summary": "no test can be made to fail",
    });
    world.ends_with(JobKind::Build, ticket, "blocked", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("passes before the fix"), "{}", park.seen);
    assert!(world.named(ticket, "build.done").is_empty());
    let started = world.jobs.started();
    let authors = started
        .iter()
        .filter(|spec| matches!(spec.kind, JobKind::Build | JobKind::Fix));
    assert_eq!(authors.count(), 1);
}

/// P3: a question pass ends through the tool: its questions park
/// `questions` as before, and its `description` is read from the form.
#[test]
fn a_question_pass_ends_through_the_tool() {
    let world = World::new("questions");
    let ticket = world.ticket_of(TicketKind::Task);
    let form = json!({"questions": ["Refuse or drop a fifth item?"], "description": "problem"});
    world.ends_with(JobKind::Questions, ticket, "done", form.to_string());

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.reason, ParkReason::Questions);
    assert!(park.seen.contains("Refuse or drop"), "{}", park.seen);
    let asked = &world.named(ticket, "questions.done")[0];
    assert_eq!(asked["description"], "problem");
    assert!(asked.get("warning").is_none(), "{asked}");
}

/// t-1790: a `questions` park's text names no role; `for` says who takes it.
#[test]
fn a_questions_park_names_no_role_in_its_text() {
    let mut world = World::new("questions-park-text");
    let routing = ParkRouting {
        repo_roles: [(REPO.to_string(), "coordinator".to_string())].into(),
        ..ParkRouting::default()
    };
    world.store.set_routing(routing).unwrap();
    let ticket = world.ticket_of(TicketKind::Task);
    let form = json!({"questions": ["Refuse or drop a fifth item?"]});
    world.ends_with(JobKind::Questions, ticket, "done", form.to_string());

    world.run(ticket);

    let parked = &world.named(ticket, "parked")[0];
    assert_eq!(parked["for"], "coordinator", "{parked}");
    let seen = parked["seen"].as_str().unwrap();
    assert!(
        seen.starts_with("questions no doc answers: Refuse or drop a fifth item?"),
        "{seen}"
    );
    assert!(!seen.contains("surveyor"), "{seen}");
}

/// P3: a `question` parks with reason `question`, for the role `[questions]`
/// names for its kind: `design` to surveyor, `process` to flywheel, `tools`
/// to switchyard. With no `[questions]`, it parks for the ticket's repo's
/// role (parks.md section 2, D-1064-1), whatever its kind. The park's text
/// carries the question and what was checked.
#[test]
fn a_question_parks_for_the_role_its_kind_names() {
    let named = |role: &str| Some(role.to_string());
    let by_kind = Questions {
        design: named("surveyor"),
        process: named("flywheel"),
        tools: named("switchyard"),
    };
    for (kind, role) in [
        ("design", "surveyor"),
        ("process", "flywheel"),
        ("tools", "switchyard"),
    ] {
        for (questions, expected) in [
            (by_kind.clone(), role),
            (Questions::default(), "coordinator"),
        ] {
            let mut world = World::new(&format!("route-{kind}-{expected}"));
            let routing = ParkRouting {
                questions,
                repo_roles: [(REPO.to_string(), "coordinator".to_string())].into(),
                ..crate::team::team()
            };
            world.store.set_routing(routing).unwrap();
            let ticket = world.ticket();
            let form = json!({
                "question": "Refuse or evict? Refuse keeps the API.",
                "kind": kind,
                "checked": "docs/widgets.md, all of it",
                "summary": "whether to refuse or evict",
            });
            world.ends_with(JobKind::Build, ticket, "question", form.to_string());

            let report = world.run(ticket);

            let Outcome::Park(park) = report.outcome else {
                panic!("expected a park: {report:?}");
            };
            assert_eq!(park.reason, ParkReason::Question, "{kind}");
            assert_eq!(park.step, Step::Build, "{kind}");
            assert!(park.seen.contains("Refuse or evict?"), "{}", park.seen);
            assert!(park.seen.contains("docs/widgets.md"), "{}", park.seen);
            let parked = world.named(ticket, "parked");
            assert_eq!(parked[0]["reason"], "question", "{kind}");
            assert_eq!(parked[0]["for"], expected, "{kind} {expected}");
        }
    }
}

/// A build that asked a question while the runner read success is not
/// adopted as the finished build after the answer: the build runs again.
#[test]
fn an_answered_question_build_is_not_adopted_as_done() {
    let world = World::new("answer-not-adopted");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Asking.\n",
    );
    let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
    world.ends_with(JobKind::Build, ticket, "question", form.to_string());
    let Outcome::Park(_) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    let answered = Event::QuestionAnswered {
        by: "surveyor".to_string(),
        then: None,
    };
    let (name, payload) = answered.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();
    world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 2);
}

/// A check repair that asked a question while the runner read success is not
/// adopted as the finished repair after the answer: the repair runs again.
#[test]
fn an_answered_question_check_repair_is_not_adopted_as_done() {
    let world = World::new("answer-repair");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.jobs.script_text(
        JobKind::Build,
        JobState::Succeeded,
        JobOutput::None,
        "Built.\n",
    );
    let failed = JobOutput::Check {
        failed: vec!["widgets::holds_three".to_string()],
        failed_on_base: Vec::new(),
        exit: "exit 101".to_string(),
        running: Vec::new(),
        base_timed_out: false,
        token_lost: false,
        flaky: Vec::new(),
        test_report: None,
    };
    world.jobs.script(JobKind::Check, JobState::Failed, failed);
    // The build ends done, its repair asks, the repair again ends done.
    let question = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    world.ends_with(JobKind::Build, ticket, "question", question.to_string());
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A change."));
    let Outcome::Park(park) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(park.reason, ParkReason::Question, "{}", park.seen);
    let answered = Event::QuestionAnswered {
        by: "surveyor".to_string(),
        then: None,
    };
    let (name, payload) = answered.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    world
        .store
        .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
        .unwrap();

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.started(JobKind::Build), 3);
}

/// P3: an answer runs the node that asked again; one that names an earlier
/// node with `--then` runs that node first.
#[test]
fn an_answer_runs_the_node_again_or_the_one_then_names() {
    for then in [None, Some("questions")] {
        let world = World::new(&format!("answer-{}", then.unwrap_or("same")));
        let ticket = world.ticket();
        world.reviews_approve(ticket);
        let form = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs",
                      "summary": "refuse or evict"});
        world.ends_with(JobKind::Build, ticket, "question", form.to_string());
        let Outcome::Park(park) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(park.reason, ParkReason::Question);

        // What `yard answer` writes.
        let answered = Event::QuestionAnswered {
            by: "surveyor".to_string(),
            then: then.map(str::to_string),
        };
        let (name, payload) = answered.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
        world
            .store
            .append_event(ticket, "unparked", &json!({"by": "surveyor"}))
            .unwrap();
        if then.is_some() {
            world.no_questions(ticket);
        }
        world.ends_with(JobKind::Build, ticket, "done", done_form("- Refuses."));

        let report = world.run(ticket);

        assert_eq!(report.outcome, Outcome::Done, "{then:?}: {report:?}");
        assert_eq!(world.started(JobKind::Build), 2, "{then:?}");
        let questions = match then {
            Some(_) => 2,
            None => 1,
        };
        assert_eq!(world.started(JobKind::Questions), questions, "{then:?}");
    }
}

/// P3: `blocked` carries its kind and details and raises today's parks:
/// `environment` and `denied` park for switchyard with no retry, `other`
/// parks `job_failed`, each with its details.
#[test]
fn a_blocked_job_raises_todays_parks() {
    let cases = [
        (
            json!({"kind": "environment", "details": "cargo test killed: signal 9"}),
            ParkReason::Environment,
        ),
        (
            json!({"kind": "denied", "details": "a push", "command": "git push",
                   "cwd": "/w", "refused": "no pushes"}),
            ParkReason::Denied,
        ),
        (
            json!({"kind": "other", "details": "the ticket contradicts itself"}),
            ParkReason::JobFailed,
        ),
    ];
    for (n, (blocked, reason)) in cases.into_iter().enumerate() {
        let world = World::new(&format!("blocked-{n}"));
        let ticket = world.ticket();
        let details = blocked["details"].as_str().unwrap().to_string();
        let form = json!({"blocked": blocked, "summary": "the job could not go on"});
        world.ends_with(JobKind::Build, ticket, "blocked", form.to_string());

        let report = world.run(ticket);

        let Outcome::Park(park) = report.outcome else {
            panic!("expected a park: {report:?}");
        };
        assert_eq!(park.reason, reason);
        assert!(park.seen.contains(&details), "{}", park.seen);
        assert_eq!(world.started(JobKind::Build), 1);
    }
}

/// A bug-labelled task must tell its author to save a new failing test first,
/// so the repository's red-commit check does not park an otherwise fixed bug.
#[test]
fn a_bug_labelled_task_asks_for_a_separate_failing_test_commit() {
    let world = World::new("bug-label-red-commit");
    let ticket = world.ticket();
    world.store.label(ticket, "bug", false).unwrap();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let report = world.run(ticket);
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert!(build.brief.contains("commit it alone"), "{}", build.brief);
}

/// A not-found diagnosis leaves the author to write the test. A role may
/// send it to fix; only a branch still without its own commit can save it first.
#[test]
fn a_not_found_fix_is_asked_for_a_test_commit_only_on_an_empty_branch() {
    for own_commit in [false, true] {
        let world = World::new(&format!("not-found-fix-{own_commit}"));
        let ticket = world.ticket_of(TicketKind::Bug);
        world.no_questions(ticket);
        world.ends_with(
            JobKind::Diagnose,
            ticket,
            "done",
            json!({
                "verdict": "not_found",
                "symptoms": "A full widget drops its fourth item.",
                "ruled_out": ["the parser"],
            })
            .to_string(),
        );
        assert!(matches!(world.run(ticket).outcome, Outcome::Park(_)));
        if own_commit {
            world
                .git
                .set_head(yard::types::CommitSha("earlier-fix".into()));
        }
        // A role sends the undiagnosed bug to its author, without rewriting
        // any history. The branch state is what determines the request.
        world
            .store
            .append_event(
                ticket,
                "ticket.placed",
                &json!({
                    "node": "fix", "decision": "D-1-1", "by": "surveyor"
                }),
            )
            .unwrap();
        world
            .store
            .append_event(
                ticket,
                "unparked",
                &json!({
                    "by": "surveyor", "ruling": "D-1-1"
                }),
            )
            .unwrap();
        world.reviews_approve(ticket);
        let mut fix: serde_json::Value = serde_json::from_str(&done_form("- The fix.")).unwrap();
        fix["left_out"] = json!("Why no test: only a full disk shows it.");
        world.ends_with(JobKind::Fix, ticket, "done", fix.to_string());
        world.run(ticket);
        let body = world.code_host.body(PR).expect("fix opens a PR");
        assert!(
            body.contains("## Why no test\n\nonly a full disk shows it."),
            "{body}"
        );
        assert_eq!(body.matches("only a full disk").count(), 1, "{body}");
        let started = world.jobs.started();
        let fix = started
            .iter()
            .find(|spec| spec.kind == JobKind::Fix)
            .expect("the role sent the ticket to fix");
        assert_eq!(
            fix.brief.contains("commit it alone"),
            !own_commit,
            "{}",
            fix.brief
        );
        if !own_commit {
            assert!(
                fix.brief.contains("overrides the build or fix brief"),
                "{}",
                fix.brief
            );
            assert!(
                fix.brief.contains("existing test already reproduces"),
                "{}",
                fix.brief
            );
            assert!(fix.brief.contains("`Why no test:`"), "{}", fix.brief);
        }
    }
}

/// A task that only adds tests is not a bug fix and needs no red commit.
#[test]
fn a_test_only_task_is_not_asked_for_a_red_commit() {
    let world = World::new("test-only-no-red-commit");
    let ticket = world.ticket();
    world.store.label(ticket, "test-only", false).unwrap();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", done_form("- A test."));
    world.run(ticket);
    let started = world.jobs.started();
    let build = started
        .iter()
        .find(|spec| spec.kind == JobKind::Build)
        .unwrap();
    assert!(!build.brief.contains("commit it alone"), "{}", build.brief);
}

/// t-1532: the diagnosis's test is committed by itself before the build, so
/// a repo whose CI wants it failing without the fix finds it in the
/// branch's first commit.
#[test]
fn a_written_test_is_committed_alone_before_the_fix() {
    let (world, ticket, report) = diagnosed("test-first", confirmed_form(true), ONE_TEST);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let messages = world.git.commit_messages();
    assert_eq!(
        messages.first().map(String::as_str),
        Some(format!("Test for {ticket}: fails until the fix").as_str()),
        "{messages:?}"
    );
    assert_eq!(messages.len(), 2, "the test, then the fix: {messages:?}");
}

/// The build's brief for a bug whose diagnosis wrote no test, by what the
/// diagnosis reproduced it with (D-1532-1).
#[test]
fn a_build_is_asked_for_a_test_commit_only_when_no_test_shows_the_bug() {
    let brief = |name: &str, form: String, diff: &str| {
        let (world, _, report) = diagnosed(name, form, diff);
        assert_eq!(report.outcome, Outcome::Done, "{report:?}");
        world
            .jobs
            .started()
            .into_iter()
            .find(|spec| spec.kind == JobKind::Build)
            .unwrap()
            .brief
    };

    let patch = brief("ask-patch", confirmed_form(true), ONE_TEST);
    assert!(patch.contains("It is committed already"), "{patch}");
    assert!(!patch.contains("The diagnosis wrote no test"), "{patch}");

    let existing = brief("ask-existing", confirmed_form(false), "");
    assert!(existing.contains("this test already fails"), "{existing}");
    assert!(
        !existing.contains("The diagnosis wrote no test"),
        "{existing}"
    );

    let mut form: serde_json::Value = serde_json::from_str(&confirmed_form(false)).unwrap();
    form["reproduce"]["test"] = json!(null);
    form["reproduce"]["command"] = json!("widget push 4");
    let command = brief("ask-command", form.to_string(), "");
    assert!(
        command.contains("The diagnosis wrote no test. `widget push 4` shows the bug."),
        "{command}"
    );
    assert!(command.contains("commit it alone"), "{command}");
    assert!(command.contains("`Why no test:`"), "{command}");
    assert!(!command.contains("keep it as a test"), "{command}");
}

/// A test that no longer applies parks the ticket: no build starts without
/// it.
#[test]
fn a_test_that_does_not_apply_parks_before_the_build() {
    let world = World::new("test-conflict");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.git.set_worktree_diff(ONE_TEST);
    world
        .git
        .refuse_patch("error: patch failed: src/widget.rs:50");
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));

    let report = world.run(ticket);

    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park: {report:?}");
    };
    assert_eq!(park.step, Step::Build);
    assert_eq!(park.reason, ParkReason::JobFailed);
    assert!(park.seen.contains("src/widget.rs:50"), "{}", park.seen);
    assert!(
        world
            .jobs
            .started()
            .iter()
            .all(|spec| spec.kind != JobKind::Build),
        "a build started without the test"
    );
}

/// The test's commit is on the remote's wip ref, recorded as the newest
/// save, before the build starts: a build moved to another host starts from
/// it (parks.md section 3).
#[test]
fn a_test_commit_is_saved_to_the_remote_before_the_build_starts() {
    let world = World::new("test-saved");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    let (checkout, remote) = real_worktree(&world);
    world.jobs.on_start(JobKind::Diagnose, move |_| {
        std::fs::write(checkout.join("drops.rs"), "fn drops_fourth_item() {}\n").unwrap();
    });
    let seen = Arc::new(std::sync::Mutex::new(None));
    let (open, at_build) = (world.opener(), seen.clone());
    world.jobs.on_start(JobKind::Build, move |_| {
        let events = open().events(ticket).unwrap();
        let saved = events.into_iter().rev().find(|row| row.name == "wip.saved");
        let refs = git_in(
            &remote,
            &[
                "for-each-ref",
                "--format=%(objectname) %(subject)",
                "refs/yard/wip",
            ],
        );
        *at_build.lock().unwrap() = Some((saved.unwrap().payload, refs));
    });
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let (saved, refs) = seen.lock().unwrap().clone().expect("the build started");
    let commit = saved["commit"].as_str().unwrap();
    assert_eq!(
        refs.trim(),
        format!("{commit} Test for {ticket}: fails until the fix")
    );
    let diagnosed = &world.named(ticket, "diagnose.done")[0]["job"];
    assert_eq!(&saved["after_job"], diagnosed);
}

/// A save of the test's commit that fails is recorded and does not stop the
/// build: the diagnosis's record holds the patch.
#[test]
fn a_test_commit_whose_save_fails_is_recorded_and_the_build_runs() {
    let world = World::new("test-save-fails");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(ONE_TEST);
    world.git.fail_wip_save_after_patch();
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(world.named(ticket, "wip.failed").len(), 1);
    assert_eq!(world.started(JobKind::Build), 1);
}

/// A pass that died after the commit and before its save: the next pass
/// finds the commit there, and saves it before the build.
#[test]
fn a_test_commit_a_dead_pass_left_unsaved_is_saved_by_the_next() {
    let world = World::new("test-unsaved");
    let ticket = world.ticket_of(TicketKind::Bug);
    world.no_questions(ticket);
    world.reviews_approve(ticket);
    world.git.set_worktree_diff(ONE_TEST);
    world.git.die_after_next_patch();
    world.ends_with(JobKind::Diagnose, ticket, "done", confirmed_form(true));
    world.ends_with(JobKind::Build, ticket, "done", done_form("- The fix."));
    let died = world.try_run(ticket, &world.jobs).unwrap_err();
    assert!(died.contains("died after the commit"), "{died}");
    let worktree = Worktree {
        path: "unused".into(),
        branch: "unused".to_string(),
    };
    let test = world.git.current_head(&worktree).unwrap();
    assert!(!world.git.wip_saves().contains(&test));

    let report = world.run(ticket);

    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(world.git.wip_saves().contains(&test));
    let saved = world.named(ticket, "wip.saved");
    assert!(saved.iter().any(|wip| wip["commit"] == test.0), "{saved:?}");
}

/// D-1532-1: a build that says no test can show the bug has its reason in
/// the PR body under "Why no test", not under "Left out", and a later fix,
/// whose own form gives none, does not take it away.
#[test]
fn a_builds_reason_for_no_test_stays_in_the_pr_body_after_a_fix() {
    let mut build: serde_json::Value = serde_json::from_str(&done_form("- The build's.")).unwrap();
    build["left_out"] =
        json!("The old widget keeps its cap.\nWhy no test: only a full disk shows it.");
    let part = |body: &str, heading: &str| {
        let after = body.split_once(&format!("## {heading}\n"));
        let (_, after) = after.unwrap_or_else(|| panic!("no {heading}: {body}"));
        after.split("\n#").next().unwrap().trim().to_string()
    };

    let world = World::new("why-no-test");
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    world.ends_with(JobKind::Build, ticket, "done", build.to_string());
    world.run(ticket);
    let built = world.code_host.body(PR).unwrap();

    let world = World::new("why-no-test-fixed");
    let ticket = world.ticket();
    build_of_then_fix(&world, ticket, &build, || {});
    let fixed = world.code_host.body(PR).unwrap();

    assert!(built.contains("- The build's."), "{built}");
    assert!(fixed.contains("- The fix's."), "{fixed}");
    for body in [&built, &fixed] {
        assert!(
            part(body, "Why no test").contains("only a full disk shows it."),
            "{body}"
        );
        assert_eq!(body.matches("only a full disk").count(), 1, "{body}");
        assert!(!body.contains("Why no test:"), "{body}");
    }
    assert!(
        part(&built, "Left out").contains("The old widget keeps its cap."),
        "{built}"
    );
}

/// The reason for no test is part of `left_out`, so a configured build form
/// that does not mark that field for `pr` keeps it out of the PR body.
#[test]
fn a_reason_for_no_test_stays_out_of_a_pr_its_form_does_not_give_left_out() {
    let mut world = World::new("why-no-test-readers");
    let mut config = yard::conductor::settings::testing::config_leased(
        REPO,
        std::time::Duration::from_secs(600),
    );
    let form = toml::from_str(
        "[changed]\nreaders = [\"pr\"]\n[check]\nreaders = [\"pr\"]\n\
         [left_out]\nreaders = [\"author\"]\n[weakened]\nreaders = [\"pr\"]\n",
    )
    .unwrap();
    config.pipelines.forms.insert("mine".to_string(), form);
    let path = world.dir.join("yard.db");
    let mut store = Store::open(&path, world.clock.clone())
        .unwrap()
        .with_forms(&config);
    store.set_routing(crate::team::team()).unwrap();
    world.store = store;
    let ticket = world.ticket();
    world.reviews_approve(ticket);
    let mut build: serde_json::Value = serde_json::from_str(&done_form("- The build's.")).unwrap();
    build["left_out"] = json!("Why no test: internal-only explanation");
    let (open, clock) = (path.clone(), world.clock.clone());
    world.jobs.on_start(JobKind::Build, move |key| {
        let store = Store::open(&open, clock.clone())
            .unwrap()
            .with_forms(&config);
        let job = store.jobs(ticket).unwrap().last().unwrap().id;
        store.set_job_node(job, "form:mine").unwrap();
        store
            .end_job_with_form(ticket, Some(key), key, "done", &build.to_string())
            .unwrap();
    });

    world.run(ticket);

    let body = world.code_host.body(PR).unwrap();
    assert!(body.contains("- The build's."), "{body}");
    assert!(!body.contains("internal-only explanation"), "{body}");
}
