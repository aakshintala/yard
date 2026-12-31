//! Ticket detail and shared ticket wording behavior.

use super::*;

/// t-506: a finding not filed for not being on main shows in the verify's
/// step, so a reader of the ticket can see and check it.
#[test]
fn a_verify_step_shows_what_was_not_filed_for_not_being_on_main() {
    let verified = |warning: Option<&str>| Event::Verified {
        job: crate::types::JobId(5),
        commit: crate::types::CommitSha("c1".to_string()),
        open: Vec::new(),
        surveyor: Vec::new(),
        causes: Default::default(),
        reading: None,
        unquoted: Vec::new(),
        node: None,
        warning: warning.map(str::to_string),
        failed: Vec::new(),
        refused: Vec::new(),
        unsent: Vec::new(),
    };
    assert_eq!(step_text(&verified(None)).unwrap(), "Verified");
    assert_eq!(
        step_text(&verified(Some(
            "finding 3 not found on main as cited; no ticket filed\n\
             elsewhere:0 not found on main as cited; no ticket filed: src/gone.rs:3: leaks"
        )))
        .unwrap(),
        "Verified. finding 3 not found on main as cited; no ticket filed; \
         elsewhere:0 not found on main as cited; no ticket filed: src/gone.rs:3: leaks"
    );
}

/// t-3075: a cause no job made fail is not shown as a plain diagnosis.
#[test]
fn a_diagnosis_step_says_when_the_cause_was_not_reproduced() {
    let diagnosed = Event::Diagnosed {
        job: crate::types::JobId(5),
        report: "d.md".to_string(),
        verdict: Some(crate::ports::job_runner::Diagnosis::Unreproduced {
            cause: "push ignores the check".to_string(),
            file: "src/widget.rs".to_string(),
            line: 42,
            explains: "the result is dropped".to_string(),
            tried: vec!["four pushes: all kept".to_string()],
        }),
        host_refused: None,
        node: None,
    };
    assert_eq!(
        step_text(&diagnosed).unwrap(),
        "Diagnosed: cause found, not reproduced"
    );
}

/// t-697: the ticket's Activity shows an unpark's reason and a hand
/// push's sha, a saved commit not used, and a placement move.
#[test]
fn the_ticket_activity_shows_unpark_detail_unused_saves_and_moves() {
    let row = |name: &str, payload: Value| {
        let row = crate::store::EventRow {
            seq: 1,
            ticket: crate::types::TicketId(1),
            name: name.to_string(),
            payload,
            at: crate::types::Timestamp(0),
        };
        Event::from_row(&row).unwrap()
    };
    let unparked = row(
        "unparked",
        json!({"by": "flywheel", "why": "CI was down", "pushed": "0123456789abcdef"}),
    );
    assert_eq!(
        step_text(&unparked).unwrap(),
        "Unparked by flywheel, 0123456 pushed by hand: CI was down"
    );
    let notice = row(
        "notice.sent",
        json!({"to": "coordinator", "post": 3, "headline": "t-1 has had 3 conflicts",
               "body": "t-1 has had 3 conflicts\n\n1. main abc: a.rs, b.rs"}),
    );
    assert_eq!(
        step_text(&notice).unwrap(),
        "Notice to coordinator: t-1 has had 3 conflicts\n\n1. main abc: a.rs, b.rs"
    );
    let unused = row(
        "after_merge.save_unused",
        json!({"commit": "fedcba9876543210"}),
    );
    assert_eq!(
        step_text(&unused).unwrap(),
        "Saved work fedcba9 was not used"
    );
    let moved = row(
        "placement.moved",
        json!({"from": "a", "to": "b", "by": "yardd"}),
    );
    assert_eq!(step_text(&moved).unwrap(), "Moved from a to b");
}

/// t-639: a rewritten adoption names the new head and the commit it
/// abandoned; one that descends reads as before.
#[test]
fn a_rewritten_adoption_names_the_abandoned_commit() {
    let sha = |s: &str| crate::types::CommitSha(s.to_string());
    let adopted = |rewritten: bool| Event::HeadAdopted {
        from: sha("0123456789abcdef"),
        commit: sha("fedcba9876543210"),
        by: "flywheel".to_string(),
        note: "rebased on main".to_string(),
        rewritten,
        abandoned: rewritten.then(|| sha("0123456789abcdef")),
    };
    assert_eq!(
        step_text(&adopted(true)).unwrap(),
        "Adopted a rewritten branch at fedcba9; 0123456 abandoned"
    );
    assert_eq!(
        step_text(&adopted(false)).unwrap(),
        "Head pushed by hand adopted by flywheel"
    );
}

#[test]
fn a_title_s_group_is_its_words_before_the_number() {
    assert_eq!(
        title_group("Console 45: System: what is running"),
        Some("Console")
    );
    assert_eq!(
        title_group("Roles R20: the stand-up and the ledger"),
        Some("Roles")
    );
    assert_eq!(title_group("Two words 3: rest"), Some("Two words"));
    for title in [
        "Fix the flaky upload test",
        "Console: no number",
        "45: no words",
        "Console 45 without a colon",
        "Console v2x: not a number",
    ] {
        assert_eq!(title_group(title), None, "{title}");
    }
}

#[test]
fn blocked_started_ticket_is_not_ready_or_duplicated_in_waiting() {
    let (store, _) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "started", &[]).id;
    let blocker = crate::store::testing::ticket(&store, "blocker", &[]).id;
    store
        .append_event(id, "push.done", &json!({"head": "abc"}))
        .unwrap();
    store.block(id, blocker).unwrap();
    assert!(store.ready_list().unwrap().iter().any(|t| t.id == id));
    assert_eq!(
        state_of(&store, store.ticket(id).unwrap()).unwrap(),
        "blocked"
    );
    let rows = waiting(&store).unwrap();
    let rows: Vec<_> = rows
        .iter()
        .filter(|row| row["ticket"] == id.to_string())
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["kind"], "blocker");
}

#[test]
fn a_wait_on_the_owner_has_the_owner_decision_kind_as_its_kind() {
    let (store, _) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "Fix the socket path", &[]).id;
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
    store
        .move_park(
            id,
            OWNER,
            "flywheel",
            Some("only you can merge past it"),
            || Ok(()),
        )
        .unwrap();
    let waits = waiting(&store).unwrap();
    assert_eq!(waits.len(), 1, "{waits:?}");
    assert_eq!(waits[0]["kind"], json!(DecisionKind::Owner));
    assert_eq!(waits[0]["on"], OWNER);
}

#[test]
fn done_when_reads_the_list_under_its_heading() {
    let body = "Intro.\n\n## Done when\n\n- [ ] First thing\n- [x] Second\n* Third\n\n## Notes\n- not this\n";
    assert_eq!(done_when(body), ["First thing", "Second", "Third"]);
    assert!(done_when("Done when:\n- [ ] not a heading\n").is_empty());
    assert!(done_when("").is_empty());
}

#[test]
fn done_when_stops_at_the_end_of_its_list() {
    let body = "## Done when\n\n- [ ] a\n  wrapped\n\n- [ ] b\n\nAlso:\n\n- not this\n";
    assert_eq!(done_when(body), ["a", "b"]);
    assert!(done_when("## Done when\n## Notes\n- not this\n").is_empty());
    assert_eq!(done_when("## Done when\nAll of:\n- a\n"), ["a"]);
}

#[test]
fn a_section_is_the_text_under_its_heading() {
    let body =
        "Intro.\n\n## Problem\n\nIt breaks.\nOften.\n\n### Detail\nmore\n\n## After this\nFixed.\n";
    assert_eq!(
        section(body, "problem").as_deref(),
        Some("It breaks.\nOften.\n\n### Detail\nmore")
    );
    assert_eq!(section(body, "after this").as_deref(), Some("Fixed."));
    assert_eq!(section(body, "done when"), None);
    assert_eq!(section("## Problem\n", "problem").as_deref(), Some(""));
    assert_eq!(
        intro("Why.\n\n## Done when\n- a\n").as_deref(),
        Some("Why.")
    );
    assert_eq!(intro("## Done when\n- a\n"), None);
    assert_eq!(intro("Only prose.\n").as_deref(), Some("Only prose."));
}
