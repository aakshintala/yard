use crate::StoreConfig;
use std::collections::BTreeSet;

mod approval;

use super::*;
use crate::conductor::{ConductorError, Outcome, Report};
use crate::dispatcher::Dispatcher;
use crate::ports::github::BaseCi;
use crate::service::Shared;
use crate::service::actor;
use crate::service::reload::tests::{live, server, write};
use crate::service::server::{Request, Response, Server};
use crate::store::{NewToken, Store};
use crate::testing::TempDir;

/// The keys a role sets alone.
const ALONE: [&str; 16] = [
    "open_pr_limit",
    "pr_title",
    "commit_message",
    "overlap_wait_minutes",
    "failure_group_hours",
    "ci_start_minutes",
    "fix_cancel_after_secs",
    "share_milestones",
    "share_percent",
    "pull_requests.labels",
    "split_lines",
    "merge_method",
    "close_issue",
    "file_flake_tickets",
    "merge_skip_repeat",
    "alert_workflows",
];

/// The keys requiring a ratified decision.
const DECISION: [&str; 2] = ["pull_requests.draft", "pull_requests.draft_checks"];

/// Every other key: the chief's to change in the file. The repo's rules are
/// [`RULES`].
const REFUSED: &str = "
    access_only base_branch role on format check_timeout_secs base_timeout_secs check_env
    failed_test_pattern passed_test_pattern fix_first_pattern local_fix_first_pattern
    migrations migrations.dir migrations.version
    generated generated.paths generated.regenerate
    running_test_pattern test_report main_checks
    environment_hints environment_hints.pattern environment_hints.hint
    docs docs.always docs.by_label docs.by_path docs.by_step docs.rule
    merge_full_review_lines merge_uncounted merge_always_full labels ci_labels
    only_label team_logins sighting_logins
    quiet_close quiet_close.base_runs quiet_close.days
    milestones
    import import.blocked_marker import.blockers import.default_kind
    import.diagnose_first import.fixes_main_labels import.kind
    import.low_labels import.plan_pattern import.ruling_pattern
    import.scheduler import.skip_labels import.state import.triage
    import.unmapped_blocker import.blockers.pattern import.blockers.then
    import.diagnose_first.title_prefix
    export export.state
    release_hold release_hold.events release_hold.jobs release_hold.workflow
    report report.owner report.title
    red_main_holds_merges flake gate_jobs ci_verdict
    ci_test_jobs ci_test_jobs.artifact ci_test_jobs.job ci_test_jobs.parts
    rerun_failed_checks pull_requests
    second_review second_review.check_paths second_review.paths
    second_review.role
    ci_covers_check_on skip_check_after_ci_failed fix_before_full_check
    lanes host_for_label mac_checks linux_checks builds build_mem_gb build_free_gb
    test_mem_gb test_free_gb receipt_days pipeline ticket_template pr_template
    briefs job_build_dir cache_max_gb park_clean park_clean_after
    fix_cancel_max_fraction alert_workflows.workflow alert_workflows.events
    alert_workflows.jobs
";

/// The keys the table at `path` takes, as its refusal of an unknown one
/// names them: none when it is not a table with fixed keys. A level of the
/// path whose bit is set in `lists` is a list of tables.
fn keys_of(path: &[String], lists: u32) -> Vec<String> {
    let mut text = "zzz_probe = 1".to_string();
    for (depth, name) in path.iter().enumerate().rev() {
        text = match lists & (1 << depth) {
            0 => format!("{name} = {{ {text} }}"),
            _ => format!("{name} = [{{ {text} }}]"),
        };
    }
    let Err(error) = toml::from_str::<crate::config::Repo>(&text) else {
        return Vec::new();
    };
    let error = error.to_string();
    let Some((_, expected)) = error.split_once("unknown field `zzz_probe`, expected ") else {
        return Vec::new();
    };
    let expected = expected.lines().next().unwrap_or_default();
    expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// Every key and nested key of a repo's table, dotted.
fn every_key(path: &[String], found: &mut BTreeSet<String>) {
    let keys = (0..1 << path.len())
        .map(|lists| keys_of(path, lists))
        .find(|keys| !keys.is_empty());
    for key in keys.unwrap_or_default() {
        let mut path = path.to_vec();
        path.push(key);
        found.insert(path.join("."));
        every_key(&path, found);
    }
}

#[test]
fn every_repo_config_key_is_in_exactly_one_group() {
    let mut found = BTreeSet::new();
    every_key(&[], &mut found);
    assert!(found.contains("host_checks"), "{found:?}");
    assert!(found.contains("docs.by_path"), "{found:?}");
    let refused: Vec<&str> = REFUSED.split_whitespace().collect();
    let wrong: Vec<&String> = found
        .iter()
        .filter(|key| {
            let top = key.split('.').next().unwrap();
            let groups = [
                ALONE.contains(&key.as_str()),
                DECISION.contains(&key.as_str()),
                key.as_str() == "deep_paths",
                RULES.contains(&top),
                refused.contains(&key.as_str()),
            ];
            groups.iter().filter(|in_it| **in_it).count() != 1
        })
        .collect();
    assert_eq!(
        wrong,
        Vec::<&String>::new(),
        "give each repos.<name>.* key one group, here and in settings.md"
    );
    let listed: BTreeSet<&str> = crate::settings::REPO_KEYS
        .iter()
        .map(|(key, _)| *key)
        .collect();
    assert_eq!(
        listed,
        ALONE
            .into_iter()
            .chain(DECISION)
            .chain(["deep_paths"])
            .collect()
    );
}

#[test]
fn a_subject_template_holds_no_ci_skip_marker() {
    let check = |text: &str| template("k", &toml::Value::String(text.to_string()));
    assert_eq!(check("{title} (#{issue})"), Ok(()));
    for text in [
        "{title} [skip ci]",
        "[CI Skip] {title}",
        "{title} [no ci]",
        "{title} [skip   actions]",
        "{title} [actions\nskip]",
        "{title}\nskip-checks: true",
        "Skip-Checks:  TRUE",
    ] {
        let error = check(text).unwrap_err();
        assert!(error.ends_with("it skips CI"), "{text:?}: {error}");
    }
    assert!(template("k", &toml::Value::Integer(1)).is_err());
}

const WIDGETS: &str = "repos.example/widgets";
const GADGETS: &str = "repos.example/gadgets";

/// `yardd` over a config where `flywheel` owns `example/widgets`,
/// `switchyard` owns `example/gadgets` and `surveyor` is the chief.
struct World {
    _dir: TempDir,
    path: std::path::PathBuf,
    server: Server,
    store: Store,
}

impl World {
    fn new(name: &str, enforce: &str) -> World {
        let dir = TempDir::new("settings-repo", name);
        let path = write(&dir, |text| {
            let text = text
                .replacen("enforce = \"off\"", &format!("enforce = {enforce:?}"), 1)
                .replacen("[roles.surveyor]\n", "[roles.surveyor]\nchief = true\n", 1);
            // `enforce = "on"` takes no host without a worker token. A
            // host with one takes no work until its worker connects, so
            // the other modes leave it without.
            let text = match enforce {
                "on" => text
                    .replacen(
                        "[service]\n",
                        "[service]\nworker_listen = \"127.0.0.1:0\"\n",
                        1,
                    )
                    .replacen(
                        "[hosts.lane-host]\n",
                        "[hosts.lane-host]\nworker_token = \"yardd-worker.token\"\n",
                        1,
                    ),
                _ => text,
            };
            format!(
                "{text}\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\n\
                 role = \"switchyard\"\ncheck = \"cargo test\"\n"
            )
        });
        let live = live(&path);
        let store = Store::open_configured(
            &live.get(),
            std::sync::Arc::new(crate::ports::clock::SystemClock),
        )
        .unwrap();
        for role in ["surveyor", "flywheel", "switchyard"] {
            let token = NewToken {
                identity: format!("role:{role}"),
                hash: actor::hash(role),
                scope: serde_json::json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            };
            store.issue_token(&token, "admin").unwrap();
        }
        World {
            _dir: dir,
            path,
            server: server(&live),
            store,
        }
    }

    /// `yard <args>` with `role`'s token, or as admin.
    fn run(&self, role: Option<&str>, args: &[&str]) -> Result<String, String> {
        let command = crate::cli::Cli::try_parse_from(["yard"].iter().chain(args))
            .unwrap()
            .command;
        let request = Request {
            command,
            stdin: String::new(),
            token: role.map(str::to_string),
        };
        let own = actor::own_uid();
        let peer = if role.is_some() { own + 1 } else { own };
        match self.server.answer_from(&request, peer) {
            Response::Ok(output) => Ok(output.text),
            Response::Error(error) => Err(error.to_string()),
        }
    }

    fn set(&self, role: &str, key: &str, value: &str) -> Result<String, String> {
        self.run(Some(role), &["set", key, value, "--why", "tuning"])
    }

    fn clear(&self, role: &str, key: &str) -> Result<String, String> {
        self.run(Some(role), &["set", key, "--clear", "--why", "undo"])
    }

    fn widgets(&self) -> crate::config::Repo {
        let file = self.server.config.get();
        crate::settings::in_force(&file, &self.store).unwrap().repos["example/widgets"].clone()
    }

    fn rows(&self) -> usize {
        self.store.settings().unwrap().len()
    }
}

#[test]
fn a_role_sets_and_clears_its_own_repos_keys_and_the_next_use_reads_them() {
    let world = World::new("own", "on");
    let file = std::fs::read(&world.path).unwrap();
    let before = world.widgets();
    for (field, value) in [
        ("pr_title", "\"{title} (t-{id})\""),
        ("commit_message", "\"{title}\""),
        ("overlap_wait_minutes", "7"),
        ("failure_group_hours", "3"),
        ("share_milestones", "[\"beta\"]"),
        ("open_pr_limit", "2"),
        ("share_percent", "40"),
    ] {
        let key = format!("{WIDGETS}.{field}");
        world.set("flywheel", &key, value).unwrap();
    }
    let after = world.widgets();
    assert!(after.pr_title.is_some() && after.commit_message.is_some());
    assert_eq!(after.overlap_wait_minutes, 7);
    assert_eq!(after.failure_group_hours, 3);
    assert_eq!(after.share_milestones, ["beta"]);
    assert_eq!(after.open_pr_limit, Some(2));
    assert_eq!(after.share_percent, 40);
    for field in [
        "pr_title",
        "commit_message",
        "overlap_wait_minutes",
        "failure_group_hours",
        "share_milestones",
        "open_pr_limit",
        "share_percent",
    ] {
        world
            .clear("flywheel", &format!("{WIDGETS}.{field}"))
            .unwrap();
    }
    assert_eq!(world.widgets(), before);
    assert_eq!(std::fs::read(&world.path).unwrap(), file);
}

#[test]
fn another_repos_role_and_the_chiefs_are_refused_and_nothing_is_written() {
    for enforce in ["off", "warn", "on"] {
        let world = World::new(&format!("other-{enforce}"), enforce);
        for role in ["switchyard", "surveyor"] {
            for (field, value) in [("share_milestones", "[\"beta\"]"), ("share_percent", "40")] {
                let key = format!("{WIDGETS}.{field}");
                let refused = [
                    world.set(role, &key, value),
                    world.clear(role, &key),
                    world.run(Some(role), &["set", &key, value, "--dry-run"]),
                ];
                for answer in refused {
                    let error = answer.unwrap_err();
                    assert!(error.contains("does not own example/widgets"), "{error}");
                }
            }
        }
        let error = world
            .set("flywheel", &format!("{GADGETS}.share_percent"), "40")
            .unwrap_err();
        assert!(error.contains("does not own example/gadgets"), "{error}");
        assert_eq!(world.rows(), 0);
    }
}

#[test]
fn rules_other_keys_and_skip_markers_are_refused_to_a_role() {
    let world = World::new("refused", "on");
    for (field, expected) in [
        ("required_checks", "one of the repo's rules"),
        ("review", "repo-policy.md section 3"),
        ("check", "one of the repo's rules"),
        ("milestones", "the chief's to change in the file"),
        ("pull_requests.draft", "--decision is required"),
    ] {
        let error = world
            .set("flywheel", &format!("{WIDGETS}.{field}"), "false")
            .unwrap_err();
        assert!(error.contains(expected), "{field}: {error}");
    }
    for field in ["pr_title", "commit_message"] {
        let key = format!("{WIDGETS}.{field}");
        let value = "\"{title} [skip ci]\"";
        for answer in [
            world.set("flywheel", &key, value),
            world.run(Some("flywheel"), &["set", &key, value, "--dry-run"]),
        ] {
            let error = answer.unwrap_err();
            assert!(error.contains("it skips CI"), "{error}");
        }
    }
    assert_eq!(world.rows(), 0);
}

#[test]
fn a_value_admin_or_the_chief_set_stays_locked_to_the_owning_role() {
    let world = World::new("locked", "on");
    let admins = format!("{WIDGETS}.share_percent");
    world
        .run(None, &["set", &admins, "20", "--why", "admin's"])
        .unwrap();
    let chiefs = format!("{WIDGETS}.overlap_wait_minutes");
    world
        .store
        .set_setting(&chiefs, Some("9"), "surveyor", "chief's", |_| Ok(()))
        .unwrap();
    for key in [&admins, &chiefs] {
        for answer in [
            world.set("flywheel", key, "30"),
            world.clear("flywheel", key),
            world.run(Some("flywheel"), &["set", key, "30", "--dry-run"]),
        ] {
            let error = answer.unwrap_err();
            assert!(error.contains("only the owner or admin"), "{error}");
        }
    }
    assert_eq!(world.widgets().share_percent, 20);
    assert_eq!(world.widgets().overlap_wait_minutes, 9);
}

#[test]
fn a_dry_run_prints_the_parsed_old_and_new_values_and_writes_nothing() {
    let world = World::new("dry", "on");
    let key = format!("{WIDGETS}.share_milestones");
    let typed = "[\n  'alpha',\n  \"beta\",\n]";
    let text = world
        .run(Some("flywheel"), &["set", &key, typed, "--dry-run"])
        .unwrap();
    let name = "repos.\"example/widgets\".share_milestones";
    assert_eq!(text, format!("{name} = []\n{name} = [\"alpha\", \"beta\"]"));
    let new: toml::Table = toml::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(
        new["repos"]["example/widgets"]["share_milestones"],
        toml::Value::from(vec!["alpha", "beta"])
    );

    let title = format!("{WIDGETS}.pr_title");
    let typed = "\"\"\"\n{title} \\\"q\\\" \\u007f\"\"\"";
    let text = world
        .run(Some("flywheel"), &["set", &title, typed, "--dry-run"])
        .unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    let new: toml::Table = toml::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(
        new["repos"]["example/widgets"]["pr_title"].as_str(),
        Some("{title} \"q\" \u{7f}")
    );
    assert_eq!(world.rows(), 0);

    world.set("flywheel", &key, "['alpha']").unwrap();
    let text = world
        .run(Some("flywheel"), &["set", &key, "--clear", "--dry-run"])
        .unwrap();
    assert_eq!(text, format!("{name} = [\"alpha\"]\nclear {name}"));
    assert_eq!(world.rows(), 1);
}

#[test]
fn a_reload_reports_a_file_change_a_set_value_shadows_and_who_set_it() {
    let world = World::new("shadowed", "off");
    let key = format!("{WIDGETS}.ci_start_minutes");
    world.set("flywheel", &key, "9").unwrap();
    let text = std::fs::read_to_string(&world.path).unwrap();
    let text = text.replacen("ci_start_minutes = 15", "ci_start_minutes = 4", 1);
    std::fs::write(&world.path, text).unwrap();
    let text = world.run(None, &["config", "reload"]).unwrap();
    assert!(
        text.contains(
            "repos.example/widgets.ci_start_minutes: the file changed, \
             but the value set by flywheel is still in force"
        ),
        "{text}"
    );
}

#[test]
fn protected_approval_keys_refuse_changes_before_requesting_a_decision() {
    let world = World::new("locked-approval", "on");
    let file_paths = world.widgets().deep_paths;
    let mut added_paths = file_paths.clone();
    added_paths.push("added/**".into());
    let stored_paths = format!("{added_paths:?}");
    let replacement_paths = format!("{file_paths:?}");
    for (field, value, setter, replacement) in [
        (
            "pull_requests.draft_checks",
            "['build']",
            "admin",
            "['test']",
        ),
        ("deep_paths", &stored_paths, "surveyor", &replacement_paths),
    ] {
        let key = format!("{WIDGETS}.{field}");
        world
            .store
            .set_setting(&key, Some(value), setter, "protected", |_| Ok(()))
            .unwrap();
        for result in [
            world.set("flywheel", &key, replacement),
            world.clear("flywheel", &key),
        ] {
            let error = result.unwrap_err();
            assert!(
                error.contains(&format!("was set by {setter} at")),
                "{error}"
            );
            assert!(error.contains("only the owner or admin"), "{error}");
        }
    }
    assert_eq!(world.rows(), 2);
}

#[test]
fn a_reload_reports_nested_repo_values_that_shadow_file_changes() {
    let world = World::new("shadowed-nested", "off");
    let key = format!("{WIDGETS}.pull_requests.labels");
    world.set("flywheel", &key, "['role-label']").unwrap();
    let text = std::fs::read_to_string(&world.path).unwrap();
    let text = text.replacen(
        "[repos.\"example/widgets\"]",
        "[repos.\"example/widgets\"]\npull_requests.labels = ['file-label']",
        1,
    );
    std::fs::write(&world.path, text).unwrap();
    let text = world.run(None, &["config", "reload"]).unwrap();
    assert!(
        text.contains(&format!(
            "{key}: the file changed, but the value set by flywheel is still in force"
        )),
        "{text}"
    );
    assert_eq!(world.widgets().pull_requests.labels, ["role-label"]);
}

/// Passes that change nothing: what a tick launched is all a test reads.
struct IdleLanes;

impl crate::service::Lanes for IdleLanes {
    fn pass(&self, _: crate::types::TicketId, _: &Shared) -> Result<Report, ConductorError> {
        Ok(Report {
            outcome: Outcome::Done,
            alerts: Vec::new(),
        })
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: crate::types::TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption")
    }
}

#[test]
fn the_next_tick_places_by_the_share_a_role_set_or_cleared() {
    let world = World::new("tick", "off");
    let file = std::fs::read(&world.path).unwrap();
    let mut dispatcher = Dispatcher::new(
        world.server.config.clone(),
        std::sync::Arc::new(crate::ports::clock::SystemClock),
        std::sync::Arc::new(IdleLanes),
        std::sync::Arc::new(Shared::new(1)),
    )
    .unwrap();
    // One tick over three new tickets for two lanes, the last in the
    // share's milestone:
    // where each of them stands in the order the tick started them.
    let mut placed = || -> Vec<usize> {
        let ids: Vec<_> = ["one", "one", "beta"]
            .iter()
            .map(|milestone| {
                let id = crate::store::testing::ticket(&world.store, milestone, &[]).id;
                world.store.set_milestone(id, Some(milestone)).unwrap();
                id
            })
            .collect();
        let started = dispatcher.tick().unwrap();
        dispatcher.settle();
        for id in &ids {
            world.store.close_ticket(*id).unwrap();
        }
        started
            .iter()
            .map(|started| ids.iter().position(|id| id == started).unwrap())
            .collect()
    };
    let milestones = format!("{WIDGETS}.share_milestones");
    let percent = format!("{WIDGETS}.share_percent");
    let set = |key: &str, value: &str| {
        world.set("flywheel", key, value).unwrap();
    };
    let clear = |key: &str| {
        world.clear("flywheel", key).unwrap();
    };

    assert_eq!(placed(), [0, 1]);
    set(&milestones, "[\"beta\"]");
    set(&percent, "40");
    // The share's ticket has the second ticket's lane.
    assert_eq!(placed(), [0, 2]);
    clear(&milestones);
    assert_eq!(placed(), [0, 1]);
    set(&milestones, "[\"beta\"]");
    assert_eq!(placed(), [0, 2]);
    clear(&percent);
    assert_eq!(placed(), [0, 1]);
    assert_eq!(std::fs::read(&world.path).unwrap(), file);
}
