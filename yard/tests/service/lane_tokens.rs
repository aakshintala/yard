use super::*;

/// A lane token minted under `holder`'s claim on `ticket`, as the conductor
/// mints one at a job's start.
pub(super) fn claimed_lane_token(
    world: &World,
    ticket: TicketId,
    holder: &str,
    token: &str,
) -> String {
    let hash = yard::service::actor::hash(token);
    world.store.issue_lane_token(ticket, holder, &hash).unwrap();
    token.to_string()
}

/// D-159-1: `yard lane stop` keeps the claim and revokes the lane's tokens
/// at once, whatever the lease says; the lane the conductor starts after the
/// unpark gets a fresh token from its launch, and that one writes.
#[test]
fn a_stopped_lanes_token_is_refused_before_its_lease_ends_and_the_next_lane_gets_a_new_one() {
    let mut world = enforcing_with("on-stop-token", "\n[roles.coordinator]\n");
    let role = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    // The lane runs its jobs, then waits on CI with its claim.
    world.pending_ci();
    assert_eq!(world.tick(), [a]);
    let launched = world.lanes.jobs.lock().unwrap().started();
    // A review's token dies with its job, so the build's is the one kept.
    let build = launched
        .iter()
        .rfind(|spec| spec.kind == yard::ports::job_runner::JobKind::Build);
    let old = build.unwrap().token.clone().unwrap().0;
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ];
    let write = |world: &World, token: &str| ask_as(world, &new, own() + 3, Some(token));
    let as_role = |world: &World, args: &[&str]| ask_as(world, args, role_uid(), Some(&role));
    let error = refusal(ask_as(&world, &new[..new.len() - 1], own() + 3, Some(&old)));
    assert!(error.contains("--as-is"), "{error}");
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    assert!(matches!(write(&world, &old), Response::Ok(_)));

    let stopped = as_role(&world, &["lane", "stop", "t-1", "--why", "misbehaving"]);
    assert!(matches!(stopped, Response::Ok(_)), "{stopped:?}");
    assert!(world.store.is_claimed(a).unwrap());
    for spec in &launched {
        let token = &spec.token.as_ref().unwrap().0;
        assert_eq!(refusal(write(&world, token)), "unauthorized");
    }

    let unparked = as_role(&world, &["unpark", "t-1", "--note", "try again"]);
    assert!(matches!(unparked, Response::Ok(_)), "{unparked:?}");
    let before = launched.len();
    {
        // CI fails and main now conflicts, so the resumed lane starts a job
        // to repair the merge.
        let git = world.lanes.git.lock().unwrap();
        let head = git.pushed().last().cloned().unwrap();
        git.set_merge_main(yard::ports::git::MergeMain::Conflict {
            main: yard::types::CommitSha("main1".to_string()),
            paths: vec!["src/widget.rs".to_string()],
        });
        let failed = FakeCodeHost::snapshot(&head, CheckState::Failed);
        let github = world.lanes.code_host.lock().unwrap();
        github.set_pr(yard::types::PrNumber(1), failed).unwrap();
    }
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));
    // The job the conductor started after the unpark got a token of its own.
    let after = world.lanes.jobs.lock().unwrap().started();
    let fresh = after[before..].iter().rfind(|spec| {
        let reviewing = matches!(
            spec.kind,
            yard::ports::job_runner::JobKind::Review | yard::ports::job_runner::JobKind::Verify
        );
        spec.ticket == a && !reviewing
    });
    let fresh = fresh.expect("no job of the lane after the unpark");
    let fresh = fresh.token.clone().expect("no token after the unpark").0;
    assert_ne!(fresh, old);
    assert!(matches!(write(&world, &fresh), Response::Ok(_)));
    assert_eq!(refusal(write(&world, &old)), "unauthorized");
}

/// `yard job end` takes the key of the job the caller's token was minted for
/// and no other: a token kept from an earlier job ends no later one.
#[test]
fn a_lane_token_ends_only_the_job_it_was_minted_for() {
    let world = enforcing("job-end-token", "on");
    let a = world.ticket("a", TicketKind::Task);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let first = world
        .store
        .new_job(run, a, yard::ports::job_runner::JobKind::Build)
        .unwrap();
    let later = world
        .store
        .new_job(run, a, yard::ports::job_runner::JobKind::Build)
        .unwrap();
    let mint = |token: &str, key: &str| {
        let hash = yard::service::actor::hash(token);
        world.store.issue_job_token(a, holder, &hash, key).unwrap();
        token.to_string()
    };
    let old = mint("yard_lane_first", &first.key);
    let own_token = mint("yard_lane_later", &later.key);
    let form = r#"{"changed": "- A change.", "check": "- `cargo test`: passes",
                   "left_out": "", "weakened": "none"}"#;
    let end = |token: &str, job: &str| {
        let args = ["job", "end", "done", "--form", "-", "--job", job];
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).unwrap();
        let request = Request {
            command: cli.command,
            stdin: form.to_string(),
            token: Some(token.to_string()),
        };
        world.server().answer_from(&request, own() + 3)
    };

    // The first job's token, with the later job's key: refused, nothing
    // recorded, so the later job can still end itself.
    let error = refusal(end(&old, &later.key));
    assert!(error.contains("a job ends only itself"), "{error}");
    assert_eq!(world.store.handoff(later.id).unwrap(), None);
    let recorded = end(&own_token, &later.key);
    assert!(matches!(recorded, Response::Ok(_)), "{recorded:?}");
    assert!(world.store.handoff(later.id).unwrap().is_some());
}

/// A questions job's split: `yard job end` refuses a slice that does not
/// open with its two parts, and records one whose parts hold code with a
/// warning for it.
#[test]
fn job_end_refuses_a_slice_without_its_parts_and_warns_about_code_in_them() {
    let world = enforcing("job-end-split", "on");
    let a = world.ticket("a", TicketKind::Task);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world
        .store
        .new_job(run, a, yard::ports::job_runner::JobKind::Questions)
        .unwrap();
    let hash = yard::service::actor::hash("yard_lane_split");
    world
        .store
        .issue_job_token(a, holder, &hash, &job.key)
        .unwrap();
    let end = |second: &str| {
        let slice = |body: &str| serde_json::json!({"title": "s", "body": body, "leaves": "green"});
        let plain = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.";
        let form = serde_json::json!({
            "questions": [], "description": "ok", "estimate": 1200,
            "split": [slice(plain), slice(second)],
        });
        let args = ["job", "end", "done", "--form", "-", "--job", &job.key];
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).unwrap();
        let request = Request {
            command: cli.command,
            stdin: form.to_string(),
            token: Some("yard_lane_split".to_string()),
        };
        world.server().answer_from(&request, own() + 3)
    };

    let error = refusal(end("## Problem\n\nIt breaks."));
    assert!(error.contains("slice 2"), "{error}");
    assert!(error.contains("`## After this`"), "{error}");
    assert_eq!(world.store.handoff(job.id).unwrap(), None);
    let Response::Ok(recorded) = end("## Problem\n\nSee src/a.rs.\n\n## After this\n\nOk.") else {
        panic!("not recorded");
    };
    assert_eq!(recorded.notes.len(), 1, "{:?}", recorded.notes);
    assert!(recorded.notes[0].contains("slice 2: `## Problem` holds code"));
    assert!(world.store.handoff(job.id).unwrap().is_some());
}

/// D-159-1 under the migration modes: a revoked lane token is refused as
/// `unauthorized` under `off` and `warn` too, not run as an unknown caller.
#[test]
fn a_stopped_lanes_token_is_refused_under_off_and_warn() {
    for mode in ["off", "warn"] {
        let world = enforcing(&format!("{mode}-stop-token"), mode);
        let a = world.ticket("a", TicketKind::Task);
        let holder = "run@lane-host";
        world
            .store
            .claim(a, holder, Duration::from_secs(3600))
            .unwrap();
        let lane = claimed_lane_token(&world, a, holder, "yard_lane_stopmode");
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            "T",
            "--as-is",
        ];
        let write = || ask_as(&world, &new, own() + 3, Some(&lane));
        assert!(matches!(write(), Response::Ok(_)), "{mode}");

        let stopped = ask_as(
            &world,
            &["lane", "stop", "t-1", "--why", "misbehaving"],
            own(),
            None,
        );
        assert!(matches!(stopped, Response::Ok(_)), "{mode}: {stopped:?}");
        assert!(world.store.is_claimed(a).unwrap());
        assert_eq!(refusal(write()), "unauthorized", "{mode}");
    }
}

/// `yard ticket close` drops the claim, and the lane's token with it; `yard
/// token list` shows a live lane token with its ticket.
#[test]
fn a_lane_token_is_listed_with_its_ticket_and_dies_at_ticket_close() {
    let world = enforcing_with("on-close-token", "\n[roles.coordinator]\n");
    let role = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let lane = claimed_lane_token(&world, a, holder, "yard_lane_close");
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ];
    assert!(matches!(
        ask_as(&world, &new, own() + 3, Some(&lane)),
        Response::Ok(_)
    ));

    let Response::Ok(list) = ask_as(&world, &["token", "list"], own(), None) else {
        panic!("token list refused admin");
    };
    let line = list
        .text
        .lines()
        .find(|line| line.contains("lane:t-1"))
        .unwrap_or_else(|| panic!("{}", list.text));
    assert_eq!(line.split('\t').nth(2), Some("t-1"), "{line}");
    assert!(!list.text.contains("yard_lane_close"));

    let closed = ask_as(
        &world,
        &["ticket", "close", "t-1", "--note", "not wanted"],
        role_uid(),
        Some(&role),
    );
    assert!(matches!(closed, Response::Ok(_)), "{closed:?}");
    assert_eq!(
        refusal(ask_as(&world, &new, own() + 3, Some(&lane))),
        "unauthorized"
    );
    let Response::Ok(list) = ask_as(&world, &["token", "list"], own(), None) else {
        panic!("token list refused admin");
    };
    assert!(!list.text.contains("lane:t-1"), "{}", list.text);
}

/// A ticket of `repo` in `world`.
fn ticket_of(world: &World, repo: &str, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: repo.to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// repos.md section 5: a large repo at its ceiling on a host leaves the
/// host's other lane to a small repo sharing it.
#[test]
fn a_repo_at_its_ceiling_leaves_a_host_lane_for_another_repo() {
    let mut world = World::with("repo-ceiling", |text| {
        text.replacen(
            "merge_uncounted = [\"Cargo.lock\"]\n",
            "merge_uncounted = [\"Cargo.lock\"]\nlanes = 1\n",
            1,
        )
        .replacen(
            "\n[hosts.lane-host]\n",
            "\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\nrole = \"flywheel\"\ncheck = \"true\"\n\n[hosts.lane-host]\n",
            1,
        )
    });
    world.pending_ci();
    assert_eq!(world.config().repos["example/widgets"].lanes, Some(1));
    let [w1, w2] = ["w1", "w2"].map(|title| world.ticket(title, TicketKind::Task));
    let small = ticket_of(&world, "example/gadgets", "small");
    // The host has two lanes; the large repo takes one, the small the other.
    assert_eq!(world.tick(), [w1, small]);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, w2), None);
}

/// repos.md section 5, D-180-1: a host whose disk is under its floor is
/// offered no ticket, one `host:<name>:disk` alert goes to switchyard, and
/// placement resumes when space returns.
#[test]
fn a_host_below_its_disk_floor_gets_no_placement_and_one_alert_until_space_returns() {
    use yard::gauges::{DiskGauge, Gauges, Memory};
    use yard::store::{PostFilter, PostKind};

    let mut world = World::with("disk-floor", |text| {
        text + "\n[alerts]\nhost = \"switchyard\"\n"
    });
    let reading = |free_gb| Gauges {
        disks: vec![DiskGauge {
            path: "/w".to_string(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 10_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    };
    let slots = world.shared.slots("lane-host");
    slots.set_gauges(Some(reading(5)));
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, a), None);
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:lane-host:disk");
    assert_eq!(conditions[0]["role"], "switchyard");
    assert!(
        status.text.contains("past its disk floor"),
        "{}",
        status.text
    );

    let posts = |world: &World, kind| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(kind),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd")
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    world.clock.advance(Duration::from_secs(31 * 60));
    world.tick();
    world.tick();
    let alerts = posts(&world, PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].starts_with("Wait host:"), "{alerts:?}");
    assert_eq!(placed_on(&world, a), None);

    slots.set_gauges(Some(reading(40)));
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    let notes: Vec<_> = world
        .store
        .posts_since(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(yard::store::resolves)
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(world.ask(&["status"]).value["conditions"], json!([]));
}

/// D-180-1: a host past a limit that nothing waits on opens no record.
#[test]
fn a_host_past_its_floor_with_no_work_waiting_opens_no_condition() {
    use yard::gauges::{Gauges, Memory};

    let mut world = World::new("memory-floor-idle");
    world.shared.slots("lane-host").set_gauges(Some(Gauges {
        disks: Vec::new(),
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 1_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    world.tick();
    let status = world.ask(&["status"]).value;
    assert_eq!(status["conditions"], json!([]));
    assert_eq!(status["hosts"][0]["guards"]["past"], json!(["memory"]));
}

/// `World::with`'s edit: the large repo's ceiling is one lane on a host of two.
fn ceiling_of_one(text: String) -> String {
    text.replacen(
        "merge_uncounted = [\"Cargo.lock\"]\n",
        "merge_uncounted = [\"Cargo.lock\"]\nlanes = 1\n",
        1,
    )
}

/// repos.md section 5, order.md section 4: the fix for a red main passes the
/// host's cap, never its repo's ceiling, so the host's other lane stays for
/// another repo.
#[test]
fn a_marked_fix_does_not_pass_its_repos_lane_ceiling() {
    let mut world = World::with("fix-repo-ceiling", ceiling_of_one);
    world.pending_ci();
    let first = world.ticket("first", TicketKind::Task);
    assert_eq!(world.tick(), [first]);
    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    let launched = world.tick();
    assert!(!launched.contains(&fix), "{launched:?}");
    assert_eq!(placed_on(&world, fix), None);
}

/// A placed ticket whose claim expired is held by a host below its disk
/// floor, and the condition counts it (D-180-1).
#[test]
fn a_placed_ticket_held_by_a_host_below_its_floor_is_one_of_the_conditions_tickets() {
    use yard::gauges::{DiskGauge, Gauges};

    let mut world = World::new("placed-guard");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "lane-host"}))
        .unwrap();
    world.shared.slots("lane-host").set_gauges(Some(Gauges {
        disks: vec![DiskGauge {
            path: "/w".to_string(),
            free_gb: 5,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: None,
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:lane-host:disk");
    assert_eq!(conditions[0]["tickets"], json!([a.to_string()]));
}

/// A worker host that registered and has sent no reading is offered no
/// ticket until its first one arrives, whatever the reading then shows.
#[test]
fn a_worker_host_with_no_reading_yet_takes_no_ticket_until_one_arrives() {
    use yard::gauges::{Gauges, Memory};

    let mut world = two_hosts("no-reading", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    world.shared.slots("far-host").await_gauges();
    let a = world.ticket("a", TicketKind::Task);
    // `lane-host` has its single lane free, so `a` goes there; fill it first.
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, b), None);
    world.shared.slots("far-host").set_gauges(Some(Gauges {
        disks: Vec::new(),
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 20_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    assert_eq!(world.tick(), [b]);
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
}

/// repos.md section 5: after a restart a build still running keeps its
/// repo, so its repo's ceiling on builds counts it.
#[test]
fn a_build_found_after_a_restart_counts_against_its_repos_build_ceiling() {
    use yard::service::gate::Need;

    let world = World::with("recover-ceiling", |text| {
        text.replacen(
            "merge_uncounted = [\"Cargo.lock\"]\n",
            "merge_uncounted = [\"Cargo.lock\"]\nbuilds = 1\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    world.running_check(a);
    // A restarted yardd: new slots, the runner still has the check.
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.in_use(), 1);
    let need = Need::of(world.config(), "example/widgets", a);
    assert_eq!(need.builds, Some(1));
    let held = slots.take("second", Duration::ZERO, &need);
    assert!(
        matches!(held, Err(yard::service::gate::HeldBack::RepoFull { .. })),
        "{held:?}"
    );
}
