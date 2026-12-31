//! Tests of parks, the store, `[console]`, hosts, apps and the loaded paths.

use super::*;

#[test]
fn enforce_requires_distinct_accounts_for_activated_roles() {
    let base = testing::full("yard.db")
        .replace("enforce = \"off\"", "enforce = \"on\"")
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let active = base.replace(
        "[roles.surveyor]\nactivations = false",
        "[roles.surveyor]\nactivations = true",
    );
    let parse = |text: &str| Config::parse(text, Path::new("etc"));
    assert!(
        parse(&active)
            .unwrap_err()
            .to_string()
            .contains("[roles.surveyor]")
    );
    let own = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    let with = |account: &str| {
        active.replace(
            "[roles.surveyor]\n",
            &format!("[roles.surveyor]\naccount = \"{account}\"\n"),
        )
    };
    assert!(
        parse(&with("yard"))
            .unwrap_err()
            .to_string()
            .contains("yardd's user")
    );
    // A role CLI may parse its own account; only the daemon checks its own uid.
    if own != "yard"
        && crate::accounts::user("yard").is_none_or(|(uid, _)| uid != unsafe { libc::geteuid() })
    {
        let config = parse(&with(&own)).unwrap();
        assert!(
            config
                .check_daemon_role_uid(unsafe { libc::geteuid() })
                .unwrap_err()
                .contains("[roles.surveyor]")
        );
        assert!(config.check_daemon_role_uid(u32::MAX).is_ok());
    }
    let valid = with("yard-test-role-a");
    assert!(parse(&valid).is_ok());
    let shared = valid.replace(
        "[roles.flywheel]\nactivations = false",
        "[roles.flywheel]\nactivations = true\naccount = \"yard-test-role-a\"",
    );
    assert!(
        parse(&shared)
            .unwrap_err()
            .to_string()
            .contains("also used")
    );
    assert!(
        parse(&shared.replace(
            "account = \"yard-test-role-a\"\nratifier = \"surveyor\"",
            "account = \"yard-test-role-b\"\nratifier = \"surveyor\""
        ))
        .is_ok()
    );
}

#[test]
fn parks_stale_hours_defaults_to_4_and_0_fails_the_load() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.parks.stale_hours, 4);
    let omitted: String = full
        .lines()
        .filter(|line| !line.starts_with("stale_hours"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert!(!omitted.contains("\nstale_hours"), "the key is removed");
    let config = Config::parse(&omitted, Path::new("")).unwrap();
    assert_eq!(config.parks.stale_hours, 4, "omitted key");
    let mut in_parks = false;
    let no_table: String = full
        .lines()
        .filter(|line| {
            in_parks = match (*line == "[parks]", line.is_empty()) {
                (true, _) => true,
                (_, true) => false,
                _ => in_parks,
            };
            !in_parks
        })
        .map(|line| format!("{line}\n"))
        .collect();
    assert!(!no_table.contains("[parks]"), "the table is removed");
    let config = Config::parse(&no_table, Path::new("")).unwrap();
    assert_eq!(config.parks.stale_hours, 4, "omitted table");
    let set = full.replace("stale_hours = 4", "stale_hours = 6");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.parks.stale_hours, 6);
    let zero = full.replace("stale_hours = 4", "stale_hours = 0");
    let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("stale_hours"), "{error}");
}

#[test]
fn parks_absent_minutes_defaults_to_30_and_0_fails_the_load() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.parks.absent_minutes, 30);
    let set = full.replace("absent_minutes = 30", "absent_minutes = 10");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.parks.absent_minutes, 10);
    let zero = full.replace("absent_minutes = 30", "absent_minutes = 0");
    let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("absent_minutes"), "{error}");
}

#[test]
fn merge_lock_lease_secs_defaults_to_60_and_takes_60_to_600() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.merge_lock_lease(), Duration::from_secs(60));
    for (secs, ok) in [
        (15, false),
        (59, false),
        (60, true),
        (600, true),
        (601, false),
    ] {
        let text = full.replace(
            "merge_lock_lease_secs = 60",
            &format!("merge_lock_lease_secs = {secs}"),
        );
        match Config::parse(&text, Path::new("")) {
            Ok(config) => assert!(ok && config.merge_lock_lease_secs == secs, "{secs}"),
            Err(error) => {
                assert!(
                    !ok && error.to_string().contains("merge_lock_lease_secs"),
                    "{secs}"
                )
            }
        }
    }
}

#[test]
fn dispatch_stop_after_defaults_to_5_and_takes_2_to_50() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.dispatch_stop_after, 5);
    for (after, ok) in [(1, false), (2, true), (50, true), (51, false)] {
        let text = format!("dispatch_stop_after = {after}\n{full}");
        match Config::parse(&text, Path::new("")) {
            Ok(config) => assert!(ok && config.dispatch_stop_after == after, "{after}"),
            Err(error) => assert!(
                !ok && error.to_string().contains("dispatch_stop_after"),
                "{after}: {error}"
            ),
        }
    }
}

#[test]
fn store_wait_days_defaults_to_90_and_takes_1_to_90() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.store.wait_days, 90);
    for (days, ok) in [(0, false), (1, true), (30, true), (90, true), (91, false)] {
        let text = full.replace("wait_days = 90", &format!("wait_days = {days}"));
        match Config::parse(&text, Path::new("")) {
            Ok(config) => assert!(ok && config.store.wait_days == days, "{days}"),
            Err(error) => assert!(!ok && error.to_string().contains("wait_days"), "{days}"),
        }
    }
}

#[test]
fn store_github_call_days_defaults_to_30_and_is_at_least_1() {
    let full = testing::full("yard.db");
    let config = Config::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.store.github_call_days, 30);
    let set = full.replace("github_call_days = 30", "github_call_days = 7");
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(config.store.github_call_days, 7);
    let zero = full.replace("github_call_days = 30", "github_call_days = 0");
    let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("github_call_days"), "{error}");
}

#[test]
fn service_backup_retry_secs_is_at_least_1() {
    let full = testing::full("yard.db");
    assert!(full.contains("backup_retry_secs = 300"));
    let zero = full.replace("backup_retry_secs = 300", "backup_retry_secs = 0");
    let error = Config::parse(&zero, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("backup_retry_secs"), "{error}");
    let one = full.replace("backup_retry_secs = 300", "backup_retry_secs = 1");
    assert_eq!(
        Config::parse(&one, Path::new(""))
            .unwrap()
            .service
            .backup_retry_secs,
        1
    );
}

#[test]
fn owner_once_days_defaults_to_7_and_is_at_least_1() {
    let full = testing::full("yard.db");
    assert_eq!(
        Config::parse(&full, Path::new("")).unwrap().owner.once_days,
        7
    );
    let set = format!("{full}\n[owner]\nonce_days = 3\n");
    assert_eq!(
        Config::parse(&set, Path::new("")).unwrap().owner.once_days,
        3
    );
    let zero = format!("{full}\n[owner]\nonce_days = 0\n");
    let error = Config::parse(&zero, Path::new("")).unwrap_err();
    assert!(error.to_string().contains("once_days"), "{error}");
}

#[test]
fn two_roles_listing_one_park_reason_fail_the_load_naming_both() {
    let full = testing::full("yard.db");
    let text = full
        + "\n[roles]\nstandup_chair = \"flywheel\"\n\n[roles.flywheel]\nparks = [\"ci_failed\", \"round_limit\"]\n\
               \n[roles.surveyor]\nparks = [\"round_limit\"]\n";
    let error = crate::config::testing::parse(&text, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("round_limit"), "{error}");
    assert!(error.contains("[roles.flywheel]"), "{error}");
    assert!(error.contains("[roles.surveyor]"), "{error}");
}

#[test]
fn park_routing_reads_parks_lists_and_workflows_holders_in_file_order() {
    let full = testing::full("yard.db");
    let text = full.clone()
        + "\n[roles]\nstandup_chair = \"zeta\"\n\n[roles.zeta]\nmay = [\"workflows\"]\nparks = [\"ci_failed\"]\n\
               \n[roles.alpha]\nmay = [\"workflows\"]\n";
    let routing = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .park_routing();
    assert_eq!(
        routing.roles,
        ["surveyor", "flywheel", "switchyard", "zeta", "alpha"]
    );
    assert_eq!(routing.workflows, ["switchyard", "zeta", "alpha"]);
    assert_eq!(routing.parks["ci_failed"], "zeta");
    let before = full.clone()
        + "\n[roles]\nstandup_chair = \"coordinator\"\n\n[roles.coordinator]\nmay = [\"workflows\"]\n\n[roles.switchyard]\n";
    let routing = crate::config::testing::parse(&before, Path::new(""))
        .unwrap()
        .park_routing();
    assert_eq!(routing.workflows, ["coordinator"]);
    let default = crate::config::testing::parse(&testing::full("yard.db"), Path::new(""))
        .unwrap()
        .park_routing();
    assert_eq!(default.workflows, ["switchyard"]);
}

#[test]
fn a_role_name_outside_the_plain_charset_or_reserved_is_refused() {
    let full = testing::full("yard.db");
    for name in [
        "\"design team\"",
        "\"worker:mac\"",
        "\"\"",
        "Design",
        "owner",
        "admin",
        "all",
        "yardd",
    ] {
        let text = format!("{full}\n[roles.{name}]\n");
        let error = crate::config::testing::parse(&text, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("a role name is"),
            "{name}: {error}"
        );
    }
    for name in ["code-review_2", "1st", "_triage"] {
        let text = format!("{full}\n[roles.{name}]\n");
        assert!(
            crate::config::testing::parse(&text, Path::new("")).is_ok(),
            "{name}"
        );
    }
}

#[test]
fn a_role_or_repo_name_too_long_for_a_left_out_line_is_refused() {
    let full = testing::full("yard.db");
    let role = "r".repeat(MAX_NAME_BYTES + 1);
    let error = crate::config::testing::parse(&format!("{full}\n[roles.{role}]\n"), Path::new(""))
        .unwrap_err();
    assert!(error.to_string().contains("at most 64 bytes"), "{error}");
    let role = "r".repeat(MAX_NAME_BYTES);
    assert!(
        crate::config::testing::parse(&format!("{full}\n[roles.{role}]\n"), Path::new("")).is_ok()
    );
    let repo = format!("example/{}", "w".repeat(MAX_REPO_BYTES));
    let text = format!("{full}\n[repos.\"{repo}\"]\nbase_branch = \"main\"\ncheck = \"true\"\n");
    let error = crate::config::testing::parse(&text, Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("a repo name is at most"),
        "{error}"
    );
}

#[test]
fn identity_defaults_to_off_and_refuses_on_and_unknown_values() {
    let full = testing::full("yard.db");
    let text = &full[..full.find("\n# Optional: who is asking").unwrap()];
    let roles = "\n[roles]\nstandup_chair = \"surveyor\"\n\n[roles.surveyor]\n\n[roles.flywheel]\n";
    let text = text.to_string() + roles;
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    assert_eq!(config.identity, Identity::default());
    let example = Config::parse(&full, Path::new("etc")).unwrap();
    assert_eq!(example.identity, Identity::default());
    assert_eq!(config.identity.enforce, Enforce::Off);
    assert_eq!(
        (
            config.identity.role_token_days,
            config.identity.worker_token_days
        ),
        (90, 30)
    );
    assert_eq!(config.client.token_file, None);

    let with = |table: &str| Config::parse(&format!("{text}\n{table}"), Path::new("etc"));
    let warn = with("[identity]\nenforce = \"warn\"\nrole_token_days = 7\n").unwrap();
    assert_eq!(warn.identity.enforce, Enforce::Warn);
    assert_eq!(warn.identity.role_token_days, 7);
    let fortnight = with("[identity]\nworker_token_days = 14\n").unwrap();
    assert_eq!(fortnight.identity.worker_token_days, 14);
    let short = with("[identity]\nworker_token_days = 13\n").unwrap_err();
    assert!(short.to_string().contains("under 14"), "{short}");
    for bad in [
        "enforce = \"strict\"",
        "enforce = \"Off\"",
        "token_days = 3",
        "worker_token_days = 13",
    ] {
        assert!(with(&format!("[identity]\n{bad}\n")).is_err(), "{bad}");
    }
    let client = with("[client]\ntoken_file = \"surveyor.token\"\n").unwrap();
    assert_eq!(
        client.client.token_file,
        Some(PathBuf::from("etc/surveyor.token"))
    );
}

#[test]
fn an_origin_is_written_as_a_browser_writes_it() {
    for (text, origin, host) in [
        (
            "https://Box.example:443",
            "https://box.example",
            "box.example",
        ),
        ("http://box:80", "http://box", "box"),
        ("https://box:80", "https://box:80", "box:80"),
        ("http://box:8080", "http://box:8080", "box:8080"),
        ("http://[::1]:7878", "http://[::1]:7878", "[::1]:7878"),
        ("https://[0:0:0:0:0:0:0:1]:443", "https://[::1]", "[::1]"),
    ] {
        let want = Some((origin.to_string(), host.to_string()));
        assert_eq!(canonical_origin(text), want, "{text}");
    }
}

#[test]
fn the_triage_role_needs_room_for_its_instructions() {
    let text = testing::full("yard.db");
    let small = format!("{text}\n[roles.surveyor]\nsubject_max_bytes = 4000\n");
    let error = crate::config::testing::parse(&small, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[roles.surveyor] subject_max_bytes is 4000"),
        "{error}"
    );
    // Another role keeps the general least.
    let other = format!("{text}\n[roles.flywheel]\nsubject_max_bytes = 4000\n");
    crate::config::testing::parse(&other, Path::new("")).unwrap();
}

/// parks.md section 2, D-741-1: each repo's triage role reaches the park
/// routing: its `import.triage` when set, else `[console] triage`, else
/// surveyor.
#[test]
fn park_routing_carries_each_repos_import_triage() {
    // D-1064-1: unset, a repo's import triage is the repo's role.
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repo_role("example/widgets"), Some("flywheel"));
    assert_eq!(config.repo_triage("example/widgets"), "flywheel");
    assert_eq!(
        config.park_routing().repo_triage["example/widgets"],
        "flywheel"
    );
    assert_eq!(
        config.park_routing().repo_roles["example/widgets"],
        "flywheel"
    );
    // `[console] triage` takes only a repo no config lists.
    let console =
        format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\ntriage = \"switchyard\"\n");
    let config = Config::parse(&console, Path::new("")).unwrap();
    assert_eq!(config.repo_triage("example/widgets"), "flywheel");
    assert_eq!(config.repo_triage("example/unlisted"), "switchyard");
    let named = format!("{console}\n[repos.\"example/widgets\".import]\ntriage = \"surveyor\"\n");
    let config = Config::parse(&named, Path::new("")).unwrap();
    assert_eq!(config.repo_triage("example/widgets"), "surveyor");
    assert_eq!(
        config.park_routing().repo_triage["example/widgets"],
        "surveyor"
    );
    assert_eq!(
        config.park_routing().repo_roles["example/widgets"],
        "flywheel"
    );
    assert_eq!(config.triage(), "switchyard");
}

/// parks.md section 2 (D-1064-1): every repo names its role, and the
/// role must be configured; the load error names the repo.
#[test]
fn a_repo_without_a_configured_role_fails_the_load_naming_it() {
    let text = testing::full("yard.db");
    let unnamed = text.replace("role = \"flywheel\"\n", "");
    assert_ne!(unnamed, text, "the example names its repo's role");
    let error = Config::parse(&unnamed, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[repos.\"example/widgets\"] has no role"),
        "{error}"
    );

    let gadgets =
        format!("{text}\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\ncheck = \"true\"\n");
    let error = Config::parse(&gadgets, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[repos.\"example/gadgets\"] has no role"),
        "{error}"
    );

    let ghost = text.replace("role = \"flywheel\"", "role = \"ghost\"");
    let error = Config::parse(&ghost, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("[repos.\"example/widgets\"] role = \"ghost\" names no configured role"),
        "{error}"
    );
}

#[test]
fn the_triage_role_is_surveyor_unless_console_names_a_configured_role() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.triage(), "surveyor");
    assert_eq!(config.park_routing().triage, "surveyor");
    let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    let named = format!("{on}triage = \"flywheel\"\n");
    let config = Config::parse(&named, Path::new("")).unwrap();
    assert_eq!(config.park_routing().triage, "flywheel");
    let unknown = format!("{on}triage = \"nobody\"\n");
    let error = Config::parse(&unknown, Path::new("")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("triage \"nobody\" is not a configured role"),
        "{error}"
    );
}

#[test]
fn idle_close_days_is_gone_so_a_config_that_sets_it_is_refused() {
    // Threads never close (console-api.md, The board), so nothing closes
    // one for being idle (t-695).
    let text = testing::full("yard.db");
    let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    Config::parse(&on, Path::new("")).unwrap();
    let set = format!("{on}idle_close_days = 14\n");
    let error = Config::parse(&set, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("idle_close_days"), "{error}");
}

#[test]
fn yardd_replies_to_names_a_role_and_the_diff_cut_is_at_least_20_lines() {
    let text = testing::full("yard.db");
    let routing = Config::parse(&text, Path::new("")).unwrap().park_routing();
    assert_eq!(routing.yardd_replies_to, None);
    assert_eq!(routing.workflow_diff_max_lines, 200);
    let console = |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
    let set = console("yardd_replies_to = \"flywheel\"\nworkflow_diff_max_lines = 20\n");
    let routing = Config::parse(&set, Path::new("")).unwrap().park_routing();
    assert_eq!(routing.yardd_replies_to.as_deref(), Some("flywheel"));
    assert_eq!(routing.workflow_diff_max_lines, 20);
    let error = Config::parse(&console("yardd_replies_to = \"nobody\"\n"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("[console] yardd_replies_to"), "{error}");
    let error = Config::parse(&console("workflow_diff_max_lines = 19\n"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("workflow_diff_max_lines"), "{error}");
}

#[test]
fn app_reports_names_a_configured_role_and_is_unset_by_default() {
    let text = testing::full("yard.db");
    let console = |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
    let routing = Config::parse(&console(""), Path::new(""))
        .unwrap()
        .park_routing();
    assert_eq!(routing.app_reports, None);
    let set = console("app_reports = \"flywheel\"\n");
    let routing = Config::parse(&set, Path::new("")).unwrap().park_routing();
    assert_eq!(routing.app_reports.as_deref(), Some("flywheel"));
    let error = Config::parse(&console("app_reports = \"nobody\"\n"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("[console] app_reports"), "{error}");
}

/// `quota_warn_pct` is gone (console-api.md, System, "Fuel"): System says
/// which subscription runs out before its reset instead, so a config that
/// sets it is refused as an unknown key.
#[test]
fn quota_warn_pct_is_no_longer_a_console_key() {
    let text = testing::full("yard.db");
    let set = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\nquota_warn_pct = 20\n");
    let error = Config::parse(&set, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("quota_warn_pct"), "{error}");
}

#[test]
fn silent_minutes_defaults_to_120_and_is_set_from_10_to_1440() {
    let text = testing::full("yard.db");
    assert_eq!(
        Config::parse(&text, Path::new(""))
            .unwrap()
            .silent_minutes(),
        120
    );
    let console = |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
    assert_eq!(
        Config::parse(&console(""), Path::new(""))
            .unwrap()
            .silent_minutes(),
        120
    );
    for minutes in [10, 45, 1440] {
        let set = console(&format!("silent_minutes = {minutes}\n"));
        assert_eq!(
            Config::parse(&set, Path::new("")).unwrap().silent_minutes(),
            minutes
        );
    }
    for minutes in [0, 9, 1441] {
        let error = Config::parse(
            &console(&format!("silent_minutes = {minutes}\n")),
            Path::new(""),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("[console] silent_minutes is"), "{error}");
        assert!(error.contains("10 to 1440"), "{error}");
    }
}

#[test]
fn start_command_is_kept_from_the_file_and_none_by_default() {
    let text = testing::full("yard.db");
    assert_eq!(
        Config::parse(&text, Path::new("")).unwrap().start_command(),
        None
    );
    let console = |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
    assert_eq!(
        Config::parse(&console(""), Path::new(""))
            .unwrap()
            .start_command(),
        None
    );
    let set = console("start_command = \"systemctl --user start yardd\"\n");
    assert_eq!(
        Config::parse(&set, Path::new("")).unwrap().start_command(),
        Some("systemctl --user start yardd")
    );
}

#[test]
fn file_settings_default_and_a_host_that_is_not_bare_stops_the_load() {
    let text = testing::full("yard.db");
    let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    let config = Config::parse(&on, Path::new("")).unwrap();
    let console = config.console.clone().unwrap();
    assert_eq!(console.file_script_hosts, vec!["cdnjs.cloudflare.com"]);
    assert_eq!(console.file_kinds.len(), 11);
    let limits = config.file_limits();
    assert_eq!(
        (limits.max_bytes, limits.max_total),
        (10_000_000, 5_000_000_000)
    );
    let set = format!(
        "{on}file_max_bytes = 5\nfile_kinds = [\"png\", \"html\"]\n\
             file_script_hosts = [\"cdnjs.cloudflare.com\", \"xn--bcher-kva.example\", \"a-1.b2.io\"]\n"
    );
    let limits = Config::parse(&set, Path::new("")).unwrap().file_limits();
    assert_eq!((limits.max_bytes, limits.kinds.len()), (5, 2));
    let empty = format!("{on}file_script_hosts = []\n");
    assert!(
        Config::parse(&empty, Path::new(""))
            .unwrap()
            .file_script_hosts()
            .is_empty()
    );
    let kind = format!("{on}file_kinds = [\"exe\"]\n");
    let error = Config::parse(&kind, Path::new("")).unwrap_err().to_string();
    assert!(error.contains("not a kind"), "{error}");
    for bad in [
        "CDN.example.com",
        "cdn.example.com.",
        "localhost",
        "127.0.0.1",
        "[::1]",
        "::1",
        "bücher.example",
        "",
        "cdn .example.com",
        " cdn.example.com",
        "*.example.com",
        "cdn.example.com:443",
        "https://cdn.example.com",
        "cdn.example.com/x",
        "-a.example.com",
        "a-.example.com",
        "a..example.com",
    ] {
        let hosts = format!("{on}file_script_hosts = [{bad:?}]\n");
        let error = Config::parse(&hosts, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a bare host name"), "{bad:?}: {error}");
    }
    let long = format!("{}.com", "a".repeat(64));
    assert!(check_host_name(&long).is_err());
    let longest = vec!["a".repeat(63); 4].join(".");
    assert!(check_host_name(&longest).is_err(), "255 characters");
}

#[test]
fn push_hosts_default_and_push_contact_is_a_mailto_or_https_or_nothing() {
    let text = testing::full("yard.db");
    let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    let console = Config::parse(&on, Path::new("")).unwrap().console.unwrap();
    assert_eq!(console.push_hosts, DEFAULT_PUSH_HOSTS);
    assert_eq!(console.push_contact, None);
    for good in ["mailto:ops@example.com", "https://example.com/contact"] {
        let set = format!("{on}push_contact = {good:?}\npush_hosts = [\"push.example.com\"]\n");
        let console = Config::parse(&set, Path::new("")).unwrap().console.unwrap();
        assert_eq!(console.push_contact.as_deref(), Some(good));
        assert_eq!(console.push_hosts, ["push.example.com"]);
    }
    for bad in [
        "ops@example.com",
        "http://example.com",
        "mailto:nobody",
        "mailto:a b@c.d",
        "",
    ] {
        let set = format!("{on}push_contact = {bad:?}\n");
        let error = Config::parse(&set, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("[console] push_contact"), "{bad:?}: {error}");
    }
    let hosts = format!("{on}push_hosts = [\"https://push.example.com\"]\n");
    assert!(Config::parse(&hosts, Path::new("")).is_err());
}

#[test]
fn the_upload_floor_is_the_service_hosts_not_a_workers() {
    let mut config = Config::parse(&testing::full("/data/yard.db"), Path::new("")).unwrap();
    let disk = |gb| crate::gauges::DiskFloor {
        path: PathBuf::from("/data"),
        min_free_gb: gb,
    };
    let host = |token: Option<&str>, gb| Host {
        worker_token: token.map(PathBuf::from),
        disks: vec![disk(gb)],
        ..config.hosts["lane-host"].clone()
    };
    let service = host(None, 20);
    let worker = host(Some("keys/other.token"), 0);
    config.hosts.insert("a-service".into(), service);
    config.hosts.insert("z-worker".into(), worker);
    assert_eq!(config.file_limits().floor_bytes, 20_000_000_000);
}

/// Each host that runs in `yardd` gives its own `test_threads`, 4 when
/// it sets none; a host the config does not list has the default
/// (worker.md section 6c).
#[test]
fn a_hosts_test_threads_is_its_own_with_a_default_of_four() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert_eq!(Host::test_threads_of(&config, "lane-host"), 4);
    assert_eq!(Host::test_threads_of(&config, "unlisted"), 4);
    let set = text.replacen(
        "[hosts.lane-host]\n",
        "[hosts.lane-host]\ntest_threads = 0\n",
        1,
    );
    assert_ne!(set, text);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(Host::test_threads_of(&config, "lane-host"), 0);
}

/// A host's `ci_released` is half its lanes in effect, rounded down, unless
/// it sets its own; 0 turns it off, and a host not listed has none.
#[test]
fn a_hosts_ci_released_is_half_its_lanes_unless_set() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let of = |config: &Config, lanes| Host::ci_released_of(config, "lane-host", lanes);
    assert_eq!([0, 1, 2, 5, 12].map(|n| of(&config, n)), [0, 0, 1, 2, 6]);
    assert_eq!(Host::ci_released_of(&config, "unlisted", 12), 0);
    for set in [0, 7] {
        let line = format!("[hosts.lane-host]\nci_released = {set}\n");
        let text = text.replacen("[hosts.lane-host]\n", &line, 1);
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(of(&config, 5), set);
    }
}

#[test]
fn the_owners_time_zone_is_a_name_or_absent() {
    let text = testing::full("yard.db");
    let console = |more: &str| format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n{more}");
    let zone = |line: &str| {
        Config::parse(&console(line), Path::new(""))
            .unwrap()
            .console
            .unwrap()
            .time_zone
    };
    assert_eq!(zone(""), None);
    assert_eq!(
        zone("time_zone = \"Europe/Berlin\"\n").as_deref(),
        Some("Europe/Berlin")
    );
}

#[test]
fn the_console_is_off_unless_listen_is_set_and_listens_on_loopback_only() {
    let text = testing::full("yard.db");
    assert_eq!(Config::parse(&text, Path::new("")).unwrap().console, None);

    let on = format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    let console = Config::parse(&on, Path::new("")).unwrap().console.unwrap();
    assert_eq!(console.listen.to_string(), "127.0.0.1:7878");
    let six = format!("{text}\n[console]\nlisten = \"[::1]:7878\"\n");
    assert!(Config::parse(&six, Path::new("")).is_ok());

    for addr in ["0.0.0.0:7878", "100.64.0.1:7878", "[::]:7878"] {
        let off = format!("{text}\n[console]\nlisten = \"{addr}\"\n");
        let error = Config::parse(&off, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("is not a loopback address"),
            "{error}"
        );
    }
    let junk = format!("{text}\n[console]\nlisten = \"localhost\"\n");
    assert!(Config::parse(&junk, Path::new("")).is_err());

    let origin = format!("{on}origin = \"https://Box.example.ts.net\"\n");
    let console = Config::parse(&origin, Path::new(""))
        .unwrap()
        .console
        .unwrap();
    assert_eq!(
        console.origin.as_deref(),
        Some("https://Box.example.ts.net")
    );
    for bad in [
        "box.example",
        "https://",
        "https://box/x",
        "ftp://box",
        "https://:443",
        "https://box:abc",
        "https://box:99999",
        "https://box:0",
        "https://box:",
        "https://u@box",
        "https://[nothost]",
        "https://box:1:2",
        "https://..",
        "https://box..example",
        "https://-box",
        "https://box-.example",
        "https://box.",
    ] {
        let bad = format!("{on}origin = \"{bad}\"\n");
        let error = Config::parse(&bad, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("is not a scheme and host"),
            "{error}"
        );
    }
}

#[test]
fn enforce_on_is_refused_while_yardd_runs_jobs_in_process() {
    let on = testing::full("yard.db").replacen("enforce = \"off\"", "enforce = \"on\"", 1);
    assert!(on.contains("enforce = \"on\""));
    let off = Config::parse(&testing::full("yard.db"), Path::new("etc")).unwrap();
    assert!(off.runs_in_process());
    assert!(
        off.review_trust_refusal()
            .unwrap()
            .contains("as its own children")
    );
    let error = Config::parse(&on, Path::new("etc")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("while yardd runs jobs and checks as its own children"),
        "{error}"
    );
    // The same through `load`, which is what yardd and the CLI call.
    let dir = crate::testing::temp_path("enforce");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.toml");
    std::fs::write(&path, &on).unwrap();
    assert!(matches!(
        Config::load(&path),
        Err(ConfigError::Parse { .. })
    ));
    let _ = std::fs::remove_dir_all(&dir);

    // Its jobs in a worker: `on` loads.
    let worker = on
        .replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        );
    let config = Config::parse(&worker, Path::new("etc")).unwrap();
    assert_eq!(config.identity.enforce, Enforce::On);
    assert!(config.remote(&config.service.host));
    assert!(!config.runs_in_process());
    assert_eq!(config.review_trust_refusal(), None);
}

#[test]
fn a_worker_lease_under_two_minutes_is_refused() {
    let text = testing::full("yard.db").replacen(
        "worker_lease_secs = 7200\n",
        "worker_lease_secs = 119\n",
        1,
    );
    let error = Config::parse(&text, Path::new("etc")).unwrap_err();
    assert!(error.to_string().contains("at least 120"), "{error}");
    let text = text.replacen("= 119", "= 120", 1);
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    assert_eq!(config.service.worker_lease_secs, 120);
}

#[test]
fn a_worker_token_is_read_against_the_file_and_needs_worker_listen() {
    let text = testing::full("yard.db");
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    assert_eq!(config.service.worker_listen, None);
    let token = text.replacen(
        "builds = 1\n",
        "builds = 1\nworker_token = \"keys/lane.token\"\n",
        1,
    );
    let error = Config::parse(&token, Path::new("etc")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("host lane-host has a worker_token but [service] worker_listen is missing"),
        "{error}"
    );
    let listen = token.replacen(
        "backup_keep = 6\n",
        "backup_keep = 6\nworker_listen = \"127.0.0.1:7879\"\n",
        1,
    );
    let config = Config::parse(&listen, Path::new("etc")).unwrap();
    assert_eq!(
        config.hosts["lane-host"].worker_token,
        Some(PathBuf::from("etc/keys/lane.token"))
    );
    assert_eq!(
        config
            .service
            .worker_listen
            .map(|addr| addr.to_string())
            .as_deref(),
        Some("127.0.0.1:7879")
    );
}

#[test]
fn tickets_unknown_filer_is_required_and_must_name_a_role() {
    let full = testing::full("yard.db");
    let config = crate::config::testing::parse(&full, Path::new("")).unwrap();
    assert_eq!(config.tickets.unknown_filer, "surveyor");
    assert_eq!(config.park_routing().unknown_filer, "surveyor");
    let line = "[tickets]\nunknown_filer = \"surveyor\"\n";
    assert!(full.contains(line));
    let absent = full.replacen(line, "", 1);
    let error = crate::config::testing::parse(&absent, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("[tickets] unknown_filer"), "{error}");
    let empty = full.replacen(line, "[tickets]\n", 1);
    let error = crate::config::testing::parse(&empty, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("[tickets] unknown_filer"), "{error}");
    for name in ["nobody", "owner", "admin"] {
        let text = full.replacen(
            "unknown_filer = \"surveyor\"",
            &format!("unknown_filer = \"{name}\""),
            1,
        );
        let error = crate::config::testing::parse(&text, Path::new(""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[tickets] unknown_filer"), "{error}");
    }
    let added = full.replacen(
        "unknown_filer = \"surveyor\"",
        "unknown_filer = \"triage\"",
        1,
    ) + "\n[roles.triage]\n";
    let config = crate::config::testing::parse(&added, Path::new("")).unwrap();
    assert_eq!(config.park_routing().unknown_filer, "triage");
}

#[test]
fn removed_ticket_and_wake_settings_are_unknown_keys() {
    let full = testing::full("yard.db");
    for (anchor, key) in [
        ("\n[tickets]\n", "title_max = 80"),
        ("\n[service]\n", "wake_floor_secs = 2"),
    ] {
        let text = full.replacen(anchor, &format!("{anchor}{key}\n"), 1);
        let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
        assert!(error.contains("unknown field"), "{error}");
        assert!(error.contains(key.split_once(' ').unwrap().0), "{error}");
    }
}

#[test]
fn an_app_takes_exactly_one_of_key_path_and_key_credential() {
    let base = testing::full("yard.db");
    let credential = base.replacen(
        "key_path = \"keys/agents.pem\"",
        "key_credential = \"agents.pem\"",
        1,
    );
    let config = Config::parse(&credential, Path::new("etc")).unwrap();
    let agents = &config.github.as_ref().unwrap().agents;
    assert_eq!(agents.key_path, None);
    assert_eq!(agents.key_credential.as_deref(), Some("agents.pem"));
    let both = base.replacen(
        "key_path = \"keys/agents.pem\"",
        "key_path = \"keys/agents.pem\"\nkey_credential = \"agents.pem\"",
        1,
    );
    let neither = base.replacen("key_path = \"keys/reviewer.pem\"\n", "", 1);
    let a_path = base.replacen(
        "key_path = \"keys/agents.pem\"",
        "key_credential = \"../agents.pem\"",
        1,
    );
    for (text, table) in [(both, "agents"), (neither, "reviewer"), (a_path, "agents")] {
        let error = Config::parse(&text, Path::new("etc")).unwrap_err();
        assert!(
            error.to_string().contains(&format!("[github.{table}]")),
            "{error}"
        );
    }
}

#[test]
fn a_missing_key_is_an_error() {
    let text = testing::full("yard.db").replacen("base_branch = \"main\"\n", "", 1);
    let error = Config::parse(&text, Path::new("")).unwrap_err();
    assert!(
        error.to_string().contains("missing field `base_branch`"),
        "{error}"
    );
}

/// Until GitHub is connected yardd serves no repo, and needs no `[github]`
/// (setup.md, section 8).
#[test]
fn github_may_be_left_out_only_while_no_repo_is_served() {
    let text = testing::full("yard.db");
    let config = Config::parse(&testing::unconnected(&text), Path::new("etc")).unwrap();
    assert!(config.github.is_none());
    assert!(config.repos.is_empty());

    let start = text.find("[github]").unwrap();
    let end = text.find("[jobs]").unwrap();
    let with_a_repo = format!("{}{}", &text[..start], &text[end..]);
    let error = Config::parse(&with_a_repo, Path::new("etc")).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("[github] is missing"), "{error}");
    assert!(error.contains("[repos.\"example/widgets\"]"), "{error}");
}

/// The example is the box's: its host has a worker token and yardd a
/// worker listener, so no job runs as yardd's user (D-62-1 4).
#[test]
fn the_example_gives_the_box_host_a_worker_token() {
    let config = Config::load(Path::new("yard.example.toml")).unwrap();
    assert!(config.remote(&config.service.host));
    assert!(config.service.worker_listen.is_some());
}

/// What `yard-setup base` writes loads as it is: no GitHub, no repo, jobs in
/// a worker, and no role that starts anything (setup.md, section 1).
#[test]
fn the_setup_programs_config_files_load() {
    let etc = crate::testing::TempDir::new("config", "setup-etc");
    for file in [
        "setup/yard.toml",
        "starter/authority.md",
        "starter/auto-mode.json",
    ] {
        let name = Path::new(file).file_name().unwrap();
        std::fs::copy(Path::new("deploy").join(file), etc.join(name)).unwrap();
    }
    std::fs::create_dir(etc.join("roles.d")).unwrap();
    for (source, target) in [
        ("deploy/setup/chief.toml", "roles.d/chief.toml"),
        ("deploy/starter/chief.md", "roles.d/chief.md"),
    ] {
        std::fs::copy(source, etc.join(target)).unwrap();
    }
    let config = Config::load(&etc.join("yard.toml")).unwrap();
    assert_eq!(config.role_names(), ["chief"]);
    assert_eq!(config.chief(), Some("chief"));
    assert!(config.github.is_none());
    assert!(config.repos.is_empty());
    assert!(config.remote(&config.service.host));
    assert!(config.activating_roles().is_empty());
    let path = Path::new("deploy/setup/worker.toml");
    let worker = crate::worker::WorkerConfig::load(path).unwrap();
    assert_eq!(worker.host, config.service.host);
    let listen = config.service.worker_listen.unwrap().to_string();
    assert_eq!(worker.yardd, listen);
    let path = Path::new("deploy/setup/review-worker.toml");
    let review = crate::worker::WorkerConfig::load(path).unwrap();
    assert!(review.review);
    assert_eq!(review.host, "worker:review");
    assert_eq!(review.yardd, listen);
    assert_eq!(review.socket, Some(config.service.socket));
}

#[test]
fn load_makes_every_path_absolute_against_the_files_dir() {
    // Tests run in the crate dir, so this path is relative.
    let config = Config::load(Path::new("yard.example.toml")).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let jobs = &config.jobs;
    let github = config.github.as_ref().unwrap();
    for (path, relative) in [
        (&config.database, "yard.db"),
        (&config.clones, "clones"),
        (&config.worktrees, "worktrees"),
        (github.agents.key_path.as_ref().unwrap(), "keys/agents.pem"),
        (
            github.posting().key_path.as_ref().unwrap(),
            "keys/reviewer.pem",
        ),
        (&jobs.state, "jobs"),
        (&jobs.briefs, "briefs"),
        (&jobs.check_tmp, "tmp"),
        (&config.service.socket, "yardd.sock"),
        (&config.service.backup_dir, "backups"),
    ] {
        assert!(path.is_absolute(), "{}", path.display());
        assert_eq!(*path, dir.join(relative));
    }
}

/// repos.md, "A repo's own briefs": a repo's `briefs` resolves beside
/// the config as `[jobs] briefs` does, and only that repo's jobs read it.
#[test]
fn a_repos_briefs_resolves_as_jobs_briefs_does_for_that_repo_only() {
    let dir = crate::testing::TempDir::new("config", "repo-briefs");
    let text = testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nbriefs = \"widgets-briefs\"\n",
        1,
    );
    let path = dir.join("yard.toml");
    std::fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    let own = config.briefs_for("example/widgets");
    assert_eq!(own.shared, config.jobs.briefs);
    assert_eq!(own.own, Some(dir.join("widgets-briefs")));
    assert_eq!(config.briefs_for("other/repo").own, None);
}

/// descriptions.md section 7: `[jobs] templates` and a repo's own
/// `ticket_template` and `pr_template` load, the repo's winning per
/// file; a missing file, an unknown placeholder or a `pr.md` without
/// `{link}` fails the load, naming the file.
#[test]
fn the_templates_load_and_a_bad_one_fails_naming_its_file() {
    let dir = crate::testing::TempDir::new("config", "templates");
    let with = |jobs: &str, repo: &str| {
        let text = testing::full("yard.db")
            .replacen("[jobs]\n", &format!("[jobs]\n{jobs}"), 1)
            .replacen(
                "[repos.\"example/widgets\"]\n",
                &format!("[repos.\"example/widgets\"]\n{repo}"),
                1,
            );
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        Config::load(&path)
    };
    // None named and no `templates/` beside the config: the shipped ones.
    let config = with("", "").unwrap();
    assert_eq!(config.templates, crate::templates::Templates::default());

    std::fs::create_dir_all(dir.join("t")).unwrap();
    std::fs::write(dir.join("t/ticket.md"), "## Why\n").unwrap();
    std::fs::write(dir.join("t/pr.md"), "{link}\n\n{changed}\n").unwrap();
    std::fs::write(dir.join("own.md"), "{link}\n\n{problem}\n").unwrap();
    let config = with("templates = \"t\"\n", "pr_template = \"own.md\"\n").unwrap();
    let templates = &config.templates;
    assert_eq!(templates.ticket(Some("example/widgets")), "## Why\n");
    assert_eq!(
        *templates.pr("example/widgets"),
        crate::templates::PrTemplate::parse("{link}\n\n{problem}\n").unwrap()
    );
    assert_eq!(*templates.pr("other/repo"), templates.pr);

    let error = with("templates = \"none\"\n", "").unwrap_err().to_string();
    assert!(error.contains("none/ticket.md"), "{error}");
    let error = with("templates = \"t\"\n", "ticket_template = \"gone.md\"\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("gone.md"), "{error}");
    std::fs::write(dir.join("own.md"), "{link}\n\n{summary}\n").unwrap();
    let error = with("templates = \"t\"\n", "pr_template = \"own.md\"\n")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("own.md") && error.contains("unknown placeholder {summary}"),
        "{error}"
    );
    std::fs::write(dir.join("t/pr.md"), "## Problem\n\n{problem}\n").unwrap();
    let error = with("templates = \"t\"\n", "").unwrap_err().to_string();
    assert!(
        error.contains("t/pr.md") && error.contains("no {link}"),
        "{error}"
    );
}

#[test]
fn load_names_the_file_it_could_not_read() {
    let error = Config::load(Path::new("no-such-dir/yard.toml")).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("config no-such-dir/yard.toml: ")
    );
}

const DISPLAY_BODY: &str = "[models]\ndiagnose = { model = \"a\", family = \"family-a\" }\n\
                    build = { model = \"a\", family = \"family-a\" }\n\
                    review = { model = \"b\", family = \"family-b\", display = \"Model B\" }\n\
                    behaviour = { model = \"b\", family = \"family-b\" }\n\
                    questions = { model = \"a\", family = \"family-a\" }\n\
                    fix = { model = \"a\", family = \"family-a\" }\n\
                    verify = { model = \"b\", family = \"family-b\" }\n";

#[test]
fn a_job_reads_its_display_from_its_own_step_only() {
    let config = Config::parse(&with_models(DISPLAY_BODY), Path::new("/")).unwrap();
    let models = &config.models;
    // Review names it; behaviour and verify list the same model without.
    assert_eq!(
        models.display(JobKind::Review, Tier::Normal, "b"),
        Some("Model B")
    );
    assert_eq!(models.display(JobKind::Behaviour, Tier::Normal, "b"), None);
    assert_eq!(models.display(JobKind::Verify, Tier::Normal, "b"), None);
    assert_eq!(models.display(JobKind::Review, Tier::Normal, "c"), None);
}

#[test]
fn a_job_reads_its_display_from_the_tier_it_ran_under() {
    let body = DISPLAY_BODY.replace(
        "review = { model = \"b\", family = \"family-b\", display = \"Model B\" }",
        "review = { small = { model = \"b\", family = \"family-b\" },\n\
             normal = { model = \"b\", family = \"family-b\" },\n\
             deep = { model = \"b\", family = \"family-b\", display = \"Deep B\" } }",
    );
    let config = Config::parse(&with_models(&body), Path::new("/")).unwrap();
    let models = &config.models;
    assert_eq!(
        models.display(JobKind::Review, Tier::Deep, "b"),
        Some("Deep B")
    );
    // The deep entry's display does not mask the normal entry's none.
    assert_eq!(models.display(JobKind::Review, Tier::Normal, "b"), None);
    assert_eq!(models.display(JobKind::Review, Tier::Small, "b"), None);
}

#[test]
fn a_display_matches_the_recorded_identity_with_its_effort() {
    let body = DISPLAY_BODY.replace(
        "review = { model = \"b\", family",
        "review = { model = \"b\", effort = \"high\", family",
    );
    let config = Config::parse(&with_models(&body), Path::new("/")).unwrap();
    assert_eq!(
        config
            .models
            .display(JobKind::Review, Tier::Normal, "b:high"),
        Some("Model B")
    );
    assert_eq!(
        config.models.display(JobKind::Review, Tier::Normal, "b"),
        None
    );
}

/// D-1064-2 (D-1064-1: live routing is unchanged): with the routing part
/// of the live config as a fixture (each role's `parks` list, the repos'
/// `role`), every park reason routes, for both repos, to the role the
/// per-reason defaults of before t-1064 sent it to.
#[test]
fn every_park_reason_routes_where_it_did_before_the_repos_role() {
    let fixture = include_str!("../../../tests/fixtures/park_routing/live.toml");
    let text = format!("{}\n{fixture}", testing::full("yard.db"));
    let config = crate::config::testing::parse(&text, Path::new("")).unwrap();
    assert_eq!(config.repo_role("aakshintala/yard"), Some("coordinator"));
    assert_eq!(config.repo_role("aakshintala/fiber"), Some("flywheel"));
    let routing = config.park_routing();
    // The old defaults, from `ParkRouting::taker_in` on main before t-1064
    // (a spec_gap with no role filer went to the triage role, surveyor).
    let before = |reason: &str| -> String {
        match reason {
            "host_fit" => routing.alerts.host.first().to_string(),
            "workflow_edit" => routing.workflows.first().cloned().unwrap_or("owner".into()),
            "questions" | "spec_gap" | "surveyor" | "no_ci_job" | "cause_not_found"
            | "pr_closed" | "nothing_built" | "too_big" => "surveyor".to_string(),
            "ci_missing" | "environment" | "denied" | "pass_failed" | "host_lost"
            | "ready_failed" | "evicted" => "switchyard".to_string(),
            "merge_workflow" => "coordinator".to_string(),
            _ => "flywheel".to_string(),
        }
    };
    let mut reasons: Vec<String> = crate::conductor::ParkReason::ALL
        .iter()
        .map(|reason| {
            serde_json::to_value(reason)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    reasons.push("spend.stopped".to_string());
    assert_eq!(reasons.len(), 34, "{reasons:?}");
    for repo in ["aakshintala/yard", "aakshintala/fiber"] {
        for reason in &reasons {
            // `plan_review` is new in t-1260, so no old default exists: no
            // role's `parks` list names it, and it goes to the repo's role.
            let expected = if reason == "plan_review" {
                config.repo_role(repo).unwrap().to_string()
            } else {
                before(reason)
            };
            assert_eq!(
                routing.taker_in(reason, None, Some(repo)),
                expected,
                "{reason} on {repo}"
            );
        }
    }
}

/// The live-routing fixture appended to the example config, with `extra`
/// after it.
fn routed(extra: &str) -> Config {
    let fixture = include_str!("../../../tests/fixtures/park_routing/live.toml");
    let text = format!("{}\n{fixture}\n{extra}", testing::full("yard.db"));
    crate::config::testing::parse(&text, Path::new("")).unwrap()
}

/// D-1064-3: `yard config check` reports no difference for a park whose route
/// turns on nothing but its reason, and, by filer and question kind, only a
/// `spec_gap` filed by a role that does not own the repo, which goes to the
/// `parks` list's role or the repo's, as review-rounds.md section 1d has it.
#[test]
fn config_check_names_each_route_that_moved() {
    let fixture = include_str!("../../../tests/fixtures/park_routing/live.toml");
    let config = routed("");
    let found = super::super::route_check::differences(&config);
    let moved: Vec<_> = found
        .iter()
        .map(|each| {
            (
                each.repo.as_str(),
                each.reason.as_str(),
                each.case.as_deref().unwrap_or(""),
            )
        })
        .collect();
    assert!(
        found
            .iter()
            .all(|each| each.reason == "spec_gap" && each.case.is_some()),
        "{moved:?}"
    );
    for repo in ["aakshintala/yard", "aakshintala/fiber"] {
        let owner = config.repo_role(repo).unwrap();
        for filer in config.role_names() {
            let named = found
                .iter()
                .find(|each| each.repo == repo && each.case == Some(format!("filed by {filer}")));
            // The filer that owns the repo, or the role the parks list sends
            // a spec_gap to anyway (surveyor), takes it as before.
            assert_eq!(
                named.is_some(),
                filer != owner && filer != "surveyor",
                "{repo} filed by {filer}: {moved:?}"
            );
            if let Some(each) = named {
                assert_eq!(
                    (each.before.as_str(), each.now.as_str()),
                    (filer, "surveyor")
                );
            }
        }
    }
    let (text, _) = super::super::route_check::report(&config);
    assert!(text.contains(" routes changed:"), "{text}");
    assert!(
        text.contains(
            "aakshintala/yard spec_gap (filed by switchyard): before switchyard, now surveyor"
        ),
        "{text}"
    );
    // The coordinator's list no longer holds `merge_workflow`: fiber's goes
    // to its role, flywheel, and yard's still to its role, coordinator.
    let moved = fixture.replace("parks = [\"merge_workflow\"]", "parks = []");
    let text = format!("{}\n{moved}", testing::full("yard.db"));
    let config = crate::config::testing::parse(&text, Path::new("")).unwrap();
    let found = super::super::route_check::differences(&config);
    assert!(
        found.iter().any(|each| each.reason == "merge_workflow"
            && each.repo == "aakshintala/fiber"
            && each.before == "coordinator"
            && each.now == "flywheel"),
        "{found:?}"
    );
}

/// Finding 5072: before t-1064 a `spec_gap` of no role filer went to the
/// repo's import triage role whatever a `parks` list held; the check reads
/// that route, so a repo that triaged to coordinator and now reaches
/// surveyor through the list is reported.
#[test]
fn config_check_reads_the_repos_old_import_triage_for_a_spec_gap() {
    let before = super::super::route_check::differences(&routed(""));
    assert!(
        !before
            .iter()
            .any(|each| each.reason == "spec_gap" && each.case.is_none()),
        "{before:?}"
    );
    let config = routed("[repos.\"aakshintala/yard\".import]\ntriage = \"coordinator\"\n");
    let found = super::super::route_check::differences(&config);
    assert!(
        found.iter().any(|each| each.reason == "spec_gap"
            && each.repo == "aakshintala/yard"
            && each.case.is_none()
            && each.before == "coordinator"
            && each.now == "surveyor"),
        "{found:?}"
    );
    // The other repo, whose triage is still the console's, is unchanged.
    assert!(
        !found.iter().any(|each| each.reason == "spec_gap"
            && each.repo == "aakshintala/fiber"
            && each.case.is_none()),
        "{found:?}"
    );
}

/// Finding 5076: the old route of `too_big` and of an unclaimed `spec_gap`
/// was the repo's import triage, so a repo whose triage and role are both
/// switchyard, with no `parks` list holding either reason, did not move.
#[test]
fn config_check_reports_no_move_where_the_import_triage_is_the_new_role() {
    // Take both reasons off every list, and the repo's role to switchyard.
    let text = include_str!("../../../tests/fixtures/park_routing/live.toml")
        .replace("\"spec_gap\", ", "")
        .replace(", \"too_big\"", "")
        .replace(
            "role = \"coordinator\"",
            "role = \"switchyard\"\n[repos.\"aakshintala/yard\".import]\ntriage = \"switchyard\"",
        );
    let config = crate::config::testing::parse(
        &format!("{}\n{text}", testing::full("yard.db")),
        Path::new(""),
    )
    .unwrap();
    assert_eq!(config.repo_role("aakshintala/yard"), Some("switchyard"));
    let found = super::super::route_check::differences(&config);
    assert!(
        !found.iter().any(|each| each.repo == "aakshintala/yard"
            && matches!(each.reason.as_str(), "too_big" | "spec_gap")
            && each.case.is_none()),
        "{found:?}"
    );
    // A move away from a non-surveyor triage role is reported: the repo
    // triaged to flywheel and its role is now switchyard.
    let config = crate::config::testing::parse(
        &format!(
            "{}\n{}",
            testing::full("yard.db"),
            text.replace("triage = \"switchyard\"", "triage = \"flywheel\"")
        ),
        Path::new(""),
    )
    .unwrap();
    let found = super::super::route_check::differences(&config);
    assert!(
        found.iter().any(|each| each.repo == "aakshintala/yard"
            && each.reason == "too_big"
            && each.before == "flywheel"
            && each.now == "switchyard"),
        "{found:?}"
    );
}

/// Finding 5075: a `question`'s route turns on its kind, and a `spec_gap`'s
/// on its filer; the check compares each.
#[test]
fn config_check_compares_a_questions_kind_and_a_spec_gaps_filer() {
    // The flywheel's list no longer holds `question`, and `[questions]`
    // sends design to surveyor: a design question stays with surveyor, a
    // process question was flywheel's own and is now yard's role,
    // coordinator.
    let fixture = include_str!("../../../tests/fixtures/park_routing/live.toml")
        .replace("\"imported\", \"question\", ", "\"imported\", ");
    let text = format!(
        "{}\n{fixture}\n[questions]\ndesign = \"surveyor\"\n",
        testing::full("yard.db")
    );
    let config = crate::config::testing::parse(&text, Path::new("")).unwrap();
    let found = super::super::route_check::differences(&config);
    let of = |repo: &str, case: &str| {
        found.iter().find(|each| {
            each.repo == repo && each.reason == "question" && each.case.as_deref() == Some(case)
        })
    };
    assert!(
        of("aakshintala/yard", "a design question").is_none(),
        "{found:?}"
    );
    let process = of("aakshintala/yard", "a process question").expect("moves");
    assert_eq!(
        (process.before.as_str(), process.now.as_str()),
        ("flywheel", "coordinator")
    );
    assert!(
        of("aakshintala/fiber", "a process question").is_none(),
        "{found:?}"
    );
    // A spec_gap filed by switchyard went to switchyard; now yard's goes
    // to the list's role.
    let filed = found.iter().find(|each| {
        each.repo == "aakshintala/yard"
            && each.reason == "spec_gap"
            && each.case.as_deref() == Some("filed by switchyard")
    });
    assert_eq!(
        filed.map(|each| each.now.as_str()),
        Some("surveyor"),
        "{found:?}"
    );
}

/// Opens a red main and a red release run for each repo of `config`, runs
/// the dispatcher's alert step, and gives every alert written as its
/// addressee and condition, sorted, with the store.
fn red_repo_alerts(config: &Config) -> (Vec<(String, String)>, crate::store::Store) {
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1_000),
    ));
    let store = crate::store::Store::in_memory(clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    let mut names = Vec::new();
    for repo in config.repos.keys() {
        for kind in ["main", "release"] {
            let name = format!("{kind}:{repo}");
            // The detail is in the alert's text, so it tells which
            // condition each post is about.
            let detail = format!("Failed: <{name}>.");
            store.condition_open(&name, Some(&detail)).unwrap();
            names.push(name);
        }
    }
    clock.advance(std::time::Duration::from_secs(31 * 60));
    assert_eq!(store.alert_due_conditions(30).unwrap(), names.len());
    let mut sent: Vec<(String, String)> = store
        .posts_since(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|post| {
            let text = format!("{}\n{}", post.body, post.detail.unwrap_or_default());
            let about = names
                .iter()
                .find(|name| text.contains(&format!("<{name}>")))
                .unwrap_or_else(|| panic!("a post about no condition: {text}"));
            (post.addressee, about.clone())
        })
        .collect();
    sent.sort();
    (sent, store)
}

/// t-1597: with `[alerts] main` and `release` unset, a repo's red main and
/// red release run are posted to that repo's role once, and to no other
/// (console-api.md, Alerts a role acts on).
#[test]
fn unset_main_and_release_alerts_go_to_each_repos_role() {
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n",
        testing::full("yard.db")
    );
    let mut config = crate::config::testing::parse(&text, Path::new("")).unwrap();
    let mut other = config.repos["example/widgets"].clone();
    other.role = Some("design".to_string());
    config.repos.insert("example/gadgets".to_string(), other);
    config.repos.get_mut("example/widgets").unwrap().role = Some("ops".to_string());
    let (sent, _) = red_repo_alerts(&config);
    let expected = [
        ("design", "main:example/gadgets"),
        ("design", "release:example/gadgets"),
        ("ops", "main:example/widgets"),
        ("ops", "release:example/widgets"),
    ];
    assert_eq!(sent, expected.map(|(to, name)| (to.into(), name.into())));
}

/// t-1597: a set `main`, `release` or `check_outside_main` wins over the
/// repo's role, its first role taking the alert and the rest a copy.
#[test]
fn a_set_repo_alert_key_wins_over_the_repos_role() {
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n\n[alerts]\n\
         main = [\"ops\", \"design\"]\nrelease = \"design\"\ncheck_outside_main = \"ops\"\n",
        testing::full("yard.db")
    );
    let routing = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .park_routing();
    let of = |name: &str| routing.alerts.condition(name, |_| "surveyor".to_string());
    let main = of("main:example/widgets").unwrap();
    assert_eq!(main.names(), ["ops", "design"]);
    assert_eq!(of("release:example/widgets").unwrap().names(), ["design"]);
    let outside = routing.alerts.outside_main(|| "surveyor".to_string());
    assert_eq!(outside.names(), ["ops"]);
}

/// t-1721: a failed listed workflow is the repo's role's, unless
/// `[alerts] workflow_failed` names others.
#[test]
fn a_failed_listed_workflow_goes_to_the_repos_role_unless_its_key_is_set() {
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.design]\n",
        testing::only("yard.db", "ops")
    );
    let to = |text: &str| {
        let routing = Config::parse(text, Path::new("")).unwrap().park_routing();
        let name = "workflow:example/widgets:nightly.yml:7.1";
        let roles = routing.alerts.condition(name, |_| "surveyor".to_string());
        roles.unwrap().names().to_vec()
    };
    assert_eq!(to(&text), ["surveyor"]);
    let set = format!("{text}\n[alerts]\nworkflow_failed = [\"ops\", \"design\"]\n");
    assert_eq!(to(&set), ["ops", "design"]);
}

/// t-1597: a config with no `[roles.flywheel]` table and the three repo
/// alert keys unset loads, and none of the three alerts goes to flywheel.
#[test]
fn unset_repo_alert_keys_need_no_flywheel_role() {
    let text = testing::only("yard.db", "ops") + "\n[roles.ops]\n";
    let config = Config::parse(&text, Path::new("")).unwrap();
    assert!(!config.roles.as_ref().unwrap().contains_key("flywheel"));
    assert_eq!(config.role_names(), ["ops"]);
    let (sent, store) = red_repo_alerts(&config);
    let expected = [
        ("ops", "main:example/widgets"),
        ("ops", "release:example/widgets"),
    ];
    assert_eq!(sent, expected.map(|(to, name)| (to.into(), name.into())));
    let outside = store.outside_main_roles("example/widgets");
    assert_eq!(outside.names(), ["ops"]);
}

/// identities.md section 5, "Config": what counts as one App, as two, and
/// what is refused.
#[test]
fn one_app_or_two_load_and_a_mix_is_refused() {
    let two = testing::full("yard.db");
    let reviewer = "[github.reviewer]\napp_id = 2\nkey_path = \"keys/reviewer.pem\"\n";
    let same = reviewer.replace("= 2", "= 1");
    let same_key = same.replace("reviewer.pem", "agents.pem");
    let parse = |edit: &str| {
        assert!(two.contains(reviewer));
        Config::parse(&two.replacen(reviewer, edit, 1), Path::new("etc"))
    };
    for (text, one, apps) in [
        (reviewer, false, vec![("agents", 1), ("reviewer", 2)]),
        ("", true, vec![("agents", 1)]),
        (&same_key, true, vec![("agents", 1)]),
    ] {
        let config = parse(text).unwrap();
        let github = config.github.as_ref().unwrap();
        assert_eq!(github.one_app(), one, "{text}");
        let named: Vec<_> = (github.apps().iter())
            .map(|(name, app)| (*name, app.app_id))
            .collect();
        assert_eq!(named, apps, "{text}");
        assert!(github.earlier_logins.is_empty());
    }
    // One App has one key: two are a half-made move.
    let error = parse(&same).unwrap_err().to_string();
    assert!(error.contains("one app_id and different keys"), "{error}");
    // The App agents act through is the one that may not be left out.
    let start = two.find("[github.agents]").unwrap();
    let end = two.find("[github.reviewer]").unwrap();
    let alone = format!("{}{}", &two[..start], &two[end..]);
    let error = Config::parse(&alone, Path::new("etc"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing field `agents`"), "{error}");
}
