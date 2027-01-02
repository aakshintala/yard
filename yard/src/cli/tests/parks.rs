use super::*;

#[test]
fn the_cli_asks_the_client_url_when_the_config_sets_one() {
    let (url, api) = crate::worker::tests::fake_api("from the network API");
    let text =
        testing::full("yard.db").replacen("[client]\n", &format!("[client]\nurl = {url:?}\n"), 1);
    let config = Config::parse(&text, Path::new("/nonexistent")).unwrap();
    let request = Request {
        command: Command::Status(StatusArgs {
            role: None,
            doing: None,
            waiting: Vec::new(),
            note: None,
            by: None,
            history: false,
        }),
        stdin: String::new(),
        token: Some("yard_lane_x".to_string()),
    };
    // The socket does not exist: only the URL can answer.
    let output = send_to(Some(&config), &request, None).unwrap();
    assert_eq!(output.text, "from the network API");
    let sent = api.join().unwrap();
    assert!(sent.starts_with("POST /v1/command "), "{sent}");
    assert!(sent.contains("Bearer yard_lane_x"), "{sent}");
    assert!(
        !sent.contains("\"token\""),
        "the token went in the body: {sent}"
    );
}

#[test]
fn settle_refuses_a_closed_finding_or_another_tickets() {
    let world = World::new("settle-refused");
    world.new_ticket("a", &[]);
    world.new_ticket("b", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let mine = reviewed(&world, id, &["off by one".to_string(), "typo".to_string()]);
    let theirs = reviewed(&world, TicketId(2), &["leak".to_string()]);
    let settle = |ids: &[String]| {
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let args = [
            &["settle", "t-1", "--by", "flywheel"][..],
            &ids,
            &["--text", "Not a defect."],
        ];
        world.yard(&args.concat())
    };
    let id_text = |id: FindingId| id.0.to_string();

    settle(&[id_text(mine[0])]).unwrap();
    let before = store.events(id).unwrap().len();
    for stray in [mine[0], theirs[0]] {
        let error = settle(&[id_text(mine[1]), id_text(stray)]).unwrap_err();
        assert!(
            error.to_string().contains("is not an open finding"),
            "{error}"
        );
        assert_eq!(store.events(id).unwrap().len(), before);
        assert_eq!(store.open_findings(id).unwrap()[0].id, mine[1]);
        assert_eq!(store.decisions(id).unwrap().len(), 1);
    }
    assert_eq!(store.open_findings(TicketId(2)).unwrap().len(), 1);
}

/// Two verifies that leave the review's finding open park the ticket
/// `finding_stuck`, and `seen` carries the finding's first stored line
/// after its id.
#[test]
fn a_finding_two_verifies_leave_open_parks_with_its_first_line() {
    let world = World::new("finding-stuck");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("off by one\nin the loop".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..2 {
        let verify = JobOutput::Verify {
            quotes: quoted(&[FindingId(1)]),
            reading: None,
            open: vec![FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK);
    let report = &park.value["report"];
    assert_eq!(report["reason"], "finding_stuck");
    assert_eq!(report["step"], "verify");
    assert_eq!(
        report["seen"],
        "findings 2 verifies in a row left open:\n1 off by one"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().payload["seen"], report["seen"]);
}

/// A ticket marked `fixes_main` on a red main, in milestone `v1`, whose
/// review gives `findings`, with those at the places in `blocks_main`
/// marked as leaving main red.
pub(super) fn red_main_fix(name: &str, findings: &[(&str, Cause)], blocks_main: &[usize]) -> World {
    let world = World::new(name);
    world.new_ticket(
        "Fix main",
        &["--by", "surveyor", "--fixes-main", "--why", "x fails"],
    );
    world.store.set_milestone(TicketId(1), Some("v1")).unwrap();
    world.code_host.set_main_red("main-1", &["ci"]);
    let review = JobOutput::Review {
        findings: findings
            .iter()
            .map(|(text, cause)| (text.to_string(), *cause))
            .collect(),
        blocks_main: blocks_main.to_vec(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
}

/// order.md, Amendment 2026-12-12: a `fixes_main` ticket on a red main
/// gets one review round. A finding not marked `blocks_main`, a
/// `spec_gap` one included, is deferred to a follow-up ticket in the
/// parent's milestone that links it; no fix runs, and the ticket merges.
/// The review's brief names main's failing check.
#[test]
fn a_red_mains_fix_stops_after_one_round_and_files_the_rest() {
    let world = red_main_fix(
        "red-main-defer",
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("which unit is the timeout in", Cause::SpecGap),
        ],
        &[],
    );
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert!(fix_briefs(&world).is_empty());
    let reviews: Vec<String> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .map(|spec| spec.brief)
        .collect();
    assert!(reviews[0].contains("## Main is red"), "{}", reviews[0]);
    assert!(reviews[0].contains("`ci`"), "{}", reviews[0]);
    assert!(reviews[0].contains("blocks_main"), "{}", reviews[0]);

    let findings = world.store.findings(TicketId(1)).unwrap();
    assert_eq!(findings.len(), 2);
    let record = world.store.events(TicketId(1)).unwrap();
    for finding in &findings {
        assert_eq!(finding.state, crate::store::FindingState::Deferred);
        let follow_up = finding.follow_up.unwrap();
        let deferred = record
            .iter()
            .find(|e| e.name == "finding.deferred" && e.payload["finding"] == finding.id.0)
            .unwrap();
        assert_eq!(deferred.payload["ticket"], follow_up.to_string());
        let filed = world.store.ticket(follow_up).unwrap();
        assert_eq!(filed.milestone.as_deref(), Some("v1"));
        assert!(
            filed.body.contains(&format!("finding {}", finding.id)),
            "{}",
            filed.body
        );
        assert!(filed.body.contains("t-1"), "{}", filed.body);
    }
    assert!(record.iter().any(|e| e.name == "merge.done"));
}

/// A review whose brief did not ask about red main never assessed
/// `blocks_main`: if main turns red before its findings are settled,
/// they still get their fix round, not a deferral.
#[test]
fn main_turning_red_after_an_ordinary_review_does_not_defer_its_findings() {
    let world = red_main_fix(
        "red-main-unasked",
        &[(
            "src/a.rs:3: main's test is still wrong",
            Cause::Implementation,
        )],
        &[],
    );
    world
        .code_host
        .set_base(crate::ports::github::BaseCi::Green);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let first = drive(&world);
    assert_eq!(first.code, EXIT_PARK, "{}", first.text);
    let reviews = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .count();
    assert_eq!(reviews, 1);
    let findings = world.store.findings(TicketId(1)).unwrap();
    assert!(findings[0].unasked);

    world.code_host.set_main_red("main-1", &["ci"]);
    let unpark = ["unpark", "t-1", "--by", "surveyor", "--why", "go on"];
    world.yard(&unpark).unwrap();
    drive(&world);
    let findings = world.store.findings(TicketId(1)).unwrap();
    assert_ne!(findings[0].state, crate::store::FindingState::Deferred);
    assert_eq!(findings[0].follow_up, None);
}

/// A finding marked `blocks_main` still gets a fix round, and is the only
/// one sent to it; the others are deferred. The verify after the fix
/// splits its findings the same way: a new finding it adds without
/// `blocks_main` is deferred.
#[test]
fn a_finding_that_leaves_main_red_gets_a_fix_round() {
    let world = red_main_fix(
        "red-main-blocks",
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[1],
    );
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: vec!["src/b.rs:10: the fix leaks a handle".to_string()],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes: Vec<JobSpec> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let sent: Vec<FindingId> = fixes[0].findings.iter().map(|f| f.id).collect();
    assert_eq!(sent, [FindingId(2)]);
    let findings = world.store.findings(TicketId(1)).unwrap();
    let states: Vec<_> = findings.iter().map(|f| (f.id.0, f.state)).collect();
    use crate::store::FindingState::{Closed, Deferred};
    assert_eq!(states, [(1, Deferred), (2, Closed), (3, Deferred)]);
    assert!(findings[1].blocks_main);
}

/// With main green, or the mark cleared, a `fixes_main` ticket's
/// findings go to the normal fix rounds.
#[test]
fn with_main_green_or_the_mark_cleared_the_normal_rounds_apply() {
    for case in ["green", "cleared"] {
        let world = red_main_fix(
            &format!("red-main-{case}"),
            &[("src/a.rs:3: an unrelated name", Cause::Implementation)],
            &[],
        );
        match case {
            "green" => world
                .code_host
                .set_base(crate::ports::github::BaseCi::Green),
            _ => {
                let clear = ["ticket", "fixes-main", "t-1", "--by", "surveyor", "--clear"];
                world.yard(&clear).unwrap();
            }
        }
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        // Cleared on a red main, the ticket waits at its merge as any.
        let done = drive(&world);
        if case == "green" {
            assert_eq!(done.code, EXIT_DONE, "{case}: {}", done.text);
        }
        assert_eq!(fix_briefs(&world).len(), 1, "{case}: {}", done.text);
        let findings = world.store.findings(TicketId(1)).unwrap();
        assert_eq!(
            findings[0].state,
            crate::store::FindingState::Closed,
            "{case}"
        );
        assert_eq!(findings[0].follow_up, None, "{case}");
    }
}

/// A ruling on a `surveyor` park takes the held finding out of the hold
/// and buys one fix round, whose brief names the park and the ruling
/// (D-239-4).
#[test]
fn a_ruling_on_a_surveyor_park_runs_a_fix_with_the_ruling() {
    let world = parked_on_surveyor("surveyor-ruling");
    assert_eq!(fix_briefs(&world).len(), 1);
    let unpark = ["unpark", "t-1", "--by", "surveyor", "--ruling", NOTE];
    world.yard(&unpark).unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    let unparked = &record.last().unwrap().payload;
    assert_eq!(unparked["ruling"], "D-1-1");
    assert_eq!(unparked["findings"], json!([1]));

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let briefs = fix_briefs(&world);
    assert_eq!(briefs.len(), 2);
    let brief = &briefs[1];
    assert!(brief.contains("parked `surveyor`"), "{brief}");
    assert!(
        brief.contains(&format!("released with ruling D-1-1: {NOTE}")),
        "{brief}"
    );
    let mut sent = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix);
    let sent: Vec<FindingId> = sent
        .next_back()
        .unwrap()
        .findings
        .iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(sent, [FindingId(1)]);
    assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
}

/// `yard settle` on a `surveyor` park still closes the held finding with
/// no fix: it stays the path for a finding that is wrong.
#[test]
fn settling_a_finding_held_for_surveyor_closes_it_with_no_fix() {
    let world = parked_on_surveyor("surveyor-settle");
    let settle = [
        "settle",
        "t-1",
        "--by",
        "surveyor",
        "1",
        "--text",
        "Not a defect.",
    ];
    world.yard(&settle).unwrap();
    assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!(fix_briefs(&world).len(), 1);
}

/// Settling the one open finding of a ticket parked `round_limit` appends
/// `unparked` by the settler, so the dispatcher runs it again, and the
/// next pass merges.
#[test]
fn settling_the_last_open_finding_lifts_a_round_limit_park() {
    let (world, open) = parked_on_round_limit("settle-lifts", &["off by one"]);
    let settle = [
        "settle",
        "t-1",
        &open[0].to_string(),
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; t-1 may run again"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let tail: Vec<(&str, &Value)> = record[record.len() - 2..]
        .iter()
        .map(|event| (event.name.as_str(), &event.payload))
        .collect();
    assert_eq!(tail[0].0, "findings.settled");
    assert_eq!(tail[1], ("unparked", &json!({ "by": "flywheel" })));
    assert_eq!(crate::dispatcher::stopped(&record), None);

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let record = world.store.events(TicketId(1)).unwrap();
    assert!(record.iter().any(|event| event.name == "merge.done"));
}

/// A settle on a ticket stopped by `spend.stopped` keeps the stop the
/// last record and says so.
#[test]
fn settling_on_a_spend_stop_leaves_the_spend_stop() {
    let (world, open) = parked_on_round_limit("settle-spend", &["off by one"]);
    world
        .store
        .append_event(TicketId(1), "spend.stopped", &json!({}))
        .unwrap();
    let settle = [
        "settle",
        "t-1",
        &open[0].to_string(),
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; t-1 stays stopped by spend.stopped"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names[names.len() - 2..],
        ["findings.settled", "spend.stopped"]
    );
    assert!(!names.contains(&"unparked"));
    assert_eq!(crate::dispatcher::stopped(&record), Some("spend.stopped"));
}

/// An unpark of a `round_limit` park acknowledges the round first, by the
/// unparking actor, owner included: the next pass runs round 6 instead of
/// parking `round_limit` again.
#[test]
fn unparking_a_round_limit_park_acknowledges_the_round() {
    // The note's decision is the `unparked` ruling.
    let cases: [(&[&str], Value); 2] = [
        (
            &["unpark", "t-1", "--by", "owner"],
            json!({ "by": "owner" }),
        ),
        (
            &[
                "unpark",
                "t-1",
                "--by",
                "flywheel",
                "--note",
                "Fix the loop bound.",
            ],
            json!({ "by": "flywheel", "ruling": "D-1-1" }),
        ),
    ];
    for (n, (unpark, unparked)) in cases.into_iter().enumerate() {
        let (world, _) = parked_on_round_limit(&format!("unpark-acks-{n}"), &["off by one"]);
        world.yard(unpark).unwrap();
        let by = unpark[3];
        let record = world.store.events(TicketId(1)).unwrap();
        let tail: Vec<(&str, &Value)> = record[record.len() - 2..]
            .iter()
            .map(|event| (event.name.as_str(), &event.payload))
            .collect();
        assert_eq!(
            tail,
            [
                ("rounds.acknowledged", &json!({ "by": by })),
                ("unparked", &unparked),
            ]
        );

        let next = world
            .yard(&["run", "t-1", "--host", "lane-host", "--holder", "lane-a"])
            .unwrap();
        assert_ne!(next.code, EXIT_PARK, "{by}: {}", next.text);
        let record = world.store.events(TicketId(1)).unwrap();
        let parks = record.iter().filter(|e| e.name == "parked").count();
        assert_eq!(parks, 1, "{by}");
    }
}

/// A tier change after a `round_limit` park leaves the ticket stopped, so
/// the unpark still releases that park and acknowledges the round: the
/// next pass does not park `round_limit` again.
#[test]
fn a_tier_change_after_a_round_limit_park_does_not_hide_it_from_the_unpark() {
    let unparks: [&[&str]; 2] = [
        &["unpark", "t-1", "--by", "flywheel", "--why", "go on"],
        &[
            "unpark",
            "t-1",
            "--by",
            "flywheel",
            "--note",
            "Fix the bound.",
        ],
    ];
    for (n, unpark) in unparks.into_iter().enumerate() {
        let (world, _) = parked_on_round_limit(&format!("tier-then-unpark-{n}"), &["off by one"]);
        world
            .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
            .unwrap();
        world.yard(unpark).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record[record.len() - 3..]
            .iter()
            .map(|event| event.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["tier.set", "rounds.acknowledged", "unparked"],
            "{n}"
        );

        let next = world
            .yard(&["run", "t-1", "--host", "lane-host", "--holder", "lane-a"])
            .unwrap();
        assert_ne!(next.code, EXIT_PARK, "{n}: {}", next.text);
    }
}

/// An unpark of any other park appends `unparked` alone.
#[test]
fn unparking_another_park_acknowledges_nothing() {
    let world = parked_on_failed("unpark-no-ack", JobKind::Build);
    world
        .yard(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"])
        .unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    assert!(!record.iter().any(|e| e.name == "rounds.acknowledged"));
    assert_eq!(record.last().unwrap().name, "unparked");
}

/// Settling one of two open findings leaves the `round_limit` park the
/// last record: the ticket stays parked.
#[test]
fn settling_one_of_two_open_findings_leaves_the_park() {
    let (world, open) = parked_on_round_limit("settle-keeps", &["off by one", "typo"]);
    let settle = [
        "settle",
        "t-1",
        &open[0].to_string(),
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; \
             t-1 stays parked round_limit: an open finding is left"
    );

    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["findings.settled", "parked"]);
    assert_eq!(record.last().unwrap().payload["reason"], "round_limit");
    assert_eq!(crate::dispatcher::stopped(&record), Some("parked"));
    let left = world.store.open_findings(TicketId(1)).unwrap();
    assert_eq!(
        left.iter().map(|f| f.id).collect::<Vec<_>>(),
        [FindingId(open[1])]
    );
}

/// Settling one of two stuck findings leaves the `finding_stuck` park
/// the last record, and the output says a stuck finding holds it.
#[test]
fn settling_one_of_two_stuck_findings_leaves_a_finding_stuck_park() {
    let world = World::new("settle-stuck-keeps");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            ("off by one".to_string(), Cause::Implementation),
            ("typo".to_string(), Cause::Implementation),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..2 {
        let verify = JobOutput::Verify {
            quotes: quoted(&[FindingId(1), FindingId(2)]),
            reading: None,
            open: vec![FindingId(1), FindingId(2)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "finding_stuck");
    let settle = [
        "settle",
        "t-1",
        "1",
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; \
             t-1 stays parked finding_stuck: a stuck finding is left"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["findings.settled", "parked"]);
    assert_eq!(record.last().unwrap().payload["reason"], "finding_stuck");
    assert!(!names.contains(&"unparked"));
}

/// A `tier.set` after the park leaves the ticket parked, so a settle of
/// its last stuck finding still lifts the park.
#[test]
fn settling_after_a_tier_change_lifts_a_finding_stuck_park() {
    let world = World::new("settle-after-tier");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("off by one".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..2 {
        let verify = JobOutput::Verify {
            quotes: quoted(&[FindingId(1)]),
            reading: None,
            open: vec![FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "finding_stuck");
    world
        .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
        .unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().name, "tier.set");
    assert_eq!(crate::dispatcher::stopped(&record), Some("parked"));
    let settle = [
        "settle",
        "t-1",
        "1",
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; t-1 may run again"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().name, "unparked");
    assert_eq!(crate::dispatcher::stopped(&record), None);
}

/// Settling the one stuck finding lifts a `finding_stuck` park though
/// another finding is open: the next pass sends that one to a fix.
#[test]
fn settling_the_last_stuck_finding_lifts_a_finding_stuck_park() {
    let world = World::new("settle-stuck");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("off by one".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // Both verifies keep 1 open and the second adds 2, so only 1 is
    // stuck. The third closes what is left.
    let verifies = [
        (vec![FindingId(1)], Vec::new()),
        (vec![FindingId(1)], vec!["typo".to_string()]),
        (Vec::new(), Vec::new()),
    ];
    for (open, new) in verifies {
        let verify = JobOutput::Verify {
            quotes: quoted(&open),
            reading: None,
            open,
            blocks_main: Vec::new(),
            new,
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "finding_stuck");
    let settle = [
        "settle",
        "t-1",
        "1",
        "--by",
        "flywheel",
        "--text",
        "Not a defect.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; t-1 may run again"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["findings.settled", "unparked"]);
    assert_eq!(crate::dispatcher::stopped(&record), None);

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let mut fixes = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix);
    let last = fixes.next_back().unwrap();
    assert_eq!(
        last.findings.iter().map(|f| f.id).collect::<Vec<_>>(),
        [FindingId(2)]
    );
}

/// An unpark of a `round_limit` park with a note runs one fix with the
/// note in its brief, and `unparked` names the note's decision.
#[test]
fn a_noted_unpark_of_a_round_limit_park_runs_one_fix_with_the_note() {
    let (world, _) = parked_on_round_limit("noted-round", &["off by one"]);
    let fixes = || {
        let started = world.jobs.started().into_iter();
        started
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect::<Vec<_>>()
    };
    assert_eq!(fixes().len(), 5);

    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    world.yard(&unpark).unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().payload["ruling"], "D-1-1");
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes = fixes();
    assert_eq!(fixes.len(), 6);
    let brief = &fixes[5].brief;
    assert!(brief.contains(&format!("- D-1-1: {NOTE}")), "{brief}");
}

/// review-rounds.md section 2a: a confirmed cause goes to build, and the
/// build brief quotes its file, line and reproduction and asks that the
/// reproduction pass.
#[test]
fn a_confirmed_cause_builds_with_its_reproduction_in_the_brief() {
    let world = World::new("cause-confirmed");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
        file: "src/widget.rs".to_string(),
        line: 42,
        test: Some("widget::drops_fourth_item".to_string()),
        command: None,
        local: true,
        ci_job: None,
        host: None,
        written: false,
        test_patch: None,
    };
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::Diagnosis(confirmed),
    );
    drive(&world);
    let record = world.store.events(TicketId(1)).unwrap();
    let done = record.iter().find(|e| e.name == "diagnose.done").unwrap();
    assert_eq!(done.payload["verdict"], "confirmed");
    assert_eq!(done.payload["line"], 42);
    let builds: Vec<JobSpec> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 1);
    let brief = &builds[0].brief;
    assert!(brief.contains("Cause: `src/widget.rs:42`"), "{brief}");
    assert!(
        brief.contains("Reproduction, a test: `widget::drops_fourth_item`"),
        "{brief}"
    );
    assert!(
        brief.contains("The reproduction above must pass when you are done; keep it as a test."),
        "{brief}"
    );
}

/// review-rounds.md section 2c: a `no_ci_job` park is the repo's role's; a
/// ruling alone, `--ci-job` without a ruling, or both moves at once is
/// refused, writing nothing. `--ci-job` with a ruling records the job
/// on `unparked`, and the build runs.
#[test]
fn a_no_ci_job_park_takes_exactly_one_of_a_ci_job_and_a_waiver() {
    let world = parked_on_no_ci_job("no-ci-job");
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().payload["for"], "flywheel");
    // A ruling alone and a CI job with no ruling reach the command and
    // are refused there; both moves at once clap refuses.
    let refused: [&[&str]; 3] = [
        &["--ruling", "fine"],
        &["--ci-job", "check-macos"],
        &[
            "--ruling",
            "fine",
            "--waive-proof",
            "--ci-job",
            "check-macos",
        ],
    ];
    for flags in refused {
        let base = [
            "yard",
            "--config",
            "unused.toml",
            "unpark",
            "t-1",
            "--by",
            "surveyor",
        ];
        let parsed = Cli::try_parse_from(base.iter().chain(flags));
        if let Ok(cli) = parsed {
            let env = Env {
                store: &world.store,
                config: &world.config,
                code_host: &world.code_host,
                jobs: &world.jobs,
                git: &world.git,
            };
            let error = execute(&cli.command, &env, &mut "".as_bytes()).unwrap_err();
            assert!(error.to_string().contains("--ci-job"), "{error}");
        }
        assert_eq!(
            world.store.events(TicketId(1)).unwrap(),
            record,
            "{flags:?}"
        );
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
    }
    world
        .yard(&[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            "add it",
            "--ci-job",
            "check-macos",
        ])
        .unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    let unparked = record.last().unwrap();
    assert_eq!(unparked.name, "unparked");
    assert_eq!(unparked.payload["ci_job"], "check-macos");
    assert!(unparked.payload.get("waive_proof").is_none());
    drive(&world);
    let builds = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .count();
    assert_eq!(builds, 1);
}

/// `--waive-proof` with a ruling releases a `no_ci_job` park, and
/// `unparked` says so; on any other park both moves are refused.
#[test]
fn a_waiver_answers_only_a_no_ci_job_park() {
    let world = parked_on_no_ci_job("waive-proof");
    world
        .yard(&[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            "linux-only users",
            "--waive-proof",
        ])
        .unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().payload["waive_proof"], true);
    assert!(record.last().unwrap().payload.get("ci_job").is_none());

    let world = World::new("proof-on-another-park");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    drive(&world);
    let record = world.store.events(TicketId(1)).unwrap();
    for flag in [&["--waive-proof"][..], &["--ci-job", "check-macos"]] {
        let args: Vec<&str> = ["unpark", "t-1", "--by", "surveyor", "--ruling", "x"]
            .iter()
            .chain(flag)
            .copied()
            .collect();
        let error = world.yard(&args).unwrap_err();
        assert!(error.to_string().contains("no_ci_job"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap(), record);
    }
}

/// A CI job's name is letters, digits, `.`, `_`, ` ` and `-`, at most
/// 100 bytes: clap refuses another, and so does the check a socket
/// request runs, which skips clap.
#[test]
fn a_ci_job_name_with_a_semicolon_is_refused() {
    let args = |name: &str| {
        [
            "yard",
            "--config",
            "unused.toml",
            "unpark",
            "t-1",
            "--ruling",
            "x",
            "--ci-job",
        ]
        .into_iter()
        .chain([name])
        .map(str::to_string)
        .collect::<Vec<_>>()
    };
    assert!(Cli::try_parse_from(args("check;rm -rf")).is_err());
    assert!(Cli::try_parse_from(args(&"a".repeat(101))).is_err());
    let cli = Cli::try_parse_from(args("check-macos 14.x_arm")).unwrap();
    check_unpark_flags(&cli.command).unwrap();
    let Command::Unpark(UnparkArgs {
        ticket, by, ruling, ..
    }) = cli.command
    else {
        panic!("an unpark");
    };
    let sent = Command::Unpark(UnparkArgs {
        ticket,
        by,
        ruling,
        ruling_file: None,
        doc: None,
        body: None,
        not_a_gap: false,
        ci_job: Some("check;rm".to_string()),
        waive_proof: false,
        recheck: false,
        overrides: false,
        decision: None,
        ran: false,
        ran_as: None,
        model: None,
        why: None,
    });
    let error = check_unpark_flags(&sent).unwrap_err();
    assert!(error.to_string().contains("CI job name"), "{error}");
}

/// review-rounds.md section 2b: a cause not found parks at `diagnose`
/// for surveyor; a bare unpark is refused, and a ruling sends the ticket
/// to build.
#[test]
fn a_cause_not_found_parks_until_a_ruling_sends_it_to_build() {
    let world = World::new("cause-not-found");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "cause_not_found");
    assert_eq!(park.value["report"]["step"], "diagnose");
    assert_eq!(
        park.value["report"]["seen"],
        "no cause found; ruled out: the parser"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().payload["for"], "flywheel");
    let error = world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--why", "go on"])
        .unwrap_err();
    assert!(error.to_string().contains("--ruling"), "{error}");
    let ruling = "src/widget.rs:42: the loop stops one short; reproduce with widget::drops";
    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--ruling", ruling])
        .unwrap();
    drive(&world);
    let builds: Vec<JobSpec> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 1);
    assert!(builds[0].brief.contains(ruling), "{}", builds[0].brief);
}

/// `yard diagnose again` runs the diagnosis once more on the `deep`
/// list: a second cause not found parks again, and a second `diagnose
/// again` is refused, writing nothing.
#[test]
fn a_diagnosis_runs_again_once_on_the_deep_list() {
    let mut world = World::new("diagnose-again");
    let mut large = world.config.models.diagnose.get(Tier::Normal)[0].clone();
    large.model = "model-a-large".to_string();
    let normal = world.config.models.diagnose.get(Tier::Normal).to_vec();
    world.config.models.diagnose = crate::config::Step(crate::config::Tiers {
        small: normal.clone(),
        normal,
        deep: vec![large],
    });
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the cache"),
    );
    assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");

    let again = world
        .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
        .unwrap();
    assert_eq!(again.code, 0, "{}", again.text);
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["diagnose.again", "unparked"]);
    assert_eq!(record[record.len() - 2].payload["by"], "surveyor");

    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "cause_not_found");
    assert_eq!(
        park.value["report"]["seen"],
        "no cause found; ruled out: the cache"
    );
    let tiers: Vec<Tier> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Diagnose)
        .map(|spec| spec.tier)
        .collect();
    assert_eq!(tiers, [Tier::Normal, Tier::Deep]);

    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = world
        .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
        .unwrap_err();
    assert!(error.to_string().contains("already ran again"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
}

/// t-1180, D-1180-1: a capture ticket is filed by a role, so it is refused
/// without a summary, naming the flag, and with one over 140 bytes.
#[test]
fn a_capture_needs_a_summary() {
    let world = World::new("capture-summary");
    let base = [
        "ticket",
        "capture",
        "t-1",
        "--title",
        "Log it",
        "--body-file",
        "-",
        "--by",
        "surveyor",
    ];
    let args = ["yard", "--config", "unused.toml"].iter().chain(&base);
    let error = Cli::try_parse_from(args).unwrap_err().to_string();
    assert!(error.contains("--summary"), "{error}");
    let long = "x".repeat(141);
    let mut with = base.to_vec();
    with.extend(["--summary", &long]);
    assert!(matches!(
        world.yard_with_stdin(&with, "Log it."),
        Err(CliError::Usage(_))
    ));
}

/// move.md section 4a: a capture is refused, writing nothing, unless
/// the ticket is parked `cause_not_found`, and refused for a blank body.
#[test]
fn a_capture_is_refused_unless_parked_cause_not_found_or_with_a_blank_body() {
    let world = World::new("capture-refused");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    let error = capture(&world, "Log it.").unwrap_err().to_string();
    assert!(error.contains("not parked `cause_not_found`"), "{error}");
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
    let before = world.store.events(TicketId(1)).unwrap().len();
    assert!(matches!(capture(&world, " \n "), Err(CliError::Usage(_))));
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert!(world.store.ticket(TicketId(2)).is_err());
    assert!(world.store.holds(TicketId(1)).unwrap().is_empty());
    // A capture ends the park: a second is refused.
    capture(&world, "Log it.").unwrap();
    let error = capture(&world, "Log it.").unwrap_err().to_string();
    assert!(error.contains("not parked `cause_not_found`"), "{error}");
    assert!(world.store.ticket(TicketId(3)).is_err());
}

/// move.md section 4a, one issue throughout: a diagnosis finds no
/// cause; a capture ticket is filed, its PR refers to the issue and its
/// merge closes none; a sighting ends the parent's hold; the second
/// diagnosis, on the first list with the capture and what was ruled out
/// in its brief, confirms a cause; the fix merges and closes the issue.
#[test]
fn a_flake_is_captured_seen_again_diagnosed_and_fixed() {
    use crate::types::PrNumber;

    let world = World::new("capture-flow");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");

    let filed = capture(&world, "Log the widget's state on a drop.").unwrap();
    assert!(
        filed.text.contains("sighting hold cannot end by itself"),
        "{}",
        filed.text
    );
    assert!(
        filed
            .text
            .contains("example/widgets has no sighting_logins"),
        "{}",
        filed.text
    );
    assert_eq!(filed.value["id"], "t-2", "{}", filed.text);
    let child = world.store.ticket(TicketId(2)).unwrap();
    assert!(child.internal);
    assert_eq!(child.kind, TicketKind::Task);
    assert_eq!(child.tier, Tier::Normal);
    assert_eq!(child.repo, "example/widgets");
    assert_eq!(
        child.summary.as_deref(),
        Some("Logs the widget's state so the next drop can be diagnosed")
    );
    assert!(!child.visible);
    for part in ["Log the widget's state", "t-1", "Refs #1", "- the parser"] {
        assert!(child.body.contains(part), "{part}: {}", child.body);
    }
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["capture.filed", "unparked"]);
    assert_eq!(
        record[record.len() - 2].payload,
        json!({"capture": "t-2", "by": "surveyor"})
    );
    assert_eq!(world.store.holds(TicketId(1)).unwrap(), [Hold::Sighting]);

    let merged = drive_ticket(&world, TicketId(2));
    assert_eq!(merged.code, EXIT_DONE, "{}", merged.text);
    let body = world.code_host.body(PrNumber(1)).unwrap();
    assert!(body.starts_with("Refs #1"), "{body}");
    assert!(!body.contains("Closes"), "{body}");
    assert!(world.code_host.closing_references(PrNumber(1)).is_empty());
    assert!(world.code_host.closed_issues().is_empty());

    // The sighting ends the hold; the diagnosis runs again.
    world
        .store
        .clear_hold(TicketId(1), Some(&Hold::Sighting))
        .unwrap();
    let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
        file: "src/widget.rs".to_string(),
        line: 42,
        test: Some("widget::drops_fourth_item".to_string()),
        command: None,
        local: true,
        ci_job: None,
        host: None,
        written: false,
        test_patch: None,
    };
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::Diagnosis(confirmed),
    );
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let diagnoses: Vec<JobSpec> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Diagnose)
        .collect();
    assert_eq!(diagnoses.len(), 2);
    assert_eq!(diagnoses[1].tier, Tier::Normal);
    let brief = &diagnoses[1].brief;
    assert!(brief.contains("## Earlier diagnoses"), "{brief}");
    assert!(brief.contains("- the parser"), "{brief}");
    assert!(brief.contains("- t-2 (PR #1)"), "{brief}");
    assert!(!diagnoses[0].brief.contains("Earlier diagnoses"));
    let fix = world.code_host.body(PrNumber(2)).unwrap();
    assert!(fix.starts_with("Closes #1"), "{fix}");
    assert_eq!(
        world.code_host.closing_references(PrNumber(2)),
        [IssueNumber(1)]
    );
}

/// D-155-1: with one `diagnose` list for every tier, `yard diagnose
/// again` would run the same models: it is refused, writing nothing, and
/// names the ways on.
#[test]
fn diagnose_again_is_refused_when_no_deep_list_is_configured() {
    let world = World::new("diagnose-again-flat");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = world
        .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("no deep diagnose list is configured"),
        "{error}"
    );
    assert!(error.contains("[models.diagnose]"), "{error}");
    assert!(error.contains("--ruling"), "{error}");
    assert!(error.contains("ticket close"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
}

/// A tier change after a `cause_not_found` park leaves it open, so
/// `yard diagnose again` still runs: the check is on the latest stop no
/// release followed, not on the last record.
#[test]
fn diagnose_again_runs_after_a_tier_change_on_the_park() {
    let mut world = World::new("diagnose-again-tier");
    world.config.models.diagnose = diagnose_lists(&world, "model-a", "model-a-large");
    world
        .jobs
        .use_model(JobKind::Diagnose, "model-a", "family-a");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
    world
        .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
        .unwrap();
    let again = world
        .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
        .unwrap();
    assert_eq!(again.code, 0, "{}", again.text);
}

/// `yard diagnose again` runs only when `deep` is a different list from the
/// one the first job walked, whatever the lists are when the role asks. The
/// same model at a higher effort is not a bigger model (D-155-1).
#[test]
fn diagnose_again_runs_only_on_another_list_than_the_first_job_used() {
    type List<'a> = &'a [(&'a str, Option<&'a str>)];
    let a: List = &[("model-a", None)];
    let b: List = &[("model-b", None)];
    let two: List = &[("model-small", None), ("model-large", None)];
    let low: List = &[("model-a", Some("low"))];
    let high: List = &[("model-a", Some("high"))];
    // name, (normal, deep) at the first job, the same when asked, runs
    let cases = [
        ("config", None, a, Some((b, b)), true),
        ("config-rev", None, a, Some((b, a)), false),
        ("shared-two", Some((two, two)), two, None, false),
        ("shorter", Some((two, &two[..1])), two, None, true),
        ("effort", Some((low, high)), low, None, false),
    ];
    for (name, before, first, after, runs) in cases {
        let mut world = World::new(&format!("diagnose-again-{name}"));
        if let Some((normal, deep)) = before {
            world.config.models.diagnose = diagnose_step(&world, normal, deep);
        }
        first_diagnosis_on(&mut world, first);
        if let Some((normal, deep)) = after {
            world.config.models.diagnose = diagnose_step(&world, normal, deep);
        }
        match diagnose_again(&world) {
            Ok(out) if runs => assert_eq!(out.code, 0, "{name}: {}", out.text),
            Err(_) if !runs => {}
            got => panic!("{name}: {:?}", got.map(|out| (out.code, out.text))),
        }
    }
}

/// A review's `spec_gap` finding parks the ticket at `fix` before any
/// fix job, for the filer (surveyor when the filer is no role), with an
/// alert to it. A bare unpark, both forms of the ruling at once, or a
/// `--doc` outside the repo is refused, writing nothing. A ruling records
/// the decision with its document, names the finding on `unparked`, and
/// the fix brief's Amendments hold it.
#[test]
fn a_spec_gap_park_is_released_only_by_a_ruling_that_reaches_the_fix_brief() {
    let world = World::new("spec-gap");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "which unit is the timeout in\nseconds or ms".to_string(),
            Cause::SpecGap,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK);
    assert_eq!(park.value["report"]["reason"], "spec_gap");
    assert_eq!(park.value["report"]["step"], "fix");
    assert_eq!(
        park.value["report"]["seen"],
        "spec gap for flywheel: [1] which unit is the timeout in"
    );
    let fixes = || {
        let started = world.jobs.started().into_iter();
        started
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect::<Vec<_>>()
    };
    assert!(fixes().is_empty());
    let alerts: Vec<_> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == PostKind::Alert && post.sender == "yardd")
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(alerts[0].addressee, "flywheel");
    assert_eq!(alerts[0].ticket, Some(TicketId(1)));
    assert!(
        alerts[0].body.contains("[1] which unit"),
        "{}",
        alerts[0].body
    );

    let before = world.store.events(TicketId(1)).unwrap().len();
    // Both forms at once is refused as the command is read.
    let both = [
        "yard",
        "--config",
        "unused.toml",
        "unpark",
        "t-1",
        "--ruling",
        NOTE,
    ];
    let both = both.iter().chain(&["--note", NOTE]);
    assert!(Cli::try_parse_from(both).is_err());
    let refused: [&[&str]; 3] = [
        &["unpark", "t-1", "--by", "surveyor", "--why", "go on"],
        &[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            NOTE,
            "--doc",
            "/etc/x.md",
        ],
        &[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            NOTE,
            "--doc",
            "docs/../x.md",
        ],
    ];
    for unpark in refused {
        assert!(world.yard(unpark).is_err(), "{unpark:?}");
    }
    let error = world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--why", "go on"])
        .unwrap_err();
    assert!(error.to_string().contains("--ruling"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

    let unpark = [
        "unpark",
        "t-1",
        "--by",
        "surveyor",
        "--note",
        NOTE,
        "--doc",
        "docs/units.md",
    ];
    world.yard(&unpark).unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    let unparked = &record.last().unwrap().payload;
    assert_eq!(unparked["ruling"], "D-1-1");
    assert_eq!(unparked["findings"], json!([1]));
    let decision = &world.store.decisions(TicketId(1)).unwrap()[0];
    assert_eq!(decision.kind, crate::store::DecisionKind::Role);
    assert_eq!(decision.text, NOTE);
    assert_eq!(decision.doc.as_deref(), Some("docs/units.md"));

    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes = fixes();
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(
        brief.contains(&format!("- D-1-1: {NOTE} (docs/units.md)")),
        "{brief}"
    );
}

/// A verify that gives a finding the cause `environment` parks the
/// ticket at `fix` for the repo's role before any second fix, with the
/// finding and what yard knows of the verify. A bare unpark runs the
/// verify again, and no fix job is sent the finding.
#[test]
fn an_environment_finding_parks_for_the_repos_role_and_its_unpark_runs_the_verify_again() {
    let world = World::new("environment-finding");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "the widget test fails\nmore".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let verify = |open: Vec<FindingId>, causes: Vec<(FindingId, Cause)>, reading| {
        let failed = causes
            .iter()
            .filter(|(_, cause)| *cause == Cause::Environment)
            .map(|(id, _)| (*id, FAILED.to_string()))
            .collect();
        JobOutput::Verify {
            quotes: quoted(&open),
            reading,
            open,
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes,
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed,
        }
    };
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![FindingId(1)],
            vec![(FindingId(1), Cause::Environment)],
            Some("memory: 1 GB available".to_string()),
        ),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "environment");
    assert_eq!(park.value["report"]["step"], "fix");
    let seen = park.value["report"]["seen"].as_str().unwrap();
    assert!(
        seen.starts_with(&format!(
            "environment for flywheel: [1] the widget test fails\n  failed: {FAILED}\n"
        )),
        "{seen}"
    );
    // The notice names the command that failed (t-819).
    let notice = world.store.open_park(TicketId(1)).unwrap().unwrap();
    assert!(notice.body.contains(FAILED), "{}", notice.body);
    for part in [
        "\nhost: ",
        "\njob: ",
        "\nmodel: ",
        "\nhead: ",
        "\nworktree: ",
        "\nlog: ",
        "\nhost reading: memory: 1 GB available",
    ] {
        assert!(seen.contains(part), "{part} in {seen}");
    }
    let started = |kind| {
        world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == kind)
            .count()
    };
    assert_eq!((started(JobKind::Fix), started(JobKind::Verify)), (1, 1));

    world
        .yard(&["unpark", "t-1", "--by", "switchyard", "--why", "go on"])
        .unwrap();
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(Vec::new(), Vec::new(), None),
    );
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!((started(JobKind::Fix), started(JobKind::Verify)), (1, 2));
}

/// The command and last error line a verify gives for its cause
/// `environment` (t-819).
const FAILED: &str = "`cargo test widget`: signal: 9, SIGKILL: kill";

/// A verify that gives a finding the cause `environment` with no failed
/// command, from an old brief or a form bypassed, does not park: the
/// finding keeps its earlier cause, needs no quote, and goes straight to a
/// fix job, and that verify does not count it toward `finding_stuck`
/// (t-819, D-819-1).
#[test]
fn an_environment_cause_with_no_command_keeps_the_cause_and_sends_a_fix() {
    let world = World::new("environment-no-command");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("the widget test is missing".to_string(), Cause::TestGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let verify = |open: Vec<FindingId>, causes| JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open,
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes,
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    for _ in 0..2 {
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(vec![FindingId(1)], vec![(FindingId(1), Cause::Environment)]),
        );
    }
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(Vec::new(), Vec::new()),
    );
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let started = |kind| {
        world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == kind)
            .count()
    };
    // Two refused verifies, each followed by a fix, then a verify that
    // closes it: no park, and no re-verify for the missing quote.
    assert_eq!((started(JobKind::Fix), started(JobKind::Verify)), (3, 3));
    let record = world.store.events(TicketId(1)).unwrap();
    assert!(
        record.iter().all(|event| event.name != "parked"),
        "{record:?}"
    );
    let verified: Vec<_> = record
        .iter()
        .filter(|event| event.name == "verify.done")
        .collect();
    assert_eq!(verified[0].payload["refused"], json!([1]));
    assert!(verified[0].payload.get("causes").is_none(), "{verified:?}");
    let finding = &world.store.findings(TicketId(1)).unwrap()[0];
    assert_eq!(finding.cause, Cause::TestGap);
}

/// The same for a failed entry that names the finding but not both the
/// command and its last error line: it is no evidence either (t-819).
#[test]
fn an_environment_cause_with_a_failed_entry_missing_a_part_is_no_evidence() {
    for (at, entry) in [
        "",
        "`cargo test`:",
        "`cargo test`:  ",
        "cargo test: killed",
        "``: killed",
    ]
    .into_iter()
    .enumerate()
    {
        let world = World::new(&format!("environment-bad-command-{at}"));
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("the widget test is missing".to_string(), Cause::TestGap)],
            notes: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let verify = |open: Vec<FindingId>, causes, failed| JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open,
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes,
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed,
        };
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(
                vec![FindingId(1)],
                vec![(FindingId(1), Cause::Environment)],
                vec![(FindingId(1), entry.to_string())],
            ),
        );
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(Vec::new(), Vec::new(), Vec::new()),
        );
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{entry:?}: {}", done.text);
        let record = world.store.events(TicketId(1)).unwrap();
        assert!(
            record.iter().all(|event| event.name != "parked"),
            "{entry:?}: {record:?}"
        );
        let finding = &world.store.findings(TicketId(1)).unwrap()[0];
        assert_eq!(finding.cause, Cause::TestGap, "{entry:?}");
    }
}

/// A ruling on an `environment` park answers the host's repair, not a
/// spec gap the same verify left open: the verify that runs after it
/// decides whether the gap stands, and a gap that does parks for its
/// taker instead of starting a fix.
#[test]
fn a_ruling_on_an_environment_park_does_not_answer_a_spec_gap() {
    let world = World::new("environment-ruling");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            ("the widget test fails".to_string(), Cause::Implementation),
            ("the unit is unsettled".to_string(), Cause::Implementation),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let verify = |open: Vec<FindingId>, causes: Vec<(FindingId, Cause)>| {
        let failed = causes
            .iter()
            .filter(|(_, cause)| *cause == Cause::Environment)
            .map(|(id, _)| (*id, FAILED.to_string()))
            .collect();
        JobOutput::Verify {
            quotes: quoted(&open),
            reading: None,
            open,
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes,
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed,
        }
    };
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![FindingId(1), FindingId(2)],
            vec![
                (FindingId(1), Cause::Environment),
                (FindingId(2), Cause::SpecGap),
            ],
        ),
    );
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "environment");

    world
        .yard(&[
            "unpark",
            "t-1",
            "--by",
            "switchyard",
            "--ruling",
            "The host is repaired.",
        ])
        .unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    // An empty list is left out of the payload.
    let named = &record.last().unwrap().payload["findings"];
    assert!(named.as_array().is_none_or(Vec::is_empty), "{named}");

    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(vec![FindingId(2)], Vec::new()),
    );
    let again = drive(&world);
    assert_eq!(again.code, EXIT_PARK, "{}", again.text);
    assert_eq!(again.value["report"]["reason"], "spec_gap");
}

/// `yard unpark --ruling <text> --body <file>` replaces the ticket's
/// body in the ruling's transaction, keeping the old one in
/// `ticket.body_changed`, and the next review brief is built from the
/// new body. `--body` without a ruling is refused, writing nothing.
#[test]
fn a_ruling_with_a_body_replaces_the_body_every_later_brief_is_built_from() {
    let world = World::new("ruling-body");
    let old = "## Done when\n- [ ] the widget holds three items\n";
    let new = "## Done when\n- [ ] the widget holds four items\n";
    world
        .yard_with_stdin(
            &[
                "ticket",
                "new",
                "--repo",
                "example/widgets",
                "--summary",
                "S",
                "--title",
                "Work",
                "--as-is",
                "--body-file",
                "-",
            ],
            old,
        )
        .unwrap();
    // The first review fails and parks; the ruling changes the ticket.
    world
        .jobs
        .script(JobKind::Review, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    let reviews = || {
        let started = world.jobs.started().into_iter();
        started
            .filter(|spec| spec.kind == JobKind::Review)
            .collect::<Vec<_>>()
    };
    assert!(reviews()[0].brief.contains("three items"));

    let path = world.dir.join("body.md");
    std::fs::write(&path, new).unwrap();
    let path = path.to_str().unwrap();
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--body", path])
        .unwrap_err();
    assert!(
        error.to_string().contains("--body needs --ruling"),
        "{error}"
    );
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert_eq!(world.store.ticket(TicketId(1)).unwrap().body, old);

    let unpark = [
        "unpark", "t-1", "--by", "surveyor", "--ruling", NOTE, "--body", path,
    ];
    world.yard(&unpark).unwrap();
    let ticket = world.store.ticket(TicketId(1)).unwrap();
    assert_eq!(ticket.body, new);
    let record = world.store.events(TicketId(1)).unwrap();
    let changed = &record[record.len() - 2];
    assert_eq!(changed.name, "ticket.body_changed");
    assert_eq!(changed.payload["old"], old);
    assert_eq!(changed.payload["ruling"], "D-1-1");
    assert_eq!(changed.payload["by"], "surveyor");
    assert_eq!(record.last().unwrap().payload["ruling"], "D-1-1");
    // The old text stays readable at its revision.
    let (_, kept) = world
        .store
        .ticket_text_at(TicketId(1), ticket.revision - 1)
        .unwrap()
        .unwrap();
    assert_eq!(kept, old);

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let reviews = reviews();
    let brief = &reviews.last().unwrap().brief;
    assert!(
        brief.contains("- [ ] the widget holds four items"),
        "{brief}"
    );
    assert!(!brief.contains("three items"), "{brief}");
    assert!(brief.contains(&format!("- D-1-1: {NOTE}")), "{brief}");
}

/// `--direct unpark` reads the ticket's repo's base branch, as `run` and
/// `adopt` do, not the default `main`.
#[test]
fn a_direct_unpark_selects_the_tickets_repo() {
    let world = World::new("unpark-repo");
    world.new_ticket("Work", &[]);
    let repo = |args: &[&str]| {
        let base = ["yard", "--config", "unused.toml"];
        let cli = Cli::try_parse_from(base.iter().chain(args)).unwrap();
        live_repo(&cli.command, &world.store).unwrap()
    };
    let ruling = ["unpark", "t-1", "--ruling", NOTE, "--doc", "docs/units.md"];
    assert_eq!(repo(&ruling).as_deref(), Some("example/widgets"));
    assert_eq!(repo(&["events", "t-1"]), None);
}

/// `--not-a-gap` names a document on the base branch: the finding takes
/// cause `implementation`, `unparked` says so, the one miss is against
/// the review, and the next fix is sent the finding as `implementation`.
/// A document only on the lane's branch, or no `--doc`, is refused,
/// writing nothing.
#[test]
fn a_not_a_gap_ruling_needs_a_document_on_the_base_branch() {
    let world = World::new("not-a-gap");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("which unit?".to_string(), Cause::SpecGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "spec_gap");
    let misses = || -> Vec<(i64, String)> {
        let misses = world.store.spec_gap_misses(TicketId(1)).unwrap();
        misses
            .into_iter()
            .map(|miss| (miss.finding.0, miss.against))
            .collect()
    };
    let before = world.store.events(TicketId(1)).unwrap().len();

    let no_doc = [
        "yard",
        "--config",
        "unused.toml",
        "unpark",
        "t-1",
        "--ruling",
        NOTE,
    ];
    let no_doc = no_doc.iter().chain(&["--not-a-gap"]);
    assert!(Cli::try_parse_from(no_doc).is_err());
    world.git.set_not_on_main(&["docs/new.md"]);
    let branch_only = [
        "unpark",
        "t-1",
        "--by",
        "surveyor",
        "--ruling",
        NOTE,
        "--doc",
        "docs/new.md",
        "--not-a-gap",
    ];
    let error = world.yard(&branch_only).unwrap_err();
    assert!(error.to_string().contains("base branch"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
    assert!(misses().is_empty());

    let unpark = [
        "unpark",
        "t-1",
        "--by",
        "surveyor",
        "--ruling",
        NOTE,
        "--doc",
        "docs/units.md",
        "--not-a-gap",
    ];
    world.yard(&unpark).unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    let unparked = &record.last().unwrap().payload;
    assert_eq!(unparked["ruling"], "D-1-1");
    assert_eq!(unparked["findings"], json!([1]));
    assert_eq!(unparked["not_a_gap"], true);
    assert_eq!(unparked["causes"], json!({"1": "implementation"}));
    assert_eq!(misses(), [(1, "review".to_string())]);

    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 1);
    let sent: Vec<_> = fixes[0]
        .findings
        .iter()
        .map(|finding| (finding.id.0, finding.cause))
        .collect();
    assert_eq!(sent, [(1, Cause::Implementation)]);
    assert!(
        fixes[0]
            .brief
            .contains(&format!("- D-1-1: {NOTE} (docs/units.md)")),
        "{}",
        fixes[0].brief
    );
}

/// The filer settling the last unanswered `spec_gap` finding as disputed
/// lifts the park: no gap remains, so a bare unpark is not needed.
#[test]
fn settling_the_last_spec_gap_finding_lifts_the_spec_gap_park() {
    let world = World::new("settle-spec-gap");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("which unit?".to_string(), Cause::SpecGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "spec_gap");
    let settle = [
        "settle",
        "t-1",
        "1",
        "--by",
        "surveyor",
        "--text",
        "The ticket says seconds.",
    ];
    let output = world.yard(&settle).unwrap();
    assert_eq!(
        output.text,
        "D-1-1 recorded; findings settled on t-1; t-1 may run again"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    assert_eq!(record.last().unwrap().name, "unparked");
    assert_eq!(crate::dispatcher::stopped(&record), None);
}

/// t-89's record: a ticket parked `round_limit` at round 6 with a
/// finding open, then a bare unpark and no `yard ack`. The unpark is the
/// acknowledgement, so rounds 6 to 9 run and the ticket finishes
/// without parking `round_limit` again.
#[test]
fn a_bare_unpark_of_a_round_limit_park_runs_every_later_round() {
    let (world, _) = parked_on_round_limit("unpark-past-6", &["off by one"]);
    world
        .yard(&["unpark", "t-1", "--by", "coordinator"])
        .unwrap();
    for _ in 0..3 {
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: vec!["off by one".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let clean = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, clean);

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let fixes = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .count();
    assert_eq!(fixes, 9);
    let record = world.store.events(TicketId(1)).unwrap();
    let parks = record.iter().filter(|e| e.name == "parked").count();
    assert_eq!(parks, 1);
    let acks = record
        .iter()
        .filter(|e| e.name == "rounds.acknowledged")
        .count();
    assert_eq!(acks, 1);
}

/// A bare unpark names a settled decision recorded after the park as
/// its ruling, though the clock has not moved since the park; an
/// unratified team decision, or one recorded before the park, it does not.
#[test]
fn a_bare_unpark_names_a_settled_decision_recorded_since_the_park() {
    use crate::store::DecisionKind;

    let world = parked_on_failed("unpark-since", JobKind::Build);
    let (store, id) = (&world.store, TicketId(1));
    let decide = |kind, sentence| {
        let role = Some("flywheel");
        store
            .record_decision(id, kind, sentence, None, role, None)
            .unwrap()
    };
    let unpark = || {
        world
            .yard(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"])
            .unwrap();
        let record = store.events(id).unwrap();
        assert_eq!(record.last().unwrap().name, "unparked");
        // A bare unpark's plain reason is its `ruling` too; only a name counts.
        let ruling = record.last().unwrap().payload.get("ruling").cloned();
        ruling.filter(|r| r.as_str().is_some_and(|r| r.starts_with("D-")))
    };
    decide(DecisionKind::Team, "Maybe build it from the parser down.");
    assert_eq!(unpark(), None);

    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    assert_eq!(drive(&world).value["report"]["reason"], "job_failed");
    decide(DecisionKind::Role, "Build it from the parser down.");
    assert_eq!(unpark(), Some(serde_json::json!("D-1-2")));

    // The build fails again and parks after the decision: a bare
    // unpark of that park names none.
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    assert_eq!(drive(&world).value["report"]["reason"], "job_failed");
    assert_eq!(unpark(), None);
}

/// `yard answer` takes an answer only while the ticket's last record is
/// the questions park, so an answer never lands before the park and is
/// parked over.
#[test]
fn answer_needs_the_questions_park_last() {
    use crate::conductor::{ParkReport, Step};
    use crate::types::JobId;

    let world = World::new("answer-park");
    assert!(matches!(
        world.yard(&["answer", "t-9", "--by", "surveyor", "--text", "A fade."]),
        Err(CliError::Store(StoreError::NoTicket(TicketId(9))))
    ));
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let (name, payload) = Event::QuestionsAsked {
        job: JobId(1),
        questions: vec!["Fade or cut?".to_string()],
        description: Default::default(),
        warning: None,
        node: None,
    }
    .to_row()
    .unwrap();
    store.append_event(id, &name, &payload).unwrap();
    let answer = || world.yard(&["answer", "t-1", "--by", "surveyor", "--text", "A fade."]);

    let error = answer().unwrap_err();
    assert!(
        error.to_string().contains("no unanswered questions"),
        "{error}"
    );
    assert_eq!(store.events(id).unwrap().len(), 1);
    assert!(store.decisions(id).unwrap().is_empty());

    let park = Event::Parked(ParkReport {
        step: Step::Questions,
        reason: ParkReason::Questions,
        seen: "questions no doc answers: Fade or cut?".to_string(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
    answer().unwrap();
    assert_eq!(world.value(&["events", "t-1"])[3]["name"], "unparked");
}

/// `docs/design/pipeline.md`, P3: a job's `question` park takes an
/// answer, which records `question.answered` (not `questions.answered`)
/// and unparks. `--then` names an earlier job node of the ticket's
/// pipeline; one that comes after the node that asked, or one the
/// pipeline does not have, is refused and nothing is written.
#[test]
fn answer_then_sends_a_question_back_only_to_an_earlier_node() {
    use crate::conductor::{ParkReport, Step};
    use crate::ports::job_runner::JobKind;

    let world = World::new("answer-then");
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    let asked = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
    store
        .insert_handoff(job.id, id, "build", "question", &asked)
        .unwrap();
    let park = Event::Parked(ParkReport {
        step: Step::Build,
        reason: ParkReason::Question,
        seen: "the build job asks (design): Refuse or evict?".to_string(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
    let before = store.events(id).unwrap().len();
    let answer = |then: &str| {
        world.yard(&[
            "answer", "t-1", "--by", "surveyor", "--text", "Refuse.", "--then", then,
        ])
    };

    for (then, says) in [
        ("fix", "comes after build"),
        ("format", "pipeline default has no node format"),
        ("check", "not a job node"),
    ] {
        let error = answer(then).unwrap_err().to_string();
        assert!(error.contains(says), "{then}: {error}");
        assert_eq!(store.events(id).unwrap().len(), before, "{then}");
        assert!(store.decisions(id).unwrap().is_empty(), "{then}");
    }

    answer("questions").unwrap();
    let events = store.events(id).unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[before..], ["question.answered", "unparked"]);
    assert_eq!(
        events[before].payload,
        json!({"by": "surveyor", "then": "questions"})
    );
    assert_eq!(store.decisions(id).unwrap().len(), 1);
}

/// t-1073: `yard answer --owner-said` on a job's `question` park names the
/// job's question as the one asked even when a record that is not an
/// annotation or a release comes after the park.
#[test]
fn owner_said_answer_names_the_job_question_after_a_later_record() {
    use crate::conductor::{ParkReport, Step};
    use crate::ports::job_runner::JobKind;

    let world = World::new("answer-owner-said-later");
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    let asked = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
    store
        .insert_handoff(job.id, id, "build", "question", &asked)
        .unwrap();
    let park = Event::Parked(ParkReport {
        step: Step::Build,
        reason: ParkReason::Question,
        seen: "the build job asks (design): Refuse or evict?".to_string(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
    store
        .append_event(id, "tier.set", &json!({"tier": "high"}))
        .unwrap();
    world
        .yard(&[
            "answer",
            "t-1",
            "--by",
            "surveyor",
            "--owner-said",
            "Refuse.",
        ])
        .unwrap();
    let said = store.session_answers("surveyor").unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].record.asked.as_deref(), Some("Refuse or evict?"));
}

/// `--then` is for a job's question: the question pass's park refuses it.
#[test]
fn answer_then_is_refused_on_the_question_pass_park() {
    use crate::conductor::{ParkReport, Step};

    let world = World::new("answer-then-pass");
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let park = Event::Parked(ParkReport {
        step: Step::Questions,
        reason: ParkReason::Questions,
        seen: "questions no doc answers".to_string(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
    let error = world
        .yard(&[
            "answer", "t-1", "--by", "surveyor", "--text", "A fade.", "--then", "build",
        ])
        .unwrap_err()
        .to_string();
    assert!(error.contains("only a job's `question` park"), "{error}");
}

/// A park moved to another taker is still the ticket's last park: the
/// new taker answers its questions.
#[test]
fn answer_works_after_the_park_moved() {
    use crate::conductor::{ParkReport, Step};

    let world = World::new("answer-moved");
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let park = Event::Parked(ParkReport {
        step: Step::Questions,
        reason: ParkReason::Questions,
        seen: "questions no doc answers".to_string(),
        logs: Vec::new(),
    });
    let (name, payload) = park.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
    world
        .yard(&[
            "park", "move", "t-1", "--to", "flywheel", "--why", "yours", "--by", "surveyor",
        ])
        .unwrap();
    assert_eq!(store.events(id).unwrap().last().unwrap().name, "park.moved");
    world
        .yard(&["answer", "t-1", "--by", "flywheel", "--text", "A fade."])
        .unwrap();
    assert_eq!(store.events(id).unwrap().last().unwrap().name, "unparked");
}

/// t-1073: a questions park the conductor made, moved by admin to
/// another role, is answered by that role, and the ticket runs on.
#[test]
fn a_moved_questions_park_is_answered_by_its_new_taker_and_runs() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("answer-moved-run");
    world.new_ticket("Work", &[]);
    world.jobs.script(
        JobKind::Questions,
        JobState::Succeeded,
        JobOutput::Questions {
            questions: vec!["Fade or cut?".to_string()],
            description: Default::default(),
            warning: None,
            estimate: None,
            split: Vec::new(),
        },
    );
    let parked = drive(&world);
    assert_eq!(parked.code, EXIT_PARK, "{}", parked.text);
    // A record that is neither an annotation nor a release, after the
    // park, leaves it open: `yard unpark` reads it as parked on questions,
    // so `yard answer` must take it too.
    world
        .store
        .append_event(TicketId(1), "tier.set", &json!({"tier": "high"}))
        .unwrap();
    world
        .yard_as(
            "admin",
            &["park", "move", "t-1", "--to", "flywheel", "--by", "admin"],
        )
        .unwrap();
    let names = |world: &World| -> Vec<String> {
        let events = world.store.events(TicketId(1)).unwrap();
        events.into_iter().map(|event| event.name).collect()
    };
    assert_eq!(names(&world).last().unwrap(), "park.moved");
    world
        .yard_as(
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
        .unwrap_or_else(|error| panic!("{error}: {:?}", names(&world)));
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}: {:?}", done.text, names(&world));
}

/// A block, unblock, edit, hold, mark or priority change between a
/// questions park and its answer leaves the park answerable: `yard answer`
/// records the answer and the unpark after each, run as the real command.
#[test]
fn answer_works_after_each_triage_operation() {
    use crate::conductor::{ParkReport, Step};

    let world = World::new("answer-triage");
    world.new_ticket("a", &[]);
    world.new_ticket("b", &[]);
    let (store, id) = (&world.store, TicketId(1));
    // `ticket mark` needs yardd, so the marks are written to the store.
    type Operation<'a> = (&'a str, Box<dyn Fn() + 'a>);
    let operations: Vec<Operation> = {
        let cli = |args: &'static [&'static str]| -> (&'static str, Box<dyn Fn()>) {
            let world = &world;
            (
                args[1],
                Box::new(move || {
                    world.yard(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
                }),
            )
        };
        vec![
            cli(&["ticket", "block", "t-1", "--by", "t-2"]),
            cli(&["ticket", "unblock", "t-1", "--by", "t-2"]),
            cli(&[
                "ticket", "edit", "t-1", "--at", "1", "--title", "a2", "--by", "surveyor",
            ]),
            cli(&["note", "t-1", "--text", "triage", "--by", "surveyor"]),
            cli(&[
                "ticket",
                "hold",
                "t-1",
                "--merge-only",
                "--why",
                "w",
                "--by",
                "flywheel",
            ]),
            (
                "mark",
                Box::new(|| {
                    store.set_host_mark(id, Some("box"), "flywheel").unwrap();
                }),
            ),
            cli(&["ticket", "priority", "t-1", "low", "--by", "flywheel"]),
            cli(&[
                "ticket",
                "fixes-main",
                "t-1",
                "--by",
                "flywheel",
                "--why",
                "red",
            ]),
        ]
    };
    for (label, operation) in operations {
        let park = Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers".to_string(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        operation();
        world
            .yard(&["answer", "t-1", "--by", "surveyor", "--text", "A fade."])
            .unwrap_or_else(|e| panic!("answer after {label}: {e}"));
        let events = store.events(id).unwrap();
        let names: Vec<_> = events
            .iter()
            .rev()
            .take(2)
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, ["unparked", "questions.answered"], "{label}");
    }
}

#[test]
fn denied_override_requires_a_verified_refused_call() {
    use crate::ports::job_runner::{Blocked, BlockedKind};
    use crate::store::DecisionKind;

    let world = World::new("unverified-denial");
    world.new_ticket("Work", &[]);
    let summary = "[edit script]";
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: "guard refused an edit".into(),
            command: Some(summary.into()),
            cwd: Some(".".into()),
            refused: Some("refused".into()),
            reading: None,
        }),
    );
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "denied");
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            DecisionKind::Team,
            summary,
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap()
        .name();
    let result = world.yard(&[
        "unpark",
        "t-1",
        "--by",
        "flywheel",
        "--override",
        "--decision",
        &decision,
    ]);
    assert!(
        result.is_err(),
        "unverified summary was accepted as a command"
    );
}

#[test]
fn denied_park_uses_complete_record_not_the_jobs_summary() {
    use crate::ports::job_runner::{Blocked, BlockedKind};
    use crate::store::DecisionKind;
    let world = World::new("full-denial");
    world.new_ticket("Work", &[]);
    let command = "printf 'first\\n'\ncat ~/file";
    world.jobs.script_session_events(
        JobKind::Build,
        vec![json!({
            "kind": "tool", "at": 1, "name": "shell", "text": "{}", "result": "refused",
            "failed": true, "left_out": 0, "denied_command": command, "denied_home": true
        })],
    );
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: "guard refused".into(),
            command: Some("[edit script]".into()),
            cwd: Some(".".into()),
            refused: Some("refused".into()),
            reading: None,
        }),
    );
    let park = drive(&world);
    let seen = park.value["report"]["seen"].as_str().unwrap();
    assert_eq!(crate::store::denied_command(seen), Some(command));
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            DecisionKind::Team,
            command,
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap()
        .name();
    world
        .yard(&[
            "unpark",
            "t-1",
            "--by",
            "flywheel",
            "--override",
            "--decision",
            &decision,
        ])
        .unwrap();
    drive(&world);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    let brief = &builds[1].brief;
    assert!(brief.contains("cat ~/file"), "{brief}");
    assert!(brief.contains("home directory"), "{brief}");
}

#[test]
fn a_secret_removed_from_a_refused_call_prevents_override() {
    use crate::ports::job_runner::{Blocked, BlockedKind};
    use crate::store::DecisionKind;
    let world = World::new("secret-denial");
    world.new_ticket("Work", &[]);
    let redacted = "echo [removed:secret]";
    world.jobs.script_session_events(JobKind::Build, vec![json!({
        "kind": "tool", "at": 1, "name": "shell", "text": "[removed:secret]", "result": "refused",
        "failed": true, "left_out": 0, "denied_command": redacted, "denied_home": false,
        "denied_unverified": "a secret was removed"
    })]);
    world.jobs.script(
        JobKind::Build,
        JobState::Failed,
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: "guard refused".into(),
            command: Some("[edit script]".into()),
            cwd: Some(".".into()),
            refused: Some("refused".into()),
            reading: None,
        }),
    );
    let park = drive(&world);
    assert_eq!(
        crate::store::denied_command(park.value["report"]["seen"].as_str().unwrap()),
        Some(redacted)
    );
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            DecisionKind::Team,
            redacted,
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap()
        .name();
    let why = world
        .yard(&[
            "unpark",
            "t-1",
            "--by",
            "flywheel",
            "--override",
            "--decision",
            &decision,
        ])
        .unwrap_err()
        .to_string();
    assert!(why.contains("a secret was removed"), "{why}");
}

#[test]
fn a_redacted_nested_refusal_is_not_skipped_for_an_earlier_call() {
    use crate::ports::job_runner::{Blocked, BlockedKind};
    use crate::session_log::{LogRules, Redactor, Writer};
    let secret = "quoted\"secret\nwith-newline";
    for earlier in [false, true] {
        let world = World::new("nested-secret-denial");
        world.new_ticket("Work", &[]);
        let rules = LogRules::default();
        let mut writer = Writer::new(
            Redactor::new(&rules, vec![secret.into()], None).unwrap(),
            rules,
        );
        let event = |command: &str| harness::Event::Tool {
            name: "shell".into(),
            input: json!({"command": command}).to_string(),
            result: "The user doesn't want to proceed".into(),
            failed: true,
            action: None,
        };
        let nested = json!({"value": secret}).to_string();
        let mut events = Vec::new();
        if earlier {
            events.push(writer.line(&event("echo unrelated"), 1).unwrap());
        }
        events.push(writer.line(&event(&nested), 2).unwrap());
        assert!(!events.last().unwrap().to_string().contains("with-newline"));
        world.jobs.script_session_events(JobKind::Build, events);
        world.jobs.script(
            JobKind::Build,
            JobState::Failed,
            JobOutput::Blocked(Blocked {
                kind: BlockedKind::Denied,
                text: "guard refused".into(),
                command: Some("[edit script]".into()),
                cwd: Some(".".into()),
                refused: Some("refused".into()),
                reading: None,
            }),
        );
        let park = drive(&world);
        let seen = park.value["report"]["seen"].as_str().unwrap();
        if earlier {
            assert!(
                seen.contains("does not identify one refused call"),
                "{seen}"
            );
            assert_ne!(crate::store::denied_command(seen), Some("echo unrelated"));
        } else {
            assert!(seen.contains("a secret was removed"), "{seen}");
        }
    }
}

/// Identities 18 end to end: a build refused a push parks `denied`; an
/// override under a ratified decision sends the next build the command
/// to run once; refused again, the park says so and only `--ran` is
/// taken, which a store run alone refuses, since it cannot read the
/// commits a push would push.
#[test]
fn an_override_reaches_the_next_brief_and_a_second_refusal_takes_only_ran() {
    use crate::ports::job_runner::{Blocked, BlockedKind};
    use crate::store::DecisionKind;

    const PUSH: &str = "git push origin HEAD:yard/t-1";
    let world = World::new("override");
    world.new_ticket("Work", &[]);
    let denied = || {
        JobOutput::Blocked(Blocked {
            kind: BlockedKind::Denied,
            text: format!("{PUSH} | cwd: /lane | refused by: no pushes"),
            command: Some(PUSH.to_string()),
            cwd: Some("/lane".to_string()),
            refused: Some("no pushes".to_string()),
            reading: None,
        })
    };
    for _ in 0..2 {
        world.jobs.script_session_events(
            JobKind::Build,
            vec![json!({
                "kind": "tool", "at": 1, "name": "shell", "text": "{}", "result": "refused",
                "failed": true, "left_out": 0, "denied_command": PUSH, "denied_home": false
            })],
        );
    }
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, denied());
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, denied());
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "denied", "{}", park.text);
    let text = format!("The guard is wrong: `{PUSH}` pushes the ticket's own branch.");
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            DecisionKind::Team,
            &text,
            None,
            Some("surveyor"),
            Some("flywheel"),
        )
        .unwrap()
        .name();
    let base = ["unpark", "t-1", "--by", "flywheel", "--override"];
    let missing = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&base));
    assert!(missing.is_err(), "--override needs --decision");
    let override_ = [&base[..], &["--decision", &decision]].concat();
    let noted = [&override_[..], &["--note", "go"]].concat();
    let both = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&noted));
    assert!(both.is_err(), "--override takes no note");
    world.yard(&override_).unwrap();

    let again = drive(&world);
    assert_eq!(again.value["report"]["reason"], "denied", "{}", again.text);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(!builds[0].brief.contains("A refused command, overridden"));
    let brief = &builds[1].brief;
    assert!(
        brief.contains("## A refused command, overridden"),
        "{brief}"
    );
    assert!(brief.contains(&format!("    {PUSH}\n")), "{brief}");
    assert!(
        brief.contains(&format!(
            "{decision}, made by surveyor and ratified by flywheel, rules that refusal false"
        )),
        "{brief}"
    );
    assert!(
        brief.contains("Run that command once, word for word"),
        "{brief}"
    );

    let record = world.store.events(TicketId(1)).unwrap();
    let last = record
        .iter()
        .rev()
        .find(|row| row.name == "parked")
        .unwrap();
    assert_eq!(last.payload["refused_twice"], json!(true));
    let retry = world.yard(&override_).unwrap_err().to_string();
    assert!(retry.contains("the one retry is spent"), "{retry}");
    let alone = [&override_[..], &["--ran-as", "git push"]].concat();
    let alone = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&alone));
    assert!(alone.is_err(), "--ran-as needs --ran");
    let ran = [&override_[..], &["--ran"]].concat();
    let ran = world.yard(&ran).unwrap_err().to_string();
    assert!(ran.contains("could not read the commits"), "{ran}");
}

/// harness.md section 2 (H6): a note to the lane with no job running is
/// at the head of the next author-side brief under `## Notes`, and not
/// in the one after; a lane's token may not write one, nor anything but
/// a note on a ticket. Every brief says how a message from yard arrives.
#[test]
fn a_note_to_the_lane_is_in_the_next_author_brief_once() {
    const LANE_NOTE: &str = "The fixture you need is on main now, merge it.";
    let world = World::new("lane-note");
    world.new_ticket("Work", &[]);
    let to_lane = |caller: &str, kind: &str, ticket: Option<&str>| {
        let mut args = vec![
            "post", "--from", "surveyor", "--to", "lane", "--kind", kind, "--text", LANE_NOTE,
        ];
        if let Some(ticket) = ticket {
            args.extend(["--ticket", ticket]);
        }
        world.yard_as(caller, &args)
    };
    let refused = to_lane("lane:t-1", "post", Some("t-1"))
        .unwrap_err()
        .to_string();
    assert!(refused.contains("never a lane"), "{refused}");
    let refused = to_lane("surveyor", "alert", Some("t-1"))
        .unwrap_err()
        .to_string();
    assert!(refused.contains("--kind post"), "{refused}");
    let refused = to_lane("surveyor", "post", None).unwrap_err().to_string();
    assert!(refused.contains("--ticket"), "{refused}");
    let note = to_lane("surveyor", "post", Some("t-1")).unwrap().value["id"]
        .as_i64()
        .unwrap();

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);

    // The question pass is the first job doing the ticket's work.
    let started = world.jobs.started();
    let authors: Vec<_> = started
        .iter()
        .filter(|spec| crate::store::author_side(spec.kind))
        .collect();
    assert_eq!(
        authors.iter().map(|spec| spec.kind).collect::<Vec<_>>(),
        [JobKind::Questions, JobKind::Build]
    );
    let line = format!("- P-{note} by surveyor: {LANE_NOTE}\n");
    assert!(
        authors[0].brief.starts_with("## Notes\n\n"),
        "{}",
        authors[0].brief
    );
    assert!(authors[0].brief.contains(&line), "{}", authors[0].brief);
    for spec in started.iter().filter(|spec| spec.kind != JobKind::Check) {
        assert!(
            spec.brief.contains(crate::sends::HOW_IT_ARRIVES),
            "{}: {}",
            spec.kind,
            spec.brief
        );
        if spec.kind != JobKind::Questions {
            assert!(!spec.brief.contains(LANE_NOTE), "{}", spec.brief);
        }
    }
}

/// parks.md: `yard answer` releases a `questions` park; an unpark, bare,
/// with a ruling or with `--recheck`, is refused, names `yard answer`, and
/// records nothing.
#[test]
fn every_unpark_refuses_a_questions_park_and_names_yard_answer() {
    let world = parked_on_questions("unpark-questions");
    let record = world.store.events(TicketId(1)).unwrap();
    let moves: [&[&str]; 3] = [
        &["--ruling", "fade"],
        &["--why", "go on"],
        &["--ruling", "fade", "--recheck"],
    ];
    for flags in moves {
        let args = [&["unpark", "t-1", "--by", "surveyor"][..], flags].concat();
        let error = world.yard(&args).unwrap_err().to_string();
        assert!(
            error.contains("yard answer t-1 --text-file <file>"),
            "{flags:?}: {error}"
        );
        assert_eq!(
            world.store.events(TicketId(1)).unwrap(),
            record,
            "{flags:?}"
        );
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
    }
}

/// t-1094: the reason a job failed reaches `jobs.reason` through the
/// conductor's own end: a form-less blocked STATUS line gives its kind, and
/// what the runner said of a harness that timed out or crashed is kept.
#[test]
fn a_failed_build_stores_why_through_the_conductor() {
    use crate::ports::job_runner::{Blocked, BlockedKind, Usage};

    let reasons = |world: &World| -> Vec<String> {
        let rows = world
            .store
            .query("select reason from jobs where state = 'failed' order by id")
            .unwrap();
        rows.rows
            .iter()
            .map(|row| row[0].as_str().unwrap_or("NULL").to_string())
            .collect()
    };
    let blocked = |kind| {
        JobOutput::Blocked(Blocked {
            kind,
            text: "stopped".to_string(),
            command: None,
            cwd: None,
            refused: None,
            reading: None,
        })
    };
    for (kind, want) in [
        (BlockedKind::Environment, "blocked: environment"),
        (BlockedKind::Denied, "blocked: denied"),
    ] {
        let world = World::new("blocked-reason");
        world.new_ticket("Work", &[]);
        world
            .jobs
            .script(JobKind::Build, JobState::Failed, blocked(kind));
        drive(&world);
        assert_eq!(reasons(&world), [want]);
    }
    for failure in ["timeout", "exit 3"] {
        let world = World::new("usage-reason");
        world.new_ticket("Work", &[]);
        world.jobs.use_usage(Usage {
            failure: Some(failure.to_string()),
            ..Usage::default()
        });
        world
            .jobs
            .script(JobKind::Build, JobState::Failed, JobOutput::None);
        drive(&world);
        assert_eq!(reasons(&world)[0], failure);
    }
}

/// t-1174, D-1174-1: the advertised `yard activation end --waiting-on
/// t-<n> --why <line>` runs from a park activation's token, records the
/// wait, and the clean end is `waiting`; a ticket already closed is
/// refused through the same command.
#[test]
fn activation_end_waiting_on_a_ticket_records_the_wait_and_refuses_a_closed_one() {
    let mut world = World::new("end-waiting-on-ticket");
    world.activate_flywheel();
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let parked = world.new_ticket("Parked", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let fix = world.new_ticket("Fix", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let done = world.new_ticket("Done", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let parked_id: crate::types::TicketId = parked.parse().unwrap();
    let payload = serde_json::json!({"step": "build", "reason": "job_failed"});
    let seq = store
        .append_event(parked_id, "parked", &payload)
        .unwrap()
        .seq;
    // The park queued the role's activation on it.
    let id = 1;
    assert_eq!(store.activation(id).unwrap().subject, format!("park:{seq}"));
    let started = crate::store::Started {
        key: format!("A-{id}"),
        ..crate::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    store.close_ticket(done.parse().unwrap()).unwrap();
    let refused = world
        .yard_in(
            id,
            "flywheel",
            &["activation", "end", "--waiting-on", &done, "--why", "x"],
        )
        .unwrap_err()
        .to_string();
    assert!(refused.contains("already merged or closed"), "{refused}");
    let out = world
        .yard_in(
            id,
            "flywheel",
            &[
                "activation",
                "end",
                "--waiting-on",
                &fix,
                "--why",
                "until the fix is live",
            ],
        )
        .unwrap();
    assert!(out.text.contains("waiting on"), "{}", out.text);
    // The bare number the command took before still names the ticket.
    let bare = fix.trim_start_matches("t-");
    let out = world
        .yard_in(
            id,
            "flywheel",
            &["activation", "end", "--waiting-on", bare, "--why", "bare"],
        )
        .unwrap();
    assert!(out.text.contains("waiting on"), "{}", out.text);
    let row = store.activation(id).unwrap();
    let wait = row.wait.expect("the wait is stored");
    assert_eq!(wait.ticket.to_string(), fix);
    assert_eq!(wait.why, "bare");
    let ended = store
        .end_activation(
            id,
            crate::store::Exit::Job { succeeded: true },
            &crate::store::Ended::default(),
        )
        .unwrap();
    assert_eq!(ended.end_reason, Some(crate::store::EndReason::Waiting));
}

/// A commitment its role closed by reading a kept helper job (t-3448): a
/// park starts the role's activation, the activation runs, its kept helper
/// is read through `helper_read`. Returns the store and the commitment's name.
pub(super) fn read_commitment(world: &World) -> (Store, String) {
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let ticket: crate::types::TicketId = world.new_ticket("one", &[])["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // The park queues the role's activation, as in the test above.
    let payload = serde_json::json!({"step": "build", "reason": "job_failed"});
    store.append_event(ticket, "parked", &payload).unwrap();
    let started = crate::store::Started {
        key: "A-1".to_string(),
        ..crate::store::Started::default()
    };
    store.mark_running(1, &started).unwrap();
    let store = store.with_activation(1, "flywheel");
    let (helper, kept) = store.new_kept_helper("model-a", 1).unwrap();
    crate::activations::helper_read(&store, helper.id).unwrap();
    (store, kept.name())
}

#[test]
fn hand_up_naming_a_commitment_its_role_read_says_it_is_closed_already() {
    // t-3448: `--only` on a commitment its role closed by reading the helper
    // job says so; nothing is handed up.
    let mut world = World::new("hand-up-read");
    world.activate_flywheel();
    let (_store, read) = read_commitment(&world);
    let said = world
        .yard_in(
            1,
            "flywheel",
            &["activation", "hand-up", "--why", "x", "--only", &read],
        )
        .unwrap();
    assert_eq!(
        said.text,
        format!("{read} closed already: its role read the helper job")
    );
}
