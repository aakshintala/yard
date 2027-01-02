use super::*;
use crate::StoreConfig;

#[test]
fn sighting_hold_refuses_unreachable_issues_and_missing_logins_without_writes() {
    let world = World::new("sighting-refusal");
    world.new_ticket("Published", &[]);
    for internal in [false, true] {
        world
            .store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/widgets".into(),
                title: "No issue".into(),
                body: String::new(),
                kind: TicketKind::Task,
                internal,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap();
    }
    for (id, reason) in [
        (1, "sighting_logins"),
        (2, "no GitHub issue"),
        (3, "internal"),
    ] {
        let name = format!("t-{id}");
        let before = world.store.events(TicketId(id)).unwrap();
        let error = world
            .yard(&[
                "ticket",
                "hold",
                &name,
                "--until",
                "2026-12-25",
                "--sighting",
            ])
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{error}");
        if id == 1 {
            assert!(error.contains("example/widgets"), "{error}");
        }
        assert!(world.store.holds(TicketId(id)).unwrap().is_empty());
        assert_eq!(
            world.store.events(TicketId(id)).unwrap().len(),
            before.len()
        );
        world.store.hold(TicketId(id), &Hold::Sighting).unwrap();
        world
            .yard(&["ticket", "hold", &name, "--clear", "--sighting"])
            .unwrap();
        assert!(world.store.holds(TicketId(id)).unwrap().is_empty());
    }
}

#[test]
fn start_hold_accepts_a_reason() {
    let world = World::on(
        "start-hold-reason",
        &testing::full("yard.db").replace(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nsighting_logins = [\"tester\"]\n",
        ),
    );
    world.new_ticket("First", &[]);
    world
        .yard(&["ticket", "hold", "t-1", "--sighting", "--why", "waiting"])
        .unwrap();
}

/// `unpark --note` records one `role` decision and one `unparked`; the
/// next build brief and the PR it opens carry the note.
#[test]
fn an_unpark_note_reaches_the_build_brief_and_the_pr_body() {
    use crate::store::DecisionKind;

    let world = listing_decisions(parked_on_failed("unpark-note", JobKind::Build));
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    let output = world.yard(&unpark).unwrap();
    assert_eq!(output.text, "D-1-1 recorded; t-1 may run again");

    let decisions = world.store.decisions(TicketId(1)).unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].kind, DecisionKind::Role);
    assert_eq!(decisions[0].text, NOTE);
    assert_eq!(decisions[0].decided_by.as_deref(), Some("flywheel"));
    let record = world.store.events(TicketId(1)).unwrap();
    let unparks = record.iter().filter(|e| e.name == "unparked").count();
    assert_eq!(unparks, 1);
    assert_eq!(record.last().unwrap().name, "unparked");

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(!builds[0].brief.contains(NOTE));
    assert!(
        builds[1].brief.contains(&format!("- D-1-1: {NOTE}")),
        "{}",
        builds[1].brief
    );
    let body = &world.code_host.opened()[0].body;
    assert!(
        body.contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
        "{body}"
    );
}

/// The shipped `pr.md` lists no decisions and no note (descriptions.md,
/// amendment 2): an owner decision, a role decision and a role's
/// unpark note reach the build brief but none of the PR's body.
#[test]
fn the_shipped_pr_body_carries_no_decision_and_no_note() {
    use crate::store::DecisionKind;

    const OWNER_SAID: &str = "Ship the widget without the gear.";
    const ROLE_SAID: &str = "The gear waits for its own ticket.";
    let world = parked_on_failed("no-decisions-in-pr", JobKind::Build);
    let store = &world.store;
    store
        .record_decision(
            TicketId(1),
            DecisionKind::Owner,
            OWNER_SAID,
            None,
            Some("owner"),
            None,
        )
        .unwrap();
    store
        .record_decision(
            TicketId(1),
            DecisionKind::Role,
            ROLE_SAID,
            None,
            None,
            Some("flywheel"),
        )
        .unwrap();
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    world.yard(&unpark).unwrap();

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert!(builds[1].brief.contains(NOTE), "{}", builds[1].brief);
    let opened = world.code_host.opened();
    let bodies = world.code_host.bodies();
    let all = opened
        .iter()
        .map(|pr| pr.body.as_str())
        .chain(bodies.iter().map(|(_, body)| body.as_str()));
    let mut seen = 0;
    for body in all {
        seen += 1;
        assert!(!body.contains("## Decisions"), "{body}");
        for text in [OWNER_SAID, ROLE_SAID, NOTE, "D-1-"] {
            assert!(!body.contains(text), "{text} in {body}");
        }
    }
    assert!(seen > 0);
}

/// A note given after the PR opened reaches its body at the next push.
#[test]
fn an_unpark_note_reaches_an_open_pr_body_at_the_next_push() {
    use crate::types::PrNumber;

    let world = listing_decisions(parked_after_the_pr_opens("unpark-note-open"));
    assert_eq!(world.code_host.opened().len(), 1);
    assert!(!world.code_host.opened()[0].body.contains(NOTE));
    assert!(world.code_host.bodies().is_empty());
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    world.yard(&unpark).unwrap();

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let bodies = world.code_host.bodies();
    assert!(!bodies.is_empty());
    assert!(bodies.iter().all(|(pr, _)| *pr == PrNumber(1)));
    assert!(
        bodies[0]
            .1
            .contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
        "{}",
        bodies[0].1
    );
}

/// An owner's note (the console's unpark) is listed in the PR's
/// Decisions as `owner`, and refreshes an open PR's body at the push.
#[test]
fn an_owner_note_reaches_an_open_pr_body_as_owner() {
    use crate::store::DecisionKind;

    let world = listing_decisions(parked_after_the_pr_opens("owner-note-open"));
    let owner = Some("owner");
    let store = &world.store;
    store
        .record_decision(TicketId(1), DecisionKind::Owner, NOTE, None, owner, None)
        .unwrap();
    store.unpark(TicketId(1), "owner", || Ok(())).unwrap();
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let bodies = world.code_host.bodies();
    assert!(!bodies.is_empty(), "an owner note alone refreshes the body");
    assert!(
        bodies[0]
            .1
            .contains(&format!("## Decisions\n\n- D-1-1 (owner): {NOTE}")),
        "{}",
        bodies[0].1
    );
    let builds: Vec<_> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    let brief = &builds.last().unwrap().brief;
    assert!(
        brief.contains(&format!("- D-1-1 (owner): {NOTE}")),
        "{brief}"
    );
}

/// A body that fails to set pushes nothing: a push with no `push.done`
/// would show the PR read a head the record lacks and park the lane.
#[test]
fn a_failed_pr_body_update_leaves_nothing_pushed_to_retry() {
    let world = listing_decisions(parked_after_the_pr_opens("unpark-note-body-fails"));
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    world.yard(&unpark).unwrap();
    let pushes = world.git.pushed().len();
    let pushed_events = |world: &World| {
        let record = world.store.events(TicketId(1)).unwrap();
        record.iter().filter(|e| e.name == "push.done").count()
    };
    let recorded = pushed_events(&world);

    world.code_host.fail_next_set_pr_body();
    let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
    for _ in 0..20 {
        if world.yard(&args).is_err() {
            break;
        }
    }
    assert_eq!(world.git.pushed().len(), pushes);
    assert_eq!(pushed_events(&world), recorded);
    assert!(world.code_host.bodies().is_empty());

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert!(world.git.pushed().len() > pushes);
    let bodies = world.code_host.bodies();
    assert!(bodies[0].1.contains(&format!("- D-1-1 (flywheel): {NOTE}")));
}

/// A note recorded after the PR's body was built and before GitHub opened
/// it is in the body set after the open.
#[test]
fn a_note_recorded_as_the_pr_opens_reaches_its_body() {
    use crate::ports::clock::fake::FakeClock;
    use crate::store::DecisionKind;

    let world = listing_decisions(parked_on_failed("unpark-note-race", JobKind::Build));
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--why", "go on"];
    world.yard(&unpark).unwrap();
    let database = world.config.database.clone();
    world.code_host.before_next_open(move || {
        let clock = Arc::new(FakeClock::new(Timestamp(2_000)));
        let store = Store::open(&database, clock).unwrap();
        let by = Some("flywheel");
        let kind = DecisionKind::Role;
        store
            .record_decision(TicketId(1), kind, NOTE, None, by, None)
            .unwrap();
    });

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert!(!world.code_host.opened()[0].body.contains(NOTE));
    let bodies = world.code_host.bodies();
    assert!(
        bodies
            .iter()
            .any(|(_, body)| body.contains(&format!("- D-1-1 (flywheel): {NOTE}"))),
        "{bodies:?}"
    );
}

/// A PR already open for the branch, with no `pr.opened` recorded, gets
/// the role decisions in its body when the PR step finds it.
#[test]
fn an_unpark_note_reaches_a_pr_opened_outside_the_record() {
    use crate::ports::github::{GitHub, OpenPr};
    use crate::types::CommitSha;

    let world = listing_decisions(parked_on_failed("unpark-note-existing", JobKind::Build));
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
    world.yard(&unpark).unwrap();
    let existing = OpenPr {
        draft: false,
        labels: Vec::new(),
        repo: "example/widgets".to_string(),
        branch: "yard/t-1".to_string(),
        head: CommitSha("c0".to_string()),
        title: "Work".to_string(),
        body: "someone's body".to_string(),
    };
    world.code_host.open_pr(&existing).unwrap();

    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    assert_eq!(world.code_host.opened().len(), 1);
    let bodies = world.code_host.bodies();
    assert!(
        bodies[0]
            .1
            .contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
        "{bodies:?}"
    );
}

/// The client sends a note file as stdin, and an unpark with no note
/// file as it is: yardd reads no stdin for it.
#[test]
fn a_note_file_goes_to_yardd_as_stdin_and_no_file_as_none() {
    let dir = temp_dir("unpark-note-request");
    let path = dir.join("note.md");
    std::fs::write(&path, NOTE).unwrap();
    let parse = |args: &[&str]| {
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        Cli::try_parse_from(args).unwrap().command
    };
    let bare = request(&parse(&["unpark", "t-1"])).unwrap();
    assert!(matches!(
        bare.command,
        Command::Unpark(UnparkArgs {
            ruling_file: None,
            ..
        })
    ));
    assert_eq!(bare.stdin, "");
    let file = path.to_str().unwrap();
    let sent = request(&parse(&["unpark", "t-1", "--note-file", file])).unwrap();
    let Command::Unpark(UnparkArgs { ruling_file, .. }) = &sent.command else {
        panic!("an unpark");
    };
    assert_eq!(ruling_file.as_deref(), Some(Path::new("-")));
    assert_eq!(sent.stdin, NOTE);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An empty note or one over 2,000 characters writes nothing.
#[test]
fn an_empty_or_over_long_unpark_note_writes_nothing() {
    let world = parked_on_failed("unpark-note-refused", JobKind::Build);
    let before = world.store.events(TicketId(1)).unwrap().len();
    let long = "x".repeat(2_001);
    let padded = format!("{} ", "x".repeat(2_000));
    let leading = format!("{}x", " ".repeat(2_000));
    for note in ["", "  \n", long.as_str(), padded.as_str(), leading.as_str()] {
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", note];
        assert!(world.yard(&unpark).is_err(), "{note:?}");
    }
    let error = world
        .yard_with_stdin(
            &["unpark", "t-1", "--by", "flywheel", "--note-file", "-"],
            "",
        )
        .unwrap_err();
    assert!(error.to_string().contains("blank"), "{error}");
    let error = world
        .yard_with_stdin(
            &["unpark", "t-1", "--by", "flywheel", "--note-file", "-"],
            &padded,
        )
        .unwrap_err();
    assert!(error.to_string().contains("over"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

    // 2,000 characters is taken, from a file as from the flag.
    let at_limit = "y".repeat(2_000);
    let unpark = ["unpark", "t-1", "--by", "flywheel", "--note-file", "-"];
    world.yard_with_stdin(&unpark, &at_limit).unwrap();
    assert_eq!(
        world.store.decisions(TicketId(1)).unwrap()[0].text,
        at_limit
    );
}

/// `yard run` starts every model job kind from the config file, and each
/// model keeps the family the cross-family check reads.
#[test]
fn the_config_names_a_model_for_every_model_job_kind() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
    let models = models(&config.models);
    for kind in [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Questions,
        JobKind::Fix,
        JobKind::Verify,
        JobKind::Plan,
        JobKind::PlanVerify,
    ] {
        for tier in Tier::ALL {
            assert!(models.contains_key(&(kind, tier)), "{kind} {tier}");
        }
    }
    assert_eq!(models.len(), 9 * 3);
    // A plan runs on the build list, its verify on the verify list.
    assert_eq!(
        models[&(JobKind::Plan, Tier::Normal)],
        models[&(JobKind::Build, Tier::Normal)]
    );
    assert_eq!(
        models[&(JobKind::PlanVerify, Tier::Normal)],
        models[&(JobKind::Verify, Tier::Normal)]
    );
    assert_eq!(
        models[&(JobKind::Behaviour, Tier::Small)][0].family,
        "family-b"
    );
    assert_eq!(models[&(JobKind::Build, Tier::Deep)][0].family, "family-a");
    assert_eq!(
        models[&(JobKind::Build, Tier::Small)][0].model,
        "model-a-small"
    );
    assert_eq!(
        models[&(JobKind::Fix, Tier::Deep)][0].model,
        "model-a-large"
    );
    assert_eq!(
        models[&(JobKind::Review, Tier::Deep)][0].effort.as_deref(),
        Some("high")
    );
    assert_eq!(models[&(JobKind::Review, Tier::Small)][0].effort, None);
}

#[test]
fn a_ticket_takes_a_tier_at_creation_and_a_role_changes_it_on_the_record() {
    let world = World::new("tier");
    let small = world.value(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "Typo",
        "--as-is",
        "--tier",
        "small",
    ]);
    assert_eq!(small["tier"], "small");
    let row = world.value(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
    assert_eq!(row["name"], "tier.set");
    assert_eq!(row["payload"], json!({"tier": "deep", "by": "surveyor"}));
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert_eq!(shown.value["tier"], "deep");
    assert_eq!(shown.value["effective_tier"], "deep");
    assert!(shown.text.contains("\ntier: deep"), "{}", shown.text);
    assert!(parse_tier("huge").is_err());
}

/// Order O8 (`docs/design/order.md`, Amendment 2026-12-10): a bug with
/// no milestone, in a repo that has milestones, reads "untriaged".
#[test]
fn ready_marks_a_bug_with_no_milestone_untriaged() {
    let world = World::new("untriaged");
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.new_ticket("Add a widget", &[]);
    // Each ready ticket's id and whether it reads untriaged, by id.
    let untriaged = || -> BTreeMap<String, bool> {
        world
            .value(&["ticket", "ready"])
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let id = row["id"].as_str().unwrap().to_string();
                (id, row["untriaged"].as_bool().unwrap())
            })
            .collect()
    };
    let both = |one, two| BTreeMap::from([("t-1".to_string(), one), ("t-2".to_string(), two)]);
    // A repo with no milestones triages into none.
    assert_eq!(untriaged(), both(false, false));
    world.store.set_milestone(TicketId(2), Some("v1")).unwrap();
    assert_eq!(untriaged(), both(true, false));
    let text = world.yard(&["ticket", "ready"]).unwrap().text;
    let line = |id: &str| {
        text.lines()
            .find(|line| line.starts_with(&format!("{id}\t")))
            .unwrap()
            .to_string()
    };
    assert!(line("t-1").ends_with("\tuntriaged"), "{text}");
    assert!(!line("t-2").contains("untriaged"), "{text}");
    world.store.set_milestone(TicketId(1), Some("v1")).unwrap();
    assert_eq!(untriaged(), both(false, false));
}

/// Order O1 (`docs/design/order.md`, section 2).
#[test]
fn a_role_sets_a_priority_on_the_record_and_show_and_ready_print_it() {
    let world = World::new("priority");
    let refused = |args: &[&str]| world.yard(args).unwrap_err().to_string();
    let new = |title: &str, more: &[&str]| {
        let mut args = vec![
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            title,
            "--as-is",
        ];
        args.extend(more);
        world.yard(&args)
    };
    // urgent needs a why; a why is one line of at most 200 bytes.
    let error = new("fix", &["--by", "surveyor", "--priority", "urgent"]).unwrap_err();
    assert!(error.to_string().contains("urgent needs --why"), "{error}");
    assert_eq!(world.store.list_tickets().unwrap(), Vec::new());
    let fix = new(
        "fix",
        &[
            "--by",
            "surveyor",
            "--priority",
            "urgent",
            "--why",
            "ci fails on main",
        ],
    )
    .unwrap()
    .value;
    assert_eq!(fix["priority"], "urgent");
    assert_eq!(fix["priority_by"], "surveyor");
    assert_eq!(fix["priority_why"], "ci fails on main");
    let events = world.store.events(TicketId(1)).unwrap();
    assert_eq!(events[0].name, "ticket.priority");
    assert_eq!(
        events[0].payload,
        json!({"level": "urgent", "by": "surveyor", "why": "ci fails on main"})
    );
    let plain = new("plain", &["--by", "flywheel"]).unwrap().value;
    assert_eq!(plain["priority"], "normal");
    assert_eq!(plain["priority_by"], json!(null));
    assert!(world.store.events(TicketId(2)).unwrap().is_empty());

    let long = "x".repeat(201);
    let urgent = ["ticket", "priority", "t-2", "urgent", "--by", "flywheel"];
    for why in ["two\nlines", long.as_str()] {
        let error = refused(&[&urgent[..], &["--why", why]].concat());
        assert!(error.contains("--why is"), "{error}");
    }
    assert!(refused(&urgent).contains("urgent needs --why"));
    // A lane sets no level.
    let error = refused(&["ticket", "priority", "t-2", "low", "--by", "lane:t-2"]);
    assert!(error.contains("lane:t-2 may not"), "{error}");
    assert!(world.store.events(TicketId(2)).unwrap().is_empty());

    let row = world.value(&["ticket", "priority", "t-2", "low", "--by", "flywheel"]);
    assert_eq!(row["name"], "ticket.priority");
    assert_eq!(
        row["payload"],
        json!({"level": "low", "by": "flywheel", "why": null})
    );
    // t-2 blocks the urgent t-1, so it reads urgent and inherits from it.
    world
        .yard(&["ticket", "block", "t-1", "--by", "t-2"])
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-2"]).unwrap();
    assert_eq!(shown.value["priority"], "low");
    assert_eq!(shown.value["priority_effective"], "urgent");
    assert_eq!(shown.value["priority_from"], "t-1");
    assert!(
        shown
            .text
            .contains("\npriority: urgent (own low, inherits from t-1), set by flywheel"),
        "{}",
        shown.text
    );
    let ready = world.yard(&["ticket", "ready"]).unwrap();
    assert_eq!(
        ready.text,
        "t-2\topen\ttask\texample/widgets\tplain\turgent (own low, inherits from t-1), set by flywheel"
    );
    assert_eq!(ready.value[0]["priority_effective"], "urgent");
    assert_eq!(ready.value[0]["started"], false);
    // Once its build has finished the row says it is started.
    world
        .store
        .append_event(TicketId(2), "build.done", &json!({}))
        .unwrap();
    let ready = world.yard(&["ticket", "ready"]).unwrap();
    assert!(
        ready.text.ends_with("set by flywheel\tstarted"),
        "{}",
        ready.text
    );
    assert_eq!(ready.value[0]["started"], true);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(
        shown
            .text
            .contains("\npriority: urgent, set by surveyor: ci fails on main"),
        "{}",
        shown.text
    );

    // A level the owner set is the owner's.
    world
        .yard(&["ticket", "priority", "t-1", "normal", "--by", "owner"])
        .unwrap();
    let error = refused(&[
        "ticket", "priority", "t-1", "urgent", "--by", "surveyor", "--why", "again",
    ]);
    assert!(error.contains("set by owner"), "{error}");
    assert_eq!(
        world
            .store
            .ticket(TicketId(1))
            .unwrap()
            .priority_by
            .as_deref(),
        Some("owner")
    );
    assert!(parse_priority("high").is_err());
}

/// Order O3 (`docs/design/order.md`, section 4).
#[test]
fn a_role_or_the_owner_marks_a_ticket_as_fixing_main_and_a_lane_may_not() {
    let world = World::new("fixes-main");
    let refused = |args: &[&str]| world.yard(args).unwrap_err().to_string();
    let new = |more: &[&str]| {
        let mut args = vec![
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            "fix",
            "--as-is",
        ];
        args.extend(more);
        world.yard(&args)
    };
    let error = new(&["--by", "surveyor", "--fixes-main"]).unwrap_err();
    assert!(error.to_string().contains("needs --why"), "{error}");
    assert_eq!(world.store.list_tickets().unwrap(), Vec::new());
    let error = new(&["--by", "lane:t-1", "--fixes-main", "--why", "w"]).unwrap_err();
    assert!(error.to_string().contains("lane:t-1 may not"), "{error}");
    // --why with neither --priority nor --fixes-main says nothing.
    let args = [
        "yard",
        "ticket",
        "new",
        "--repo",
        "o/r",
        "--summary",
        "S",
        "--title",
        "t",
        "--why",
        "w",
    ];
    assert!(Cli::try_parse_from(args).is_err());

    let fix = new(&["--by", "surveyor", "--fixes-main", "--why", "test x fails"])
        .unwrap()
        .value;
    assert_eq!(fix["fixes_main"], true);
    assert_eq!(fix["fixes_main_by"], "surveyor");
    assert_eq!(fix["fixes_main_why"], "test x fails");
    assert_eq!(fix["priority"], "normal");
    let events = world.store.events(TicketId(1)).unwrap();
    assert_eq!(events[0].name, "ticket.fixes_main");
    assert_eq!(
        events[0].payload,
        json!({"by": "surveyor", "set": true, "why": "test x fails"})
    );

    new(&["--by", "flywheel"]).unwrap();
    let mark = ["ticket", "fixes-main", "t-2", "--by", "flywheel"];
    assert!(refused(&mark).contains("needs --why"));
    let error = refused(&[
        "ticket",
        "fixes-main",
        "t-2",
        "--by",
        "lane:t-2",
        "--why",
        "w",
    ]);
    assert!(error.contains("lane:t-2 may not"), "{error}");
    let error = refused(&["ticket", "fixes-main", "t-2", "--by", "lane:t-2", "--clear"]);
    assert!(error.contains("lane:t-2 may not"), "{error}");
    assert!(world.store.events(TicketId(2)).unwrap().is_empty());

    let row = world.value(&[&mark[..], &["--why", "the base is broken"]].concat());
    assert_eq!(row["name"], "ticket.fixes_main");
    assert!(world.store.ticket(TicketId(2)).unwrap().fixes_main);
    let row = world.value(&["ticket", "fixes-main", "t-2", "--by", "owner", "--clear"]);
    assert_eq!(
        row["payload"],
        json!({"by": "owner", "set": false, "why": null})
    );
    let cleared = world.store.ticket(TicketId(2)).unwrap();
    assert!(!cleared.fixes_main);
    assert_eq!(cleared.fixes_main_by, None);

    // The mark is gone once the ticket closes.
    world.store.close_ticket(TicketId(1)).unwrap();
    let closed = world.store.ticket(TicketId(1)).unwrap();
    assert!(!closed.fixes_main);
    assert_eq!(closed.fixes_main_at, None);
    let error = refused(&["ticket", "fixes-main", "t-1", "--by", "owner", "--why", "w"]);
    assert!(error.contains("closed"), "{error}");
}

#[test]
fn show_prints_the_ref_a_close_saved_until_it_is_deleted() {
    use crate::types::CommitSha;
    let world = World::new("saved-ref");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let append = |event: Event| {
        let (name, payload) = event.to_row().unwrap();
        world
            .store
            .append_event(TicketId(1), &name, &payload)
            .unwrap();
    };
    append(Event::CloseSaved {
        reference: "refs/yard/closed/t-1".to_string(),
        commit: CommitSha("abc123".to_string()),
    });
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(
        shown
            .text
            .contains("\nsaved work: refs/yard/closed/t-1 at abc123"),
        "{}",
        shown.text
    );
    assert_eq!(shown.value["saved_work"]["ref"], "refs/yard/closed/t-1");
    append(Event::CloseSavedDeleted {
        reference: "refs/yard/closed/t-1".to_string(),
    });
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(!shown.text.contains("saved work"), "{}", shown.text);
    assert_eq!(shown.value["saved_work"], Value::Null);
}

#[test]
fn show_prints_a_build_that_quit_and_where_it_moved() {
    let world = World::new("gave-up-shown");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(!shown.text.contains("job.retried"), "{}", shown.text);
    assert_eq!(shown.value.get("gave_up"), None);

    let run = world.store.start_run(TicketId(1), "test-host").unwrap();
    let job = world
        .store
        .new_job(run, TicketId(1), JobKind::Build)
        .unwrap();
    let event = Event::JobRetried {
        job: job.id,
        kind: JobKind::Build,
        rule: "gave_up".to_string(),
        commit: None,
        may_still_run: None,
        model: Some("a-1".to_string()),
        text: Some("not in this run".to_string()),
        next: Some("b-1".to_string()),
    };
    let (name, payload) = event.to_row().unwrap();
    world
        .store
        .append_event(TicketId(1), &name, &payload)
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    let line = format!(
        "\njob.retried gave_up: build job {} on a-1 gave up, next b-1: not in this run",
        job.key
    );
    assert!(shown.text.contains(&line), "{}", shown.text);
    assert_eq!(
        shown.value["gave_up"],
        json!([{"job": job.key, "model": "a-1", "text": "not in this run", "next": "b-1"}])
    );
    let event = Event::JobRetried {
        job: job.id,
        kind: JobKind::Fix,
        rule: "unfinished".to_string(),
        commit: None,
        may_still_run: None,
        model: Some("a-1".to_string()),
        text: Some("done with code; tests remain".to_string()),
        next: None,
    };
    let (name, payload) = event.to_row().unwrap();
    world
        .store
        .append_event(TicketId(1), &name, &payload)
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(
        shown.text.contains(&format!(
            "job.retried unfinished: fix job {} on a-1 continued: done with code; tests remain",
            job.key
        )),
        "{}",
        shown.text
    );
    assert_eq!(
        shown.value["unfinished"],
        json!([{"job": job.key, "kind": "fix", "model": "a-1", "text": "done with code; tests remain"}])
    );
}

#[test]
fn show_and_read_print_a_parks_text_then_a_blank_line_then_its_detail() {
    let world = World::new("park-detail");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let payload =
        json!({"step": "build", "reason": "job_failed", "seen": "error: boom", "logs": []});
    world
        .store
        .append_event(TicketId(1), "parked", &payload)
        .unwrap();
    let park = world.store.open_park(TicketId(1)).unwrap().unwrap();
    let detail = park.detail.clone().expect("a park carries its detail");
    assert!(detail.contains("error: boom"), "{detail}");
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(
        shown
            .text
            .ends_with(&format!("\n\n{}\n\n{detail}", park.body)),
        "{}",
        shown.text
    );
    let line = post_line(&park);
    let text = unescape(line.split('\t').nth(7).unwrap());
    assert_eq!(text, format!("{}\n\n{detail}", park.body));
}

#[test]
fn wait_returns_a_park_with_its_blank_line_and_detail_in_the_text_field() {
    let world = World::new("park-wait-detail");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let payload =
        json!({"step": "build", "reason": "job_failed", "seen": "error: boom", "logs": []});
    world
        .store
        .append_event(TicketId(1), "parked", &payload)
        .unwrap();
    let park = world.store.open_park(TicketId(1)).unwrap().unwrap();
    let detail = park.detail.clone().unwrap();
    let taker = park.addressee.clone();
    let out = world
        .yard(&["wait", "--for", &taker, "--after", "0", "--timeout", "1"])
        .unwrap();
    let row = out
        .text
        .lines()
        .find(|line| line.starts_with(&format!("{}\t", park.id)))
        .unwrap_or_else(|| panic!("{}", out.text));
    // A row is one line: the field reverses to the body, a blank line, the detail.
    assert_eq!(
        unescape(row.split('\t').nth(7).unwrap()),
        format!("{}\n\n{detail}", park.body)
    );
}

#[test]
fn show_puts_the_filer_after_the_whole_tier_line() {
    let world = World::new("raised-filer");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let (name, payload) = Event::TierRaised {
        to: Tier::Deep,
        paths: vec!["src/lib.rs".to_string()],
    }
    .to_row()
    .unwrap();
    world
        .store
        .append_event(TicketId(1), &name, &payload)
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert!(
        shown
            .text
            .contains("\ntier: normal, review deep (raised by the conductor)\nfiled by: surveyor"),
        "{}",
        shown.text
    );
}

#[test]
fn labels_go_on_with_new_and_edit() {
    let world = World::new("move");
    let first = world.new_ticket("First", &["--label", "area:tui", "--label", "bug"]);
    assert_eq!(first["labels"], json!(["area:tui", "bug"]));
    // A label alone changes no text, so needs no --at.
    world.value(&["ticket", "edit", "t-1", "--label", "p1"]);
    let shown = world.value(&["ticket", "show", "t-1", "--json"]);
    assert_eq!(shown["labels"], json!(["area:tui", "bug", "p1"]));
    assert_eq!(shown["revision"], first["revision"]);
    let blank = world.yard(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "Blank",
        "--label",
        " ",
    ]);
    assert!(blank.is_err());
    assert_eq!(
        world.value(&["ticket", "list"]).as_array().unwrap().len(),
        1
    );
}

#[test]
fn milestones_are_ranked_and_listed() {
    let world = World::new("move");
    for (title, milestone) in [("A", "v2"), ("B", "v1"), ("C", "v1")] {
        let ticket = world.new_ticket(title, &[]);
        let id = ticket["id"].as_str().unwrap().to_string();
        world.value(&["ticket", "milestone", &id, milestone]);
    }
    let rank = |args: &[&str]| world.yard(&[&["milestone", "rank"], args].concat());
    assert!(rank(&["v1", "1", "--by", "surveyor"]).is_err());
    assert!(rank(&["v7", "1", "--why", "W", "--by", "surveyor"]).is_err());
    let ranked = rank(&["v1", "1", "--why", "first", "--by", "surveyor"]).unwrap();
    assert_eq!(
        ranked.value,
        json!({"repo": "example/widgets", "name": "v1", "from": 2, "to": 1,
               "by": "surveyor", "why": "first"})
    );
    let listed = world.yard(&["milestone", "list"]).unwrap();
    assert_eq!(listed.value[0]["name"], "v1");
    assert_eq!(
        listed.text,
        "example/widgets\n  1. v1  2 open, 0 done\n  2. v2  1 open, 0 done\n\
         0 finished milestones not shown; --all lists them"
    );
    let other = world.yard(&["milestone", "list", "--repo", "example/gadgets"]);
    assert_eq!(
        other.unwrap().text,
        "no milestones\n0 finished milestones not shown; --all lists them"
    );
}

#[test]
fn ticket_new_names_a_milestone_or_says_it_has_none() {
    // example/gadgets is a second repo with no milestones.
    let world = World::on(
        "new-milestone",
        &(testing::full("yard.db")
            + "\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\nrole = \"surveyor\"\ncheck = \"true\"\n"),
    );
    let first = world.new_ticket("A", &[]);
    world.value(&["ticket", "milestone", first["id"].as_str().unwrap(), "v1"]);
    // v0 is finished: its one ticket is closed, so it must not be listed.
    let done = world.new_ticket("Done", &[]);
    let done_id = done["id"].as_str().unwrap();
    world.value(&["ticket", "milestone", done_id, "v0"]);
    world.value(&[
        "ticket", "close", done_id, "--note", "done", "--by", "surveyor",
    ]);
    let file = |repo: &str, more: &[&str]| {
        let args = [
            &[
                "ticket",
                "new",
                "--repo",
                repo,
                "--summary",
                "S",
                "--title",
                "B",
                "--as-is",
            ][..],
            more,
        ]
        .concat();
        world.yard(&args)
    };
    // Named: set in the filing write.
    let named = file("example/widgets", &["--milestone", "v1"]).unwrap();
    assert_eq!(named.value["milestone"], "v1");
    assert!(!named.text.contains("no milestone"), "{}", named.text);
    // Unknown: refused, files nothing, lists the unfinished milestones.
    let before = world.value(&["ticket", "list"]).as_array().unwrap().len();
    let unknown = file("example/widgets", &["--milestone", "v9"]).unwrap_err();
    assert_eq!(
        unknown.to_string(),
        "v9 is no milestone of example/widgets; its unfinished milestones: v1"
    );
    let after = world.value(&["ticket", "list"]).as_array().unwrap().len();
    assert_eq!(before, after);
    // Left out: filed, with the line saying so and how to set one.
    let left_out = file("example/widgets", &[]).unwrap();
    assert_eq!(left_out.value["milestone"], Value::Null);
    assert_eq!(left_out.value["milestone_missing"], true);
    let id = left_out.value["id"].as_str().unwrap();
    assert!(
        left_out.text.ends_with(&format!(
            "\n{id} has no milestone: it sorts after every ranked ticket; \
             set one with `yard ticket milestone {id} <name>`"
        )),
        "{}",
        left_out.text
    );
    // A repo with no milestones: filed, and no such line.
    let gadget = file("example/gadgets", &[]).unwrap();
    assert!(!gadget.text.contains("no milestone"), "{}", gadget.text);
    assert!(gadget.value.get("milestone_missing").is_none());
    // A milestone that only example/gadgets has is no milestone of
    // example/widgets: refused, and nothing filed.
    let other = file("example/gadgets", &[]).unwrap();
    world.value(&[
        "ticket",
        "milestone",
        other.value["id"].as_str().unwrap(),
        "vg",
    ]);
    let before = world.value(&["ticket", "list"]).as_array().unwrap().len();
    let cross = file("example/widgets", &["--milestone", "vg"]).unwrap_err();
    assert_eq!(
        cross.to_string(),
        "vg is no milestone of example/widgets; its unfinished milestones: v1"
    );
    let after = world.value(&["ticket", "list"]).as_array().unwrap().len();
    assert_eq!(before, after);
}

#[test]
fn a_finished_milestone_leaves_the_list_and_comes_back_at_its_rank() {
    let world = World::new("move");
    let file = |title: &str, milestone: &str| {
        let ticket = world.new_ticket(title, &[]);
        let id = ticket["id"].as_str().unwrap().to_string();
        world.value(&["ticket", "milestone", &id, milestone]);
        id
    };
    let first = file("A", "v1");
    file("B", "v2");
    world.value(&[
        "ticket", "close", &first, "--note", "done", "--by", "surveyor",
    ]);
    let listed = world.yard(&["milestone", "list"]).unwrap();
    assert_eq!(
        listed.text,
        "example/widgets\n  2. v2  1 open, 0 done\n\
         1 finished milestone not shown; --all lists them"
    );
    assert_eq!(listed.value.as_array().unwrap().len(), 1);
    let all = world.yard(&["milestone", "list", "--all"]).unwrap();
    assert_eq!(
        all.text,
        "example/widgets\n  1. v1  0 open, 1 done\n  2. v2  1 open, 0 done"
    );
    file("C", "v1");
    assert_eq!(
        world.yard(&["milestone", "list"]).unwrap().text,
        "example/widgets\n  1. v1  1 open, 1 done\n  2. v2  1 open, 0 done\n\
         0 finished milestones not shown; --all lists them"
    );
}

#[test]
fn labels_milestones_holds_and_diagnose_first_are_set_shown_and_filtered() {
    let world = World::on(
        "move",
        &testing::full("yard.db").replace(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nsighting_logins = [\"tester\"]\n",
        ),
    );
    let first = world.new_ticket("First", &["--diagnose-first"]);
    assert_eq!(first["diagnose_first"], true);
    world.new_ticket("Second", &[]);
    let ids = |args: &[&str]| {
        let listed = world.value(&[&["ticket", "list"], args].concat());
        let listed = listed.as_array().unwrap().iter();
        listed
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };

    world.value(&["ticket", "label", "t-1", "area:tui"]);
    world.value(&["ticket", "label", "t-1", "bug"]);
    world.value(&["ticket", "label", "t-2", "area:tui"]);
    world.value(&["ticket", "milestone", "t-2", "v0.0.1"]);
    assert_eq!(ids(&["--label", "area:tui"]), ["t-1", "t-2"]);
    assert_eq!(ids(&["--label", "area:tui", "--label", "bug"]), ["t-1"]);
    assert_eq!(ids(&["--label", "area:*"]), Vec::<String>::new());
    assert_eq!(
        ids(&["--label", "area:tui", "--milestone", "v0.0.1"]),
        ["t-2"]
    );
    world.value(&["ticket", "label", "t-1", "bug", "--remove"]);
    assert_eq!(ids(&["--label", "bug"]), Vec::<String>::new());
    world.value(&["ticket", "milestone", "t-2", "--clear"]);
    assert_eq!(ids(&["--milestone", "v0.0.1"]), Vec::<String>::new());

    let ready = || ids(&[]).len() - world.value(&["ticket", "ready"]).as_array().unwrap().len();
    world.value(&[
        "ticket",
        "hold",
        "t-1",
        "--until",
        "2026-12-25",
        "--issue",
        "41",
    ]);
    world.value(&["ticket", "hold", "t-1", "--sighting"]);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    for line in [
        "\nlabels: area:tui",
        "\ndiagnose first",
        "\nheld until 2026-12-25",
        "\nheld until the next sighting on its issue",
        "\nheld until issue #41 closes",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    assert_eq!(ready(), 1);
    let held = world.value(&["ticket", "show", "t-1", "--json"]);
    assert_eq!(
        held["holds"],
        json!([
            {"kind": "date", "until": crate::store::parse_day("2026-12-25").unwrap().0},
            {"kind": "sighting"},
            {"kind": "issue", "issue": 41},
        ])
    );
    world.value(&["ticket", "hold", "t-1", "--clear", "--until"]);
    world.value(&["ticket", "hold", "t-1", "--clear", "--issue", "41"]);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    assert!(!shown.contains("held until 2026"), "{shown}");
    assert!(shown.contains("held until the next sighting"), "{shown}");
    assert_eq!(ready(), 1);
    world.value(&["ticket", "hold", "t-1", "--clear"]);
    assert_eq!(ready(), 0);

    for bad in [
        &["ticket", "hold", "t-1"][..],
        &["ticket", "hold", "t-1", "--until", "2026-02-30"],
        &["ticket", "hold", "t-1", "--until"],
    ] {
        assert!(
            matches!(world.yard(bad), Err(CliError::Usage(_))),
            "{bad:?}"
        );
    }

    // A merge hold leaves the ticket ready and shows who set it and why.
    world.value(&[
        "ticket",
        "hold",
        "t-1",
        "--merge-only",
        "--why",
        "measure first",
        "--by",
        "flywheel",
    ]);
    assert_eq!(ready(), 0);
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    assert!(shown.contains("\nmerge held by flywheel since "), "{shown}");
    assert!(shown.contains(": measure first"), "{shown}");
    // A merge hold takes no start-hold kind, and --why needs it.
    let bad = [
        "yard",
        "--config",
        "c",
        "ticket",
        "hold",
        "t-1",
        "--merge-only",
        "--sighting",
    ];
    assert!(Cli::try_parse_from(bad).is_err());
    // A merge hold's --until is a trigger, never a day.
    let day = [
        "ticket",
        "hold",
        "t-1",
        "--merge-only",
        "--why",
        "x",
        "--until",
        "2026-12-25",
        "--by",
        "flywheel",
    ];
    let said = format!("{:?}", world.yard(&day));
    assert!(said.contains("not a one-shot trigger"), "{said}");
    // A start hold takes its reason; the store test `start_hold_keeps_its_reason`
    // reads back what is recorded.
    world
        .yard(&[
            "ticket",
            "hold",
            "t-1",
            "--why",
            "waiting on a sighting",
            "--sighting",
        ])
        .unwrap();
    // A reason may go with a clear; it is recorded as a ticket.hold_cleared event.
    let clear = [
        "ticket",
        "hold",
        "t-1",
        "--clear",
        "--why",
        "the sighting came in",
        "--sighting",
    ];
    world.yard(&clear).unwrap();
    let cleared = hold_cleared_events(&world);
    assert!(cleared.contains("the sighting came in"), "{cleared}");
    assert!(cleared.contains("--sighting"), "{cleared}");
}

#[test]
fn ticket_new_show_list_and_ready_print_tickets() {
    let world = World::new("new");
    let first = world.new_ticket("First", &[]);
    assert_eq!(
        first,
        json!({
            "id": "t-1",
            "github_issue": 1,
            "repo": "example/widgets",
            "title": "First",
            "body": "",
            "state": "open",
            "kind": "task",
            "internal": false,
            "created_at": 1_000,
            "tier": "normal",
            "filed_by": "unknown",
            "revision": 1,
            "priority": "normal",
            "priority_by": null,
            "priority_why": null,
            "priority_at": null,
            "fixes_main": false,
            "fixes_main_by": null,
            "fixes_main_why": null,
            "fixes_main_at": null,
            "labels": [],
            "milestone": null,
            "branch": null,
            "rounds_before": 0,
            "diagnose_first": false,
            "imported_label": null,
            "outside": false,
            "host_mark": null,
            "not_harness": [],
            "run_mark": false,
            "summary": "S",
            "visible": false,
        })
    );
    let body = world.dir.join("body.md");
    std::fs::write(&body, "Sweep the lot.").unwrap();
    let options = [
        "--body-file",
        body.to_str().unwrap(),
        "--kind",
        "sweep",
        "--internal",
        "--github-issue",
        "12",
        "--blocked-by",
        "1",
        "--by",
        "surveyor",
    ];
    let second = world.new_ticket("Second", &options);
    assert_eq!(second["kind"], "sweep");
    assert_eq!(second["internal"], true);
    assert_eq!(second["github_issue"], 12);
    // The first got its issue when the command ran; the second is
    // internal and has the one it named.
    assert!(
        world
            .store
            .issues_wanted("example/widgets")
            .unwrap()
            .is_empty()
    );
    let filed = world.code_host.issue(IssueNumber(1)).unwrap();
    assert_eq!(filed.title, "First");
    assert!(world.code_host.issue(IssueNumber(2)).is_none());

    let shown = world.yard(&["ticket", "show", "t-2"]).unwrap();
    assert_eq!(shown.value["body"], "Sweep the lot.");
    assert_eq!(shown.value["blocked_by"], json!(["t-1"]));
    assert_eq!(shown.value["spent"]["jobs"], 0);
    assert_eq!(
        shown.text,
        "t-2\topen\tsweep\texample/widgets\tSecond\nsummary: S\nvisible: no\ntier: normal\nfiled by: surveyor\n\
             revision: 1\npriority: normal\nissue: #12\ninternal\nblocked by: t-1\n\nSweep the lot."
    );
    let list = world.yard(&["ticket", "list"]).unwrap();
    assert_eq!(list.value, json!([first, second]));
    assert_eq!(
        list.text,
        "t-1\topen\ttask\texample/widgets\tFirst\nt-2\topen\tsweep\texample/widgets\tSecond"
    );
    let mut ready = first.clone();
    ready["priority_effective"] = json!("normal");
    ready["priority_from"] = json!(null);
    ready["started"] = json!(false);
    ready["untriaged"] = json!(false);
    assert_eq!(world.value(&["ticket", "ready"]), json!([ready]));
}

#[test]
fn a_body_of_dash_is_read_from_stdin() {
    let world = World::new("stdin");
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--body-file",
        "-",
        "--as-is",
    ];
    let ticket = world.yard_with_stdin(&new, "From stdin.\n").unwrap();
    assert_eq!(ticket.value["body"], "From stdin.\n");
    let missing = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--body-file",
    ];
    let error = world
        .yard(&[&missing[..], &["no-such-file"]].concat())
        .unwrap_err();
    assert!(error.to_string().starts_with("body: "), "{error}");
}

#[test]
fn a_failed_issue_filing_leaves_the_ticket_made_and_says_so() {
    let world = World::new("new-unfiled");
    let args = [
        "yard",
        "--config",
        "unused.toml",
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "Unfiled",
        "--as-is",
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    let Command::Ticket {
        command: TicketCommand::New(new),
    } = &cli.command
    else {
        panic!("not a ticket new");
    };
    let made = execute_store_on(
        &cli.command,
        &world.store,
        &world.config,
        &mut "".as_bytes(),
        &|| Ok(()),
        &|_, _| Ok(true),
    )
    .unwrap();
    let told = with_issue(
        &world.store,
        new,
        made,
        || Err("GitHub is down".to_string()),
    )
    .unwrap();
    assert_eq!(told.value["github_issue"], Value::Null);
    // The empty body's own warnings come first.
    let last = told.notes.last().unwrap();
    assert!(last.contains("GitHub is down"), "{:?}", told.notes);
    assert_eq!(
        world.store.issues_wanted("example/widgets").unwrap(),
        vec![TicketId(1)]
    );
}

/// The fixed limit of 80 bounds a title `ticket new`
/// and `ticket edit --title` take, counted in characters, not bytes.
#[test]
fn a_title_over_title_max_is_refused_naming_the_limit_and_the_length() {
    let world = World::new("title-max");
    let fits = "é".repeat(80);
    world.new_ticket(&fits, &[]);
    let long = "a".repeat(81);
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        long.as_str(),
    ];
    let error = world.yard(&new).unwrap_err().to_string();
    assert!(error.contains("81 characters"), "{error}");
    assert!(error.contains("limit of 80"), "{error}");
    assert!(!error.contains("title_max"), "{error}");
    let edit = [
        "ticket", "edit", "t-1", "--at", "1", "--title", &long, "--by", "surveyor",
    ];
    let error = world.yard(&edit).unwrap_err().to_string();
    assert!(error.contains("81 characters"), "{error}");
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert_eq!(shown.value["title"], fits.as_str());
    assert_eq!(shown.value["revision"], 1);
}

/// `ticket new` refuses a ticket without `--summary`, naming the flag, and
/// one that is blank, two lines or over 140 bytes; `--visible` marks it.
/// `ticket edit --summary` and `--visible` change them with no `--at` and no
/// revision, and `ticket show` prints both (descriptions.md, section 3).
#[test]
fn ticket_new_needs_a_summary_and_edit_changes_it_and_the_visible_mark() {
    let world = World::new("summary");
    let bare = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "T",
        "--as-is",
    ];
    let full = ["yard", "--config", "unused.toml"].iter().chain(&bare);
    let error = Cli::try_parse_from(full).unwrap_err().to_string();
    assert!(error.contains("--summary"), "{error}");
    let long = "a".repeat(141);
    for (summary, says) in [
        ("  ", "--summary is blank"),
        ("one\ntwo", "--summary is one line"),
        (long.as_str(), "--summary is at most 140 bytes, not 141"),
    ] {
        let error = world
            .yard(&[&bare[..], &["--summary", summary]].concat())
            .unwrap_err()
            .to_string();
        assert!(error.contains(says), "{error}");
    }
    assert_eq!(world.value(&["ticket", "list"]), json!([]));

    let fits = "a".repeat(140);
    let made = world.value(&[&bare[..], &["--summary", &fits, "--visible"]].concat());
    assert_eq!(made["summary"], fits.as_str());
    assert_eq!(made["visible"], true);
    let quiet = world.new_ticket("Quiet", &[]);
    assert_eq!(quiet["visible"], false);
    let said = world.new_ticket("Said no", &["--visible", "no"]);
    assert_eq!(said["visible"], false);

    world
        .yard(&[
            "ticket",
            "edit",
            "t-1",
            "--summary",
            "The app shows the cost",
            "--visible",
            "no",
            "--by",
            "surveyor",
        ])
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert_eq!(shown.value["summary"], "The app shows the cost");
    assert_eq!(shown.value["visible"], false);
    assert_eq!(shown.value["revision"], 1, "the summary is not brief text");
    assert!(
        shown.text.starts_with(
            "t-1\topen\ttask\texample/widgets\tT\nsummary: The app shows the cost\nvisible: no\n"
        ),
        "{}",
        shown.text
    );
    world
        .yard(&["ticket", "edit", "t-2", "--visible", "--by", "surveyor"])
        .unwrap();
    assert_eq!(world.value(&["ticket", "show", "t-2"])["visible"], true);
    let error = world
        .yard(&[
            "ticket",
            "edit",
            "t-2",
            "--summary",
            &long,
            "--by",
            "surveyor",
        ])
        .unwrap_err()
        .to_string();
    assert!(error.contains("at most 140 bytes"), "{error}");
    let events = world.value(&["events", "t-1"]);
    let marks: Vec<&Value> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["name"] == "ticket.summary")
        .collect();
    assert_eq!(marks.len(), 1, "the filing records none: {events}");
    assert_eq!(marks[0]["payload"]["summary"], fits.as_str());
    assert_eq!(marks[0]["payload"]["visible"], true);
}

#[test]
fn ticket_edit_changes_the_text_at_the_revision_shown_and_show_prints_the_new_one() {
    let world = World::new("edit");
    world.new_ticket("Old", &["--by", "owner"]);
    let edit = |args: &[&str], stdin: &str| {
        let command = [&["ticket", "edit", "t-1"][..], args].concat();
        world.yard_with_stdin(&command, stdin)
    };

    // No --at, or a stale one, is refused naming the current revision.
    let stale = ["--at", "2", "--title", "New", "--by", "surveyor"];
    for args in [&["--title", "New", "--by", "surveyor"][..], &stale] {
        let error = edit(args, "").unwrap_err().to_string();
        assert!(error.contains("at revision 1"), "{error}");
    }
    let edited = edit(
        &["--at", "1", "--body-file", "-", "--by", "flywheel"],
        "A new body.",
    )
    .unwrap();
    assert_eq!(edited.value["name"], "ticket.edited");
    assert_eq!(edited.value["payload"]["by"], "flywheel");
    assert_eq!(edited.value["payload"]["body"], "");
    assert_eq!(edited.text, "t-1 edited by flywheel: now at revision 2");

    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    assert_eq!(shown.value["revision"], 2);
    assert_eq!(shown.value["title"], "Old");
    assert_eq!(shown.value["body"], "A new body.");
    assert!(shown.text.contains("\nrevision: 2\n"), "{}", shown.text);
    // An edit names some text to change.
    let bare = [
        "yard", "--config", "c", "ticket", "edit", "t-1", "--at", "2",
    ];
    assert!(Cli::try_parse_from(bare).is_err());
    let id = TicketId(1);
    let run = world.store.start_run(id, "test").unwrap();
    world.store.new_job(run, id, JobKind::Questions).unwrap();
    let edited = edit(&["--at", "2", "--title", "Revised", "--by", "flywheel"], "").unwrap();
    assert!(
        edited
            .text
            .contains("questions step will read the new text"),
        "{}",
        edited.text
    );
}

#[test]
fn block_and_unblock_edit_edges_and_refuse_a_cycle() {
    let world = World::new("block");
    world.new_ticket("A", &[]);
    world.new_ticket("B", &["--blocked-by", "t-1"]);

    let error = world
        .yard(&["ticket", "block", "t-1", "--by", "2"])
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "ticket t-1 cannot be blocked by t-2: t-2 already waits on t-1"
    );
    assert!(world.yard(&["ticket", "block", "1", "--by", "1"]).is_err());

    let unblocked = world.value(&["ticket", "unblock", "t-2", "--by", "t-1"]);
    assert_eq!(unblocked["blocked_by"], json!([]));
    let blocked = world
        .yard(&["ticket", "block", "t-1", "--by", "t-2"])
        .unwrap();
    assert_eq!(blocked.value["blocked_by"], json!(["t-2"]));
    assert!(blocked.text.ends_with("blocked by: t-2"));
    let ready: Vec<Value> = serde_json::from_value(world.value(&["ticket", "ready"])).unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0]["id"], "t-2");
}

#[test]
fn close_closes_a_ticket_nothing_of_which_is_on_a_host_in_the_command() {
    let world = World::new("close");
    world.new_ticket("A", &[]);
    world.new_ticket("B", &["--blocked-by", "t-1"]);
    let close = [
        "ticket",
        "close",
        "t-1",
        "--note",
        "Won't do: superseded by t-2.",
    ];

    let requested = world
        .yard(&[&close[..], &["--by", "surveyor"]].concat())
        .unwrap();
    assert_eq!(requested.value["name"], "close.requested");
    assert_eq!(
        requested.value["payload"],
        json!({"reason": "Won't do: superseded by t-2.", "by": "surveyor"})
    );
    assert_eq!(requested.text, "t-1 closed");
    assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "closed");
    assert!(world.jobs.started().is_empty());
    let again = world.yard(&[&close[..], &["--by", "surveyor"]].concat());
    assert_eq!(again.unwrap_err().to_string(), "ticket t-1 is closed");
}

/// t-1188: a close with no merge withdraws each question to the owner still
/// waiting on the ticket, keep_list ones included, with the close reason;
/// another ticket's question stays.
#[test]
fn a_close_withdraws_the_owners_waiting_questions_on_the_ticket() {
    use crate::store::{NewPost, PostKind};

    let world = World::new("close-withdraws");
    world.new_ticket("A", &[]);
    world.new_ticket("B", &[]);
    let ask = |ticket: i64, keep_list: bool| {
        let body = json!({"topic": "yard", "keep_list": keep_list, "title": "Test the buttons",
            "context": [], "options": [{"key": "A", "label": "Works", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"});
        world
            .store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(TicketId(ticket)),
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
    };
    let checklist = ask(1, false);
    let keep = ask(1, true);
    let other = ask(2, false);

    world
        .yard(&[
            "ticket",
            "close",
            "t-1",
            "--note",
            "Buttons removed\nby t-3",
            "--by",
            "surveyor",
        ])
        .unwrap();

    for question in [&checklist, &keep] {
        let topic = world.store.topic(question.id).unwrap();
        assert!(!topic.open, "question {} is still waiting", question.id);
        let last = topic.replies.last().unwrap();
        assert_eq!(last.sender, "yardd");
        assert_eq!(last.kind, PostKind::Event);
        assert_eq!(last.body, "Withdrawn: t-1 closed: Buttons removed");
        assert!(
            topic
                .replies
                .iter()
                .all(|post| post.kind != PostKind::Answer)
        );
    }
    assert!(world.store.topic(other.id).unwrap().open);
}

/// t-1188, D-1188-1: the conductor's close of a placed ticket withdraws its
/// waiting questions to the owner; a merged ticket's stay, so a post-merge
/// check survives the merge.
#[test]
fn the_close_steps_withdraw_waiting_questions_and_a_merge_keeps_them() {
    use crate::store::{NewPost, PostKind};

    let world = World::new("close-steps-withdraw");
    world.new_ticket("Merged", &[]);
    world.new_ticket("Abandoned", &[]);
    let ask = |ticket: i64| {
        let body = json!({"topic": "yard", "title": "Check it", "context": [],
            "options": [{"key": "A", "label": "Fine", "recommended": false,
            "for": [], "against": []}], "recommendation": "R"});
        world
            .store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(TicketId(ticket)),
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
            .id
    };
    let (kept, withdrawn) = (ask(1), ask(2));

    world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
    assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "closed");
    assert!(world.store.topic(kept).unwrap().open);

    world
        .store
        .append_event(TicketId(2), "placed", &json!({"host": "lane-host"}))
        .unwrap();
    let close = [
        "ticket",
        "close",
        "t-2",
        "--note",
        "Not needed",
        "--by",
        "surveyor",
    ];
    world.yard(&close).unwrap();
    assert!(
        world.store.topic(withdrawn).unwrap().open,
        "the request alone withdrew it"
    );
    world.yard(&["run", "t-2", "--host", "lane-host"]).unwrap();
    assert_eq!(world.value(&["ticket", "show", "t-2"])["state"], "closed");
    let topic = world.store.topic(withdrawn).unwrap();
    assert!(!topic.open);
    assert_eq!(
        topic.replies.last().unwrap().body,
        "Withdrawn: t-2 closed: Not needed"
    );
}

#[test]
fn status_with_a_role_sets_its_status_and_without_one_needs_yardd() {
    let world = World::new("role-status");
    let set = world
        .yard(&[
            "status",
            "--role",
            "flywheel",
            "--doing",
            "holding t-56",
            "--waiting",
            "CI on t-41",
            "--waiting",
            "t-58's plan",
        ])
        .unwrap();
    assert_eq!(set.text, "flywheel: holding t-56");
    assert_eq!(
        set.value,
        json!({"name": "flywheel", "doing": "holding t-56", "since": 1_000,
               "waiting": ["CI on t-41", "t-58's plan"]})
    );
    assert_eq!(
        world
            .store
            .role_status("flywheel")
            .unwrap()
            .unwrap()
            .waiting,
        ["CI on t-41", "t-58's plan"]
    );
    let unknown = world.yard(&["status", "--role", "owner", "--doing", "x"]);
    assert!(
        unknown
            .unwrap_err()
            .to_string()
            .contains("owner is not a role")
    );
    assert!(matches!(
        world.yard(&["status"]),
        Err(CliError::NeedsService("status"))
    ));
    for args in [
        &["status", "--role", "flywheel"][..],
        &["status", "--doing", "x"],
        &["status", "--waiting", "x"],
    ] {
        let args = ["yard", "--config", "c"].iter().chain(args);
        assert!(Cli::try_parse_from(args).is_err());
    }
}

#[test]
fn status_takes_the_roles_the_config_names() {
    let mut world = World::new("role-status-config");
    let text = testing::full("yard.db")
        + "\n[roles]\nstandup_chair = \"coordinator\"\n\n[roles.coordinator]\n\n[roles.design]\n";
    world.config.roles = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .roles;
    let set = world.yard(&["status", "--role", "coordinator", "--doing", "x"]);
    assert_eq!(set.unwrap().text, "coordinator: x");
    // So do the example's own roles, each with a table.
    let own = world.yard(&["status", "--role", "surveyor", "--doing", "x"]);
    assert_eq!(own.unwrap().text, "surveyor: x");
    let refused = world.yard(&["status", "--role", "nobody", "--doing", "x"]);
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("nobody is not a role")
    );
}

#[test]
fn a_blank_resolution_note_is_refused() {
    for note in ["", "   ", "\n\t"] {
        let args = [
            "yard", "--config", "c", "ticket", "close", "t-1", "--by", "s", "--note", note,
        ];
        let error = Cli::try_parse_from(args).unwrap_err();
        assert!(
            error.to_string().contains("the resolution note is blank"),
            "{error}"
        );
    }
}

#[test]
fn a_close_while_a_pass_runs_ends_that_pass_with_the_claim_lost() {
    let world = World::new("close-claimed");
    world.new_ticket("Work", &[]);
    let close = TicketCommand::Close(TicketCloseArgs {
        ticket: TicketId(1),
        note: "Abandoned.".to_string(),
        into: None,
        split: None,
        by: Some("surveyor".to_string()),
    });
    let jobs = During {
        jobs: &world.jobs,
        during: std::cell::RefCell::new(Some(Box::new(|| {
            ticket_command(
                &close,
                &world.store,
                &world.config,
                &mut "".as_bytes(),
                &|| Ok(()),
            )
            .unwrap();
        }))),
    };
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &jobs,
        git: &world.git,
    };
    let run = Command::Run(RunArgs {
        ticket: TicketId(1),
        host: Some("lane-host".to_string()),
        holder: Some("lane-a".to_string()),
    });

    let error = execute(&run, &env, &mut "".as_bytes()).unwrap_err();

    assert_eq!(
        error.to_string(),
        "lane-a no longer holds the claim on ticket t-1"
    );
    let events: Vec<String> = world
        .store
        .events(TicketId(1))
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(
        events,
        [
            "placed",
            "claim.done",
            "questions.start_head",
            "job.started",
            "close.requested"
        ]
    );
    assert!(world.git.pushed().is_empty());
    assert!(world.code_host.opened().is_empty());
}

/// identities.md section 3, D-162-1: `--direct` hears no worker, so it
/// holds a host that runs through one to the strictest rule, for `run`
/// and for `claim` alike; a ticket marked for another host, or for none,
/// is not run or claimed there.
/// D-378-1: `yard --direct run` and `yard --direct claim` refuse a
/// ticket marked `run`, writing nothing.
#[test]
fn a_direct_run_or_claim_refuses_a_ticket_marked_run() {
    let world = World::new("direct-run-mark");
    world.new_ticket("By hand", &[]);
    world
        .store
        .set_run_mark(TicketId(1), false, "surveyor")
        .unwrap();
    let bar = "t-1 is marked run: roles work it by hand; clear the mark to start a job \
                   (`yard ticket mark t-1 run --clear`)";
    let ran = world.yard(&["run", "t-1"]).unwrap_err().to_string();
    assert!(ran.contains(bar), "{ran}");
    let claimed = world
        .yard(&["claim", "t-1", "--holder", "someone", "--lease-secs", "60"])
        .unwrap_err()
        .to_string();
    assert!(claimed.contains(bar), "{claimed}");
    assert!(!world.store.is_claimed(TicketId(1)).unwrap());
    assert!(world.store.runs(TicketId(1)).unwrap().is_empty());
}

#[test]
fn a_direct_run_or_claim_on_a_worker_host_follows_the_host_marks() {
    let mut world = World::new("direct-marks");
    let path = world.dir.join("yard.toml");
    let text = testing::full("yard.db")
        .replacen(
            "\n[github]\n",
            "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"far.token\"\n\n[github]\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    std::fs::write(&path, text).unwrap();
    world.config = Config::load(&path).unwrap();
    world.store =
        Store::open_configured(&world.config, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
    world.new_ticket("Unmarked", &[]);
    world.new_ticket("Marked", &[]);
    world
        .store
        .set_host_mark(TicketId(2), Some("far-host"), "surveyor")
        .unwrap();

    let run = |ticket: &str, host: &str| {
        world
            .yard(&["run", ticket, "--host", host])
            .unwrap_err()
            .to_string()
    };
    // An unmarked ticket is not run on a host that may take only marked
    // ones, and a marked one on no other host.
    assert!(run("t-1", "far-host").contains("far-host takes only tickets marked host:far-host"));
    assert!(run("t-2", "lane-host").contains("t-2 is marked for host far-host, not lane-host"));
    let claim = |ticket: &str, holder: &str| {
        world
            .yard(&["claim", ticket, "--holder", holder, "--lease-secs", "60"])
            .unwrap_err()
            .to_string()
    };
    assert!(claim("t-1", "run@far-host").contains("t-1 not claimed: far-host takes only"));
    assert!(claim("t-2", "run@lane-host").contains("marked for host far-host, not lane-host"));
    assert!(claim("t-2", "someone").contains("claimed only as run@far-host"));
    // Nothing was written.
    assert!(!world.store.is_claimed(TicketId(1)).unwrap());
    assert!(!world.store.is_claimed(TicketId(2)).unwrap());
    // Its own host's holder claims the marked ticket, and the host that
    // runs in this process takes the unmarked one.
    world
        .yard(&[
            "claim",
            "t-2",
            "--holder",
            "run@far-host",
            "--lease-secs",
            "60",
        ])
        .unwrap();
    world
        .yard(&[
            "claim",
            "t-1",
            "--holder",
            "run@lane-host",
            "--lease-secs",
            "60",
        ])
        .unwrap();
}

#[test]
fn a_second_pass_over_a_ticket_on_one_host_exits_at_once() {
    let world = World::new("two-passes");
    world.new_ticket("Work", &[]);
    let second = std::cell::RefCell::new(None);
    let jobs = During {
        jobs: &world.jobs,
        during: std::cell::RefCell::new(Some(Box::new(|| {
            *second.borrow_mut() = Some(pass(&world, &world.jobs));
        }))),
    };

    let first = pass(&world, &jobs).unwrap();

    let second = second.take().unwrap().unwrap_err();
    assert_eq!(
        second.to_string(),
        "a pass over ticket t-1 is already running on this host"
    );
    assert_eq!(first.code, EXIT_DONE);
    assert_eq!(world.store.runs(TicketId(1)).unwrap().len(), 1);
    // The lock went with the first pass: a later one runs.
    assert!(pass(&world, &world.jobs).is_ok());
}

#[test]
fn a_closing_pass_waits_while_another_pass_holds_the_ticket() {
    let world = World::new("close-waits");
    world.new_ticket("Work", &[]);
    let close = TicketCommand::Close(TicketCloseArgs {
        ticket: TicketId(1),
        note: "Abandoned.".to_string(),
        into: None,
        split: None,
        by: Some("surveyor".to_string()),
    });
    let second = std::cell::RefCell::new(None);
    let jobs = During {
        jobs: &world.jobs,
        during: std::cell::RefCell::new(Some(Box::new(|| {
            ticket_command(
                &close,
                &world.store,
                &world.config,
                &mut "".as_bytes(),
                &|| Ok(()),
            )
            .unwrap();
            *second.borrow_mut() = Some(pass(&world, &world.jobs));
        }))),
    };

    let first = pass(&world, &jobs).unwrap_err();

    let second = second.take().unwrap().unwrap();
    assert_eq!(second.code, EXIT_WAIT);
    assert_eq!(
        second.text,
        "wait at after_merge: another pass over the ticket is running on this host"
    );
    assert!(
        first.to_string().contains("no longer holds the claim"),
        "{first}"
    );
    assert_eq!(world.store.runs(TicketId(1)).unwrap().len(), 1);
    assert!(world.git.removed().is_empty());
    let done = pass(&world, &world.jobs).unwrap();
    assert_eq!(done.code, EXIT_DONE);
    assert_eq!(world.git.removed().len(), 1);
}

/// A valid pipeline that has one review, a code review, and no
/// behaviour review.
const ONE_REVIEW: &str = r#"
[pipeline.default.build]
type = "job"
brief = "build"
done = "check"

[pipeline.default.check]
type = "check"
pass = "review"
fail = "repair"

[pipeline.default.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.default.review]
type = "review"
kind = "code"
approved = "publish"
findings = "fix"

[pipeline.default.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.default.publish]
type = "publish"
done = "wait_ci"

[pipeline.default.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.default.merge]
type = "merge"
"#;

/// Append `event` to t-1's record.
fn append_to_t1(world: &World, event: &Event) {
    let (name, payload) = event.to_record().unwrap();
    world
        .store
        .append_event(TicketId(1), &name, &payload)
        .unwrap();
}

/// pipeline.md, P7: `yard pipeline check` prints each refusal of a
/// file, and with `--against-open` names the open tickets it would park
/// `pipeline_changed`.
#[test]
fn pipeline_check_refuses_a_file_and_lists_the_tickets_it_would_park() {
    let world = World::new("pipeline-check");
    world.new_ticket("Work", &[]);
    // t-1 was placed at the behaviour review, which the file's pipeline
    // does not have.
    append_to_t1(
        &world,
        &Event::TicketPlaced {
            node: "behaviour_review".to_string(),
            by: "role".to_string(),
            decision: "D-1-1".to_string(),
            after_job: None,
        },
    );
    let file = world.dir.join("pipeline.toml");
    std::fs::write(&file, ONE_REVIEW).unwrap();
    let path = file.to_str().unwrap();
    let loaded = world.yard(&["pipeline", "check", path]).unwrap();
    assert!(
        loaded.text.ends_with("1 pipeline and 0 forms load"),
        "{}",
        loaded.text
    );
    let open = world
        .yard(&["pipeline", "check", path, "--against-open"])
        .unwrap();
    assert_eq!(open.value["parks"][0]["ticket"], "t-1");
    assert_eq!(open.value["parks"][0]["node"], "behaviour_review");
    assert!(
        open.text.contains(
            "t-1 (example/widgets): its last node behaviour_review is not in pipeline default"
        ),
        "{}",
        open.text
    );
    // A file with no review: refused, each rule on its line.
    let no_review = ONE_REVIEW
        .split("[pipeline.default.review]")
        .next()
        .unwrap()
        .replace("pass = \"review\"", "pass = \"publish\"")
        + &ONE_REVIEW[ONE_REVIEW.find("[pipeline.default.publish]").unwrap()..];
    std::fs::write(&file, no_review).unwrap();
    let refused = world
        .yard(&["pipeline", "check", path])
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no review node"), "{refused}");
}

/// A ticket whose last result is its check's, its review's or a repair's
/// keeps it when those nodes move into a group (pipeline.md section 1,
/// "Groups"): `--against-open` names no park.
#[test]
fn pipeline_check_against_open_keeps_a_result_whose_node_moved_into_a_group() {
    use crate::types::{CommitSha, JobId, ReviewId};
    let commit = || CommitSha("c1".to_string());
    let results = [
        Event::Checked {
            job: JobId(1),
            commit: commit(),
            receipt: None,
        },
        Event::CheckRepaired {
            job: JobId(1),
            commit: commit(),
            node: None,
        },
        Event::Reviewed {
            node: Some("review".to_string()),
            job: JobId(1),
            review: ReviewId(1),
            commit: commit(),
            findings: Vec::new(),
            kind: crate::store::ReviewKind::Code,
            causes: Vec::new(),
        },
    ];
    let repair = ONE_REVIEW.find("[pipeline.default.repair]").unwrap();
    let review = ONE_REVIEW.find("[pipeline.default.review]").unwrap();
    let grouped = format!("{}{}", &ONE_REVIEW[..repair], &ONE_REVIEW[review..])
        .replace("pass = \"review\"\nfail = \"repair\"\n", "")
        .replace("approved = \"publish\"\nfindings = \"fix\"\n", "")
        .replace("done = \"check\"", "done = \"verdicts\"")
        + "\n[pipeline.default.verdicts]\ntype = \"group\"\n\
           members = [\"check\", \"review\"]\npass = \"publish\"\nfail = \"fix\"\n";
    for (n, event) in results.iter().enumerate() {
        let world = World::new(&format!("pipeline-check-group-{n}"));
        world.new_ticket("Work", &[]);
        append_to_t1(&world, event);
        let file = world.dir.join("pipeline.toml");
        std::fs::write(&file, &grouped).unwrap();
        let open = world
            .yard(&[
                "pipeline",
                "check",
                file.to_str().unwrap(),
                "--against-open",
            ])
            .unwrap();
        assert_eq!(open.value["parks"], serde_json::json!([]), "{}", open.text);
    }
}

/// t-530: a file that renames the build node, its brief kept, would park
/// a ticket whose last result is the build's: `--against-open` names it.
#[test]
fn pipeline_check_against_open_names_a_ticket_whose_job_node_was_renamed() {
    let world = World::new("pipeline-check-rename");
    world.new_ticket("Work", &[]);
    append_to_t1(
        &world,
        &Event::Built {
            job: crate::types::JobId(1),
            commit: crate::types::CommitSha("c1".to_string()),
            node: None,
        },
    );
    let file = world.dir.join("pipeline.toml");
    let path = file.to_str().unwrap();
    std::fs::write(&file, ONE_REVIEW).unwrap();
    let kept = world
        .yard(&["pipeline", "check", path, "--against-open"])
        .unwrap();
    assert_eq!(kept.value["parks"], serde_json::json!([]), "{}", kept.text);
    std::fs::write(
        &file,
        ONE_REVIEW.replace("[pipeline.default.build]", "[pipeline.default.make]"),
    )
    .unwrap();
    let renamed = world
        .yard(&["pipeline", "check", path, "--against-open"])
        .unwrap();
    assert_eq!(renamed.value["parks"][0]["ticket"], "t-1");
    assert_eq!(renamed.value["parks"][0]["node"], "build");
    assert!(
        renamed
            .text
            .contains("t-1 (example/widgets): its last node build is not in pipeline default"),
        "{}",
        renamed.text
    );
}

/// `yard ticket place`: a role puts a ticket at a node of its pipeline
/// under a decision on it, which releases a `pipeline_changed` park; a
/// node the pipeline lacks and a decision on another ticket are refused.
#[test]
fn ticket_place_puts_a_ticket_at_a_node_and_releases_a_pipeline_changed_park() {
    let world = World::new("ticket-place");
    world.new_ticket("Work", &[]);
    world.new_ticket("Other", &[]);
    let on = |ticket| {
        world
            .store
            .record_decision(
                TicketId(ticket),
                crate::store::DecisionKind::Role,
                "Its review node was renamed: place it at the review.",
                None,
                Some("flywheel"),
                None,
            )
            .unwrap()
            .name()
    };
    let decision = on(1);
    let elsewhere = on(2);
    append_to_t1(
        &world,
        &Event::WorktreeMoved {
            commit: crate::types::CommitSha("c1".to_string()),
        },
    );
    append_to_t1(
        &world,
        &Event::Parked(crate::conductor::ParkReport {
            step: crate::conductor::Step::Review,
            reason: ParkReason::PipelineChanged,
            seen: "the ticket's last node, security_review, is gone".to_string(),
            logs: Vec::new(),
        }),
    );
    let place = |node: &str, decision: &str| {
        world.yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                node,
                "--decision",
                decision,
                "--by",
                "flywheel",
            ],
        )
    };
    let error = place("security_review", &decision).unwrap_err().to_string();
    assert!(
        error.contains("pipeline default has no node security_review"),
        "{error}"
    );
    let error = place("merge", &elsewhere).unwrap_err().to_string();
    assert!(error.contains("is not a decision on t-1"), "{error}");
    let placed = place("code_review", &decision).unwrap();
    assert_eq!(placed.value["node"], "code_review");
    let rows = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names[names.len() - 2..], ["ticket.placed", "unparked"]);
    let placed = &rows[rows.len() - 2].payload;
    assert_eq!(placed["node"], "code_review");
    assert_eq!(placed["by"], "flywheel");
    assert_eq!(placed["decision"], decision.as_str());
    // With no park open, a placement releases nothing.
    place("merge", &decision).unwrap();
    let rows = world.store.events(TicketId(1)).unwrap();
    assert_eq!(rows.last().unwrap().name, "ticket.placed");
}

/// A node that needs a commit cannot be placed on an empty record.
#[test]
fn ticket_place_refuses_commit_dependent_nodes_without_a_commit() {
    let world = World::new("ticket-place-no-head");
    world.new_ticket("Work", &[]);
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            crate::store::DecisionKind::Role,
            "Check the existing work.",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap()
        .name();
    for node in [
        "code_review",
        "behaviour_review",
        "second_review",
        "repair",
        "publish",
        "wait_ci",
        "merge",
    ] {
        let before = world.store.events(TicketId(1)).unwrap().len();
        let result = world.yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                node,
                "--decision",
                &decision,
                "--by",
                "flywheel",
            ],
        );
        let error = result.unwrap_err().to_string();
        assert!(error.contains("no recorded commit"), "{node}: {error}");
        assert!(
            error.contains("place it at build instead"),
            "{node}: {error}"
        );
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    }
    world
        .yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                "check",
                "--decision",
                &decision,
                "--by",
                "flywheel",
            ],
        )
        .unwrap();
}

/// t-1773, D-1773-1: a placement at `second_review` on a head that review
/// does not run on is refused with the reason that applies, and writes
/// nothing. On a due, unapproved head it is taken.
#[test]
fn ticket_place_at_a_second_review_the_head_is_not_due_is_refused() {
    use crate::types::CommitSha;

    let world = World::new("ticket-place-second-review");
    world.new_ticket("Work", &[]);
    let decision = world
        .store
        .record_decision(
            TicketId(1),
            crate::store::DecisionKind::Role,
            "Read the head again.",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap()
        .name();
    let head = |name: &str| CommitSha(name.to_string());
    let built = |name: &str| {
        append_to_t1(
            &world,
            &Event::Built {
                node: None,
                job: JobId(1),
                commit: head(name),
            },
        );
    };
    let due = |name: &str, check: &[&str]| {
        append_to_t1(
            &world,
            &Event::SecondReviewDue {
                head: head(name),
                paths: vec!["crates/loop/src/reviewer/mod.rs".to_string()],
                check: check.iter().map(|path| path.to_string()).collect(),
                role: "surveyor".to_string(),
            },
        );
    };
    let place = || {
        world.yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                "second_review",
                "--decision",
                &decision,
                "--by",
                "flywheel",
            ],
        )
    };
    let refused = |reasons: &[&str]| {
        let before = world.store.events(TicketId(1)).unwrap();
        let error = place().unwrap_err().to_string();
        for reason in reasons {
            assert!(error.contains(reason), "{error}");
        }
        assert_eq!(world.store.events(TicketId(1)).unwrap(), before);
    };

    built("c1");
    refused(&["no second_review.due", "touches a named path"]);
    due("c1", &["scripts/check"]);
    refused(&["required check", "yard approve t-1 --head c1"]);
    due("c1", &[]);
    append_to_t1(
        &world,
        &Event::SecondReviewApproved {
            role: "surveyor".to_string(),
            head: head("c1"),
        },
    );
    refused(&["surveyor has approved t-1 at c1"]);
    // A due record of an older head does not make the new one due.
    built("c2");
    refused(&["no second_review.due"]);

    due("c2", &[]);
    place().unwrap();
    let rows = world.store.events(TicketId(1)).unwrap();
    assert_eq!(rows.last().unwrap().name, "ticket.placed");
}

/// t-1231: a role's decision post on a ticket mints a `D-<ticket>-<n>` id
/// that `yard ticket place` accepts.
#[test]
fn a_decision_post_on_a_ticket_can_be_placed() {
    let world = World::new("place-posted-decision");
    world.new_ticket("Work", &[]);
    let posted = world
        .yard_as(
            "flywheel",
            &[
                "post",
                "--from",
                "flywheel",
                "--to",
                "owner",
                "--kind",
                "decision",
                "--ticket",
                "t-1",
                "--text",
                "Run fix before merge.",
            ],
        )
        .unwrap();
    // The minted id prints beside the post's.
    let post = posted.value["id"].as_i64().unwrap();
    assert_eq!(posted.text, post.to_string());
    assert!(posted.notes[0].starts_with("D-1-1: "), "{:?}", posted.notes);
    assert_eq!(posted.value["decision"], "D-1-1");
    // The brief's Amendments carry the decision once, as the post.
    let lines: Vec<String> = crate::conductor::amendment_items(&world.store, TicketId(1))
        .unwrap()
        .into_iter()
        .map(|item| item.line)
        .collect();
    assert_eq!(
        lines,
        [format!("- P-{post} by flywheel: Run fix before merge.")]
    );
    let place = |node: &str, decision: &str| {
        world.yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                node,
                "--decision",
                decision,
                "--by",
                "flywheel",
            ],
        )
    };
    // A post's id is refused, naming the D- form, and writes nothing.
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = place("fix", &format!("P-{post}")).unwrap_err().to_string();
    assert!(error.contains("D-1-<n>"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    let placed = place("fix", "D-1-1").unwrap();
    assert_eq!(placed.value["node"], "fix");
    assert_eq!(placed.value["decision"], "D-1-1");
    append_to_t1(
        &world,
        &Event::WorktreeMoved {
            commit: crate::types::CommitSha("c1".to_string()),
        },
    );
    let placed = place("merge", "D-1-1").unwrap();
    assert_eq!(placed.value["decision"], "D-1-1");
}

/// t-1231: `yard read --decisions --ticket` lists a decision post once, as
/// its post, not again as the `D-` id minted for it.
#[test]
fn a_decision_post_is_listed_once_by_the_ticket_s_decision_read() {
    let world = World::new("posted-decision-read");
    world.new_ticket("Work", &[]);
    let posted = world
        .yard_as(
            "flywheel",
            &[
                "post",
                "--from",
                "flywheel",
                "--to",
                "owner",
                "--kind",
                "decision",
                "--ticket",
                "t-1",
                "--text",
                "Run fix before merge.",
            ],
        )
        .unwrap();
    let post = posted.value["id"].as_i64().unwrap();
    let read = world
        .yard_as("flywheel", &["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    assert_eq!(
        read.text.matches("Run fix before merge.").count(),
        1,
        "{}",
        read.text
    );
    assert!(read.text.contains(&format!("P-{post}")), "{}", read.text);
    assert!(!read.text.contains("D-1-1"), "{}", read.text);
}

/// t-1231: `yard note` records a post and mints no `D-` id.
#[test]
fn a_note_mints_no_decision() {
    let world = World::new("note-mints-none");
    world.new_ticket("Work", &[]);
    world
        .yard_as(
            "flywheel",
            &[
                "note",
                "t-1",
                "--text",
                "Run fix before merge.",
                "--by",
                "flywheel",
            ],
        )
        .unwrap();
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
}

#[test]
fn placing_at_fix_ends_an_earlier_unfinished_check() {
    let world = World::new("place-fix-ends-check");
    world.new_ticket("Work", &[]);
    let ticket = TicketId(1);
    append_to_t1(
        &world,
        &Event::WorktreeMoved {
            commit: crate::types::CommitSha("c1".to_string()),
        },
    );
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let check = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    world.jobs.know(&check.key);
    world.store.set_job_handle(check.id, "job-1").unwrap();
    let decision = world
        .store
        .record_decision(
            ticket,
            crate::store::DecisionKind::Role,
            "Fix the head before checking it again.",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap()
        .name();
    world
        .yard_as(
            "flywheel",
            &[
                "ticket",
                "place",
                "t-1",
                "fix",
                "--decision",
                &decision,
                "--by",
                "flywheel",
            ],
        )
        .unwrap();
    assert!(
        !world
            .store
            .unfinished_jobs(ticket)
            .unwrap()
            .iter()
            .any(|job| job.id == check.id),
        "obsolete check {} remains unfinished after placement at fix; stopped jobs: {:?}",
        check.id,
        world.jobs.stopped(),
    );
}

#[test]
fn check_forget_deletes_the_ticket_s_receipts() {
    let world = World::new("check-forget");
    world.new_ticket("Work", &[]);
    let ticket = TicketId(1);
    let run = world.store.start_run(ticket, "a").unwrap();
    let job = world
        .store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Check)
        .unwrap()
        .id;
    let key = crate::store::ReceiptKey {
        repo: "example/widgets".to_string(),
        tree: "t1".to_string(),
        command_hash: crate::store::command_hash(&["cargo test".to_string()]),
        tools: String::new(),
        host: "a".to_string(),
    };
    world.store.write_receipt(&key, job).unwrap();
    let forgot = world.yard(&["check", "forget", "t-1"]).unwrap();
    assert_eq!(forgot.value, json!({"ticket": "t-1", "forgotten": 1}));
    assert_eq!(forgot.text, "t-1: 1 check receipts deleted");
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    assert_eq!(world.store.receipt(&key, day).unwrap(), None);
}

#[test]
fn claim_prints_the_claim_and_takes_the_ticket_off_the_ready_list() {
    let world = World::new("claim");
    world.new_ticket("Work", &[]);
    let claim = ["claim", "t-1", "--holder", "lane-a", "--lease-secs", "60"];

    let claimed = world.yard(&claim).unwrap();
    assert_eq!(
        claimed.value,
        json!({"ticket": "t-1", "holder": "lane-a", "claimed_at": 1_000, "expires_at": 61_000, "gen": 1})
    );
    assert_eq!(claimed.text, "t-1 claimed by lane-a until 61000");
    assert_eq!(world.value(&["ticket", "ready"]), json!([]));
    let error = world.yard(&claim).unwrap_err();
    assert_eq!(
        error.to_string(),
        "ticket t-1 is claimed by lane-a until 61000"
    );
}

#[test]
fn events_and_ack_print_the_record() {
    let world = World::new("events");
    world.new_ticket("Work", &[]);
    world
        .store
        .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
        .unwrap();
    let ack = world.yard(&["ack", "1", "--by", "flywheel"]).unwrap();
    assert_eq!(ack.value["name"], "rounds.acknowledged");
    assert_eq!(
        ack.text,
        "2\t1000\trounds.acknowledged\t{\"by\":\"flywheel\"}"
    );

    let events = world.yard(&["events", "t-1"]).unwrap();
    assert_eq!(
        events.value,
        json!([
            {"seq": 1, "ticket": "t-1", "name": "push.done", "payload": {"commit": "c1"}, "at": 1_000},
            {"seq": 2, "ticket": "t-1", "name": "rounds.acknowledged", "payload": {"by": "flywheel"}, "at": 1_000},
        ])
    );
    assert_eq!(
        events.text,
        "1\t1000\tpush.done\t{\"commit\":\"c1\"}\n2\t1000\trounds.acknowledged\t{\"by\":\"flywheel\"}"
    );
    assert_eq!(
        world.yard(&["events", "t-999"]).unwrap_err().to_string(),
        "ticket t-999 does not exist"
    );
}

/// D-630-1: `yard approve` records `second_review.approved` only from
/// the repo's `second_review.role` and only for the ticket's pushed head;
/// `ticket show` names a second review wait's cause.
#[test]
fn approve_takes_only_the_role_and_the_pushed_head() {
    let mut world = World::new("approve");
    world.new_ticket("Work", &[]);
    world
        .store
        .append_event(
            TicketId(1),
            "build.done",
            &json!({"job": 1, "commit": "c1"}),
        )
        .unwrap();
    world
        .store
        .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
        .unwrap();
    let refused = world.yard(&["approve", "t-1", "--head", "c1", "--by", "surveyor"]);
    assert!(
        matches!(&refused, Err(CliError::Service(why)) if why.contains("sets no second_review")),
        "{refused:?}"
    );
    world
        .config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .second_review = Some(crate::config::SecondReview {
        paths: vec!["src".to_string()],
        role: "surveyor".to_string(),
        check_paths: Vec::new(),
    });
    let refused = world.yard(&["approve", "t-1", "--head", "c1", "--by", "flywheel"]);
    assert!(
        matches!(&refused, Err(CliError::Service(why)) if why.contains("only surveyor approves")),
        "{refused:?}"
    );
    let refused = world.yard(&["approve", "t-1", "--head", "c0", "--by", "surveyor"]);
    assert!(
        format!("{refused:?}").contains("its current head is c1"),
        "{refused:?}"
    );
    let approved = world
        .yard(&["approve", "t-1", "--head", "c1", "--by", "surveyor"])
        .unwrap();
    assert_eq!(
        approved.text,
        "3\t1000\tsecond_review.approved\t{\"head\":\"c1\",\"role\":\"surveyor\"}"
    );

    // A new local head, not pushed: the old pushed head is no longer the
    // ticket's head, and the new one is not pushed.
    world
        .store
        .append_event(
            TicketId(1),
            "fix.done",
            &json!({"job": 2, "commit": "c2", "round": 1}),
        )
        .unwrap();
    for head in ["c1", "c2"] {
        let refused = world.yard(&["approve", "t-1", "--head", head, "--by", "surveyor"]);
        assert!(refused.is_err(), "{head}: {refused:?}");
    }

    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    world
        .store
        .wait_set(
            TicketId(1),
            &crate::store::Waiting::new(crate::store::Reason::Merge)
                .cause("second_review")
                .detail("surveyor's approval of c1 (`yard approve`)"),
        )
        .unwrap();
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
    let since = crate::store::shown_at(crate::types::Timestamp(0));
    assert!(
        shown.text.contains(&format!(
            "waiting: merge since {since}, cause second_review: surveyor's \
             approval of c1 (`yard approve`)"
        )),
        "{}",
        shown.text
    );
}

#[test]
fn ack_and_approve_do_not_refold_a_long_ticket() {
    let mut world = World::new("bounded-ack-approve");
    world.new_ticket("Work", &[]);
    let id = TicketId(1);
    world
        .config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .second_review = Some(crate::config::SecondReview {
        paths: vec!["src".into()],
        role: "surveyor".into(),
        check_paths: Vec::new(),
    });
    world
        .store
        .append_event(id, "build.done", &json!({"job": 1, "commit": "c1"}))
        .unwrap();
    world
        .store
        .append_event(id, "push.done", &json!({"commit": "c1"}))
        .unwrap();
    world.store.append_event(id, "parked", &json!({
        "step": "fix", "reason": "round_limit", "seen": "round is past max_round", "logs": []
    })).unwrap();
    world
        .store
        .append_event(id, crate::values::constants::SPEND_STOPPED, &json!({}))
        .unwrap();
    for _ in 0..100 {
        world.store.append_event(id, "padding", &json!({})).unwrap();
    }
    let work = crate::store::testing::count_operation(&mut world.store);
    let refused = world.yard(&["ack", "t-1", "--by", "flywheel"]).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("no unpark or ack admits another"),
        "{refused}"
    );
    assert!(work.taken().event_rows < 20, "{:?}", work.taken());
    drop(work);
    let work = crate::store::testing::count_operation(&mut world.store);
    let approved = world
        .yard(&["approve", "t-1", "--head", "c1", "--by", "surveyor"])
        .unwrap();
    assert_eq!(approved.value[0]["name"], "second_review.approved");
    assert!(work.taken().event_rows < 20, "{:?}", work.taken());
}

#[test]
fn run_prints_done_and_exits_zero() {
    let world = World::new("run-done");
    world.new_ticket("Work", &[]);
    let done = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
    assert_eq!(
        (done.value, done.text.as_str(), done.code),
        (json!({"outcome": "done", "alerts": []}), "done", EXIT_DONE)
    );
    assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "closed");
    let events = world.value(&["events", "t-1"]);
    assert_eq!(events[0]["name"], "placed");
    assert_eq!(events[0]["payload"]["host"], "lane-host");
    assert_eq!(events[1]["payload"]["holder"], "run@lane-host");
}

/// D-474-1: a `--direct` run's jobs cannot run `yard job end`, and
/// neither can `yard --direct job end` record one, so a review's result
/// can never reach it. The run stops before the review job, starting
/// none and writing nothing to the record, and `yardd` goes on from
/// there.
#[test]
fn a_direct_run_stops_before_a_review_and_leaves_the_ticket_for_yardd() {
    let world = World::new("run-needs-yardd");
    world.new_ticket("Work", &[]);
    let refused = world.yard(&[
        "job",
        "end",
        "approved",
        "--form",
        "form.json",
        "--job",
        "t-1-review",
    ]);
    assert_eq!(
        refused.unwrap_err().to_string(),
        "job end needs yardd: run it without --direct"
    );
    let unread = [
        JobKind::Diagnose,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
    ];
    world.jobs.unread(&unread);
    let message = "t-1 is at review, which needs yardd: start yardd and it goes on from here";

    let stopped = world.yard(&["run", "t-1", "--host", "lane-host"]);

    assert_eq!(stopped.unwrap_err().to_string(), message);
    let started: Vec<JobKind> = world.jobs.started().iter().map(|spec| spec.kind).collect();
    assert!(
        started.iter().all(|kind| !unread.contains(kind)),
        "{started:?}"
    );
    // The ticket is at review now, with the whole record it has.
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record.iter().map(|event| event.name.as_str()).collect();
    assert!(
        names.iter().all(|name| !name.starts_with("park")
            && !name.starts_with("worktree.")
            && !name.starts_with("tier.")
            && !name.starts_with("review.")),
        "{names:?}"
    );
    // A run of the ticket already at review stops at the same place,
    // starting no job and writing nothing: not one event.
    let again = world.yard(&["run", "t-1", "--host", "lane-host"]);
    assert_eq!(again.unwrap_err().to_string(), message);
    assert_eq!(world.jobs.started().len(), started.len());
    assert_eq!(world.store.events(TicketId(1)).unwrap(), record);
    let runs = world.store.runs(TicketId(1)).unwrap();
    assert_eq!(runs.last().unwrap().outcome.as_deref(), Some("needs_yardd"));
    assert_eq!(world.store.errors_in_a_row(TicketId(1), 0).unwrap(), 0);
    // A runner that reads the review, as yardd's does, goes on from review.
    world.jobs.unread(&[]);
    let done = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
    assert_eq!(done.code, EXIT_DONE);
    let review = &world.jobs.started()[started.len()];
    assert_eq!(review.kind, JobKind::Review);
}

#[test]
fn run_prints_a_wait_and_exits_ten() {
    let world = World::new("run-wait");
    world.new_ticket("Work", &[]);
    world
        .code_host
        .open_with(crate::ports::github::CheckState::Pending);
    let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
    let wait = world.yard(&args).unwrap();
    assert_eq!(wait.code, EXIT_WAIT);
    assert_eq!(wait.value["outcome"], "wait");
    assert_eq!(wait.value["step"], "wait_ci");
    assert!(
        wait.text
            .starts_with("wait at wait_ci: checks are still running"),
        "{}",
        wait.text
    );
}

#[test]
fn run_prints_a_park_report_and_exits_twenty() {
    let world = World::new("run-park");
    world.new_ticket("Work", &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let park = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
    assert_eq!(park.code, EXIT_PARK);
    assert_eq!(park.value["outcome"], "park");
    assert_eq!(park.value["report"]["reason"], "job_failed");
    assert_eq!(
        park.text,
        "park at check: job_failed\nthe local check on c1 failed with no exit recorded\nlogs: logs/job-3.log"
    );
}

#[test]
fn ticket_new_refuses_a_repo_the_config_does_not_name_and_names_those_it_does() {
    let world = World::new("new-refused");
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/other",
        "--summary",
        "S",
        "--title",
        "X",
    ];
    let error = world.yard(&new).unwrap_err();
    assert_eq!(
        error.to_string(),
        "repo example/other is not in the config; the config has: example/widgets"
    );
    assert_eq!(world.value(&["ticket", "list"]), json!([]));
}

/// `ticket new --host` reads the workers yardd hears, so `--direct` refuses
/// it and files nothing; `--help` lists the flag.
#[test]
fn ticket_new_with_a_host_needs_yardd_and_its_help_lists_the_flag() {
    let world = World::new("new-host-direct");
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "X",
    ];
    let error = world.yard(&[&new[..], &["--host", "lane-host"]].concat());
    assert!(
        matches!(error, Err(CliError::NeedsService("ticket new --host"))),
        "{error:?}"
    );
    assert_eq!(world.value(&["ticket", "list"]), json!([]));
    let help = Cli::try_parse_from(["yard", "ticket", "new", "--help"])
        .unwrap_err()
        .to_string();
    assert!(help.contains("--host <HOST>"), "{help}");
}

#[test]
fn run_refuses_a_host_or_repo_the_config_does_not_name() {
    let world = World::new("run-refused");
    world.new_ticket("Work", &[]);
    // Filed before its repo left the config: `ticket new` refuses it now.
    let other = NewTicket {
        github_issue: None,
        repo: "example/other".to_string(),
        title: "X".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&other).unwrap();
    let error = world
        .yard(&["run", "t-1", "--host", "elsewhere"])
        .unwrap_err();
    assert_eq!(error.to_string(), "host elsewhere is not in the config");
    let error = world
        .yard(&["run", "t-2", "--host", "lane-host"])
        .unwrap_err();
    assert_eq!(error.to_string(), "repo example/other is not in the config");
    assert_eq!(world.value(&["events", "t-1"]), json!([]));
}

#[test]
fn run_with_no_host_uses_the_only_host_or_lists_them() {
    let world = World::new("run-no-host");
    world.new_ticket("Work", &[]);
    let done = world.yard(&["run", "t-1"]).unwrap();
    assert_eq!(done.code, EXIT_DONE);
    let events = world.value(&["events", "t-1"]);
    assert_eq!(events[0]["name"], "placed");
    assert_eq!(events[0]["payload"]["host"], "lane-host");
    assert_eq!(events[1]["payload"]["holder"], "run@lane-host");

    let mut two = World::new("run-two-hosts");
    two.new_ticket("Work", &[]);
    let host = two.config.hosts["lane-host"].clone();
    two.config.hosts.insert("other-host".to_string(), host);
    let error = two.yard(&["run", "t-1"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "name the host with --host or YARD_HOST; the config has: lane-host, other-host"
    );
}

/// yardd wires the adapters with its own path. Its lanes' credential
/// helper still runs `yard credential`, since yardd has no such command.
#[test]
fn a_lane_wired_by_yardd_asks_the_yard_beside_it_for_credentials() {
    let dir = temp_dir("helper-binary");
    let key = key_file("cli-helper-binary");
    let text = testing::full("yard.db")
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
        .replacen("\"keys/reviewer.pem\"", &format!("{key:?}"), 1);
    let path = dir.join("yard.toml");
    std::fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    let tokens = TokenCache::default();
    let bin = dir.join("bin");
    let wired = |exe: &str| {
        let live = live_ports(&config, &bin.join(exe), None, &tokens).unwrap();
        live.git.yard
    };
    assert_eq!(wired("yardd"), Some(bin.join("yard")));
    assert_eq!(wired("yard"), Some(bin.join("yard")));
    let _ = std::fs::remove_file(&key);
}

/// `ticket close --into` through the command: the flake ticket's test is
/// tracked on the target, so two later sightings file nothing and are noted
/// there, and the close records the target as `into`.
#[test]
fn closing_a_flake_ticket_into_another_files_nothing_on_later_sightings() {
    use crate::store::Held;
    use std::time::Duration;

    let world = World::new("close-into-flake");
    world.new_ticket("Work", &[]);
    world.new_ticket("Flaky test: a", &[]);
    world.new_ticket("Covers it", &[]);
    let lease = Duration::from_secs(60);
    world.store.claim(TicketId(1), "lane-a", lease).unwrap();

    let closed = world
        .yard(&[
            "ticket", "close", "t-2", "--into", "t-3", "--note", "Covered.", "--by", "surveyor",
        ])
        .unwrap();
    assert_eq!(closed.text, "t-2 closed");
    let events = world.store.events(TicketId(2)).unwrap();
    let asked = events.iter().find(|e| e.name == "close.requested").unwrap();
    assert_eq!(asked.payload["into"], json!(TicketId(3)));

    for commit in ["c1", "c2"] {
        let held = Held {
            ticket: TicketId(1),
            holder: "lane-a",
            lease,
        };
        let new = crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Flaky test: a".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            tier: crate::types::Tier::Normal,
            blocked_by: vec![],
        };
        let file = [("a".to_string(), new)];
        let seen = [(
            "flake.seen".to_string(),
            json!({"test": "a", "commit": commit}),
        )];
        let filed = world
            .store
            .file_seen_before(held, "flake.seen", "flake.filed", &file, &seen)
            .unwrap();
        assert!(filed.is_empty());
    }
    let noted = world.store.events(TicketId(3)).unwrap();
    let noted = noted.iter().filter(|e| e.name == "flake.sighted").count();
    assert_eq!(noted, 2);
    assert!(world.store.ticket(TicketId(4)).is_err());
}

/// `--direct run` reads the limits in force, `yard set` values over the
/// file: two refused merges park the ticket under a stored
/// `limits.merge_refusals` of 2, where the file's own limit still merges.
#[test]
fn a_direct_run_reads_a_set_limit_not_the_files() {
    use crate::conductor::Event;
    use crate::ports::github::CheckState;
    use crate::types::{CommitSha, PrNumber};

    let refused = |count| Event::MergeRefused {
        commit: CommitSha("c".to_string()),
        message: "Base branch was modified".to_string(),
        count,
    };
    let at_merge = |name: &str, set: bool| {
        let world = World::new(name);
        world.new_ticket("Work", &[]);
        world.code_host.open_with(CheckState::Pending);
        let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
        let waiting = world.yard(&args).unwrap();
        assert_eq!(waiting.value["step"], "wait_ci", "{}", waiting.text);
        let events = world.store.events(TicketId(1)).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), green).unwrap();
        for count in 1..=2 {
            let (event, payload) = refused(count).to_row().unwrap();
            world
                .store
                .append_event(TicketId(1), &event, &payload)
                .unwrap();
        }
        if set {
            assert!(world.config.limits.merge_refusals > 2);
            crate::settings::set(
                &world.config,
                &world.store,
                "limits.merge_refusals",
                Some("2"),
                "flywheel",
                "fewer refused merges before a park",
            )
            .unwrap();
        }
        world.yard(&args).unwrap()
    };

    let file = at_merge("direct-limit-file", false);
    assert_eq!(file.code, EXIT_DONE, "{}", file.text);
    let set = at_merge("direct-limit-set", true);
    assert_eq!(set.code, EXIT_PARK, "{}", set.text);
    assert_eq!(set.value["report"]["reason"], "merge_refused");
}

/// yardd's pass start reads the same limits: `LiveLanes::pass_through`, the
/// path `LiveLanes::pass` takes, over fake git and GitHub. A stored
/// `limits.merge_refusals` of 2 parks the ticket at its merge after two
/// refusals; the file's own limit still merges it.
#[test]
fn a_yardd_pass_reads_a_set_limit_not_the_files() {
    use crate::conductor::{Event, Outcome, ParkReason};
    use crate::ports::github::CheckState;
    use crate::service::{LiveLanes, Shared};
    use crate::types::{CommitSha, PrNumber};

    let at_merge = |name: &str, set: bool| {
        let world = World::new(name);
        world.new_ticket("Work", &[]);
        world.code_host.open_with(CheckState::Pending);
        let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
        let waiting = world.yard(&args).unwrap();
        assert_eq!(waiting.value["step"], "wait_ci", "{}", waiting.text);
        let events = world.store.events(TicketId(1)).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), green).unwrap();
        for count in 1..=2 {
            let refused = Event::MergeRefused {
                commit: commit.clone(),
                message: "Base branch was modified".to_string(),
                count,
            };
            let (event, payload) = refused.to_row().unwrap();
            world
                .store
                .append_event(TicketId(1), &event, &payload)
                .unwrap();
        }
        if set {
            assert!(world.config.limits.merge_refusals > 2);
            crate::settings::set(
                &world.config,
                &world.store,
                "limits.merge_refusals",
                Some("2"),
                "flywheel",
                "fewer refused merges before a park",
            )
            .unwrap();
        }
        let lanes = LiveLanes {
            config: world.config.clone().into(),
            yard: std::path::PathBuf::from("yard"),
            workers: Default::default(),
            tokens: Default::default(),
            lane_tokens: Default::default(),
        };
        let shared = Shared::new(1);
        lanes
            .pass_through(
                TicketId(1),
                &shared,
                Some((&world.code_host, &world.git)),
                &|jobs| Box::new(jobs),
            )
            .unwrap()
    };

    let file = at_merge("yardd-limit-file", false);
    assert_eq!(file.outcome, Outcome::Done, "{file:?}");
    let set = at_merge("yardd-limit-set", true);
    match &set.outcome {
        Outcome::Park(report) => assert_eq!(report.reason, ParkReason::MergeRefused),
        other => panic!("{other:?}"),
    }
}

/// `--direct run` and yardd's pass start hand the conductor the same
/// settings for the same config and store: every key the conductor reads,
/// on a config that sets each, with a `yard set` limit over it. Each path
/// is run as production runs it, and the config its conductor holds is read.
#[test]
fn both_production_paths_hand_the_conductor_the_same_settings() {
    use crate::conductor::settings::testing::seen;
    use crate::conductor::settings_tests::{every_key_text, read};
    use crate::service::{LiveLanes, Shared};

    let repo = "example/widgets";
    let started = |name: &str, yardd: bool| {
        let world = World::on(name, &every_key_text());
        world.new_ticket("Work", &[]);
        assert_eq!(world.config.limits.pass_errors, 4);
        crate::settings::set(
            &world.config,
            &world.store,
            "limits.pass_errors",
            Some("2"),
            "flywheel",
            "fewer failed passes before a park",
        )
        .unwrap();
        let _ = seen();
        if yardd {
            let lanes = LiveLanes {
                config: world.config.clone().into(),
                yard: std::path::PathBuf::from("yard"),
                workers: Default::default(),
                tokens: Default::default(),
                lane_tokens: Default::default(),
            };
            let shared = Shared::new(1);
            let ports = Some((&world.code_host as &dyn GitHub, &world.git as &dyn Git));
            let _ = lanes.pass_through(TicketId(1), &shared, ports, &|jobs| Box::new(jobs));
        } else {
            let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
            let _ = world.yard(&args);
        }
        let config = seen().expect("the pass ran a conductor");
        let expected = crate::conductor::settings::in_force(&world.config, &world.store).unwrap();
        (read(&config, repo), read(&expected, repo))
    };
    let (direct, direct_expected) = started("parity-direct", false);
    let (yardd, yardd_expected) = started("parity-yardd", true);
    assert_eq!(direct, direct_expected);
    assert_eq!(yardd, yardd_expected);
    // The brief folders sit under each world's own directory; every other
    // value is the same for the same config and store.
    let (mut direct, mut yardd) = (direct, yardd);
    let same = crate::briefs::Briefs::new(std::path::Path::new("/same"), None);
    direct.briefs = same.clone();
    yardd.briefs = same;
    assert_eq!(direct, yardd);
    // Not the fallbacks: the file's values and the stored limit.
    assert_eq!(
        direct_expected.check_timeout,
        std::time::Duration::from_secs(900)
    );
    assert_eq!(direct_expected.limits.pass_errors, 2);
}

/// t-1049: admin passes every role check (identities.md), so `yard approve`
/// as admin records the second review.
#[test]
fn approve_as_admin_records_the_second_review() {
    let mut world = World::new("approve-admin");
    world.new_ticket("Work", &[]);
    world
        .store
        .append_event(
            TicketId(1),
            "build.done",
            &json!({"job": 1, "commit": "c1"}),
        )
        .unwrap();
    world
        .store
        .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
        .unwrap();
    world
        .config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .second_review = Some(crate::config::SecondReview {
        paths: vec!["src".to_string()],
        role: "surveyor".to_string(),
        check_paths: Vec::new(),
    });
    let approved = world.yard(&["approve", "t-1", "--head", "c1", "--by", "admin"]);
    assert!(approved.is_ok(), "{approved:?}");
    // The record names admin as the one who approved.
    assert_eq!(
        approved.unwrap().text,
        "3\t1000\tsecond_review.approved\t{\"head\":\"c1\",\"role\":\"admin\"}"
    );
    // Another role is still refused.
    let refused = world.yard(&["approve", "t-1", "--head", "c1", "--by", "flywheel"]);
    assert!(
        matches!(&refused, Err(CliError::Service(why)) if why.contains("only surveyor approves")),
        "{refused:?}"
    );
}

/// A world whose ticket t-1 is parked `too_big`.
fn parked_too_big(name: &str) -> World {
    let world = World::new(name);
    world.new_ticket("Work", &[]);
    world
        .store
        .append_event(
            TicketId(1),
            "parked",
            &json!({"step": "build", "reason": "too_big", "seen": "s", "logs": []}),
        )
        .unwrap();
    world
}

/// t-1049: admin passes the taker's check at a `too_big` park, so
/// `unpark --ruling` as admin records the ruling, by admin, and unparks;
/// another role is still refused.
#[test]
fn a_too_big_ruling_as_admin_rules_the_ticket_whole() {
    let world = parked_too_big("too-big-admin");
    let refused = world.yard(&["unpark", "t-1", "--by", "switchyard", "--ruling", "whole"]);
    assert!(
        format!("{refused:?}").contains("its park's taker, rules that it stays whole"),
        "{refused:?}"
    );
    let ruled = world.yard(&["unpark", "t-1", "--by", "admin", "--ruling", "whole"]);
    assert!(ruled.is_ok(), "{ruled:?}");
    let record = world.store.events(TicketId(1)).unwrap();
    let whole = record
        .iter()
        .find(|row| row.name == crate::store::TICKET_WHOLE)
        .expect("a ticket.whole event");
    assert_eq!(whole.payload["by"], "admin");
    assert!(
        record.iter().any(|row| row.name == "unparked"),
        "{record:?}"
    );
}

#[test]
fn split_by_hand_carries_parent_merge_hold_to_slices() {
    let world = parked_too_big("split-merge-hold");
    let parent = TicketId(1);
    world
        .store
        .set_merge_hold(parent, true, "admin", Some("migration pending"))
        .unwrap();
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let filed = world
        .store
        .split_by_hand(parent, "admin", &json!([slice("a"), slice("b")]))
        .unwrap();
    for id in filed {
        let hold = world
            .store
            .merge_hold(id)
            .unwrap()
            .expect("slice inherits merge hold");
        assert_eq!(
            (hold.by.as_str(), hold.why.as_str()),
            ("admin", "migration pending")
        );
        let events = world.store.events(id).unwrap();
        let event = events
            .iter()
            .find(|event| event.name == "ticket.merge_hold")
            .unwrap();
        assert_eq!(
            event.payload,
            json!({"by": "admin", "set": true, "why": "migration pending"})
        );
    }
}

/// t-1049: admin passes the taker's check for a split by hand at a
/// `too_big` park; another role is still refused.
#[test]
fn a_split_by_hand_as_admin_files_the_slices() {
    let world = parked_too_big("too-big-split-admin");
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let slices = json!([slice("a"), slice("b")]);
    let refused = world
        .store
        .split_by_hand(TicketId(1), "switchyard", &slices);
    assert!(
        format!("{refused:?}").contains("its park's taker, splits it"),
        "{refused:?}"
    );
    let filed = world.store.split_by_hand(TicketId(1), "admin", &slices);
    assert_eq!(filed.unwrap().len(), 2);
}

/// A `too_big` park handed on with `yard park move` is ruled and split by
/// the role holding it, not by the role the config now routes it to.
#[test]
fn a_moved_too_big_park_is_ruled_and_split_by_the_role_that_holds_it() {
    let world = parked_too_big("too-big-moved");
    let routed = world
        .store
        .open_park(TicketId(1))
        .unwrap()
        .unwrap()
        .addressee;
    let holder = if routed == "switchyard" {
        "surveyor"
    } else {
        "switchyard"
    };
    world
        .store
        .move_park(TicketId(1), holder, &routed, Some("not mine"), || Ok(()))
        .unwrap();
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let slices = json!([slice("a"), slice("b")]);
    let refused = world.store.split_by_hand(TicketId(1), &routed, &slices);
    assert!(
        format!("{refused:?}").contains(&format!("only {holder}, its park's taker")),
        "{refused:?}"
    );
    let ruling = world.yard(&["unpark", "t-1", "--by", &routed, "--ruling", "whole"]);
    assert!(
        format!("{ruling:?}").contains(&format!("only {holder}, its park's taker")),
        "{ruling:?}"
    );
    assert_eq!(
        world
            .store
            .split_by_hand(TicketId(1), holder, &slices)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn split_slice_jobs_receive_parent_body_and_decision() {
    let world = parked_too_big("split-parent-brief");
    let parent = TicketId(1);
    let revision = world.store.ticket(parent).unwrap().revision;
    world
        .store
        .edit_ticket(
            parent,
            &crate::store::TicketEdit {
                at: Some(revision),
                title: None,
                body: Some("## Problem\n\nA problem.\n\n## After\n\nPARENT DESIGN RULE.\n"),
                by: "admin",
                running: true,
            },
        )
        .unwrap();
    world
        .store
        .record_decision(
            parent,
            crate::store::DecisionKind::Owner,
            "PARENT DECISION RULE",
            None,
            Some("owner"),
            None,
        )
        .unwrap();
    world
        .store
        .record_decision(
            parent,
            crate::store::DecisionKind::Owner,
            "SECOND PARENT RULE",
            None,
            Some("owner"),
            None,
        )
        .unwrap();
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let filed = world
        .store
        .split_by_hand(parent, "admin", &json!([slice("a"), slice("b")]))
        .unwrap();
    world
        .store
        .record_decision(
            parent,
            crate::store::DecisionKind::Owner,
            "LATER PARENT RULE",
            None,
            Some("owner"),
            None,
        )
        .unwrap();
    for slice in &filed {
        let _ = drive_ticket(&world, *slice);
    }
    let jobs = world.jobs.started();
    assert!(!jobs.is_empty(), "no jobs started");
    for slice in &filed {
        for kind in [JobKind::Questions, JobKind::Build] {
            assert!(
                jobs.iter()
                    .any(|job| job.ticket == *slice && job.kind == kind),
                "missing {kind:?} job for {slice}"
            );
        }
    }
    for job in jobs.iter().filter(|job| filed.contains(&job.ticket)) {
        assert!(
            job.brief.contains("PARENT DESIGN RULE"),
            "missing parent body: {}",
            job.brief
        );
        assert!(
            job.brief.contains("PARENT DECISION RULE"),
            "missing parent decision: {}",
            job.brief
        );
        assert!(
            job.brief.contains("LATER PARENT RULE"),
            "missing later decision: {}",
            job.brief
        );
        assert!(job.brief.contains("## Parent ticket t-1"));
        assert!(job.brief.contains("D-1-1 (owner): PARENT DECISION RULE"));
        assert!(job.brief.contains("D-1-2 (owner): SECOND PARENT RULE"));
        assert!(job.brief.contains("D-1-3 (owner): LATER PARENT RULE"));
        assert!(job.brief.contains("### Parent decisions (t-1)"));
    }
}

/// t-1109: a slice is filed with the parent's `host:` and `not-harness:` marks.
#[test]
fn a_split_slices_carry_the_parents_marks() {
    let world = parked_too_big("split-marks");
    world
        .store
        .set_host_mark(TicketId(1), Some("mac"), "admin")
        .unwrap();
    world
        .store
        .set_not_harness(TicketId(1), "claude", false, "admin")
        .unwrap();
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let filed = world
        .store
        .split_by_hand(TicketId(1), "admin", &json!([slice("a"), slice("b")]))
        .unwrap();
    for id in filed {
        let ticket = world.store.ticket(id).unwrap();
        assert_eq!(ticket.host_mark.as_deref(), Some("mac"), "{id:?}");
        assert_eq!(ticket.not_harness, vec!["claude".to_string()], "{id:?}");
    }
}

/// t-1250: a slice's body carries the parent's problem, under its own
/// heading.
#[test]
fn a_split_slices_carry_the_parents_problem() {
    let world = parked_too_big("split-problem");
    let revision = world.store.ticket(TicketId(1)).unwrap().revision;
    let body = "## Problem\n\nThe test file is 2430 lines and every ticket conflicts in it.\n\n\
                ## Done when\n\n- [ ] split\n";
    world
        .store
        .edit_ticket(
            TicketId(1),
            &crate::store::TicketEdit {
                at: Some(revision),
                title: None,
                body: Some(body),
                by: "admin",
                running: true,
            },
        )
        .unwrap();
    world.store.label(TicketId(1), "area:app", false).unwrap();
    let slice = |title: &str| json!({"title": title, "body": "Do part.", "leaves": "main green"});
    let filed = world
        .store
        .split_by_hand(TicketId(1), "admin", &json!([slice("a"), slice("b")]))
        .unwrap();
    for id in filed {
        // P-9740: a slice keeps the parent's labels too.
        let labels = world.store.ticket(id).unwrap().labels;
        assert_eq!(labels, vec!["area:app".to_string()], "{id:?}");
        let slice_body = world.store.ticket(id).unwrap().body;
        assert!(
            slice_body.ends_with(
                "## The problem of the ticket this was split from\n\n\
                 The test file is 2430 lines and every ticket conflicts in it."
            ),
            "{id:?}: {slice_body}"
        );
    }
}

/// A slice keeps its own `## Problem` as written, with the parent's at the
/// end unless the two are the same text.
#[test]
fn a_split_slice_keeps_its_own_problem_apart_from_the_parents() {
    let world = parked_too_big("split-own-problem");
    let revision = world.store.ticket(TicketId(1)).unwrap().revision;
    let body = "## Problem\n\nThe test file is 2430 lines.\n\n## Done when\n\n- [ ] split\n";
    world
        .store
        .edit_ticket(
            TicketId(1),
            &crate::store::TicketEdit {
                at: Some(revision),
                title: None,
                body: Some(body),
                by: "admin",
                running: true,
            },
        )
        .unwrap();
    let same = json!({"title": "a", "leaves": "main green",
        "body": "## Problem\n\nThe test file is 2430 lines.\n\n## After this\n\nShort files."});
    let own = json!({"title": "b", "leaves": "main green",
        "body": "## Problem\n\nThis part is slow.\n\n## Done when\n\n- [ ] Speed it."});
    let filed = world
        .store
        .split_by_hand(TicketId(1), "admin", &json!([same, own]))
        .unwrap();
    let first = world.store.ticket(filed[0]).unwrap().body;
    assert!(!first.contains("split from"), "{first}");
    let second = world.store.ticket(filed[1]).unwrap().body;
    assert!(
        second.starts_with("## Problem\n\nThis part is slow."),
        "{second}"
    );
    assert!(
        second.ends_with("split from\n\nThe test file is 2430 lines."),
        "{second}"
    );
}

/// A filer can override opening warnings; editing still only warns.
#[test]
fn ticket_new_and_edit_warn_about_the_opening_parts() {
    let world = World::new("opening-warnings");
    let plain = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.\n";
    let long = plain.replace("It breaks.", &"x".repeat(601));
    let coded = plain.replace("It works.", "See src/cli.rs.");
    let cases = [
        (plain, None),
        (
            "## Problem\n\nIt breaks.\n",
            Some("`## After this` is missing"),
        ),
        (long.as_str(), Some("`## Problem` is 601 characters")),
        (
            coded.as_str(),
            Some("`## After this` holds code (src/cli.rs)"),
        ),
    ];
    let path = world.dir.join("body.md");
    let file = path.to_str().unwrap().to_string();
    let faulty = "## Problem\n\nSee src/cli.rs.\n";
    std::fs::write(&path, faulty).unwrap();
    let args = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "t",
        "--summary",
        "s",
        "--body-file",
        &file,
    ];
    let error = world.yard(&args).unwrap_err().to_string();
    assert!(
        error.contains("`## Problem` holds code (src/cli.rs)"),
        "{error}"
    );
    assert!(error.contains("`## After this` is missing"), "{error}");
    assert!(error.contains("--as-is"), "{error}");
    assert!(
        world
            .store
            .list_tickets_where(&[], None)
            .unwrap()
            .is_empty()
    );
    assert!(world.code_host.issue(IssueNumber(1)).is_none());
    let mut overridden = args.to_vec();
    overridden.push("--as-is");
    let filed = world.yard(&overridden).unwrap();
    assert_eq!(filed.notes.len(), 2, "{:?}", filed.notes);
    let id: TicketId = filed.value["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(world.store.ticket(id).unwrap().body, faulty);

    for (body, warned) in cases {
        std::fs::write(&path, body).unwrap();
        let mut args = vec![
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "t",
            "--summary",
            "s",
            "--body-file",
            &file,
        ];
        if warned.is_some() {
            args.push("--as-is");
        }
        let out = world.yard(&args).unwrap();
        let id: TicketId = out.value["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(world.store.ticket(id).unwrap().body, body);
        let edit = world
            .yard(&[
                "ticket",
                "edit",
                &id.to_string(),
                "--at",
                "1",
                "--body-file",
                &file,
                "--by",
                "admin",
            ])
            .unwrap();
        for notes in [out.notes, edit.notes] {
            match warned {
                None => assert!(notes.is_empty(), "{notes:?}"),
                Some(text) => assert!(notes.len() == 1 && notes[0].contains(text), "{notes:?}"),
            }
        }
    }
    let flake = world
        .store
        .new_ticket_moved_by(
            Some(crate::store::YARDD),
            &crate::store::testing::new_ticket("flake", &[]),
            &crate::store::Moved::default(),
        )
        .unwrap();
    std::fs::write(&path, "a test failed in src/cli.rs").unwrap();
    let edit = world
        .yard(&[
            "ticket",
            "edit",
            &flake.id.to_string(),
            "--at",
            "1",
            "--body-file",
            &file,
            "--by",
            "admin",
        ])
        .unwrap();
    assert!(edit.notes.is_empty(), "{:?}", edit.notes);
}

#[test]
fn a_date_hold_ends_at_midnight_in_the_owners_zone_and_an_older_one_shows_its_time() {
    let world = World::new("hold-zone");
    world.clock.set_los_angeles();
    world
        .clock
        .step(crate::store::parse_at("2026-12-24T12:00Z").unwrap());
    let held = |title: &str| {
        let id = crate::store::testing::ticket(&world.store, title, &[]).id;
        id.to_string()
    };
    let new = held("new");
    world.value(&["ticket", "hold", &new, "--until", "2026-12-26"]);
    let shown = world.yard(&["ticket", "show", &new]).unwrap().text;
    assert!(shown.contains("\nheld until 2026-12-26"), "{shown}");
    assert!(!shown.contains("2026-12-26 "), "{shown}");
    let until = crate::store::parse_at("2026-12-26T08:00Z").unwrap().0;
    let json = world.value(&["ticket", "show", &new, "--json"]);
    assert_eq!(json["holds"], json!([{"kind": "date", "until": until}]));

    // A hold stored before, ending at 00:00 UTC, keeps its instant.
    let old = held("old");
    world.clock.set_utc_offset(0);
    world.value(&["ticket", "hold", &old, "--until", "2026-12-26"]);
    world.clock.set_los_angeles();
    let shown = world.yard(&["ticket", "show", &old]).unwrap().text;
    assert!(
        shown.contains("\nheld until 2026-12-25 4:00 pm PST"),
        "{shown}"
    );
}

/// t-1964: the pass waiting on a check a placement superseded goes on to the
/// fix. Its wait fails and the check will not stop, so it is not ended as if
/// it had: it keeps its row, and so its slot.
#[test]
fn a_pass_goes_on_to_the_fix_when_a_placement_supersedes_its_check() {
    let world = World::new("place-fix-under-check");
    world.new_ticket("Work", &[]);
    let ticket = TicketId(1);
    let database = world.config.database.clone();
    let open = move || {
        let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(2_000)));
        Store::open(&database, clock).unwrap()
    };
    let place = open.clone();
    world.jobs.on_start(JobKind::Check, move |_| {
        let store = place();
        let by = Some("flywheel");
        let kind = crate::store::DecisionKind::Role;
        let decision = store
            .record_decision(ticket, kind, "Fix it first.", None, by, None)
            .unwrap()
            .name();
        store
            .place_ticket_ending_checks(ticket, "fix", "flywheel", &decision, true, |_| Ok(()))
            .unwrap();
    });
    // The questions and the build are waited on, then the check's wait fails.
    world.jobs.drop_host_after_waits(2);
    world.jobs.fail_next_stop();
    let unfinished = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = unfinished.clone();
    world.jobs.on_start(JobKind::Fix, move |_| {
        let jobs = open().unfinished_jobs(ticket).unwrap();
        seen.lock().unwrap().extend(jobs.iter().map(|job| job.kind));
    });

    let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
    let ran = world.yard(&args).unwrap();

    assert!(
        unfinished.lock().unwrap().contains(&JobKind::Check),
        "{}",
        ran.text
    );
    let record = world.store.events(ticket).unwrap();
    for name in ["parked", "job.retried", "check.failed"] {
        let found = record.iter().any(|event| event.name == name);
        assert!(!found, "{name}: {}", ran.text);
    }
}

/// `--until ticket:<n>:closed` is a wait on another ticket, not a day: the
/// refusal names the command that makes this ticket wait for it.
#[test]
fn start_hold_until_a_ticket_closes_names_the_block_command() {
    let world = World::new("hold-until-ticket");
    world.new_ticket("First", &[]);
    world.new_ticket("Second", &[]);
    let error = world
        .yard(&["ticket", "hold", "t-1", "--until", "ticket:2:closed"])
        .err()
        .unwrap();
    assert!(matches!(error, CliError::Usage(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("yard ticket block t-1 --by t-2"), "{text}");
}

/// A check run on a rented machine must say so and what it cost, or the owner
/// cannot tell what the machines are worth.
#[test]
fn ticket_show_says_which_machine_ran_a_check_and_its_cost() {
    let world = World::new("show-check-machine");
    world.new_ticket("Typo", &["--by", "surveyor"]);
    let head = "0123456789abcdef";
    let reserved = |key: &str| {
        let payload = serde_json::json!({
            "key": key, "machine": "yard-check-1", "head": head, "base": "b",
            "max_seconds": 5400, "hourly_dollars": 0.036, "dollars": 0.054,
        });
        let name = "check_machine.reserved";
        world
            .store
            .append_event(TicketId(1), name, &payload)
            .unwrap();
    };
    reserved("t-1-check-1");
    let usage = serde_json::json!({
        "key": "t-1-check-1", "machine": "yard-check-1",
        "seconds": 900, "dollars": 0.12, "result": "pass",
    });
    let name = "check_machine.usage";
    world.store.append_event(TicketId(1), name, &usage).unwrap();
    reserved("t-1-check-2");
    let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
    assert!(
        shown.contains(
            "\ncheck of 012345678 on yard-check-1: pass, 900 s, $0.12\
             \ncheck of 012345678 on yard-check-1: running"
        ),
        "{shown}"
    );
}

#[test]
fn a_bare_date_hold_replies_with_the_full_time_it_starts() {
    let world = World::new("bare-date-reply");
    world.new_ticket("Held", &[]);
    let set = world
        .yard(&["ticket", "hold", "t-1", "--until", "2027-01-07"])
        .unwrap()
        .text;
    assert!(set.contains("held until 2027-01-07 12:00 am"), "{set}");

    // An ambiguous clock time is refused with one valid example.
    let bad = world
        .yard(&["ticket", "hold", "t-1", "--until", "1:00 pm PST"])
        .unwrap_err()
        .to_string();
    assert!(bad.contains("2027-01-07"), "{bad}");
}

#[test]
fn clearing_a_hold_records_the_dates_it_removed_and_no_absent_hold() {
    let world = World::new("clear-records");
    world.new_ticket("Held", &[]);
    world.value(&["ticket", "hold", "t-1", "--until", "2027-01-07"]);
    // No sighting hold is set, so clearing one removes nothing and must not be recorded.
    world.value(&[
        "ticket",
        "hold",
        "t-1",
        "--clear",
        "--until",
        "--sighting",
        "--why",
        "the plan changed",
    ]);
    let cleared = hold_cleared_events(&world);
    assert!(cleared.contains("--until 2027-01-07"), "{cleared}");
    assert!(!cleared.contains("1970"), "{cleared}");
    assert!(!cleared.contains("sighting"), "{cleared}");
}

/// The clear and its reason are one transaction: when the reason cannot be
/// written, the hold is still there, so no hold is removed without the record
/// of why it was.
#[test]
fn a_clear_whose_reason_cannot_be_written_keeps_the_hold() {
    let world = World::new("clear-atomic");
    world.new_ticket("Held", &[]);
    world.value(&["ticket", "hold", "t-1", "--until", "2027-01-07"]);
    let other = rusqlite::Connection::open(&world.config.database).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER reject_cleared BEFORE INSERT ON events
             WHEN NEW.name = 'ticket.hold_cleared'
             BEGIN SELECT RAISE(ABORT, 'injected: no record'); END;",
        )
        .unwrap();
    let failed = world.yard(&[
        "ticket",
        "hold",
        "t-1",
        "--clear",
        "--why",
        "the plan changed",
    ]);
    assert!(failed.is_err(), "{failed:?}");
    let kept: String = other
        .query_row("SELECT kind FROM holds", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, "date");
}

/// The `ticket.hold_cleared` lines of t-1's events, read through `yard events`.
fn hold_cleared_events(world: &World) -> String {
    let events = world.yard(&["events", "t-1"]).unwrap().text;
    events
        .lines()
        .filter(|line| line.contains("ticket.hold_cleared"))
        .collect::<Vec<_>>()
        .join("\n")
}
