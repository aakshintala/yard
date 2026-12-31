use super::*;
use crate::StoreConfig;

/// A helper's `YARD_DELEGATED` makes the CLI refuse writes and allow reads.
#[test]
fn a_delegated_job_may_read_and_is_refused_every_write() {
    let flag = std::ffi::OsStr::new("1");
    let parse = |args: &[&str]| {
        let mut full = vec!["yard"];
        full.extend(args);
        Cli::try_parse_from(full).unwrap().command
    };
    let write = parse(&["note", "t-1", "--text", "hi"]);
    let start = parse(&["activation", "stop", "3"]);
    let resume = parse(&["activation", "resume"]);
    let read = parse(&["read", "--for", "surveyor"]);
    let status_write = parse(&["status", "--role", "surveyor", "--doing", "work"]);
    assert!(delegated_refuses_writes(&status_write, Some(flag), None).is_err());
    assert!(Cli::try_parse_from(["yard", "status", "--role", "surveyor"]).is_err());
    for args in [
        &["ticket", "template"][..],
        &["ticket", "ready"][..],
        &["milestone", "list"][..],
        &["lesson", "list"][..],
        &["card", "check", "card.json"][..],
        &["flake", "list"][..],
        &["role", "mark", "--list"][..],
    ] {
        assert!(
            delegated_refuses_writes(&parse(args), Some(flag), None).is_ok(),
            "{args:?}"
        );
    }
    let wait = parse(&["job", "wait", "7"]);
    for command in [&write, &start, &resume] {
        let error = delegated_refuses_writes(command, Some(flag), None).unwrap_err();
        assert!(error.to_string().contains("YARD_DELEGATED"), "{error}");
        assert!(delegated_refuses_writes(command, None, None).is_ok());
    }
    // A `--slot` helper builds through `yard slot run`, which its token
    // alone may take a slot with (harness.md section 1).
    let slot = parse(&["slot", "run", "--job", "t-0-helper-1-2", "--", "true"]);
    for command in [&read, &wait] {
        assert!(delegated_refuses_writes(command, Some(flag), None).is_ok());
    }
    assert!(delegated_refuses_writes(&slot, Some(flag), None).is_err());
    assert!(delegated_refuses_writes(&slot, Some(flag), Some(flag)).is_ok());
}

/// An edit job (t-1211) runs as a helper with `YARD_DELEGATED`, as every
/// other: it is refused git's credentials, so it cannot push its worktree
/// itself, and refused a job of its own, an edit job or any other.
#[test]
fn an_edit_jobs_helper_still_cannot_take_credentials_or_start_a_job() {
    let flag = std::ffi::OsStr::new("1");
    let parse = |args: &[&str]| {
        let mut full = vec!["yard"];
        full.extend(args);
        Cli::try_parse_from(full).unwrap().command
    };
    for command in [
        parse(&["credential", "get"]),
        parse(&["job", "run", "--model", "m", "--prompt-file", "-"]),
        parse(&[
            "job",
            "run",
            "--model",
            "m",
            "--prompt-file",
            "-",
            "--edit",
            "--repo",
            "o/r",
        ]),
        parse(&["job", "kill", "3"]),
    ] {
        let error = delegated_refuses_writes(&command, Some(flag), None).unwrap_err();
        assert!(error.to_string().contains("YARD_DELEGATED"), "{error}");
    }
}

/// Clap builds the whole command tree on every parse, and a debug build
/// gives each derived builder a frame as large as all its flags: before
/// t-470 `Command`'s and `TicketCommand`'s took 1.8 MiB of a test
/// thread's 2 MiB, and by #1157 the parse needed 1.5 MiB. Since t-771
/// every variant of `Command` and `TicketCommand` with flags of its own
/// keeps them in an `Args` struct (`cli/variant_args.rs`), whose builder
/// is a frame of its own, and the parse needs about 770 KiB on an arm64
/// Mac. `clippy::large_stack_frames` does not see derived code, so this
/// holds the parse to 1.5 MiB; a new variant with flags gets an `Args`
/// struct too. Over budget, the thread overflows and aborts the
/// test binary, naming this thread.
#[test]
fn a_ticket_command_parses_in_a_bounded_stack() {
    const BUDGET: usize = 1536 * 1024;
    let parsed = std::thread::Builder::new()
        .name("cli parse stack budget".to_string())
        .stack_size(BUDGET)
        .spawn(|| {
            // The trait method, not `Cli::try_parse_from`: that one hops to
            // `on_parser_stack`'s own thread and would dodge the budget.
            <Cli as clap::Parser>::try_parse_from(["yard", "ticket", "show", "t-1"])
                .map(|cli| cli.command)
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(matches!(
        parsed,
        Ok(Command::Ticket {
            command: TicketCommand::Show(_)
        })
    ));
}

/// Building the root parser takes about 1.6 MiB of stack in a debug build,
/// most of the 2 MiB a test thread has by default (t-493). `Cli::try_parse_from` and
/// `Cli::command` build it on their own thread, so a caller with a
/// 256 KiB stack, an eighth of a test thread's, parses and gets the
/// command; a new root `Command` variant grows only the parser's stack.
#[test]
fn the_parser_builds_on_its_own_stack_not_the_callers() {
    let small = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| {
            let cli = Cli::try_parse_from(["yard", "--config", "c", "ticket", "list"]).unwrap();
            assert!(matches!(cli.command, Command::Ticket { .. }));
            assert!(Cli::try_parse_from(["yard", "no-such-command"]).is_err());
            assert!(Cli::command().find_subcommand("ticket").is_some());
        })
        .unwrap();
    small.join().unwrap();
}

/// Console 43: `post --file` stores the files and puts them on the post,
/// a refused one posts nothing, and the client's chunked upload and
/// `file get` carry the bytes whole.
#[test]
fn post_file_stores_reads_and_gets_its_files() {
    let mut world = World::new("cli-files");
    for host in world.config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: world.dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    let page = world.dir.join("page.html");
    std::fs::write(&page, "<p>hi</p>").unwrap();
    let bad = world.dir.join("bad.txt");
    std::fs::write(&bad, b"a\0b").unwrap();
    let post = |file: &Path| {
        let file = file.to_str().unwrap();
        let args = [
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "x",
            "--file", file,
        ];
        world.yard(&args)
    };
    let error = post(&bad).unwrap_err().to_string();
    assert!(error.contains("bad.txt"), "{error}");
    let none = world.yard(&["read", "--for", "owner"]).unwrap();
    assert_eq!(none.value, json!([]));

    let posted = post(&page).unwrap();
    let read = world.yard(&["read", "--for", "owner"]).unwrap();
    assert_eq!(read.value[0]["files"][0]["name"], json!("page.html"));
    assert_eq!(read.value[0]["files"][0]["kind"], json!("html"));
    let lines: Vec<&str> = read.text.lines().collect();
    assert!(lines[1].starts_with("file\t"), "{}", read.text);
    assert!(lines[1].ends_with("\thtml\t9\tpage.html"), "{}", read.text);

    // The client's path: chunks up, parts down, through `execute`.
    let mut ask = |command: Command, stdin: String| {
        let mut command = command;
        set_by(&mut command, "surveyor", true);
        world.yard_command(&command, &stdin)
    };
    let big = world.dir.join("big.csv");
    let bytes = b"a,b\n".repeat(300_000);
    std::fs::write(&big, &bytes).unwrap();
    let id = file::upload(&big, None, &mut ask).unwrap();
    let out = world.dir.join("out.csv");
    file::get(id, &out, None, &mut ask).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    assert_eq!(posted.value["sender"], json!("surveyor"));

    // Bytes cut after the row was made are an error, and the output
    // keeps what it held.
    let hash = world.store.file(id).unwrap().unwrap().hash;
    let stored = world.store.files_dir().unwrap().join(hash);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&stored)
        .unwrap()
        .set_len(1_000)
        .unwrap();
    let error = file::get(id, &out, None, &mut ask).unwrap_err().to_string();
    assert!(error.contains("1000 bytes of the 1200000"), "{error}");
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
}

/// descriptions.md section 7: `yard ticket template` prints the
/// directory's `ticket.md` with no `--repo`, and with one that names
/// none of its own.
#[test]
fn ticket_template_prints_the_ticket_md() {
    let mut world = World::new("ticket-template");
    let shipped = crate::templates::SHIPPED_TICKET.trim_end();
    let shown = world.yard(&["ticket", "template"]).unwrap();
    assert_eq!(shown.text, shipped);
    let repo = ["ticket", "template", "--repo", "example/widgets"];
    assert_eq!(world.yard(&repo).unwrap().text, shipped);
    assert!(
        world
            .yard(&["ticket", "template", "--repo", "no/such"])
            .is_err()
    );

    // A repo that names its own gets it; the directory's is unchanged.
    std::fs::write(world.dir.join("own.md"), "## Why\n\nSay why.\n").unwrap();
    let path = world.dir.join("yard.toml");
    let text = testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nticket_template = \"own.md\"\n",
        1,
    );
    std::fs::write(&path, text).unwrap();
    world.config = Config::load(&path).unwrap();
    assert_eq!(world.yard(&repo).unwrap().text, "## Why\n\nSay why.");
    assert_eq!(world.yard(&["ticket", "template"]).unwrap().text, shipped);
}

/// worker.md 6b: `yard ticket show` gives the ticket's open wait row,
/// in its text and as `waiting` in its JSON; null with none open.
#[test]
fn ticket_show_gives_why_the_ticket_waits_now() {
    let world = World::new("show-waiting");
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let waiting = crate::store::Waiting::new(crate::store::Reason::LaneCap)
        .on("lane-host")
        .cause("unplaced")
        .detail("lanes are full");
    world.store.wait_set(id, &waiting).unwrap();

    let shown = world.yard(&["ticket", "show", &id.to_string()]).unwrap();
    let since = crate::store::shown_at(crate::types::Timestamp(0));
    assert!(
        shown
            .text
            .contains(&format!("\nwaiting: lane_cap on lane-host since {since}")),
        "{}",
        shown.text
    );
    assert_eq!(
        world.value(&["ticket", "show", &id.to_string(), "--json"])["waiting"],
        json!({
            "reason": "lane_cap",
            "host": "lane-host",
            "cause": "unplaced",
            "detail": "lanes are full",
            "since": 1_000,
        })
    );

    world.store.wait_end(id).unwrap();
    let shown = world.yard(&["ticket", "show", &id.to_string()]).unwrap();
    assert!(!shown.text.contains("waiting:"), "{}", shown.text);
    assert_eq!(
        world.value(&["ticket", "show", &id.to_string(), "--json"])["waiting"],
        Value::Null
    );
}

/// A ticket whose job waits for a build slot from the clock's 1_000 ms,
/// with its `ticket_waits` row at `build_slot`.
fn a_ticket_in_a_build_slot_wait(world: &World) -> TicketId {
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let holder = "job-runner";
    let lease = Duration::from_secs(3600);
    world.store.claim(id, holder, lease).unwrap();
    world.store.record_slot_wait(id, "job", "full").unwrap();
    let held = crate::store::Held {
        ticket: id,
        holder,
        lease,
    };
    world.store.begin_slot_wait(held).unwrap();
    let build_slot = crate::store::Waiting::new(crate::store::Reason::BuildSlot)
        .on("lane-host")
        .cause("full");
    world.store.wait_set(id, &build_slot).unwrap();
    id
}

/// worker.md 6b: the build-slot wait's start is the same while the reason
/// changes, in the text and as `slot_wait_since` in the JSON.
#[test]
fn ticket_show_keeps_the_slot_wait_start_when_the_reason_changes() {
    let world = World::new("show-slot-wait");
    let id = a_ticket_in_a_build_slot_wait(&world);
    let shown_since = crate::store::shown_at(crate::types::Timestamp(1_000));
    let line = format!(
        "\nbuild-slot wait since {shown_since}; the reason above can change without losing its place"
    );
    let check = |reason: &str| {
        let shown = world
            .yard(&["ticket", "show", &id.to_string()])
            .unwrap()
            .text;
        assert!(
            shown.contains(&format!("\nwaiting: {reason} on lane-host")),
            "{shown}"
        );
        assert!(shown.contains(&line), "{shown}");
        let value = world.value(&["ticket", "show", &id.to_string(), "--json"]);
        assert_eq!(value["slot_wait_since"], json!(1_000), "{value}");
        assert_eq!(value["waiting"]["reason"], json!(reason), "{value}");
    };
    check("build_slot");

    world.clock.advance(Duration::from_secs(60));
    let lane_cap = crate::store::Waiting::new(crate::store::Reason::LaneCap)
        .on("lane-host")
        .cause("unplaced");
    world.store.wait_set(id, &lane_cap).unwrap();
    check("lane_cap");

    world.clock.advance(Duration::from_secs(60));
    let build_slot = crate::store::Waiting::new(crate::store::Reason::BuildSlot)
        .on("lane-host")
        .cause("memory");
    world.store.wait_set(id, &build_slot).unwrap();
    check("build_slot");
}

/// worker.md 6b: once the job has started, the slot-wait line and
/// `slot_wait_since` are gone.
#[test]
fn ticket_show_drops_the_slot_wait_once_its_job_has_started() {
    let world = World::new("show-slot-started");
    let id = a_ticket_in_a_build_slot_wait(&world);
    let shown = world
        .yard(&["ticket", "show", &id.to_string()])
        .unwrap()
        .text;
    assert!(shown.contains("\nbuild-slot wait since "), "{shown}");

    let held = crate::store::Held {
        ticket: id,
        holder: "job-runner",
        lease: Duration::from_secs(3600),
    };
    world.store.resume_slot_wait(held).unwrap();
    let shown = world
        .yard(&["ticket", "show", &id.to_string()])
        .unwrap()
        .text;
    assert!(!shown.contains("build-slot wait"), "{shown}");
    assert_eq!(
        world.value(&["ticket", "show", &id.to_string(), "--json"])["slot_wait_since"],
        Value::Null
    );
}

/// worker.md 6b: a parked ticket shows no build-slot wait, though its slot
/// wait has not ended.
#[test]
fn ticket_show_gives_no_slot_wait_for_a_parked_ticket() {
    let world = World::new("show-slot-parked");
    let id = a_ticket_in_a_build_slot_wait(&world);
    let park = json!({"step": "questions", "reason": "questions", "seen": "q", "logs": []});
    world.store.append_event(id, "parked", &park).unwrap();
    let shown = world
        .yard(&["ticket", "show", &id.to_string()])
        .unwrap()
        .text;
    assert!(!shown.contains("build-slot wait"), "{shown}");
    assert_eq!(
        world.value(&["ticket", "show", &id.to_string(), "--json"])["slot_wait_since"],
        Value::Null
    );
}

/// worker.md 6b: a held or closed ticket shows no build-slot wait, and
/// the line returns when its hold clears, though its slot wait has not ended.
#[test]
fn ticket_show_gives_no_slot_wait_for_a_held_or_closed_ticket() {
    let world = World::new("show-slot-held");
    let id = a_ticket_in_a_build_slot_wait(&world);
    let shown_slot_wait = |world: &World| {
        let shown = world
            .yard(&["ticket", "show", &id.to_string()])
            .unwrap()
            .text;
        let value = world.value(&["ticket", "show", &id.to_string(), "--json"]);
        (
            shown.contains("build-slot wait since "),
            value["slot_wait_since"].clone(),
        )
    };
    assert_eq!(shown_slot_wait(&world), (true, json!(1_000)));

    // A hold is refused while a claim is live, so the claim goes first.
    world.store.release_claim(id, "job-runner").unwrap();
    world.store.hold(id, &crate::store::Hold::Sighting).unwrap();
    assert_eq!(shown_slot_wait(&world), (false, Value::Null));
    world.store.clear_hold(id, None).unwrap();
    assert_eq!(shown_slot_wait(&world), (true, json!(1_000)));

    world.store.close_ticket(id).unwrap();
    assert_eq!(shown_slot_wait(&world), (false, Value::Null));
}

/// `yard waits`: each reason and host's time, the time not recorded,
/// and since when it counts when the window is longer than the record.
#[test]
fn yard_waits_says_where_waiting_went() {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let world = World::new("waits");
    world.clock.advance(DAY * 10);
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    world.store.start_yardd_run().unwrap();
    world.store.yardd_ticked().unwrap();
    let shown = world.yard(&["waits"]).unwrap().text;
    assert!(shown.contains("\nno waits recorded"), "{shown}");

    let job_cap = crate::store::Waiting::new(crate::store::Reason::JobCap)
        .on("lane-host")
        .cause("placed")
        .holding(true);
    world.store.wait_set(id, &job_cap).unwrap();
    world.clock.advance(Duration::from_secs(1800));
    let shown = world.yard(&["waits", "--days", "1"]).unwrap().text;
    assert_eq!(
        shown,
        "where waiting went, last 1 days (since 1970-01-11)\n\
             job_cap on lane-host: 0.5h over 1 tickets, median 0.5h, p90 0.5h, \
             at most 1 at once, 0.5h holding a lane\n\
             not recorded: 0.0h\n\
             \n\
             blocked on a ticket, last 1 days\n\
             no ticket was blocked by another"
    );
    let value = world.value(&["waits", "--days", "1", "--json"]);
    assert_eq!(value["held"][0]["reason"], "job_cap");
    assert_eq!(value["held"][0]["total_secs"], 1800);
    assert_eq!(value["unseen_secs"], 0);
    assert_eq!(value["held_from"], world.store.now().0 - 1_800_000);

    // A week back takes in no run before this one: it counts from it.
    let shown = world.yard(&["waits"]).unwrap().text;
    assert!(
        shown.starts_with("where waiting went, last 7 days (since 1970-01-11)"),
        "{shown}"
    );
    for days in ["0", "91"] {
        assert!(world.yard(&["waits", "--days", days]).is_err(), "{days}");
    }
}

/// `yard waits`: the second table, blocked time by the ticket that
/// blocks, with since when it counts and `blocked[]` in `--json`.
#[test]
fn yard_waits_gives_blocked_time_by_the_ticket_that_blocks() {
    let world = World::new("waits-blocked");
    let blocker = crate::store::testing::ticket(&world.store, "blocker", &[]).id;
    crate::store::testing::ticket(&world.store, "waiting", &[blocker]);
    world.clock.advance(Duration::from_secs(3600));
    let shown = world.yard(&["waits"]).unwrap().text;
    let table = shown.split("\n\n").nth(1).unwrap();
    assert_eq!(
        table,
        format!(
            "blocked on a ticket, last 7 days (since 1970-01-01)\n\
                 ticket\tstate\ttickets\ttotal\tOnly blocker (upper bound)\ttitle\n\
                 {blocker}\topen\t1\t1.0h\t1.0h\tblocker"
        )
    );
    let value = world.value(&["waits", "--json"]);
    assert_eq!(value["blocked"][0]["ticket"], blocker.to_string());
    assert_eq!(value["blocked"][0]["sole_secs"], 3600);
    assert_eq!(value["blocked_from"], 1_000);
}

/// `yard stats pipeline`: the windows as dates on the first line, each
/// measure beside its baseline, a line per test, then the verdict; a bare
/// run compares the last four weeks with the four before (D-233-1).
#[test]
fn yard_stats_pipeline_names_both_windows_and_prints_the_rule() {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let world = World::new("stats-pipeline");
    world.clock.advance(DAY * 60);
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    let merged = serde_json::json!({"pr": 1, "commit": "c"});
    world.store.append_event(id, "merge.done", &merged).unwrap();
    let shown = world.yard(&["stats", "pipeline"]).unwrap().text;
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(
        lines[..3],
        [
            "trial 1970-02-02 to 1970-03-02, baseline 1970-01-05 to 1970-02-02, every repo",
            "merged tickets: 1 (resumed 0, new 0, before sessions 1); baseline 0",
            "fix rounds per ticket: 0.00 (resumed 0.00, new 0.00); baseline 0.00",
        ],
        "{shown}"
    );
    assert!(
        shown.contains("\nform refusals: 0; baseline 0\n"),
        "{shown}"
    );
    assert_eq!(
        lines[lines.len() - 4..],
        [
            "fix rounds: held, resumed 0.00 against baseline 0.00",
            "repeated findings: held, resumed 0.00 against baseline 0.00",
            "tokens: held, resumed 0 against baseline 0",
            "too few tickets to judge",
        ],
        "{shown}"
    );

    // Two days on, a start a day after the merge leaves it in the baseline.
    world.clock.advance(DAY * 2);
    let value = world.value(&[
        "stats",
        "pipeline",
        "--since",
        "1970-03-03",
        "--repo",
        "example/widgets",
        "--json",
    ]);
    assert_eq!(
        value["windows"]["trial"],
        serde_json::json!(["1970-03-03", "1970-03-04"])
    );
    assert_eq!(value["windows"]["baseline"][0], "1970-02-03");
    assert_eq!(value["trial"]["all"]["tickets"], 0);
    assert_eq!(value["baseline"]["all"]["tickets"], 1);
    assert_eq!(value["verdict"], "too few tickets to judge");
    assert_eq!(value["tests"][2]["name"], "tokens");

    for args in [
        &["stats", "pipeline", "--repo", "example/nothing"][..],
        &["stats", "pipeline", "--since", "1970-03-05"],
    ] {
        assert!(world.yard(args).is_err(), "{args:?}");
    }
    // A start that is not a date is refused by the parser.
    assert!(Cli::try_parse_from(["yard", "stats", "pipeline", "--since", "4w"]).is_err());
}

/// `yard stats speed`: one line per figure, its days oldest first, and `?`
/// after a day with too few readings (contracts.md, Service).
#[test]
fn yard_stats_speed_prints_each_figures_days() {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let world = World::new("stats-speed");
    world.clock.advance(DAY * 2);
    world.store.save_speed_figures().unwrap();
    world.clock.advance(DAY);
    world.store.save_speed_figures().unwrap();
    let shown = world.yard(&["stats", "speed"]).unwrap().text;
    assert!(
        shown.contains("\nservice.cpu_percent.median: 01-02 -?, 01-03 -?"),
        "{shown}"
    );
    let value = world.value(&["stats", "speed", "--json"]);
    assert_eq!(
        value["figures"][0]["days"][0],
        serde_json::json!({"day": "1970-01-02", "value": null, "samples": 0, "few": true})
    );
}

/// The root parser's own build fits in a quarter of [`PARSER_STACK`]. This
/// builds clap's tree with clap's own functions, not `Cli::command`, which
/// would build it on the 32 MiB thread, and parses on the same small stack.
/// It replaces the old budget of 1.8 MB, which guarded the caller's stack:
/// the callers no longer build the parser, so what needs guarding is the
/// margin of the reserved stack. Measured in a debug build (t-493): the
/// build and a parse peak at about 1.6 MiB, so a quarter is 5 times
/// that. When this overflows, the tree has grown past what 32 MiB is
/// meant to cover: raise [`PARSER_STACK`] with it.
#[test]
fn the_command_tree_builds_in_a_quarter_of_the_parser_stack() {
    std::thread::Builder::new()
        .stack_size(PARSER_STACK / 4)
        .spawn(|| {
            <Cli as clap::CommandFactory>::command().debug_assert();
            let cli = <Cli as Parser>::try_parse_from(["yard", "--config", "c", "ticket", "list"])
                .unwrap();
            assert!(matches!(cli.command, Command::Ticket { .. }));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// The three tests that overflowed a Linux debug test thread (t-493) pass
/// with the parser thread at half its stack, 16 MiB, so the margin is
/// shown on every CI host, Linux included. Each runs alone in a child of
/// this test binary, with [`PARSER_STACK_TEST_VAR`] set. The control runs
/// one at 256 KiB, below the 1.6 MiB the build needs, and it must fail:
/// that shows the child honours the variable, so the passes above are at
/// 16 MiB and not at the default.
#[test]
fn the_overflowing_network_api_tests_pass_at_half_the_parser_stack() {
    const TESTS: [&str; 3] = [
        "service::console::tests::command::the_network_api_answers_each_command_as_the_socket_does",
        "worker::tests::park_bundle::a_remote_hosts_bundle_comes_back_over_the_network_api",
        "cli::tests::run_wires_the_live_adapters_from_the_config",
    ];
    let run = |test: &str, stack: usize| {
        crate::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", test, "--test-threads", "1"])
            .env(PARSER_STACK_TEST_VAR, stack.to_string())
            .env(
                crate::testing::YARD_TEST_BINARY,
                crate::testing::handed(crate::testing::yard_binary()),
            )
            .output()
            .unwrap()
    };
    let control = run(TESTS[1], 256 << 10);
    assert!(
        !control.status.success(),
        "{} at 256 KiB passed, so the variable is not read",
        TESTS[1]
    );
    for test in TESTS {
        let output = run(test, PARSER_STACK / 2);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{test} at 16 MiB:\n{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// `yard flake list` gives each test seen flaky with its ticket, marked
/// `closed` when it is, or `-`, its sightings in the window by host, and its total, most first.
#[test]
fn yard_flake_list_gives_each_flaky_test_by_host_most_first() {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let world = World::new("flake-list");
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    let seen = |test: &str, host: &str| {
        let payload = json!({"test": test, "commit": "c1", "host": host, "source": "local"});
        world
            .store
            .append_event(id, "flake.seen", &payload)
            .unwrap();
    };
    assert!(
        world
            .yard(&["flake", "list"])
            .unwrap()
            .text
            .ends_with("\nno flakes seen")
    );
    seen("widgets::old", "box");
    world.clock.advance(DAY * 10);
    seen("widgets::a", "box");
    seen("widgets::b", "box");
    seen("widgets::b", "ci");
    let flake = crate::store::testing::ticket(&world.store, "Flaky test: widgets::b", &[]).id;
    let old = crate::store::testing::ticket(&world.store, "Flaky test: widgets::old", &[]).id;
    world.store.close_ticket(old).unwrap();

    let shown = world.yard(&["flake", "list"]).unwrap().text;

    assert_eq!(
        shown,
        format!(
            "flaky tests, last 7 days\n\
                 widgets::b {flake}: box 1, ci 1; 2 in all\n\
                 widgets::a -: box 1; 1 in all\n\
                 widgets::old {old} closed: none recent; 1 in all"
        )
    );
    let value = world.value(&["flake", "list", "--json"]);
    assert_eq!(value["flakes"][0]["hosts"]["ci"], 1);
    assert_eq!(value["flakes"][0]["total"], 2);
    assert_eq!(value["flakes"][0]["closed"], false);
    assert_eq!(value["flakes"][2]["closed"], true);
}

/// `yard settle` refuses a finding of another ticket and one already
/// closed, writing nothing; it takes an open finding no verify held.
/// `yard role mark`: `--list` prints the set; with no flag it prints the
/// role's mark, the same derived one each time; one flag keeps the other
/// part and stores the pair; a taken pair names its holder; an unknown
/// name is refused.
#[test]
fn role_mark_lists_prints_sets_and_refuses_a_taken_pair_or_an_unknown_name() {
    let world = World::new("role-mark");
    let roles = world.config.role_names();
    let (one, two) = (roles[0], roles[1]);
    let list = world.yard(&["role", "mark", "--list"]).unwrap();
    assert!(list.text.starts_with("glyphs:\n  circle"), "{}", list.text);
    assert!(list.text.contains("colours:\n  crimson"), "{}", list.text);
    assert_eq!(list.value["glyphs"].as_array().unwrap().len(), 24);
    let shown = world.value(&["role", "mark", "--role", one]);
    assert_eq!(world.value(&["role", "mark", "--role", one]), shown);
    assert_eq!(shown["picked"], false);
    let colour = shown["mark"]["colour"].as_str().unwrap().to_string();
    let glyph = if shown["mark"]["glyph"] == "star" {
        "moon"
    } else {
        "star"
    };
    let set = world
        .yard(&["role", "mark", "--role", one, "--glyph", glyph])
        .unwrap();
    assert_eq!(
        set.value["new"],
        serde_json::json!({"glyph": glyph, "colour": colour})
    );
    let now = world.value(&["role", "mark", "--role", one]);
    assert_eq!(
        (&now["mark"], &now["picked"]),
        (&set.value["new"], &Value::Bool(true))
    );
    let taken = world
        .yard(&[
            "role", "mark", "--role", two, "--glyph", glyph, "--colour", &colour,
        ])
        .unwrap_err()
        .to_string();
    assert!(taken.contains(one), "{taken}");
    for flag in [
        ["--glyph", "blob"],
        ["--colour", "yellow"],
        ["--glyph", "owner"],
    ] {
        let refused = world
            .yard(&["role", "mark", "--role", two, flag[0], flag[1]])
            .unwrap_err()
            .to_string();
        assert!(refused.contains(flag[1]), "{refused}");
    }
}

/// `yard role picture`: a file is told by its bytes, not its name; a
/// wrong type, an SVG, a file over 512 KB and one outside the pixel
/// bounds are refused and store nothing; `--clear` clears; only a
/// configured role's own name.
#[test]
fn role_picture_sets_by_the_bytes_and_refuses_a_bad_file_storing_nothing() {
    use crate::store::picture_samples::{SVG, gif, jpeg, png};
    let world = World::new("role-picture");
    let role = world.config.role_names()[0].to_string();
    let file = |name: &str, bytes: &[u8]| {
        let path = world.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_string()
    };
    let picture = |path: &str| world.yard(&["role", "picture", path, "--by", &role]);
    // A PNG named .gif is a PNG.
    let set = picture(&file("face.gif", &png(128, 128))).unwrap();
    assert_eq!(set.value["type"], "image/png", "{}", set.text);
    let stored = world.store.picture(&role).unwrap().unwrap();
    let mut large = png(200, 200);
    large.resize(crate::store::PICTURE_MAX_BYTES + 1, 0);
    for (name, bytes, why) in [
        ("face.png", gif(), "PNG, JPEG or WebP"),
        ("face.png", SVG.to_vec(), "SVG"),
        ("face.svg", SVG.to_vec(), "SVG"),
        ("big.png", large, "512 KB"),
        ("small.jpg", jpeg(40, 40), "40 by 40"),
        ("wide.png", png(1500, 300), "1500 by 300"),
    ] {
        let refused = picture(&file(name, &bytes)).unwrap_err().to_string();
        assert!(refused.contains(why), "{name}: {refused}");
        assert_eq!(world.store.picture(&role).unwrap().as_ref(), Some(&stored));
    }
    // The bytes as the socket carries them: base64 on stdin.
    let path = file("face.jpg", &jpeg(100, 100));
    let cli = Cli::try_parse_from(["yard", "role", "picture", &path, "--by", &role]).unwrap();
    let sent = request(&cli.command).unwrap();
    assert!(matches!(
        &sent.command,
        Command::Role { command: RoleCommand::Picture { file: Some(file), .. } } if file.as_os_str() == "-"
    ));
    world
        .yard_with_stdin(&["role", "picture", "-", "--by", &role], &sent.stdin)
        .unwrap();
    assert_eq!(
        world.store.picture(&role).unwrap().unwrap().bytes,
        jpeg(100, 100)
    );
    // A file over the limit is refused before it is sent.
    let mut large = jpeg(100, 100);
    large.resize(crate::store::PICTURE_MAX_BYTES + 1, 0);
    let path = file("large.jpg", &large);
    let cli = Cli::try_parse_from(["yard", "role", "picture", &path, "--by", &role]).unwrap();
    assert!(
        request(&cli.command)
            .unwrap_err()
            .to_string()
            .contains("512 KB")
    );
    // A name that is no role, the owner's included, sets nothing.
    for name in ["owner", "nobody"] {
        let refused = world
            .yard(&["role", "picture", &path, "--by", name])
            .unwrap_err()
            .to_string();
        assert!(refused.contains("not a configured role"), "{refused}");
        assert_eq!(world.store.picture(name).unwrap(), None);
    }
    let cleared = world
        .yard(&["role", "picture", "--clear", "--by", &role])
        .unwrap();
    assert_eq!(cleared.value["cleared"], true);
    assert_eq!(world.store.picture(&role).unwrap(), None);
    let args = ["yard", "--config", "unused.toml", "role", "picture"];
    assert!(Cli::try_parse_from(args).is_err(), "a file or --clear");
}

/// `yard role picture --small`: the close-up is set only over a picture, by
/// the role's own name; `--clear` clears it alone, or with the picture.
#[test]
fn role_picture_small_is_set_over_a_picture_and_cleared_alone_or_with_it() {
    use crate::store::picture_samples::png;
    let world = World::new("role-close-up");
    let role = world.config.role_names()[0].to_string();
    let file = |name: &str, side: u32| {
        let path = world.dir.join(name);
        std::fs::write(&path, png(side, side)).unwrap();
        path.to_str().unwrap().to_string()
    };
    let (full, other, close) = (file("a.png", 128), file("b.png", 256), file("c.png", 64));
    let picture = |args: &[&str]| {
        let mut command = vec!["role", "picture", "--by", &role];
        command.extend(args);
        world.yard(&command)
    };
    let refused = picture(&["--small", &close]).unwrap_err().to_string();
    assert!(refused.contains("set the picture first"), "{refused}");
    picture(&[&full]).unwrap();
    let set = picture(&["--small", &close]).unwrap();
    assert!(set.text.contains("close-up set"), "{}", set.text);
    let refused = world
        .yard(&["role", "picture", "--small", &close, "--by", "owner"])
        .unwrap_err()
        .to_string();
    assert!(refused.contains("not a configured role"), "{refused}");
    let cleared = picture(&["--small", "--clear"]).unwrap();
    assert_eq!(cleared.value["cleared"], true, "{}", cleared.text);
    let none = picture(&["--small", "--clear"]).unwrap();
    assert!(none.text.contains("no close-up"), "{}", none.text);
    assert!(world.store.picture(&role).unwrap().is_some());
    picture(&["--small", &close]).unwrap();
    let new = picture(&[&other]).unwrap();
    assert!(new.text.contains("is cleared"), "{}", new.text);
    assert_eq!(world.store.small_picture(&role).unwrap(), None);
    picture(&["--small", &close]).unwrap();
    picture(&["--clear"]).unwrap();
    assert_eq!(world.store.picture(&role).unwrap(), None);
    assert_eq!(world.store.small_picture(&role).unwrap(), None);
}

/// `yard role name`: a configured role sets and clears its own display
/// name; a refused name stores nothing.
#[test]
fn role_name_sets_and_clears_and_refuses_with_the_reason() {
    let world = World::new("role-name");
    let role = world.config.role_names()[0].to_string();
    let name = |args: &[&str]| {
        let mut command = vec!["role", "name", "--by", &role];
        command.extend(args);
        world.yard(&command)
    };
    let set = name(&["Old Lantern"]).unwrap();
    assert_eq!(set.value["name"], "Old Lantern", "{}", set.text);
    let refused = name(&["yardd"]).unwrap_err().to_string();
    assert!(refused.contains("reserved"), "{refused}");
    assert_eq!(world.store.role_names().unwrap()[&role], "Old Lantern");
    let refused = world
        .yard(&["role", "name", "Lantern", "--by", "owner"])
        .unwrap_err()
        .to_string();
    assert!(refused.contains("not a configured role"), "{refused}");
    assert_eq!(name(&["--clear"]).unwrap().value["cleared"], true);
    assert!(world.store.role_names().unwrap().is_empty());
    let args = ["yard", "--config", "unused.toml", "role", "name"];
    assert!(Cli::try_parse_from(args).is_err(), "a name or --clear");
}

/// `YARD_URL` comes first, config or not; `[client] url` next; the socket
/// last (t-350, D27).
#[test]
fn yard_url_wins_over_the_config_and_the_client_url_over_the_socket() {
    let text = testing::full("yard.db").replacen(
        "[client]\n",
        "[client]\nurl = \"https://config.example.ts.net\"\n",
        1,
    );
    let with = Config::parse(&text, Path::new("/nonexistent")).unwrap();
    let without = Config::parse(&testing::full("yard.db"), Path::new("/nonexistent")).unwrap();
    let env = || Some("https://env.example.ts.net".to_string());
    assert_eq!(api_url(None, env()).as_deref(), env().as_deref());
    assert_eq!(api_url(Some(&with), env()).as_deref(), env().as_deref());
    assert_eq!(api_url(Some(&without), env()).as_deref(), env().as_deref());
    assert_eq!(
        api_url(Some(&with), None).as_deref(),
        Some("https://config.example.ts.net")
    );
    assert_eq!(
        api_url(Some(&with), Some(String::new())).as_deref(),
        Some("https://config.example.ts.net")
    );
    assert_eq!(api_url(Some(&without), Some(String::new())), None);
    // A job in a role's own account, whose token the network refuses.
    assert_eq!(api_url(Some(&with), Some(SOCKET_URL.to_string())), None);
    assert_eq!(api_url(None, None), None);
}

/// A config that names a socket does not let a caller with `YARD_URL`
/// and no token reach `yardd` unauthenticated: the send fails, naming
/// the token it lacks.
#[test]
fn yard_url_with_no_token_fails_naming_the_token_though_a_config_names_a_socket() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("/nonexistent")).unwrap();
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
        token: None,
    };
    let url = Some("http://127.0.0.1:9".to_string());
    let error = send_to(Some(&config), &request, url)
        .unwrap_err()
        .to_string();
    assert!(error.contains("YARD_TOKEN"), "{error}");
}

/// `--direct` opens the store as `yardd` does; while `yardd` holds the
/// store's owner lock it is the one writer, so `--direct` is refused (t-745).
#[test]
fn direct_is_refused_while_yardd_owns_the_store_and_runs_when_nothing_does() {
    let world = World::new("direct-refused");
    let path = world.dir.join("yard.toml");
    let direct = |args: &[&str]| {
        let base = ["yard", "--direct", "--config", path.to_str().unwrap()];
        run(&Cli::try_parse_from(base.iter().chain(args)).unwrap())
    };
    let owner = crate::store::held_elsewhere(&world.config.database, 4242);
    let error = direct(&["ticket", "list"]).unwrap_err().to_string();
    assert!(error.contains("yardd (pid 4242) owns the store"), "{error}");
    drop(owner);
    assert!(
        direct(&["ticket", "list"])
            .unwrap()
            .value
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// t-837: a role's own token may not take admin's waiting upload onto its
/// post: only an owner or admin caller writes `--from` a role with its own.
#[test]
fn a_role_token_is_refused_an_upload_admin_made() {
    let world = World::new("role-file-role-token");
    let page = world.dir.join("shot.png.txt");
    std::fs::write(&page, "hi").unwrap();
    let mut ask = |command: Command, stdin: String| {
        let mut command = command;
        set_by(&mut command, "admin", true);
        world.yard_command(&command, &stdin)
    };
    let id = file::upload(&page, None, &mut ask).unwrap().to_string();
    let posted = world.yard_as(
        "coordinator",
        &[
            "post",
            "--from",
            "coordinator",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "x",
            "--file-id",
            &id,
        ],
    );
    let error = posted.unwrap_err().to_string();
    assert!(error.contains("is not an upload of yours"), "{error}");
}

/// `token issue --identity` takes `role:<name>`, not a bare role name.
#[test]
fn token_issue_help_names_role_colon_name() {
    let mut root = Cli::command();
    let issue = root
        .find_subcommand_mut("token")
        .unwrap()
        .find_subcommand_mut("issue")
        .unwrap();
    let help = issue.render_long_help().to_string();
    assert!(help.contains("role:<name>"), "{help}");
    assert!(
        help.contains("role:<name>, worker:<host> or worker:review"),
        "{help}"
    );
    assert!(
        help.contains("--identity role:surveyor --bind-uid"),
        "{help}"
    );
    assert!(!help.contains("surveyor, flywheel"), "{help}");
}

/// In the owner's time zone a bare `--since` is that day's midnight there,
/// and the dates printed are days there.
#[test]
fn yard_stats_pipeline_takes_a_date_as_midnight_in_the_owners_zone() {
    let world = World::new("stats-pipeline-zone");
    world.clock.set_los_angeles();
    let at = |text| crate::store::parse_at(text).unwrap();
    for (title, when) in [
        ("before", "2026-12-21T07:59Z"),
        ("after", "2026-12-21T08:00Z"),
    ] {
        world.clock.step(at(when));
        let id = crate::store::testing::ticket(&world.store, title, &[]).id;
        let merged = serde_json::json!({"pr": 1, "commit": "c"});
        world.store.append_event(id, "merge.done", &merged).unwrap();
    }
    // 4 pm Pacific, when the UTC day has turned.
    world.clock.step(at("2026-12-25T00:01Z"));
    let value = world.value(&["stats", "pipeline", "--since", "2026-12-21", "--json"]);
    assert_eq!(
        value["windows"]["trial"],
        serde_json::json!(["2026-12-21", "2026-12-24"])
    );
    assert_eq!(value["windows"]["baseline"][0], "2026-11-23");
    assert_eq!(value["trial"]["all"]["tickets"], 1);
    assert_eq!(value["baseline"]["all"]["tickets"], 1);
}

/// D-1993-2: with yardd down, `--direct` counts the lanes a share reads from
/// the claims in the store: a parked ticket's claim holds none.
#[test]
fn direct_counts_a_lane_share_from_the_claims_in_the_store() {
    let world = World::new("direct-share");
    let path = world.dir.join("yard.toml");
    let direct = |args: &[&str]| {
        let base = ["yard", "--direct", "--config", path.to_str().unwrap()];
        run(&Cli::try_parse_from(base.iter().chain(args)).unwrap()).unwrap()
    };
    let store = &world.store;
    let make = |title: &str, milestone: &str| {
        let id = crate::store::testing::ticket(store, title, &[]).id;
        store.set_milestone(id, Some(milestone)).unwrap();
        id
    };
    let held = make("held", "one");
    let parked = make("parked", "app");
    let host = world.config.service.host.clone();
    for id in [held, parked] {
        // `--direct` reads the real clock: the claim must still be live.
        let long = std::time::Duration::from_secs(u64::from(u32::MAX));
        store
            .claim(id, &crate::service::holder(&host), long)
            .unwrap();
    }
    store
        .append_event(parked, "parked", &serde_json::json!({}))
        .unwrap();
    let other = make("other", "one");
    let fix = make("fix", "app");

    let ids = |out: Output| -> Vec<serde_json::Value> {
        let rows = out.value.as_array().unwrap().clone();
        rows.iter().map(|row| row["id"].clone()).collect()
    };
    let id = |ticket: crate::types::TicketId| serde_json::json!(ticket);
    let today = direct(&["ticket", "ready"]);
    let plain = direct(&["milestone", "list"]);
    assert_eq!(ids(today), [id(other), id(fix)]);
    assert!(!plain.text.contains("share"), "{}", plain.text);
    assert!(plain.value[0].get("share").is_none(), "{}", plain.value);

    let key = "repos.example/widgets.share_milestones";
    direct(&["set", key, r#"["app", "upkeep"]"#, "--why", "test"]);
    let key = "repos.example/widgets.share_percent";
    direct(&["set", key, "25", "--why", "test"]);

    let listed = direct(&["milestone", "list"]);
    assert!(
        listed
            .text
            .contains("share: 25% of lanes for app, upkeep; it holds 0 of the 1 lanes held"),
        "{}",
        listed.text
    );
    assert!(
        listed
            .text
            .contains("share names upkeep, which is no milestone of example/widgets"),
        "{}",
        listed.text
    );
    assert_eq!(listed.value[0]["share"]["lanes"], 0);
    assert_eq!(listed.value[0]["share"]["repo_lanes"], 1);
    assert_eq!(ids(direct(&["ticket", "ready"])), [id(fix), id(other)]);
}

/// console-api.md, "Running members": the show names each member of the
/// ticket's group still to end, and none once a park holds it.
#[test]
fn ticket_show_names_the_running_members_of_a_group() {
    let mut world = World::on("show-members", &testing::grouped("yard.db"));
    world.store = Store::open_configured(&world.config, world.clock.clone()).unwrap();
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    let holder = crate::service::holder("lane-host");
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    world.store.claim(id, &holder, day).unwrap();
    for event in [
        conductor::Event::Claimed {
            holder,
            worktree: crate::ports::git::Worktree {
                path: "wt".into(),
                branch: "lane".to_string(),
            },
        },
        conductor::Event::QuestionsAsked {
            job: crate::types::JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        conductor::Event::Built {
            job: crate::types::JobId(2),
            commit: crate::types::CommitSha("a".repeat(40)),
            node: None,
        },
    ] {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(id, &name, &payload).unwrap();
    }
    let show = || {
        world
            .yard(&["ticket", "show", &id.to_string()])
            .unwrap()
            .text
    };
    assert!(!show().contains("\nrunning: "), "{}", show());
    let run = world.store.start_run(id, "lane-host").unwrap();
    let start = |kind| {
        let job = world.store.new_job(run, id, kind).unwrap();
        world.store.set_job_handle(job.id, &job.key).unwrap();
    };
    // The check still waits for its slot while the reviews run.
    start(crate::ports::job_runner::JobKind::Review);
    start(crate::ports::job_runner::JobKind::Behaviour);
    let line = "\nrunning: code review, behaviour review";
    assert!(show().contains(line), "{}", show());
    start(crate::ports::job_runner::JobKind::Check);
    let line = "\nrunning: check, code review, behaviour review";
    assert!(show().contains(line), "{}", show());

    let park =
        serde_json::json!({"step": "check", "reason": "environment", "seen": "s", "logs": []});
    world.store.append_event(id, "parked", &park).unwrap();
    assert!(!show().contains("\nrunning: "), "{}", show());
}
