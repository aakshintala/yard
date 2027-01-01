//! The config's load and settings tests.

use super::*;

mod ci_verdict;
mod generated;
mod models_and_roles;
mod owner_threads;
mod rentals;
mod repos_d;
mod sections;
mod shared_charter;
mod skills;
mod split_check;
mod subjects;
mod unnamed;
mod unset_routes;

#[test]
fn linux_and_mac_check_names_must_not_overlap() {
    let scratch = crate::testing::TempDir::new("config", "linux-checks");
    let base = testing::full("yard.db");
    for name in ["same", "tests (*)"] {
        let entry = format!(
            "[repos.\"example/widgets\"]\nmac_checks = [{name:?}]\nlinux_checks = [{name:?}]"
        );
        let text = base.replacen("[repos.\"example/widgets\"]", &entry, 1);
        let error = Config::parse(&text, scratch.path())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("both linux_checks and mac_checks"),
            "{error}"
        );
    }
    // Distinct patterns may overlap at runtime; matching both disables routing.
    let text = base.replacen(
        "[repos.\"example/widgets\"]",
        "[repos.\"example/widgets\"]\nmac_checks = [\"tests (*)\"]\nlinux_checks = [\"tests (4)*\"]",
        1,
    );
    Config::parse(&text, scratch.path()).unwrap();
}

/// `[roles] standup_chair` and `standup_wait_minutes` sit beside the
/// roles' tables; a chair that is not a configured role fails the load
/// (roles.md section 4).
#[test]
fn the_standup_keys_load_and_a_chair_that_is_not_a_configured_role_fails() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let with = |roles: &str| format!("{}\n{roles}", testing::only("yard.db", "surveyor"));
    let config = Config::parse(
        &with(
            "[roles]\nstandup_chair = \"surveyor\"\nstandup_wait_minutes = 45\n\n\
                 [roles.surveyor]\nmax_parallel = 3\n",
        ),
        dir,
    )
    .unwrap();
    assert_eq!(
        config.standup,
        Standup {
            chair: "surveyor".to_string(),
            wait_minutes: 45
        }
    );
    assert_eq!(config.role("surveyor").max_parallel, 3);
    assert_eq!(config.role_order, ["surveyor"]);
    assert_eq!(config.park_routing().standup.chair, "surveyor");
    // A card may name only a role with a table, not any built-in name.
    assert_eq!(config.park_routing().set_up, ["surveyor"]);
    // Unset with one role: it chairs, 30 minutes.
    let config = Config::parse(&with("[roles.surveyor]\nmax_parallel = 3\n"), dir).unwrap();
    assert_eq!(config.standup.chair, "surveyor");
    assert_eq!(config.standup.wait_minutes, 30);
    let error = Config::parse(
        &with("[roles]\nstandup_chair = \"nobody\"\n\n[roles.surveyor]\nmax_parallel = 3\n"),
        dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("standup_chair \"nobody\" is not a configured role"),
        "{error}"
    );
    // Two moved roles and a chair that is not one of them, with
    // activations on but no charter or model: a stand-up would close with
    // no chair's turn, so the load fails. A chair with activations off is
    // a session and takes its turn through the CLI (t-1201).
    let charters = crate::testing::TempDir::new("config-chair", "charter");
    let charter = charters.join("c.md");
    std::fs::write(&charter, format!("# C\n{}", testing::MAY_DECIDE)).unwrap();
    let moved = |name: &str| {
        format!(
            "[roles.{name}]\ncharter = {:?}\n\
                 model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        )
    };
    let two = testing::authority(charters.path()) + &moved("surveyor") + &moved("switchyard");
    let named = two.replacen("[roles]\n", "[roles]\nstandup_chair = \"flywheel\"\n", 1);
    let wrong = named.clone() + "[roles.flywheel]\nmax_tokens_per_day = 1000\n";
    let error = Config::parse(&with(&wrong), dir).unwrap_err().to_string();
    assert!(error.contains("standup_chair \"flywheel\""), "{error}");
    let session = named + "[roles.flywheel]\nactivations = false\n";
    let config = Config::parse(&with(&session), dir).unwrap();
    assert_eq!(config.standup.chair, "flywheel");
    let chaired = two.replacen("[roles]\n", "[roles]\nstandup_chair = \"surveyor\"\n", 1);
    Config::parse(&with(&chaired), dir).unwrap();
    let error = Config::parse(
        &with("[roles]\nstandup_wait_minutes = 0\n\n[roles.surveyor]\n"),
        dir,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("standup_wait_minutes"), "{error}");
}

/// `[roles] sweep_minutes`, `sweep_max_members` and `sweep_patient_minutes` sit beside the roles'
/// tables, reach the store, and are off with no key; the example config
/// ships 15 minutes (roles.md section 2a, t-2202).
#[test]
fn the_sweep_keys_load_and_the_example_ships_fifteen_minutes() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let load = |roles: &str| {
        let roles = format!("[roles]\n{roles}\n[roles.surveyor]\nmax_parallel = 3\n");
        Config::parse(
            &format!("{}\n{roles}", testing::only("yard.db", "surveyor")),
            dir,
        )
    };
    let unset = load("").unwrap();
    assert_eq!((unset.sweep.minutes, unset.sweep.max_members), (0, 10));
    let set = load("sweep_minutes = 15\nsweep_max_members = 4").unwrap();
    assert_eq!((set.sweep.minutes, set.sweep.max_members), (15, 4));
    assert_eq!(set.park_routing().sweep, set.sweep);
    let patient = |roles: &str| load(roles).unwrap().sweep.patient_minutes;
    assert_eq!((patient(""), patient("sweep_patient_minutes = 0")), (60, 0));
    assert_eq!(set.role_order, ["surveyor"]);
    assert_eq!(load("sweep_minutes = 0").unwrap().sweep.minutes, 0);
    for bad in [
        "sweep_minutes = -1",
        "sweep_minutes = 1441",
        "sweep_minutes = \"15\"",
        "sweep_max_members = 0",
        "sweep_patient_minutes = -1",
    ] {
        let error = load(bad).unwrap_err().to_string();
        assert!(error.contains(bad.split(' ').next().unwrap()), "{error}");
    }
    let example = Config::load(Path::new("yard.example.toml")).unwrap();
    assert_eq!(example.sweep.minutes, 15);
}

/// The feed's keys load with their defaults, and a provider's floor
/// loads; a refresh of 0 seconds fails config load.
#[test]
fn the_quota_feed_keys_load() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let base = testing::full("yard.db");
    let config = Config::parse(&base, dir).unwrap();
    assert_eq!(config.quota.feed, None);
    assert_eq!(
        (config.quota.refresh_secs, config.quota.max_age_minutes),
        (60, 30)
    );
    let fed = format!(
        "{base}\n[quota]\nfeed = \"http://127.0.0.1:9/quota\"\nrefresh_secs = 5\n\
             max_age_minutes = 10\n[quota.providers.p1]\nmin_left = 25\n"
    );
    let config = Config::parse(&fed, dir).unwrap();
    assert_eq!(
        config.quota.feed.as_deref(),
        Some("http://127.0.0.1:9/quota")
    );
    assert_eq!(
        (config.quota.refresh_secs, config.quota.max_age_minutes),
        (5, 10)
    );
    assert_eq!(config.quota.providers["p1"].min_left, Some(25));
    let zero = format!("{base}\n[quota]\nrefresh_secs = 0\n");
    let error = Config::parse(&zero, dir).unwrap_err().to_string();
    assert!(error.contains("refresh_secs"), "{error}");
}

/// The `[owner]` keys removed with the permission prompt are refused by
/// name, naming the ticket that took them out (t-1183).
#[test]
fn removed_owner_permission_keys_are_refused_naming_t_1183() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let with = |extra: &str| format!("{}\n{extra}", testing::full("yard.db"));
    let config = Config::parse(&with(""), dir).unwrap();
    assert_eq!(config.owner, OwnerSettings::default());
    for key in ["permission_wait_secs", "permission_open"] {
        let error = Config::parse(&with(&format!("[owner]\n{key} = 5\n")), dir)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("[owner] {key} is removed")),
            "{error}"
        );
        assert!(error.contains("t-1183"), "{error}");
    }
    Config::parse(&with("[owner]\nonce_days = 3\n"), dir).unwrap();
}

/// A limit pattern that does not compile fails config load, naming
/// it; patterns that compile load, with the backoff's default.
#[test]
fn a_limit_pattern_that_does_not_compile_fails_config_load() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let good = format!(
        "{}\n[quota]\nlimit_patterns = [\"limit (?P<reset>\\\\d+)\"]\n\
             [quota.providers.p1]\nlimit_patterns = [\"rate limited\"]\n",
        testing::full("yard.db")
    );
    let config = Config::parse(&good, dir).unwrap();
    assert_eq!(config.quota.backoff_minutes, 30);
    assert_eq!(config.quota.limit("p1", "rate limited, sorry"), Some(None));
    assert_eq!(config.quota.limit("p1", "limit 60"), Some(Some(60_000)));
    assert_eq!(config.quota.limit("p2", "rate limited"), None);
    let bad = format!(
        "{}\n[quota.providers.p1]\nlimit_patterns = [\"limit (\"]\n",
        testing::full("yard.db")
    );
    let error = Config::parse(&bad, dir).unwrap_err().to_string();
    assert!(
        error.contains("[quota.providers.p1] limit_patterns"),
        "{error}"
    );
}

/// pipeline.md, P7: `[pipeline.<name>]` loads with the config and a
/// repo picks it with `pipeline`; a repo naming no configured pipeline,
/// and a pipeline a load rule refuses, fail the load.
#[test]
fn a_repo_s_pipeline_loads_from_config_and_a_refused_one_fails_the_load() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let base = testing::full("yard.db");
    let config = Config::parse(&base, dir).unwrap();
    assert!(config.pipelines.pipelines.is_empty());
    let (store, _) = crate::store::testing::store();
    let made = crate::store::testing::ticket(&store, "Work", &[]);
    let ticket = |kind| crate::store::Ticket {
        kind,
        repo: "example/widgets".to_string(),
        ..made.clone()
    };
    assert_eq!(
        config
            .shape(&ticket(crate::store::TicketKind::Task))
            .pipeline
            .name,
        "default"
    );
    let nodes = PIPELINE_LINT;
    let picked = base.replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\npipeline = { bug = \"lint\" }\n",
        1,
    ) + nodes;
    let config = Config::parse(&picked, dir).unwrap();
    assert_eq!(
        config
            .shape(&ticket(crate::store::TicketKind::Bug))
            .pipeline
            .name,
        "lint"
    );
    assert_eq!(
        config
            .shape(&ticket(crate::store::TicketKind::Task))
            .pipeline
            .name,
        "default"
    );
    let unknown = picked.replace("bug = \"lint\"", "bug = \"nope\"");
    let error = Config::parse(&unknown, dir).unwrap_err().to_string();
    assert!(
        error.contains("no [pipeline.nope] is configured"),
        "{error}"
    );
    let refused = picked.replace("findings = \"fix\"", "findings = \"merge\"");
    let error = Config::parse(&refused, dir).unwrap_err().to_string();
    assert!(
        error.contains("only a review's `approved` or a wait_ci's `pass` leads to a merge"),
        "{error}"
    );
}

/// A pipeline `lint`: build, a lint command, the check, one review.
const PIPELINE_LINT: &str = r#"
[pipeline.lint.build]
type = "job"
brief = "build"
done = "lint"

[pipeline.lint.lint]
type = "command"
run = "cargo clippy -- -D warnings"
receipt = true
pass = "check"
fail = "repair"

[pipeline.lint.check]
type = "check"
pass = "review"
fail = "repair"

[pipeline.lint.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "lint"

[pipeline.lint.review]
type = "review"
kind = "code"
approved = "publish"
findings = "fix"

[pipeline.lint.publish]
type = "publish"
done = "wait_ci"

[pipeline.lint.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.lint.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "lint"

[pipeline.lint.merge]
type = "merge"
"#;

/// `[session_log]` takes its defaults when absent, its keys when set,
/// and refuses a `remove` pattern that does not compile.
#[test]
fn session_log_keys_load_and_a_bad_pattern_fails() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let config = Config::parse(&testing::full("yard.db"), dir).unwrap();
    assert_eq!(config.session_log, SessionLog::default());
    assert_eq!(config.session_log.keep_days, 90);
    let set = format!(
        "{}\n[session_log]\nkeep_days = 7\nremove = [\"corp-[0-9]+\"]\n\
             tool_input_max_bytes = 100\ntool_result_max_lines = 3\n",
        testing::full("yard.db")
    );
    let config = Config::parse(&set, dir).unwrap();
    let rules = config.session_log.rules();
    assert_eq!(config.session_log.keep_days, 7);
    assert_eq!(rules.remove, ["corp-[0-9]+"]);
    assert_eq!(
        (rules.tool_input_max_bytes, rules.tool_result_max_lines),
        (100, 3)
    );
    let bad = format!(
        "{}\n[session_log]\nremove = [\"(\"]\n",
        testing::full("yard.db")
    );
    let error = Config::parse(&bad, dir).unwrap_err().to_string();
    assert!(error.contains("[session_log] remove"), "{error}");
}

/// Every `wake_on` form the example names, its own line included,
/// parses.
#[test]
fn the_example_wake_on_forms_all_parse() {
    let text = testing::full("yard.db");
    let start = text.find("# What else wakes the role").unwrap();
    let end = start + text[start..].find("# wake_on = ").unwrap();
    let end = end + text[end..].find('\n').unwrap();
    let mut forms = 0;
    for word in text[start..end].split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let word = word.trim_matches(|c| matches!(c, '"' | '[' | ']' | '.'));
        if !(word.starts_with("ticket:") || word.starts_with("post:")) {
            continue;
        }
        let word = word
            .replace("<id>", "1")
            .replace("<kind>", "question")
            .replace("<reason>", "ci_failed")
            .replace("<ticket>", "1");
        crate::store::WakeOn::parse(&word).unwrap_or_else(|error| panic!("{error}"));
        forms += 1;
    }
    assert!(forms >= 4, "{forms}");
}

#[test]
fn host_order_follows_the_file_whatever_a_header_carries_after_it() {
    let text = testing::full("yard.db").replacen(
        "\n[github]\n",
        "\n[hosts.zed] # primary\nlanes = 1\nbuilds = 1\n\n\
             [hosts.\"far-host\"]   # remote worker\nlanes = 1\nbuilds = 1\n\n[github]\n",
        1,
    );
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    let order: Vec<&str> = config
        .host_order()
        .into_iter()
        .map(|h| h.as_str())
        .collect();
    assert_eq!(order, ["lane-host", "zed", "far-host"]);
}

#[test]
fn the_client_url_is_https_or_http_to_loopback() {
    for good in [
        "https://box.example.ts.net",
        "https://box.example.ts.net/",
        "http://127.0.0.1:7878",
        "http://localhost:7878",
        "http://[::1]:7878",
    ] {
        assert_eq!(check_url(good), Ok(()), "{good}");
    }
    for bad in [
        "http://box.example.ts.net",
        "http://192.0.2.1:7878",
        "http://100.64.0.1",
        "https://",
        "https://user@box.example.ts.net",
        "ftp://box.example.ts.net",
        "box.example.ts.net",
    ] {
        assert!(check_url(bad).is_err(), "{bad}");
    }
    let with = |url: &str| {
        let text = testing::full("yard.db").replacen(
            "[client]\n",
            &format!("[client]\nurl = {url:?}\n"),
            1,
        );
        Config::parse(&text, Path::new("etc"))
    };
    let config = with("https://box.example.ts.net").unwrap();
    assert_eq!(
        config.client.url.as_deref(),
        Some("https://box.example.ts.net")
    );
    let error = with("http://192.0.2.1:7878").unwrap_err().to_string();
    assert!(error.contains("[client] url"), "{error}");
    assert_eq!(
        Config::parse(&testing::full("yard.db"), Path::new("etc"))
            .unwrap()
            .client
            .url,
        None
    );
}

#[test]
fn a_full_config_parses_and_relative_paths_follow_the_file() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("etc")).unwrap();
    assert_eq!(config.database, PathBuf::from("etc/yard.db"));
    assert_eq!(config.lease(), Duration::from_secs(7_200));
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.base_branch, "main");
    assert_eq!(repo.check, "cargo test");
    assert_eq!(repo.check_tests.as_deref(), Some("cargo test -- --exact"));
    assert_eq!(repo.required_checks, ["ci"]);
    assert_eq!(config.clones, PathBuf::from("etc/clones"));
    assert_eq!(config.worktrees, PathBuf::from("etc/worktrees"));
    assert_eq!(
        config.hosts["lane-host"],
        Host {
            display_name: None,
            lanes: 2,
            builds: 1,
            jobs: None,
            reserve: BTreeMap::new(),
            worker_token: None,
            rented: None,
            disks: Vec::new(),
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            max_cpu_pressure: None,
            build_threads: None,
            clear_below_gb: None,
            send_mid_run: true,
            test_threads: 4,
            test_slots: 0,
            test_slot_threads: None,
            ci_released: None,
            role_sessions: None,
        }
    );
    let github = config.github.as_ref().unwrap();
    assert_eq!(github.api, "https://api.github.com");
    assert_eq!(github.reviewer.app_id, 2);
    assert_eq!(
        github.agents.key_path,
        Some(PathBuf::from("etc/keys/agents.pem"))
    );
    let jobs = &config.jobs;
    assert_eq!(jobs.state, PathBuf::from("etc/jobs"));
    assert_eq!(jobs.briefs, PathBuf::from("etc/briefs"));
    assert_eq!(jobs.check_tmp, PathBuf::from("etc/tmp"));
    assert_eq!(config.check_timeout(), Duration::from_secs(1_800));
    assert_eq!(config.job_timeout(), Duration::from_secs(14_400));
    assert!(jobs.check_env.is_empty());
    assert_eq!(
        config.models.diagnose.get(Tier::Normal)[0]
            .effort
            .as_deref(),
        Some("high")
    );
    assert_eq!(config.models.review.get(Tier::Normal)[0].model, "model-b");
    assert_eq!(config.models.review.get(Tier::Deep)[0].family, "family-b");
    assert_eq!(
        config.models.behaviour.get(Tier::Small)[0].family,
        "family-b"
    );
    assert_eq!(config.models.verify.get(Tier::Deep)[0].model, "model-b");
    assert_eq!(
        repo.deep_paths,
        [
            "yard/src/conductor",
            "yard/src/store",
            "yard/src/service",
            "yard/src/ports"
        ]
    );
    assert_eq!(config.models.questions.get(Tier::Small)[0].model, "model-a");
    assert_eq!(
        config.models.build.get(Tier::Deep)[0].model,
        "model-a-large"
    );
    let service = &config.service;
    assert_eq!(service.socket, PathBuf::from("etc/yardd.sock"));
    assert_eq!(service.host, "lane-host");
    assert_eq!((service.tick_secs, service.wait_secs), (30, 60));
    assert_eq!(service.deploy_drain_minutes, 45);
    assert_eq!(service.role_move_after_minutes, 15);
    assert_eq!(service.backup_dir, PathBuf::from("etc/backups"));
    assert_eq!((service.backup_secs, service.backup_keep), (3_600, 6));
    assert_eq!(
        (service.worker_lease_secs, service.host_alert_secs),
        (7_200, 3_600)
    );

    let absolute = Config::parse(&testing::full("/var/yard.db"), Path::new("etc")).unwrap();
    assert_eq!(absolute.database, PathBuf::from("/var/yard.db"));
}

#[test]
fn milestones_still_load_and_a_name_listed_twice_no_longer_fails() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].milestones.is_empty());

    let line = "ci_start_minutes = 15\n";
    let listed = text.replacen(
        line,
        "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\", \"v1\"]\n",
        1,
    );
    let config = Config::parse(&listed, Path::new("")).unwrap();
    assert_eq!(config.milestones()["example/widgets"], ["v1", "v2", "v1"]);
}

/// Order O10: `red_main_holds_merges` loads, default `true`.
#[test]
fn red_main_holds_merges_loads_and_defaults_to_true() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].red_main_holds_merges);

    let off = text.replacen(
        "main_checks = [\"ci\"]\n",
        "main_checks = [\"ci\"]\nred_main_holds_merges = false\n",
        1,
    );
    assert_ne!(off, text);
    let config = Config::parse(&off, Path::new("")).unwrap();
    assert!(!config.repos["example/widgets"].red_main_holds_merges);
}

/// A repo's flake keys default to today's behaviour, and each loads on its
/// own; an unknown policy is refused.
#[test]
fn flake_keys_load_and_default_to_pass_on_rerun_and_filing() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.flake, FlakePolicy::PassOnRerun);
    assert!(repo.file_flake_tickets);

    let set = |keys: &str| {
        let with = text.replacen(
            "main_checks = [\"ci\"]\n",
            &format!("main_checks = [\"ci\"]\n{keys}"),
            1,
        );
        assert_ne!(with, text);
        with
    };
    let config = Config::parse(&set("flake = \"fail\"\n"), Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.flake, FlakePolicy::Fail);
    assert!(repo.file_flake_tickets);

    let off = set("file_flake_tickets = false\n");
    let config = Config::parse(&off, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.flake, FlakePolicy::PassOnRerun);
    assert!(!repo.file_flake_tickets);
    assert_eq!(repo.failure_group_hours, 24);

    let config = Config::parse(&set("failure_group_hours = 6\n"), Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].failure_group_hours, 6);

    let unknown = set("flake = \"retry\"\n");
    assert!(Config::parse(&unknown, Path::new("")).is_err());
}

/// `host_for_label` loads a label's host kind (worker.md section 6),
/// defaults to none, and refuses a kind that is not `mac` or `linux`.
#[test]
fn host_for_label_loads_and_refuses_an_unknown_kind() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].host_for_label.is_empty());

    let set = |kind: &str| {
        let with = text.replacen(
            "main_checks = [\"ci\"]\n",
            &format!("main_checks = [\"ci\"]\nhost_for_label = {{ \"area:app\" = \"{kind}\" }}\n"),
            1,
        );
        assert_ne!(with, text);
        with
    };
    let config = Config::parse(&set("mac"), Path::new("")).unwrap();
    let rules = &config.repos["example/widgets"].host_for_label;
    assert_eq!(rules.get("area:app"), Some(&HostKind::Mac));
    let config = Config::parse(&set("linux"), Path::new("")).unwrap();
    let rules = &config.repos["example/widgets"].host_for_label;
    assert_eq!(rules.get("area:app"), Some(&HostKind::Linux));

    for refused in ["windows", "macos", "Mac"] {
        assert!(
            Config::parse(&set(refused), Path::new("")).is_err(),
            "{refused}"
        );
    }
}

/// `rerun_failed_checks` loads, default `true` (repos.md section 2).
#[test]
fn rerun_failed_checks_loads_and_defaults_to_true() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].rerun_failed_checks);

    let off = text.replacen(
        "main_checks = [\"ci\"]\n",
        "main_checks = [\"ci\"]\nrerun_failed_checks = false\n",
        1,
    );
    assert_ne!(off, text);
    let config = Config::parse(&off, Path::new("")).unwrap();
    assert!(!config.repos["example/widgets"].rerun_failed_checks);
}

/// F9: `pull_requests` loads with its defaults, a full table loads, and
/// `draft` with no `draft_checks` is refused naming the table (D-631-1).
#[test]
fn pull_requests_load_and_a_draft_with_no_draft_checks_is_refused() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].pull_requests,
        PullRequests::default()
    );
    let with = |table: &str| format!("{text}\n[repos.\"example/widgets\".pull_requests]\n{table}");
    let config = Config::parse(
        &with("draft = true\nlabels = [\"mutants\"]\ndraft_checks = [\"CI (draft)\"]\n"),
        Path::new(""),
    )
    .unwrap();
    assert_eq!(
        config.repos["example/widgets"].pull_requests,
        PullRequests {
            draft: true,
            labels: vec!["mutants".to_string()],
            draft_checks: vec!["CI (draft)".to_string()],
        }
    );
    for (table, names) in [
        ("draft = true\n", "draft_checks"),
        ("draft = true\ndraft_checks = []\n", "draft_checks"),
        ("labels = [\"\"]\n", "labels"),
        ("draft = true\ndraft_checks = [\" \"]\n", "draft_checks"),
        ("ready = true\n", "ready"),
    ] {
        let error = Config::parse(&with(table), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains(names), "{table}: {error}");
    }
    // Labels and draft checks alone, with no draft, load: nothing reads
    // the checks, and the labels go on a PR opened ready.
    let config = Config::parse(&with("labels = [\"mutants\"]\n"), Path::new("")).unwrap();
    assert!(!config.repos["example/widgets"].pull_requests.draft);
}

#[test]
fn a_head_is_judged_against_draft_checks_only_while_an_unmarked_draft() {
    let required = vec!["CI".to_string()];
    let draft = PullRequests {
        draft: true,
        labels: Vec::new(),
        draft_checks: vec!["CI (draft)".to_string()],
    };
    assert_eq!(draft.expected(&required, true), ["CI (draft)"]);
    assert_eq!(draft.expected(&required, false), ["CI"]);
    assert_eq!(PullRequests::default().expected(&required, true), ["CI"]);
}

/// F5: `second_review` loads with `paths` and `role`; the gate adds the
/// files the repo's commands name; a bad form names its key.
#[test]
fn second_review_loads_and_its_gate_names_the_check_files() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.second_review, None);
    assert_eq!(repo.second_review_gate(), None);

    let with = |table: &str| format!("{text}\n[repos.\"example/widgets\".second_review]\n{table}");
    let config = Config::parse(
        &with("paths = [\"crates/loop/src/reviewer\", \"scripts/release\"]\nrole = \"surveyor\"\n"),
        Path::new(""),
    )
    .unwrap();
    let mut repo = config.repos["example/widgets"].clone();
    assert_eq!(
        repo.second_review,
        Some(SecondReview {
            paths: vec![
                "crates/loop/src/reviewer".to_string(),
                "scripts/release".to_string()
            ],
            role: "surveyor".to_string(),
            check_paths: Vec::new(),
        })
    );
    // `cargo test` names no file; a script path does, and so does
    // `check_paths`.
    assert_eq!(
        repo.second_review_gate().unwrap().check_paths,
        [".github/workflows"]
    );
    repo.check = "scripts/check --all".to_string();
    repo.merge_check = Some("./scripts/merge-check".to_string());
    repo.format = Some("cargo fmt".to_string());
    repo.second_review.as_mut().unwrap().check_paths = vec![".config/nextest.toml".to_string()];
    let gate = repo.second_review_gate().unwrap();
    assert_eq!(
        gate.check_paths,
        [
            ".github/workflows",
            ".config/nextest.toml",
            "scripts/check",
            "scripts/merge-check"
        ]
    );
    // A workflow file is a check change whether or not the config lists it.
    assert_eq!(
        paths_under(&gate.check_paths, &[".github/workflows/ci.yml".to_string()]),
        [".github/workflows/ci.yml"]
    );
    assert_eq!(gate.role, "surveyor");

    for (table, key) in [
        ("paths = [\"a\"]\n", "role"),
        ("paths = [\"a\"]\nrole = \" \"\n", "role"),
        ("paths = [\"\"]\nrole = \"surveyor\"\n", "paths"),
        (
            "role = \"surveyor\"\ncheck_paths = [\"/\"]\n",
            "check_paths",
        ),
        ("role = \"surveyor\"\nreviewers = 2\n", "reviewers"),
    ] {
        let error = Config::parse(&with(table), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains(key), "{table}: {error}");
    }
}

/// Order O7: `release_hold` loads with its defaults, and each bad form
/// fails the load naming the key.
#[test]
fn release_hold_loads_with_its_defaults_and_a_bad_form_names_its_key() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].release_hold, None);

    let with = |table: &str| format!("{text}\n[repos.\"example/widgets\".release_hold]\n{table}");
    let config = Config::parse(&with("workflow = \"release.yml\"\n"), Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].release_hold,
        Some(ReleaseHold {
            workflow: "release.yml".to_string(),
            events: vec!["schedule".to_string(), "workflow_dispatch".to_string()],
            jobs: Vec::new(),
        })
    );
    let config = Config::parse(
        &with("workflow = \"release.yml\"\nevents = [\"schedule\"]\njobs = [\"preflight\"]\n"),
        Path::new(""),
    )
    .unwrap();
    let hold = config.repos["example/widgets"]
        .release_hold
        .clone()
        .unwrap();
    assert_eq!(
        (hold.events, hold.jobs),
        (vec!["schedule".to_string()], vec!["preflight".to_string()])
    );

    for (table, names) in [
        ("events = [\"schedule\"]\n", "workflow"),
        ("workflow = \"\"\n", "workflow"),
        ("workflow = \"release.yml\"\nevents = []\n", "events"),
        ("workflow = \"release.yml\"\nevents = [\"\"]\n", "events"),
        (
            "workflow = \"release.yml\"\njobs = [\"build\", \"\"]\n",
            "jobs",
        ),
    ] {
        let error = Config::parse(&with(table), Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains(names), "{table}: {error}");
        assert!(error.contains("release_hold"), "{table}: {error}");
    }
    // A key the table does not have is refused by name, with its line.
    let error = Config::parse(
        &with("workflow = \"release.yml\"\nbranch = \"main\"\n"),
        Path::new(""),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("unknown field `branch`"), "{error}");
}

/// order.md, "A failed listed workflow starts the repo's role":
/// `alert_workflows` loads with `release_hold`'s defaults, and a bad entry,
/// or a workflow that also holds merges, fails the load naming the key.
#[test]
fn alert_workflows_load_with_their_defaults_and_refuse_the_release_holds_workflow() {
    let text = testing::full("yard.db");
    let entry = |table: &str| format!("\n[[repos.\"example/widgets\".alert_workflows]]\n{table}");
    let parse = |more: String| Config::parse(&format!("{text}{more}"), Path::new(""));

    let config = parse(entry("workflow = \"nightly.yml\"\n")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].alert_workflows,
        [AlertWorkflow {
            workflow: "nightly.yml".to_string(),
            events: vec!["schedule".to_string(), "workflow_dispatch".to_string()],
            jobs: Vec::new(),
        }]
    );

    let hold = "\n[repos.\"example/widgets\".release_hold]\nworkflow = \"release.yml\"\n";
    let both = format!("{hold}{}", entry("workflow = \"release.yml\"\n"));
    let error = parse(both).unwrap_err().to_string();
    for key in ["alert_workflows", "release_hold", "release.yml"] {
        assert!(error.contains(key), "{error}");
    }

    for more in [
        entry("workflow = \"\"\n"),
        entry("workflow = \"a:b.yml\"\n"),
        entry("workflow = \"nightly.yml\"\nevents = []\n"),
        entry("workflow = \"nightly.yml\"\njobs = [\"\"]\n"),
        entry("workflow = \"nightly.yml\"\n").repeat(2),
    ] {
        let error = parse(more.clone()).unwrap_err().to_string();
        assert!(error.contains("alert_workflows"), "{more}: {error}");
    }
}

#[test]
fn ci_start_minutes_is_read_defaults_to_fifteen_and_rejects_zero() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.ci_start_minutes, 15);
    assert_eq!(repo.ci_start(), Duration::from_secs(15 * 60));

    let line = "ci_start_minutes = 15\n";
    let unset = text.replacen(line, "", 1);
    let config = Config::parse(&unset, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].ci_start(),
        Repo::default_ci_start()
    );

    let set = text.replacen(line, "ci_start_minutes = 30\n", 1);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].ci_start(),
        Duration::from_secs(30 * 60)
    );

    let zero = text.replacen(line, "ci_start_minutes = 0\n", 1);
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ci_start_minutes must be at least 1"),
        "{error}"
    );
}

#[test]
fn job_timeout_secs_is_read_defaults_to_four_hours_and_rejects_zero() {
    let text = testing::full("yard.db");
    let line = "job_timeout_secs = 14400\n";
    let set = text.replacen(line, "job_timeout_secs = 60\n", 1);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.job_timeout(), Duration::from_secs(60));

    let unset = text.replacen(line, "", 1);
    let config = Config::parse(&unset, Path::new("")).unwrap();
    assert_eq!(
        config.job_timeout(),
        Duration::from_secs(DEFAULT_JOB_TIMEOUT_SECS)
    );

    let zero = text.replacen(line, "job_timeout_secs = 0\n", 1);
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("job_timeout_secs must be at least 1"),
        "{error}"
    );
}

#[test]
fn helper_output_limits_default_and_validate() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(
        (
            config.jobs.output_max_files,
            config.jobs.output_max_mb,
            config.jobs.output_total_mb,
            config.jobs.output_keep_days
        ),
        (40, 4, 32, 7)
    );
    for name in [
        "output_max_files",
        "output_max_mb",
        "output_total_mb",
        "output_keep_days",
    ] {
        for value in ["0", "-1", "1.5", "\"bad\""] {
            let setting = format!("{name} = {value}\nsession_keep_days = 60\n");
            let changed = text.replacen("session_keep_days = 60\n", &setting, 1);
            assert!(
                Config::parse(&changed, Path::new("")).is_err(),
                "{name} = {value}"
            );
        }
        let setting = format!("{name} = 9\nsession_keep_days = 60\n");
        let changed = text.replacen("session_keep_days = 60\n", &setting, 1);
        let config = Config::parse(&changed, Path::new("")).unwrap();
        let value = match name {
            "output_max_files" => config.jobs.output_max_files,
            "output_max_mb" => config.jobs.output_max_mb,
            "output_total_mb" => config.jobs.output_total_mb,
            _ => config.jobs.output_keep_days,
        };
        assert_eq!(value, 9, "{name}");
    }
}

#[test]
fn session_keep_days_defaults_to_sixty_and_rejects_zero() {
    let text = testing::full("yard.db");
    let line = "session_keep_days = 60\n";
    let unset = text.replacen(line, "", 1);
    let config = Config::parse(&unset, Path::new("")).unwrap();
    assert_eq!(config.jobs.session_keep_days, 60);
    let set = text.replacen(line, "session_keep_days = 90\n", 1);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.jobs.session_keep_days, 90);
    let zero = text.replacen(line, "session_keep_days = 0\n", 1);
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("session_keep_days must be at least 1"),
        "{error}"
    );
}

#[test]
fn environment_hints_match_as_case_sensitive_substrings_in_config_order() {
    let hints = "\n[[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"from_session\"\nhint = \"first\"\n\
            [[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"disk\"\nhint = \"second\"\n\
            [[repos.\"example/widgets\".environment_hints]]\n\
            pattern = \"session\"\nhint = \"third\"\n";
    let text = testing::full("yard.db") + hints;
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(
        environment_hints(
            &repo.environment_hints,
            "test refuses from_session; disk full"
        ),
        ["first", "second", "third"]
    );
    assert_eq!(
        environment_hints(&repo.environment_hints, "a new session"),
        ["third"]
    );
    assert!(environment_hints(&repo.environment_hints, "FROM_SESSION").is_empty());

    let unset = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
    assert!(unset.repos["example/widgets"].environment_hints.is_empty());

    for bad in [
        text.replacen("pattern = \"disk\"", "pattern = \"\"", 1),
        text.replacen("hint = \"second\"", "hint = \"\"", 1),
    ] {
        let error = Config::parse(&bad, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("may not be empty"), "{error}");
    }
}

#[test]
fn repo_docs_load_and_name_files_by_step_label_and_path_each_once() {
    let docs = "\n[repos.\"example/widgets\".docs]\n\
            always = [\"AGENTS.md\", \"docs/workflow.md\"]\n\
            by_step = { build = [\"docs/code-quality.md\", \"AGENTS.md\"], review-behaviour = [\"docs/ux.md\"] }\n\
            by_label = { \"area:tui\" = [\"docs/tui.md\"], \"area:cli\" = [\"docs/cli.md\"] }\n\
            by_path = { \"Cargo.toml\" = [\"docs/dependencies.md\"], \"crates/*/tests/\" = [\"docs/testing.md\"] }\n\
            rule = \"When code and a doc disagree, the doc wins.\"\n";
    let text = testing::full("yard.db") + docs;
    let config = Config::parse(&text, Path::new("")).unwrap();
    let docs = &config.repos["example/widgets"].docs;
    assert_eq!(
        docs.rule.as_deref(),
        Some("When code and a doc disagree, the doc wins.")
    );
    let labels = ["area:tui".to_string(), "bug".to_string()];
    let changed = ["crates/app/tests/screens.rs".to_string()];
    // A build reads no diff: the path lists are not named to it.
    assert_eq!(
        docs.named(JobKind::Build, &labels, &changed),
        [
            "AGENTS.md",
            "docs/workflow.md",
            "docs/code-quality.md",
            "docs/tui.md"
        ]
    );
    assert_eq!(
        docs.named(JobKind::Fix, &labels, &changed),
        [
            "AGENTS.md",
            "docs/workflow.md",
            "docs/tui.md",
            "docs/testing.md"
        ]
    );
    assert_eq!(
        docs.named(JobKind::Behaviour, &[], &["Cargo.toml".to_string()]),
        [
            "AGENTS.md",
            "docs/workflow.md",
            "docs/ux.md",
            "docs/dependencies.md"
        ]
    );

    let unset = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
    let unset = &unset.repos["example/widgets"].docs;
    assert_eq!(unset, &Docs::default());
    assert!(unset.named(JobKind::Fix, &labels, &changed).is_empty());

    let bad = text.replacen("review-behaviour = [", "deploy = [", 1);
    assert!(Config::parse(&bad, Path::new("")).is_err());
}

#[test]
fn a_docs_path_key_is_a_prefix_in_which_a_star_is_one_directory() {
    assert!(under("Cargo.toml", "Cargo.toml"));
    assert!(!under("Cargo.toml", "crates/app/Cargo.toml"));
    assert!(under(".github/workflows/", ".github/workflows/ci.yml"));
    assert!(!under(".github/workflows/", ".github/dependabot.yml"));
    assert!(under("crates/*/tests/", "crates/app/tests/screens.rs"));
    assert!(!under("crates/*/tests/", "crates/app/src/tests/x.rs"));
    assert!(!under("crates/*/tests/", "crates/tests/x.rs"));
    assert!(under("crates/*", "crates/app/src/lib.rs"));
    assert!(!under("crates/*", "crates/"));
    assert!(!under("crates/*", "crates/README.md"));
}

/// An unset cap keeps the lane limit; zero cannot be loaded.
#[test]
fn open_pr_limit_is_optional_and_positive() {
    let text = testing::full("yard.db");
    let path = std::path::Path::new("/srv/yard");
    assert_eq!(
        Config::parse(&text, path).unwrap().repos["example/widgets"].open_pr_limit,
        None
    );
    let zero = text.replacen(
        "[repos.\"example/widgets\"]",
        "[repos.\"example/widgets\"]\nopen_pr_limit = 0",
        1,
    );
    assert!(
        Config::parse(&zero, path)
            .unwrap_err()
            .to_string()
            .contains("open_pr_limit")
    );
}

#[test]
fn split_lines_defaults_to_800_and_is_at_least_1() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].split_lines, 800);
    let set = text.replacen("# split_lines = 800", "split_lines = 500", 1);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].split_lines, 500);
    let zero = text.replacen("# split_lines = 800", "split_lines = 0", 1);
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("split_lines"), "{error}");
}

#[test]
fn the_merge_measure_is_read_per_repo_with_its_defaults() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let measure = config.repos["example/widgets"].merge_measure();
    assert_eq!(measure.limit, 30);
    assert_eq!(measure.uncounted, [Glob::parse("Cargo.lock").unwrap()]);
    assert!(measure.always_full.is_empty());

    let unset = text
        .replacen("merge_full_review_lines = 30\n", "", 1)
        .replacen("merge_uncounted = [\"Cargo.lock\"]\n", "", 1);
    let config = Config::parse(&unset, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].merge_measure(),
        MergeMeasure::default()
    );

    let set = text
        .replacen(
            "merge_full_review_lines = 30",
            "merge_full_review_lines = 12",
            1,
        )
        .replacen(
            "# merge_always_full = [\"docs/contracts.md\"]",
            "merge_always_full = [\"docs/**/*.md\"]",
            1,
        );
    let config = Config::parse(&set, Path::new("")).unwrap();
    let measure = config.repos["example/widgets"].merge_measure();
    assert_eq!(measure.limit, 12);
    assert!(measure.always_full[0].matches("docs/design/x.md"));

    let zero = text.replacen(
        "merge_full_review_lines = 30",
        "merge_full_review_lines = 0",
        1,
    );
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("at least 1"), "{error}");
    for bad in [
        text.replacen("[\"Cargo.lock\"]", "[\"src/[ab\"]", 1),
        text.replacen(
            "# merge_always_full = [\"docs/contracts.md\"]",
            "merge_always_full = [\"docs/[]\"]",
            1,
        ),
    ] {
        let error = Config::parse(&bad, Path::new("")).unwrap_err();
        assert!(error.to_string().contains("glob"), "{error}");
    }
}

#[test]
fn a_repos_check_settings_fall_back_to_the_global_ones() {
    let text = testing::full("yard.db");
    let with = |keys: &str| {
        text.replacen(
            "check = \"cargo test\"\n",
            &format!("check = \"cargo test\"\n{keys}\n"),
            1,
        )
    };
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(config.repo_check_timeout(repo), config.check_timeout());
    assert_eq!(config.repo_base_timeout(repo), config.check_timeout());
    assert_eq!(config.repo_check_env(repo), config.jobs.check_env);

    let config = Config::parse(&with("check_timeout_secs = 5400"), Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(config.repo_check_timeout(repo), Duration::from_secs(5400));
    assert_eq!(config.repo_base_timeout(repo), Duration::from_secs(5400));

    let both = with("check_timeout_secs = 5400\nbase_timeout_secs = 600");
    let config = Config::parse(&both, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(config.repo_base_timeout(repo), Duration::from_secs(600));

    // `merge_check` is unset unless a repo names one.
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].merge_check, None);
    let set = with("merge_check = \"sh yard/scripts/merge-check.sh\"");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].merge_check.as_deref(),
        Some("sh yard/scripts/merge-check.sh")
    );

    // `migrations` is unset unless a repo names its directory and format.
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].migrations, None);
    let set =
        with("migrations = { dir = \"yard/src/store/migrations\", version = \"YYYYMMDDHHMM\" }");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].migrations,
        Some(crate::ports::git::Migrations {
            dir: "yard/src/store/migrations".to_string(),
            version: crate::ports::git::VersionFormat::Minute,
        })
    );
    let bad = with("migrations = { dir = \"m\", version = \"YYYY\" }");
    assert!(Config::parse(&bad, Path::new("")).is_err());

    // `merge_method` is `squash` unless a repo names `merge`; `rebase` and
    // `queue` are refused (t-653, D-653-1).
    use crate::ports::github::MergeMethod;
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].merge_method,
        MergeMethod::Squash
    );
    let config = Config::parse(&with("merge_method = \"merge\""), Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].merge_method,
        MergeMethod::Merge
    );
    for refused in ["rebase", "queue"] {
        let bad = with(&format!("merge_method = \"{refused}\""));
        let error = Config::parse(&bad, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("not supported; see t-653"), "{error}");
    }
    let error = Config::parse(&with("merge_method = \"fast\""), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("merge_method"), "{error}");

    // `format` is unset unless a repo names one (t-540).
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repos["example/widgets"].format, None);
    let set = with("format = \"cargo fmt --manifest-path yard/Cargo.toml\"");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].format.as_deref(),
        Some("cargo fmt --manifest-path yard/Cargo.toml")
    );

    for bad in [
        "failed_test_pattern = '('",
        "failed_test_pattern = 'FAIL .*'",
        "failed_test_pattern = ['^FAIL (.+)$', 'FAIL .*']",
        "failed_test_pattern = []",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("failed_test_pattern"), "{error}");
    }
    let list = with("failed_test_pattern = ['^test (\\S+) \\.\\.\\. FAILED$', '^FAIL (.+)$']");
    let config = Config::parse(&list, Path::new("")).unwrap();
    let patterns = config.repos["example/widgets"].failed_test_pattern.clone();
    assert_eq!(patterns.map(|p| p.list().len()), Some(2));
    // `passed_test_pattern` is read as `failed_test_pattern` is (t-864).
    for bad in [
        "passed_test_pattern = '('",
        "passed_test_pattern = 'PASS .*'",
        "passed_test_pattern = []",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("passed_test_pattern"), "{error}");
    }
    let set = with("passed_test_pattern = ['PASS \\[.*\\] \\S+ (.+)', '^ok (.+)$']");
    let config = Config::parse(&set, Path::new("")).unwrap();
    let patterns = config.repos["example/widgets"].passed_test_pattern.clone();
    assert_eq!(patterns.map(|p| p.list().len()), Some(2));
    // So is `fix_first_pattern` (t-1770).
    for bad in [
        "fix_first_pattern = '('",
        "fix_first_pattern = 'MISSED .*'",
        "fix_first_pattern = []",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("fix_first_pattern"), "{error}");
    }
    // Local-only patterns have the same validation and accept a list.
    for bad in [
        "local_fix_first_pattern = '('",
        "local_fix_first_pattern = 'drawing .*'",
        "local_fix_first_pattern = []",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("local_fix_first_pattern"),
            "{error}"
        );
    }
    let set = with("local_fix_first_pattern = ['(differs from)', '(phone layout changed)']");
    let parsed = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        parsed.repos["example/widgets"]
            .local_fix_first_pattern
            .as_ref()
            .map(|p| p.list().len()),
        Some(2)
    );
    for bad in [
        "running_test_pattern = '('",
        "running_test_pattern = 'running .*'",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("running_test_pattern"),
            "{error}"
        );
    }
    // `test_report` is unset unless named, and must stay in the worktree.
    assert_eq!(config.repos["example/widgets"].test_report, None);
    let set = with("test_report = 'target/nextest/default/junit.xml'");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.repos["example/widgets"].test_report.as_deref(),
        Some("target/nextest/default/junit.xml")
    );
    for bad in [
        "test_report = ''",
        "test_report = '/tmp/junit.xml'",
        "test_report = '../junit.xml'",
    ] {
        let error = Config::parse(&with(bad), Path::new("")).unwrap_err();
        assert!(error.to_string().contains("test_report"), "{error}");
    }
}

#[test]
fn access_only_defaults_off_and_can_be_enabled() {
    let dir = crate::testing::TempDir::new("config", "access-only");
    let base = testing::full("yard.db");
    let normal = Config::parse(&base, dir.path()).unwrap();
    assert!(!normal.repos["example/widgets"].access_only);
    let restricted = base.replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\naccess_only = true\n",
        1,
    );
    let restricted = Config::parse(&restricted, dir.path()).unwrap();
    assert!(restricted.repos["example/widgets"].access_only);
}

#[test]
fn a_deep_path_prefix_matches_whole_components_only() {
    let repo = Repo {
        merge_check: None,
        ci_covers_check_on: Vec::new(),
        skip_check_after_ci_failed: false,
        fix_before_full_check: false,
        host_checks: Vec::new(),
        merge_method: Default::default(),
        migrations: None,
        generated: Vec::new(),
        base_branch: "main".to_string(),
        access_only: false,
        role: Some("flywheel".to_string()),
        check: "true".to_string(),
        check_build: None,
        check_test: None,
        check_tests: None,
        format: None,
        check_timeout_secs: None,
        base_timeout_secs: None,
        check_env: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        fix_first_pattern: None,
        local_fix_first_pattern: None,
        running_test_pattern: None,
        test_report: None,
        deep_paths: vec!["yard/src/store/".to_string(), "yard/src/ports".to_string()],
        ci_start_minutes: 15,
        required_checks: Vec::new(),
        no_ci: false,
        added_checks: Vec::new(),
        review: None,
        merge_approval: None,
        on: true,
        main_checks: Vec::new(),
        environment_hints: Vec::new(),
        docs: Default::default(),
        merge_full_review_lines: DEFAULT_MERGE_FULL_REVIEW_LINES,
        open_pr_limit: None,
        split_lines: DEFAULT_SPLIT_LINES,
        merge_uncounted: Vec::new(),
        merge_always_full: Vec::new(),
        labels: Vec::new(),
        ci_labels: Vec::new(),
        only_label: None,
        team_logins: Vec::new(),
        sighting_logins: Vec::new(),
        quiet_close: None,
        milestones: Vec::new(),
        import: Import::default(),
        export: Export::default(),
        release_hold: None,
        alert_workflows: Vec::new(),
        report: None,
        red_main_holds_merges: true,
        flake: FlakePolicy::PassOnRerun,
        file_flake_tickets: true,
        merge_skip_repeat: false,
        gate_jobs: Vec::new(),
        failure_group_hours: 24,
        ci_verdict: None,
        ci_test_jobs: Vec::new(),
        close_issue: Default::default(),
        rerun_failed_checks: true,
        pull_requests: PullRequests::default(),
        second_review: None,
        lanes: None,
        builds: None,
        build_mem_gb: 0,
        build_free_gb: 0,
        test_mem_gb: 0,
        test_free_gb: 0,
        receipt_days: 3,
        overlap_wait_minutes: 240,
        pipeline: None,
        ticket_template: None,
        pr_template: None,
        pr_title: None,
        commit_message: None,
        briefs: None,
        job_build_dir: JobBuildDir::Slot,
        cache_max_gb: None,
        park_clean: None,
        park_clean_after: Default::default(),
        fix_cancel_after_secs: 60,
        fix_cancel_max_fraction: crate::config::Fraction(0.5),
        share_milestones: vec![],
        share_percent: 0,
        host_for_label: Default::default(),
        mac_checks: Vec::new(),
        linux_checks: Vec::new(),
    };
    let touches = |paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        touches_deep(&repo.deep_paths, &paths)
    };
    assert!(touches(&["yard/src/store/mod.rs"]));
    assert!(touches(&["yard/src/ports/github/live.rs"]));
    assert!(touches(&["README.md", "yard/src/ports"]));
    assert!(!touches(&["yard/src/storefront.rs"]));
    assert!(!touches(&["yard/src/cli.rs", "yard/tests/service.rs"]));
    assert!(!touches(&[]));
}

/// The `[models]` section with `body` in place of the example's.
fn with_models(body: &str) -> String {
    let text = testing::full("yard.db");
    let start = text.find("[models]").unwrap();
    let end = text.find("# The role sent the note").unwrap();
    serve_all(&format!("{}{body}\n{}", &text[..start], &text[end..]))
}

/// `text` with the example's claude harness serving every model these
/// tests name.
fn serve_all(text: &str) -> String {
    let models = "models = [\"claude-\", \"model-a\", \"model-b\"]";
    assert!(text.contains(models));
    text.replacen(
            models,
            "models = [\"claude-\", \"model-\", \"a\", \"b\", \"c\", \"d\", \"m1\", \"m2\", \"n\", \"q\", \"s\", \"role-\"]",
            1,
        )
}

const REVIEWS: &str = "review = { model = \"model-b\", family = \"family-b\" }\n\
        behaviour = { model = \"model-b\", family = \"family-b\" }\n\
        verify = { model = \"model-b\", family = \"family-b\" }\n";

/// The key the step test's second questions entry ends on.
const WEEKLY: &str = "quota_key = \"weekly\"";

/// `job_build_dir` takes `slot`, `worktree` and `slot_copy`; any other value
/// fails the load, naming it (repos.md section 3).
#[test]
fn job_build_dir_takes_slot_copy_and_refuses_other_values() {
    let text = testing::full("yard.db");
    let with = |value: &str| {
        let changed = text.replacen(
            "main_checks = [\"ci\"]\n",
            &format!("main_checks = [\"ci\"]\njob_build_dir = \"{value}\"\n"),
            1,
        );
        assert_ne!(changed, text);
        Config::parse(&changed, Path::new(""))
    };
    for (value, dir) in [
        ("slot", JobBuildDir::Slot),
        ("worktree", JobBuildDir::Worktree),
        ("slot_copy", JobBuildDir::SlotCopy),
    ] {
        let config = with(value).unwrap();
        assert_eq!(config.repos["example/widgets"].job_build_dir, dir);
    }
    for value in ["copy", "slot-copy", "Slot_copy"] {
        let error = with(value).unwrap_err().to_string();
        assert!(error.contains(value), "{value}: {error}");
    }
}

/// t-1066: with one role and no `standup_chair`, the chair is that role,
/// not the default `flywheel`, which names no configured role.
#[test]
fn one_role_and_no_standup_chair_makes_that_role_the_chair() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let with = |roles: &str| format!("{}\n{roles}", testing::only("yard.db", "surveyor"));
    let config = Config::parse(&with("[roles.surveyor]\nmax_parallel = 3\n"), dir).unwrap();
    assert_eq!(config.standup.chair, "surveyor");
}

/// t-1066 (D-1066-1): no role table fails the load, since the repo's role
/// is then none (D-1708-1); two roles and
/// no `standup_chair`, the load fails naming the key and the roles; a
/// named chair that is no role fails as role add's load does.
#[test]
fn standup_chair_unset_or_naming_no_role_follows_one_rule() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let with = |roles: &str| format!("{}\n{roles}", testing::only("yard.db", "surveyor"));
    let error = Config::parse(&with(""), dir).unwrap_err().to_string();
    assert!(error.contains("\"surveyor\""), "{error}");
    let two = "[roles.surveyor]\nmax_parallel = 3\n\n[roles.design]\nmax_parallel = 1\n";
    let error = Config::parse(&with(two), dir).unwrap_err().to_string();
    assert!(error.contains("standup_chair is not set"), "{error}");
    assert!(error.contains("design, surveyor"), "{error}");
    let chaired = format!("[roles]\nstandup_chair = \"design\"\n\n{two}");
    assert_eq!(
        Config::parse(&with(&chaired), dir).unwrap().standup.chair,
        "design"
    );
    // The sandbox's config: the old default named, one role configured.
    let error = Config::parse(
        &with("[roles]\nstandup_chair = \"flywheel\"\n\n[roles.surveyor]\nmax_parallel = 3\n"),
        dir,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("[roles] standup_chair \"flywheel\" is not a configured role"),
        "{error}"
    );
}

/// t-2762: the switch for a failed CI does nothing without a host list.
#[test]
fn skipping_the_check_after_a_ci_failure_needs_the_hosts_ci_covers() {
    let text = testing::full("yard.db");
    let header = "[repos.\"example/widgets\"]\n";
    assert!(text.contains(header));
    let with = |keys: &str| text.replace(header, &format!("{header}{keys}"));
    let switch = "skip_check_after_ci_failed = true\n";
    let both = with(&format!("{switch}ci_covers_check_on = [\"box\"]\n"));
    let config = Config::parse(&both, Path::new("")).unwrap();
    assert!(config.repos["example/widgets"].skip_check_after_ci_failed);
    let error = Config::parse(&with(switch), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs ci_covers_check_on"), "{error}");
}

/// t-1211: `chief = true` names the one role that runs jobs outside an
/// activation, and it is a role that never activates.
#[test]
fn the_chief_is_one_role_and_one_that_never_activates() {
    let scratch = crate::testing::TempDir::new("config", "load");
    let dir = scratch.path();
    let with = |roles: &str| format!("{}\n{roles}", testing::only("yard.db", "a"));
    let one = "[roles]\nstandup_chair = \"a\"\n\n[roles.a]\nactivations = false\nchief = true\n";
    assert!(Config::parse(&with(one), dir).unwrap().roles.unwrap()["a"].chief);
    let two = format!("{one}\n[roles.b]\nactivations = false\nchief = true\n");
    let error = Config::parse(&with(&two), dir).unwrap_err().to_string();
    assert!(error.contains("the chief of staff is one role"), "{error}");
    let activating = "[roles]\nstandup_chair = \"a\"\n\n[roles.a]\nchief = true\n";
    let error = Config::parse(&with(activating), dir)
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs activations = false"), "{error}");
}

/// t-3009: an hourly destination must be one the copies already go to.
#[test]
fn a_backup_push_hourly_entry_not_in_backup_push_is_refused() {
    let text = testing::full("yard.db").replacen(
        "backup_keep = 6\n",
        "backup_keep = 6\nbackup_push = [\"one:yard\"]\nbackup_push_hourly = [\"two:yard\"]\n",
        1,
    );
    let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("two:yard"), "{error}");
}

/// t-1223: a `~` in a `backup_push` entry is never expanded, so a local push
/// makes a directory named `~` and an SSH push's `mkdir` and rsync disagree.
/// The load refuses the entry, or the destination it parses to has no `~`.
#[test]
fn a_tilde_in_a_backup_push_entry_is_refused_or_expanded() {
    let text = testing::full("yard.db");
    for entry in ["~/yard-backups", "host:~/yard-backups"] {
        let with = text.replacen(
            "backup_keep = 6\n",
            &format!("backup_keep = 6\nbackup_push = [\"{entry}\"]\n"),
            1,
        );
        assert_ne!(with, text);
        let Ok(config) = Config::parse(&with, Path::new("")) else {
            continue;
        };
        let kept = &config.service.backup_push[0];
        let dir = match crate::service::backup_push::Destination::parse(kept) {
            crate::service::backup_push::Destination::Ssh { dir, .. } => dir,
            crate::service::backup_push::Destination::Local(dir) => {
                dir.to_string_lossy().into_owned()
            }
            other => panic!("{other:?}"),
        };
        assert!(!dir.starts_with('~'), "{entry} kept its ~: {dir}");
    }
}

/// t-1223: the load refuses a `backup_push` entry whose path starts with
/// `~`, local or after `host:`, naming the entry; an `rclone:` entry and a
/// relative SSH path load.
#[test]
fn a_backup_push_entry_starting_with_a_tilde_is_refused_by_name() {
    let text = testing::full("yard.db");
    let with = |entry: &str| {
        text.replacen(
            "backup_keep = 6\n",
            &format!("backup_keep = 6\nbackup_push = [\"{entry}\"]\n"),
            1,
        )
    };
    for entry in ["~/yard-backups", "host:~/yard-backups"] {
        let Err(error) = Config::parse(&with(entry), Path::new("")) else {
            panic!("{entry} loaded");
        };
        let error = error.to_string();
        assert!(error.contains(entry), "{error}");
        assert!(
            error.contains("relative") && error.contains("absolute"),
            "{error}"
        );
    }
    for entry in ["host:yard-backups", "/srv/yard-backups", "rclone:remote:~x"] {
        Config::parse(&with(entry), Path::new("")).unwrap_or_else(|e| panic!("{entry}: {e}"));
    }
}

/// t-1256: macOS tar adds AppleDouble `._name.toml` files; `role_files`
/// reads them as roles, so the config load fails. Only `chief` is a role.
#[test]
fn role_files_skips_dotfiles() {
    let dir = crate::testing::TempDir::new("config-dotfiles", "roles.d");
    std::fs::write(dir.path().join("chief.toml"), "max_parallel = 1\n").unwrap();
    std::fs::write(dir.path().join("._chief.toml"), [0u8, 5, 0x16, 7]).unwrap();
    let files = role_files(dir.path()).unwrap();
    assert_eq!(files.keys().collect::<Vec<_>>(), ["chief"]);
}

#[test]
fn a_report_owner_that_is_no_configured_role_fails_the_load() {
    let with = |owner: &str| {
        let report =
            format!("[repos.\"example/widgets\".report]\nowner = {owner:?}\ntitle = \"Widgets\"");
        format!("{}\n{report}", testing::full("yard.db"))
    };
    let config = Config::parse(&with("flywheel"), Path::new("")).unwrap();
    let report = config.repos["example/widgets"].report.as_ref().unwrap();
    assert_eq!(report.owner, "flywheel");
    let error = Config::parse(&with("nobody"), Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("owner = \"nobody\" names no configured role"),
        "{error}"
    );
}

/// A worker's host reads 30 GB as its `clear_below_gb`. yard.toml's
/// `[hosts.<name>] clear_below_gb` wins over it when set, so 50 GB free is
/// below 65 and the host clears; unset, the worker's 30 applies and 50 GB
/// free clears nothing (repos.md section 5).
#[test]
fn a_host_s_clear_below_gb_in_yard_toml_wins_over_a_worker_s_reading() {
    let scratch = crate::testing::TempDir::new("config", "clear-below");
    let mut config = Config::parse(&testing::full("yard.db"), scratch.path()).unwrap();
    let reading = crate::gauges::Gauges {
        disks: vec![crate::gauges::DiskGauge {
            path: "/worktrees".to_string(),
            free_gb: 50,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        clear_below_gb: 30,
        ..Default::default()
    };
    let unset = clear_below_applied(&config, "lane-host", reading.clone());
    assert_eq!(unset.clear_below_gb, 30);
    assert!(!unset.below_clear());
    config.hosts.get_mut("lane-host").unwrap().clear_below_gb = Some(65);
    let set = clear_below_applied(&config, "lane-host", reading);
    assert_eq!(set.clear_below_gb, 65);
    assert!(set.below_clear());
}
