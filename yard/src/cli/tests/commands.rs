use super::*;

/// A repo's own check settings reach the check's order; unset, the
/// global ones do.
#[test]
fn a_repos_check_timeout_reaches_its_check() {
    let dir = temp_dir("repo-check-timeout");
    let text = testing::full(dir.join("yard.db").to_str().unwrap()).replacen(
        "check = \"cargo test\"\n",
        "check = \"cargo test\"\ncheck_timeout_secs = 5400\ncheck_env = [\"CI\"]\n\
             failed_test_pattern = '^FAIL (\\S+)$'\nrunning_test_pattern = '^SLOW (\\S+)$'\n",
        1,
    );
    let config = Config::parse(&text, &dir).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.check_timeout_secs, Some(5400));
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: crate::ports::job_runner::JobKind::Check,
        worktree: dir.join("worktree"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: crate::types::Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        head: None,
        slot: None,
        builds: None,
        lane: Default::default(),
        token_limit: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let order = |config: &Config| {
        let live = live_ports(
            config,
            &yard_binary(),
            Some("example/widgets"),
            &Default::default(),
        )
        .unwrap();
        live.jobs.prepare(&spec).unwrap().check.unwrap()
    };
    let check = order(&config);
    assert_eq!(check.check_timeout_ms, 5_400_000);
    assert_eq!(check.base_timeout_ms, Some(5_400_000));
    assert_eq!(check.check_env, ["CI"]);
    assert_eq!(
        check.failed_test_pattern,
        Some(crate::ports::github::TestPatterns::One(
            "^FAIL (\\S+)$".to_string()
        ))
    );
    assert_eq!(check.running_test_pattern.as_deref(), Some("^SLOW (\\S+)$"));

    let global =
        Config::parse(&testing::full(dir.join("yard.db").to_str().unwrap()), &dir).unwrap();
    let check = order(&global);
    assert_eq!(check.check_timeout_ms, 1_800_000);
    assert_eq!(check.base_timeout_ms, Some(1_800_000));
    assert_eq!(check.failed_test_pattern, None);
    assert_eq!(check.running_test_pattern, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// repos.md, "A repo's own briefs": `live_ports` hands a ticket's repo
/// the briefs directory its table names, so its jobs read that repo's
/// `build.md`; another repo, and a job with no repo, read `[jobs]
/// briefs`'. An edit to the file reaches the next job's brief.
#[test]
fn live_ports_gives_a_repo_its_own_briefs_and_every_other_job_the_shared_ones() {
    let dir = temp_dir("repo-own-briefs");
    let text = testing::full(dir.join("yard.db").to_str().unwrap()).replacen(
        "check = \"cargo test\"\n",
        "check = \"cargo test\"\nbriefs = \"own-briefs\"\n",
        1,
    ) + "\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\nrole = \"surveyor\"\ncheck = \"true\"\n";
    let mut config = Config::parse(&text, &dir).unwrap();
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let own = dir.join("own-briefs");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("build.md"), "# OWN-1 {{ticket}}\n").unwrap();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        token: None,
        ticket: TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: crate::ports::job_runner::JobKind::Build,
        worktree: dir.join("worktree"),
        brief: "Add the widget".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: crate::types::Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        head: None,
        slot: None,
        builds: None,
        lane: Default::default(),
        token_limit: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let prompt = |repo: Option<&str>| {
        let live = live_ports(&config, &yard_binary(), repo, &Default::default()).unwrap();
        let prompt = live.jobs.prepare(&spec).unwrap().prompt.unwrap();
        let guidance = include_str!("../../../briefs/tests.md").trim_end();
        prompt
            .strip_prefix(&format!("{guidance}\n\n"))
            .expect("build prompts start with the shared test guidance")
            .to_string()
    };
    assert!(prompt(Some("example/widgets")).starts_with("# OWN-1 t-1"));
    assert!(prompt(Some("example/gadgets")).starts_with("# Build a ticket\n"));
    assert!(prompt(None).starts_with("# Build a ticket\n"));
    std::fs::write(own.join("build.md"), "# OWN-2 {{ticket}}\n").unwrap();
    assert!(prompt(Some("example/widgets")).starts_with("# OWN-2 t-1"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Adapters wired twice from one cache make one token between them.
#[test]
fn live_ports_built_twice_share_one_token() {
    let dir = temp_dir("shared-token");
    let stub = Stub::serve(
        |line| match line.starts_with("GET /repos/example/widgets/pulls?") {
            true => reply("", 200, "[]"),
            false => open_pr_router(line),
        },
    );
    let key = key_file("cli-shared-token");
    let text = testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
        .replacen("\"keys/reviewer.pem\"", &format!("{key:?}"), 1);
    let path = dir.join("yard.toml");
    std::fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    let tokens = TokenCache::default();
    for _ in 0..2 {
        let live = live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens).unwrap();
        live.code_host
            .find_pr("example/widgets", "yard/t-1", None)
            .unwrap();
    }
    let posts = |prefix: &str| {
        stub.lines()
            .iter()
            .filter(|line| line.starts_with(prefix))
            .count()
    };
    assert_eq!(posts("POST /app/installations/42/access_tokens"), 1);
    assert_eq!(posts("GET /repos/example/widgets/installation"), 1);
    let _ = std::fs::remove_file(&key);
}

#[test]
fn the_credential_helper_reads_no_token_for_a_request_it_ignores() {
    let text = testing::full("yard.db").replacen(
        "# token_file = \"surveyor.token\"",
        "token_file = \"missing.token\"",
        1,
    );
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    // The host's own `YARD_TOKEN` and `YARD_TOKEN_FILE` must not decide the
    // outcome, and the lookup must not run for an ignored request.
    let lookups = std::cell::RefCell::new(Vec::new());
    let env_token = |name: &str| {
        lookups.borrow_mut().push(name.to_string());
        None
    };
    for (action, request) in [
        (
            "store",
            "protocol=https\nhost=github.com\npath=example/widgets\n",
        ),
        (
            "erase",
            "protocol=https\nhost=github.com\npath=example/widgets\n",
        ),
        (
            "get",
            "protocol=https\nhost=gitlab.com\npath=example/widgets\n",
        ),
        ("get", "protocol=https\nhost=github.com\n"),
    ] {
        let output = credential_helper(
            action,
            false,
            Some(&config),
            &env_token,
            &|| None,
            &mut request.as_bytes(),
        )
        .unwrap();
        assert_eq!(output.text, "", "{action} {request}");
    }
    assert!(
        lookups.borrow().is_empty(),
        "an ignored request read the environment"
    );
    let request = "protocol=https\nhost=github.com\npath=example/widgets\n";
    let error = credential_helper(
        "get",
        false,
        Some(&config),
        &env_token,
        &|| None,
        &mut request.as_bytes(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("missing.token"), "{error}");
    // Both variables come through the injected lookup, so the process's own
    // `YARD_TOKEN_FILE` (a job's token file) cannot bypass `missing.token`.
    assert_eq!(*lookups.borrow(), ["YARD_TOKEN", "YARD_TOKEN_FILE"]);
}

/// A GitHub token held for one git process (a tools fetch the runner
/// makes) is the helper's answer, and it asks `yardd` for nothing: with
/// no `YARD_TOKEN` and a config naming a token file that is not there,
/// the request would otherwise fail.
#[test]
fn the_credential_helper_answers_with_a_github_token_it_is_given() {
    let text = testing::full("yard.db").replacen(
        "# token_file = \"surveyor.token\"",
        "token_file = \"missing.token\"",
        1,
    );
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    // The skills pack's repo, which `[repos]` need not hold.
    let request = "protocol=https\nhost=github.com\npath=example/skills.git\n\n";
    let output = credential_helper(
        "get",
        false,
        Some(&config),
        &|_| panic!("the helper asked for a `yard` token"),
        &|| Some("ghs_held".to_string()),
        &mut request.as_bytes(),
    )
    .unwrap();
    assert_eq!(output.text, "username=x-access-token\npassword=ghs_held\n");
}

#[test]
fn the_credential_helper_answers_only_get_for_a_configured_github_repo() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("etc")).unwrap();
    let asked = std::cell::RefCell::new(Vec::new());
    let gh_token = |repo: &str| {
        asked.borrow_mut().push(repo.to_string());
        Ok("ghs_1".to_string())
    };
    let answer = |action: &str, input: &str| {
        credential(action, input, Some(&config.repos), &gh_token)
            .unwrap()
            .text
    };
    let request = "protocol=https\nhost=github.com\npath=example/widgets.git\n\n";
    assert_eq!(
        answer("get", request),
        "username=x-access-token\npassword=ghs_1\n"
    );
    assert_eq!(
        answer(
            "get",
            "protocol=https\nhost=github.com\npath=example/widgets\n"
        ),
        "username=x-access-token\npassword=ghs_1\n"
    );
    for input in [
        // No path: git sends none unless useHttpPath is set.
        "protocol=https\nhost=github.com\n",
        "protocol=https\nhost=gitlab.com\npath=example/widgets.git\n",
        "protocol=http\nhost=github.com\npath=example/widgets.git\n",
        "protocol=https\nhost=github.com\npath=example/other.git\n",
        "protocol=https\nhost=github.com\npath=example/widgets/extra\n",
        // A field after the blank line ending the request is not read.
        "protocol=https\nhost=github.com\n\npath=example/widgets\n",
    ] {
        assert_eq!(answer("get", input), "", "{input}");
    }
    assert_eq!(answer("store", request), "");
    assert_eq!(answer("erase", request), "");
    assert_eq!(*asked.borrow(), ["example/widgets", "example/widgets"]);
}

#[test]
fn bad_arguments_are_refused_before_the_store_is_touched() {
    for args in [
        &["ticket", "show", "t-x"][..],
        &["ticket", "show", "0"],
        &[
            "ticket",
            "new",
            "--repo",
            "r",
            "--summary",
            "S",
            "--title",
            "t",
            "--kind",
            "epic",
        ],
        &["ticket", "close", "t-1"],
        &["ticket", "close", "t-1", "--note", "x", "--into", "t-x"],
        &["ticket", "block", "t-1"],
        &["claim", "t-1", "--holder", "lane-a"],
        &["post"],
    ] {
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        assert!(Cli::try_parse_from(args).is_err());
    }
}

#[test]
fn by_is_optional_and_still_parses() {
    for args in [
        &["ack", "t-1"][..],
        &["unpark", "t-1"],
        &["answer", "t-1", "--text", "A"],
        &["settle", "t-1", "3", "--text", "R"],
        &["ticket", "close", "t-1", "--note", "x"],
        &["ticket", "close", "t-1", "--note", "x", "--into", "t-2"],
        &["ticket", "tier", "t-1", "deep"],
        &["ticket", "reopen", "t-1"],
        &["card", "withdraw", "1", "--why", "Moot"],
    ] {
        let base = ["yard", "--config", "unused.toml"];
        let mut bare = Cli::try_parse_from(base.iter().chain(args)).unwrap();
        assert_eq!(by_of(&mut bare.command), Some(&mut None), "{args:?}");
        let given = base.iter().chain(args).chain(&["--by", "surveyor"]);
        let mut given = Cli::try_parse_from(given).unwrap();
        let by = Some("surveyor".to_string());
        assert_eq!(by_of(&mut given.command), Some(&mut by.clone()));
        // yardd fills an absent name and keeps a given one; --direct
        // overwrites either.
        set_by(&mut bare.command, "flywheel", false);
        set_by(&mut given.command, "flywheel", false);
        assert_eq!(
            by_of(&mut bare.command).unwrap().as_deref(),
            Some("flywheel")
        );
        assert_eq!(by_of(&mut given.command), Some(&mut by.clone()));
        set_by(&mut given.command, "direct:7", true);
        assert_eq!(
            by_of(&mut given.command).unwrap().as_deref(),
            Some("direct:7")
        );
    }
    // A command with no `by` is left alone.
    let mut list = Cli::try_parse_from(["yard", "--config", "c", "ticket", "list"]).unwrap();
    assert!(by_of(&mut list.command).is_none());
}

#[test]
fn the_help_of_every_by_says_it_is_checked_against_the_token() {
    let mut root = Cli::command();
    let ticket = |root: &mut clap::Command, name: &str| {
        let ticket = root.find_subcommand_mut("ticket").unwrap();
        ticket
            .find_subcommand_mut(name)
            .unwrap()
            .render_long_help()
            .to_string()
    };
    let mut helps = vec![ticket(&mut root, "close"), ticket(&mut root, "tier")];
    for name in ["ack", "unpark", "answer", "settle", "resolve"] {
        let command = root.find_subcommand_mut(name).unwrap();
        helps.push(command.render_long_help().to_string());
    }
    for help in helps {
        assert!(
            help.contains("Checked against the caller's token"),
            "{help}"
        );
    }
}

#[test]
fn no_help_in_the_cli_says_stream() {
    fn walk(command: &mut clap::Command, path: String, found: &mut Vec<String>) {
        let help = command.render_long_help().to_string();
        let said = help.split(|c: char| !c.is_alphanumeric()).any(|word| {
            word.eq_ignore_ascii_case("stream") || word.eq_ignore_ascii_case("streams")
        });
        if said {
            found.push(path.clone());
        }
        for sub in command.get_subcommands_mut() {
            let name = format!("{path} {}", sub.get_name());
            walk(sub, name, found);
        }
    }
    let mut found = Vec::new();
    walk(&mut Cli::command(), "yard".into(), &mut found);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_help_of_pause_does_not_say_the_pause_is_in_memory() {
    let mut root = Cli::command();
    let pause = root.find_subcommand_mut("pause").unwrap();
    let help = pause.render_long_help().to_string();
    let words = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!words.contains("in memory"), "{help}");
    assert!(words.contains("stores it with the pause"), "{help}");
    assert!(
        words.contains("a restart keeps both, until a resume"),
        "{help}"
    );
}

#[test]
fn ticket_ids_parse_with_or_without_the_prefix() {
    assert_eq!(parse_ticket("t-7"), Ok(TicketId(7)));
    assert_eq!(parse_ticket("7"), Ok(TicketId(7)));
    assert_eq!(parse_ticket("x7"), Err(BadTicketId("x7".to_string())));
}

#[test]
fn compact_note_prints_the_summary_instruction_and_restore_puts_the_brief_back() {
    let mut world = World::new("activation-restore");
    world.activate_flywheel();
    world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    // A named role's list is part of the fixed part a compaction puts back.
    world
        .store
        .set_role_name("flywheel", "Wheel", &["surveyor", "flywheel", "switchyard"])
        .unwrap();
    let note = world.yard(&["activation", "compact-note"]).unwrap();
    assert!(note.text.contains("<yard-fixed>"), "{}", note.text);
    assert!(
        note.text
            .contains("Keep every item the session said it is holding")
    );
    let id = world.activation();
    let restored = world
        .yard_in(id, "flywheel", &["activation", "restore"])
        .unwrap();
    assert!(
        restored.text.starts_with("<yard-fixed>\n"),
        "{}",
        restored.text
    );
    assert!(
        restored
            .text
            .contains("### The newest posts on the subject\n")
    );
    assert!(
        restored.text.contains("## Role names\n") && restored.text.contains("- flywheel: Wheel\n"),
        "{}",
        restored.text
    );
    // The text alone records nothing: the caller records the compaction
    // once the text is out, with what the answer carried.
    assert_eq!(world.store.compactions_recorded(id).unwrap(), 0);
    let cli = Cli::parse_from(["yard", "activation", "restore"]);
    let next = restored_after(&cli, &restored).unwrap();
    let Command::Activation {
        command: ActivationCommand::Restored { shown_seq, .. },
    } = &next.command
    else {
        panic!("{:?}", next.command)
    };
    assert_eq!(restored.value["shown_seq"], *shown_seq);
    world
        .yard_in(
            id,
            "flywheel",
            &[
                "activation",
                "restored",
                "--shown-seq",
                &shown_seq.to_string(),
                "--mark",
                "m1",
            ],
        )
        .unwrap();
    assert_eq!(world.store.compactions_recorded(id).unwrap(), 1);
    let refused = world.yard(&["activation", "restore"]).unwrap_err();
    assert!(
        refused.to_string().contains("activation's token"),
        "{refused}"
    );
}

#[test]
fn activation_brief_prints_the_brief_and_records_nothing() {
    let mut world = World::new("activation-brief");
    let charter = world.dir.join("charter.md");
    world.config.authority.path = Some(crate::config::testing::authority_file(&world.dir));
    std::fs::write(&charter, "## Standing rules\n\n- Rule one.\n").unwrap();
    world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let role = crate::config::Role {
        charter: Some(charter),
        ..crate::config::Role::default()
    };
    world.config.roles = Some(
        [
            ("coordinator".to_string(), role),
            ("other".to_string(), crate::config::Role::default()),
        ]
        .into(),
    );
    // The note brings a skill whose text cannot be read.
    let asked = crate::store::PostSkill {
        name: "method".into(),
        repo: "example/pack".into(),
        version: "v1".into(),
        blob: "0".repeat(40),
    };
    let note = crate::store::NewPost {
        sender: "surveyor".into(),
        addressee: Some("coordinator".into()),
        kind: crate::store::PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "A host is down.".into(),
    };
    let note = world
        .store
        .with_skills("surveyor", vec![asked], || world.store.new_post(&note))
        .unwrap()
        .id;
    let evidence = format!("P-{note}");
    world
        .yard(&[
            "lesson",
            "add",
            "--role",
            "coordinator",
            "--kind",
            "fact",
            "--scope",
            "kind:post",
            "--evidence",
            &evidence,
            "--text",
            "hosts come back on their own",
        ])
        .unwrap();
    let before = world.store.posts_since(Timestamp(0)).unwrap();
    let subject = format!("post:{note}");
    let printed = world
        .yard(&[
            "activation",
            "brief",
            "--role",
            "coordinator",
            "--subject",
            &subject,
        ])
        .unwrap();
    assert!(
        printed
            .text
            .starts_with("## How an activation works\n\nYou are one session")
    );
    assert!(printed.text.contains("- Rule one."));
    assert!(printed.text.contains("hosts come back on their own"));
    assert!(printed.text.contains("A host is down."));
    assert!(printed.text.contains("## Skill method is missing"));
    assert_eq!(printed.value["brief_bytes"], printed.text.len());
    let lessons = world.store.live_lessons("coordinator").unwrap();
    assert_eq!(lessons[0].last_applied_at, None);
    assert_eq!(world.store.posts_since(Timestamp(0)).unwrap(), before);
    for (role, error) in [("nobody", "not a role"), ("other", "names no charter")] {
        let refused = world
            .yard(&["activation", "brief", "--role", role, "--subject", &subject])
            .unwrap_err();
        assert!(refused.to_string().contains(error), "{refused}");
    }
}

#[test]
fn activation_and_topic_attach_commands_act_on_the_store() {
    let mut world = World::new("activation-commands");
    let charter = world.dir.join("charter.md");
    world.config.authority.path = Some(crate::config::testing::authority_file(&world.dir));
    std::fs::write(&charter, "Land tickets.\n").unwrap();
    let role: crate::config::Role = toml::from_str(&format!(
        "charter = {:?}\nmodel = {{ model = \"m\", family = \"f\" }}\n\
             max_tokens_per_day = 1000000\n",
        charter.display().to_string()
    ))
    .unwrap();
    world.config.roles = Some([("flywheel".to_string(), role)].into());
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    world.store = Store::open(&world.config.database, clock)
        .unwrap()
        .with_routing(world.config.park_routing());
    let note = world.value(&[
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "n",
    ]);
    let subject = format!("topic:{}", note["id"]);
    let listed = world.value(&["activation", "list", "--role", "flywheel"]);
    assert_eq!(listed[0]["subject"], subject.as_str());
    assert_eq!(listed[0]["state"], "queued");
    let start = |role: &str| {
        world.yard(&[
            "activation",
            "start",
            "--role",
            role,
            "--subject",
            &subject,
            "--by",
            "owner",
        ])
    };
    let twice = start("flywheel").unwrap_err().to_string();
    assert!(twice.contains("already has an activation"), "{twice}");
    let off = start("surveyor").unwrap_err().to_string();
    assert!(off.contains("has no activations"), "{off}");
    let stopped = world.value(&["activation", "stop", "A-1"]);
    assert_eq!(stopped["end_reason"], "stopped");
    let shown = world.yard(&["activation", "show", "1"]).unwrap();
    assert!(shown.text.contains("ended stopped") && shown.text.ends_with("log: -"));
    let started = start("flywheel").unwrap().value;
    assert_eq!(started["started_by"], "owner");
    // A topic is not an owner's note: the day's cap holds it.
    assert_eq!(started["uncapped"], false);
    let topic = note["id"].to_string();
    let attach = |by: &str| world.yard(&["topic", "attach", &topic, "--by", by]);
    attach("flywheel").unwrap();
    let held = attach("switchyard").unwrap_err().to_string();
    assert!(held.contains("flywheel"), "{held}");
    world
        .yard(&["topic", "detach", &topic, "--by", "flywheel"])
        .unwrap();
    attach("switchyard").unwrap();
    let opened = world.value(&[
        "topic",
        "attach",
        "--new",
        "--to",
        "owner",
        "--text",
        "Live chat.",
        "--by",
        "flywheel",
    ]);
    assert_eq!(opened["role"], "flywheel");
    assert!(opened["topic"].as_i64().unwrap() > note["id"].as_i64().unwrap());
}

#[test]
fn post_takes_a_decisions_reach_and_a_refused_one_files_nothing() {
    let world = World::new("post-reach");
    let repo = world.config.repos.keys().next().unwrap().clone();
    let tickets = |world: &World| world.store.list_tickets().unwrap().len();
    let before = tickets(&world);
    let decision = |more: &[&str]| {
        let mut args = vec![
            "post",
            "--from",
            "surveyor",
            "--to",
            "flywheel",
            "--kind",
            "decision",
            "--text",
            "No cycles.",
        ];
        args.extend(more);
        world.yard(&args)
    };
    assert!(decision(&["--reach", "repo", "--repo", &repo]).is_err());
    assert!(decision(&["--reach", "repo", "--repo", "no/such", "--doc", "d.md"]).is_err());
    assert!(decision(&["--doc", "d.md"]).is_err());
    assert_eq!(tickets(&world), before);
    let posted = decision(&["--reach", "repo", "--repo", &repo, "--doc", "docs/a.md"]).unwrap();
    assert_eq!(posted.value["reach"], "repo");
    assert_eq!(posted.value["doc"], "docs/a.md");
    assert_eq!(tickets(&world), before + 1);
    let id = posted.value["id"].to_string();
    let replacing = decision(&[
        "--reach",
        "repo",
        "--repo",
        &repo,
        "--doc",
        "docs/a.md",
        "--replaces",
        &id,
    ])
    .unwrap();
    assert_eq!(replacing.value["replaces"], posted.value["id"]);
    let note = world.yard(&[
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "n",
        "--reach", "ticket",
    ]);
    assert!(note.is_err());
}

#[test]
fn a_post_line_has_eight_fields_and_its_body_reverses() {
    let body = "a\\b\nc\td\re\\n  ";
    let post = Post {
        id: 7,
        at: Timestamp(9),
        sender: "owner".to_string(),
        addressee: "all".to_string(),
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(3),
        body: body.to_string(),
        topic: Some(3),
        decision: None,
        tags: Vec::new(),
        fyi: Vec::new(),
        detail: None,
        card: None,
        card_text: None,
        card_answer: None,
        turn: false,
        revision: 1,
        edited: false,
    };
    let line = post_line(&post);
    let fields: Vec<&str> = line.split('\t').collect();
    assert_eq!(
        fields,
        ["7", "9", "owner", "all", "answer", "-", "3", &escape(body)]
    );
    assert!(!fields[7].contains(['\n', '\t', '\r']));
    assert_eq!(unescape(fields[7]), body);
}

#[test]
fn works_open_place_and_list_their_open_topics_through_the_cli() {
    let world = World::new("works");
    let yard = |args: &[&str]| world.yard(args).map(|out| out.text);
    let open = [
        "work", "open", "--name", "Console", "--slug", "console", "--scope", "S",
    ];
    assert_eq!(
        yard(&[&open[..], &["--by", "flywheel"]].concat()).unwrap(),
        "console"
    );
    yard(&[
        "work",
        "open",
        "--name",
        "Flaky tests",
        "--slug",
        "flakes",
        "--scope",
        "S",
        "--by",
        "switchyard",
    ])
    .unwrap();
    let args = [
        "yard", "--config", "c", "work", "open", "--name", "N", "--slug", "n",
    ];
    assert!(Cli::try_parse_from([&args[..], &["--scope", "S", "--stream"]].concat()).is_err());

    let post = |from: &str, more: &[&str]| {
        let base = [
            "post", "--from", from, "--to", "owner", "--kind", "post", "--text", "hi",
        ];
        yard(&[&base[..], more].concat())
    };
    // A key without a channel is refused with the reason, not a bare
    // missing-`--work` error from the parser.
    let error = post("flywheel", &["--key", "t::a"]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("a key belongs to a thread in a channel"),
        "{error}"
    );
    let keyed = post("flywheel", &["--work", "flakes", "--key", "t::a"]).unwrap();
    let again = post("switchyard", &["--work", "flakes", "--key", "t::a"]).unwrap_err();
    assert!(
        again.to_string().contains(&format!("open thread {keyed}")),
        "{again}"
    );
    let general = post("switchyard", &[]).unwrap();
    assert_eq!(
        yard(&[
            "topic", "place", &general, "--work", "console", "--by", "surveyor"
        ])
        .unwrap(),
        "Placed in Console by surveyor"
    );
    // Only triage or the owner moves a thread.
    assert!(
        yard(&[
            "topic",
            "place",
            &keyed,
            "--work",
            "console",
            "--by",
            "switchyard"
        ])
        .is_err()
    );
    assert_eq!(
        yard(&[
            "topic", "place", &keyed, "--work", "console", "--by", "surveyor"
        ])
        .unwrap(),
        "Moved from Flaky tests to Console by surveyor"
    );
    // Every open topic in it, whoever its members: the reader names
    // nobody.
    let open = yard(&["read", "--open-topics", "--work", "console"]).unwrap();
    assert_eq!(
        open,
        format!(
            "{keyed}\tpost\t-\tflywheel,owner\t-\thi\n{general}\tpost\t-\towner,switchyard\t-\thi"
        )
    );
    assert!(yard(&["read", "--open-topics", "--work", "nope"]).is_err());
    // `--work` reads only with `--open-topics`.
    let read = ["yard", "--config", "c", "read", "--work", "console"];
    assert!(Cli::try_parse_from(read).is_err());
    assert_eq!(
        yard(&["work", "list"]).unwrap(),
        "console\tcurrent\t2\tConsole\nflakes\tcurrent\t0\tFlaky tests"
    );
}

#[test]
fn alert_hand_gives_the_owner_the_card_with_the_roles_words() {
    use crate::store::alerts::{AlertKind, Raise};
    let world = World::on(
        "alert-hand",
        &testing::team_alerts(&testing::full("yard.db")),
    );
    world.store.waiter_opened("switchyard", None).unwrap();
    let alert = world
        .store
        .raise_alert(Raise {
            kind: AlertKind::Host,
            key: "host box".to_string(),
            card: crate::store::cards::host_card(
                "box",
                false,
                crate::types::Timestamp(1),
                crate::types::Timestamp(2),
                1,
                Some("switchyard"),
                &Default::default(),
            ),
            ticket: None,
            subject: None,
            away: None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(alert.addressee, "switchyard");
    let id = alert.id.to_string();
    let card = world
        .yard(&[
            "alert",
            "hand",
            &id,
            "--why",
            "it needs hands",
            "--by",
            "switchyard",
        ])
        .unwrap();
    let card = world.store.post(card.text.parse().unwrap()).unwrap();
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body.contains("Switchyard: it needs hands"),
        "{}",
        card.body
    );
    let again = world
        .yard(&["alert", "hand", &id, "--why", "again", "--by", "switchyard"])
        .unwrap_err();
    assert!(again.to_string().contains("already has"), "{again}");
    // `--why` is required by the parser.
    let args = ["yard", "--config", "c", "alert", "hand", "1"];
    assert!(Cli::try_parse_from(args).is_err());
}

#[test]
fn topic_place_over_the_socket_refuses_a_destination_that_is_not_exactly_one() {
    let world = World::new("place-socket");
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &world.jobs,
        git: &world.git,
    };
    let root = world
        .store
        .new_post(&board_post("surveyor", "flywheel", "hi"))
        .unwrap()
        .id;
    world
        .store
        .open_work(&NewWork {
            slug: "console".into(),
            name: "Console".into(),
            scope: "The console".into(),
            keeper: None,
            by: "surveyor".into(),
        })
        .unwrap();
    for (work, general) in [(None, false), (Some("console".to_string()), true)] {
        let command = Command::Topic {
            command: TopicCommand::Place {
                topic: root,
                work,
                general,
                by: Some("surveyor".into()),
            },
        };
        let error = execute(&command, &env, &mut "".as_bytes())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("work") && error.contains("general"),
            "{error}"
        );
    }
    assert_eq!(world.store.works().unwrap()[0].open, 0);
}

#[test]
fn work_hide_and_show_store_the_flag_for_the_owner_and_refuse_general_a_role_and_others() {
    let world = World::new("work-hide");
    world
        .yard(&[
            "work",
            "open",
            "--name",
            "Design",
            "--slug",
            "design",
            "--scope",
            "All of it",
            "--by",
            "surveyor",
        ])
        .unwrap();
    let hide = |verb: &str, slug: &str, by: &str| {
        world
            .yard(&["work", verb, slug, "--by", by])
            .map(|o| o.text)
    };
    assert_eq!(hide("hide", "design", "owner").unwrap(), "design hidden");
    assert!(world.store.work("design").unwrap().hidden);
    assert_eq!(hide("show", "design", "owner").unwrap(), "design shown");
    assert!(!world.store.work("design").unwrap().hidden);
    assert_eq!(hide("hide", "design", "admin").unwrap(), "design hidden");
    assert!(hide("show", "design", "flywheel").is_err());
    assert!(
        world.store.work("design").unwrap().hidden,
        "a refusal writes nothing"
    );
    let general = hide("hide", "general", "owner").unwrap_err().to_string();
    assert!(general.contains("General"), "{general}");
    assert!(
        hide("hide", "flywheel", "owner").is_err(),
        "a role's page is no channel"
    );
}

/// Finding 5071: `yard --config candidate.toml config check` reads the file
/// it is given and nothing else: no yardd (the config names a socket nobody
/// listens on), no token, no store (the database file is never made). It
/// exits 1 and names the route that moved.
#[test]
fn config_check_runs_locally_on_the_config_it_is_given() {
    let dir = temp_dir("config-check-local");
    let database = dir.join("yard.db");
    let fixture = include_str!("../../../tests/fixtures/park_routing/live.toml")
        .replace("parks = [\"merge_workflow\"]", "parks = []");
    let text = testing::own_roles(&format!(
        "{}\n{fixture}",
        testing::full(database.to_str().unwrap())
    ));
    let path = dir.join("candidate.toml");
    std::fs::write(&path, text).unwrap();
    let cli = Cli::try_parse_from([
        "yard",
        "--config",
        path.to_str().unwrap(),
        "config",
        "check",
    ])
    .unwrap();
    let output = crate::cli::run_in(&cli, &|_| None).unwrap();
    assert_eq!(output.code, 1, "{}", output.text);
    assert!(
        output
            .text
            .contains("aakshintala/fiber merge_workflow: before coordinator, now flywheel"),
        "{}",
        output.text
    );
    assert!(
        output.value["changed"]
            .as_array()
            .is_some_and(|each| !each.is_empty())
    );
    assert!(
        output
            .text
            .contains("\naakshintala/fiber stall alerts: flywheel"),
        "{}",
        output.text
    );
    assert!(
        output.value["alerts"]
            .as_array()
            .unwrap()
            .contains(&json!({"repo": "aakshintala/yard", "key": "churn", "role": "coordinator"})),
        "{}",
        output.value
    );
    // `--against` keeps the report, its facts and the exit 1, and adds after.
    let against = check_file(&path, Some(&path)).unwrap();
    assert_eq!(against.code, 1, "{}", against.text);
    assert_eq!(against.text, format!("{}\nno change", output.text));
    assert_eq!(against.value["changed"], output.value["changed"]);
    assert_eq!(against.value["alerts"], output.value["alerts"]);
    assert!(!database.exists(), "the check opened no store");
}

/// `yard pipeline show` prints a group with its members, and each member
/// with its group (pipeline.md section 1, "Groups").
#[test]
fn pipeline_show_prints_a_group_and_its_members() {
    use crate::conductor::pipeline::{NodeType, Pipeline};
    use crate::conductor::pipeline_load::Loaded;
    let dir = temp_dir("pipeline-show-group");
    let mut config =
        Config::parse(&testing::full(dir.join("yard.db").to_str().unwrap()), &dir).unwrap();
    let mut pipeline = Pipeline::default_pipeline().clone();
    pipeline.name = "grouped".to_string();
    let mut group = pipeline.node("publish").unwrap().clone();
    group.name = "verdicts".to_string();
    group.kind = NodeType::Group;
    group.edges = [("pass", "publish"), ("fail", "fix")]
        .map(|(outcome, to)| (outcome.into(), to.into()))
        .into();
    group.members = vec!["check".to_string(), "code_review".to_string()];
    pipeline.nodes.push(group);
    config.pipelines = Loaded {
        pipelines: [("grouped".to_string(), Pipeline::keep(pipeline))].into(),
        forms: Default::default(),
    };
    let show = PipelineCommand::Show {
        name: Some("grouped".to_string()),
    };
    let output = pipeline_command(&show, None, Some(&config)).unwrap();
    let line = |name: &str| {
        let mut lines = output.text.lines();
        lines
            .find(|line| line.split_whitespace().next() == Some(name))
            .unwrap_or_else(|| panic!("no {name} in {}", output.text))
    };
    assert!(line("verdicts").contains("[members: check, code_review]"));
    assert!(line("verdicts").contains("group"));
    assert!(line("check").contains("[in verdicts]"));
    assert!(line("code_review").contains("[in verdicts]"));
    assert!(!line("behaviour_review").contains("[in "));
    let nodes = output.value["nodes"].as_array().unwrap();
    let group = nodes.iter().find(|n| n["node"] == "verdicts").unwrap();
    assert_eq!(group["members"], json!(["check", "code_review"]));
}

/// `yard pipeline show` marks a label-gated node in its table and gives the
/// label in its JSON (t-1150).
#[test]
fn pipeline_show_names_a_nodes_label_gate() {
    use crate::conductor::pipeline::{Pipeline, When, gate_label};
    use crate::conductor::pipeline_load::Loaded;
    let dir = temp_dir("pipeline-show-label");
    let mut config =
        Config::parse(&testing::full(dir.join("yard.db").to_str().unwrap()), &dir).unwrap();
    let mut pipeline = Pipeline::default_pipeline().clone();
    pipeline.name = "gated".to_string();
    pipeline
        .nodes
        .iter_mut()
        .find(|node| node.name == "diagnose")
        .unwrap()
        .when = Some(When::Label(gate_label("needs-plan")));
    config.pipelines = Loaded {
        pipelines: [("gated".to_string(), Pipeline::keep(pipeline))].into(),
        forms: Default::default(),
    };
    let show = PipelineCommand::Show {
        name: Some("gated".to_string()),
    };
    let output = pipeline_command(&show, None, Some(&config)).unwrap();
    assert!(
        output.text.contains("[label needs-plan only]"),
        "{}",
        output.text
    );
    let diagnose = output.value["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["node"] == "diagnose")
        .unwrap();
    assert_eq!(diagnose["when"], json!({ "label": "needs-plan" }));
}

/// `config check` of `new`, against `live` when given one.
fn check_file(new: &Path, live: Option<&Path>) -> Result<Output, CliError> {
    let mut args = vec!["yard", "--config", new.to_str().unwrap(), "config", "check"];
    if let Some(live) = live {
        args.extend(["--against", live.to_str().unwrap()]);
    }
    crate::cli::run_in(&Cli::try_parse_from(args).unwrap(), &|_| None)
}

#[test]
fn config_check_accepts_repos_with_roles() {
    let dir = temp_dir("config-check-repo-roles");
    let path = dir.join("yard.toml");
    let text = testing::full(dir.join("yard.db").to_str().unwrap());
    std::fs::write(&path, text).unwrap();
    let output = check_file(&path, None).unwrap();
    assert_eq!(output.code, 0, "{}", output.text);
}

/// A loadable config whose one repo lists `workflows`, written to `name`.
fn with_workflows(dir: &Path, name: &str, workflows: &[(&str, bool)]) -> std::path::PathBuf {
    let database = dir.join("yard.db");
    let mut text = testing::full(database.to_str().unwrap());
    let config = Config::parse(&text, dir).unwrap();
    let repo = config.repos.keys().next().unwrap();
    for (workflow, jobs) in workflows {
        text.push_str(&format!(
            "\n[[repos.{repo:?}.alert_workflows]]\nworkflow = \"{workflow}\"\n"
        ));
        if *jobs {
            text.push_str("jobs = [\"mutants\"]\n");
        }
    }
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// P-13526: a new block one line early takes `jobs` from the entry before it.
#[test]
fn config_check_against_shows_the_entry_a_line_moved_into() {
    let dir = temp_dir("config-check-against");
    let live = with_workflows(&dir, "live.toml", &[("scheduled.yml", true)]);
    let new = with_workflows(
        &dir,
        "new.toml",
        &[("scheduled.yml", false), ("mutants-scheduled.yml", true)],
    );
    let output = check_file(&new, Some(&live)).unwrap();
    // The differences leave the exit code as the park routes set it.
    assert_eq!(output.code, check_file(&new, None).unwrap().code);
    let diff = "alert_workflows\n  \
        changed: { jobs = [\"mutants\"], workflow = \"scheduled.yml\" } -> \
        { workflow = \"scheduled.yml\" }\n  \
        added: { jobs = [\"mutants\"], workflow = \"mutants-scheduled.yml\" }";
    assert!(output.text.ends_with(diff), "{}", output.text);
    assert_eq!(
        output.value["against"][0]["added"][0],
        "{ jobs = [\"mutants\"], workflow = \"mutants-scheduled.yml\" }"
    );

    // Both entries in both files: `jobs` moves from one to the other.
    let live = with_workflows(&dir, "live.toml", &[("a.yml", true), ("b.yml", false)]);
    let new = with_workflows(&dir, "new.toml", &[("a.yml", false), ("b.yml", true)]);
    let text = check_file(&new, Some(&live)).unwrap().text;
    let diff = "alert_workflows\n  \
        changed: { jobs = [\"mutants\"], workflow = \"a.yml\" } -> { workflow = \"a.yml\" }\n  \
        changed: { workflow = \"b.yml\" } -> { jobs = [\"mutants\"], workflow = \"b.yml\" }";
    assert!(text.ends_with(diff), "{text}");
}

#[test]
fn config_check_without_against_is_unchanged_and_names_a_live_file_it_cannot_read() {
    let dir = temp_dir("config-check-plain");
    let new = with_workflows(&dir, "new.toml", &[("a.yml", true)]);
    let config = Config::load(&new).unwrap();
    let (mut expected, found) = crate::config::route_check::report(&config);
    let alerts = crate::config::route_check::repo_alerts(&config);
    for alert in &alerts {
        expected.push_str(&format!("\n{alert}"));
    }
    let plain = check_file(&new, None).unwrap();
    assert_eq!(plain.text, expected);
    assert_eq!(plain.value, json!({ "changed": found, "alerts": alerts }));
    let same = check_file(&new, Some(&new)).unwrap();
    assert_eq!(same.text, format!("{expected}\nno change"));

    // A live file this build would refuse is still compared.
    let old = dir.join("old.toml");
    std::fs::write(&old, "no_such_key = 1\n").unwrap();
    let text = check_file(&new, Some(&old)).unwrap().text;
    assert!(
        text.contains("\nno_such_key\n  old: 1\n  new: (not set)"),
        "{text}"
    );

    let missing = dir.join("missing.toml");
    std::fs::write(&old, "not toml [").unwrap();
    for live in [&missing, &old] {
        let error = check_file(&new, Some(live)).unwrap_err();
        assert_eq!(error.code(), 1);
        assert!(
            error.to_string().contains(live.to_str().unwrap()),
            "{error}"
        );
    }
}

#[test]
fn config_check_against_reads_each_files_own_role_files() {
    let dir = temp_dir("config-check-roles");
    let new = with_workflows(&dir, "new.toml", &[]);
    let roles = dir.join("roles.d");
    std::fs::create_dir(&roles).unwrap();
    std::fs::write(
        roles.join("extra.toml"),
        "activations = false\nratifier = \"surveyor\"\n",
    )
    .unwrap();
    // One folder: nothing differs.
    let beside = dir.join("live.toml");
    std::fs::copy(&new, &beside).unwrap();
    let text = check_file(&new, Some(&beside)).unwrap().text;
    assert!(text.ends_with("\nno change"), "{text}");
    // Another folder, with no roles.d: the role is only the new side's.
    std::fs::create_dir(dir.join("other")).unwrap();
    let apart = dir.join("other/live.toml");
    std::fs::copy(&new, &apart).unwrap();
    let text = check_file(&new, Some(&apart)).unwrap().text;
    assert!(
        text.contains("roles.extra.ratifier\n  old: (not set)\n  new: \"surveyor\""),
        "{text}"
    );
}

#[test]
fn activation_show_prints_a_sweep_batchs_member_count_and_cost() {
    let mut world = World::new("activation-show-sweep");
    world.activate_flywheel();
    world.config.sweep.minutes = 15;
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut world.store, spare);
    world.store = store.with_routing(world.config.park_routing());
    for text in ["water", "feed"] {
        world
            .store
            .add_commitment("flywheel", "in:2m", text, 30)
            .unwrap();
    }
    world.clock.advance(std::time::Duration::from_secs(20 * 60));
    world.store.fire_due().unwrap();
    // Past the hour plain reminders wait by themselves.
    world.clock.advance(std::time::Duration::from_secs(75 * 60));
    world.store.sweep_roles().unwrap();
    let row = world.store.activation(1).unwrap();
    let batch = row.subject().unwrap().id.unwrap();
    world.store.record_part_members(batch).unwrap();
    let started = crate::store::Started {
        key: "A-1".to_string(),
        ..crate::store::Started::default()
    };
    world.store.mark_running(1, &started).unwrap();
    let ended = crate::store::Ended {
        cost_usd: Some(0.25),
        ..crate::store::Ended::default()
    };
    let exit = crate::store::Exit::Job { succeeded: true };
    world.store.end_activation(1, exit, &ended).unwrap();

    let shown = world.yard(&["activation", "show", "1"]).unwrap();
    assert!(
        shown.text.contains("\nsweep batch: 2 members, $0.25\n"),
        "{}",
        shown.text
    );
}

#[test]
fn activation_resume_command_clears_the_streak_and_hold() {
    let (store, _) = crate::store::testing::store();
    let config = crate::config::Config::parse(
        &crate::config::testing::full("yard.db"),
        std::path::Path::new(""),
    )
    .unwrap();
    let command = crate::cli::Command::Activation {
        command: crate::cli::ActivationCommand::Resume { host: None },
    };
    crate::store::testing::activation_failed_to_start(&store);
    crate::store::testing::activation_failed_to_start(&store);
    let output = crate::cli::execute_store(&command, &store, &config, &mut "".as_bytes()).unwrap();
    assert_eq!(output.value, serde_json::json!({"resumed": true}));
    assert_eq!(output.text, "Activations resumed");
    crate::store::testing::activation_failed_to_start(&store);
    assert!(!store.activations_held().unwrap());
    crate::store::testing::activation_failed_to_start(&store);
    crate::store::testing::activation_failed_to_start(&store);
    assert!(store.activations_held().unwrap());
    crate::cli::execute_store(&command, &store, &config, &mut "".as_bytes()).unwrap();
    assert!(!store.activations_held().unwrap());
}
