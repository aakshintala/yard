//! These reads prevent false running and delivery claims, and hidden host holds.
use crate::store::*;
use crate::store::{Activating, ParkRouting, RoleMapping, Started, Subject};
use rusqlite::params;
use serde_json::{Value, json};

fn setup() -> Store {
    let (mut store, _) = crate::store::testing::store();
    let mut routing = ParkRouting {
        role_host: "lane-host".into(),
        role_hosts: [("flywheel".into(), "lane-host".into())].into(),
        roles: vec!["flywheel".into()],
        set_up: vec!["flywheel".into()],
        starting: vec!["flywheel".into()],
        unknown_filer: "flywheel".into(),
        triage: "flywheel".into(),
        ..Default::default()
    };
    routing.activating.insert(
        "flywheel".into(),
        Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.set_routing(routing).unwrap();
    store
}

fn queued(store: &Store) -> Activation {
    store
        .start_activation("flywheel", Subject::parse("improve").unwrap(), "owner")
        .unwrap()
}

#[test]
fn selected_and_bound_routes_are_not_running_and_history_never_follows_a_default() {
    let store = setup();
    let row = queued(&store);
    let read = store.activation_read(&row).unwrap();
    assert_eq!(read["machines"]["selected_host"], "lane-host");
    assert!(read["machines"]["actual_host"].is_null());
    assert_eq!(read["machines"]["state"], "queued");
    store
        .bind_role_route(
            &row,
            &RoleMapping {
                account: Some("private-account".into()),
                runner: Some("private/socket".into()),
                remote: None,
                granted: true,
            },
            "lane-host",
        )
        .unwrap();
    assert!(store.activation_machines(&row).unwrap()["actual_host"].is_null());
    store
        .mark_running(
            row.id,
            &Started {
                key: row.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    crate::store::testing::connection(&store).execute("UPDATE activations SET state = 'ended', ended_at = 100, end_reason = 'stopped' WHERE id = ?1", [row.id]).unwrap();
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE role_defaults SET host = 'new-host' WHERE role = 'flywheel'",
            [],
        )
        .unwrap();
    let read = store
        .activation_read(&store.activation(row.id).unwrap())
        .unwrap();
    assert_eq!(read["machines"]["selected_host"], "lane-host");
    assert_eq!(read["machines"]["actual_host"], "lane-host");
    assert_eq!(read["machines"]["actual_generation"], 1);
    assert_eq!(read["machines"]["account_label"], "role account");
    assert_eq!(read["machines"]["state"], "ended");
    assert_eq!(
        store.role_machines("flywheel").unwrap()["default_host"],
        "new-host"
    );
    let text = read.to_string();
    assert!(!text.contains("private-account"));
    assert!(!text.contains("private/socket"));
    assert_eq!(
        store.session_machines(&row.job_key()).unwrap()["actual_host"],
        "lane-host"
    );
}

#[test]
fn pending_and_uncertain_delivery_and_host_holds_are_not_success() {
    let store = setup();
    let row = queued(&store);
    crate::store::testing::connection(&store).execute("INSERT INTO sends (job, activation, item, kind, text, state, at) VALUES (?1, ?2, 'P-1', 'post', 'hello', 'pending', 1)", params![row.job_key(), row.id]).unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["delivery_state"], "pending");
    assert_eq!(read["deliveries"][0]["state"], "pending");
    crate::store::testing::connection(&store)
        .execute("UPDATE sends SET sending = 1", [])
        .unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["delivery_state"], "uncertain");
    assert_eq!(read["deliveries"][0]["state"], "uncertain");
    crate::store::testing::connection(&store).execute("INSERT OR REPLACE INTO activation_hosts (host, failures, held) VALUES ('lane-host', 3, 1), ('other-host', 0, 0)", []).unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["state"], "blocked");
    assert!(
        read["blocking_reason"]
            .as_str()
            .unwrap()
            .contains("startup failure hold")
    );
    assert_eq!(
        store.role_host_hold("lane-host").unwrap(),
        json!({"failures":3,"held":true,"remedy":"yard activation resume --host lane-host"})
    );
    assert_eq!(store.role_host_hold("other-host").unwrap()["held"], false);
    store.resume_activations_on("lane-host").unwrap();
    assert_eq!(store.activation_machines(&row).unwrap()["state"], "queued");
}

#[test]
fn queued_remote_work_waits_and_a_stop_never_claims_process_death() {
    let store = setup();
    let row = queued(&store);
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE activation_placements SET host = 'old-host' WHERE activation = ?1",
            [row.id],
        )
        .unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["state"], "waiting for machine");
    assert_eq!(read["delivery_state"], "waiting for machine");
    assert!(read["actual_host"].is_null());
    store
        .hold_activation_cause(
            row.id,
            Some(("tool-signin:claude", "private-account is not signed in")),
        )
        .unwrap();
    let held = store
        .activation_machines(&store.activation(row.id).unwrap())
        .unwrap();
    assert_eq!(held["state"], "blocked");
    assert_eq!(
        held["blocking_reason"],
        "Flywheel can't start on old-host: Claude isn't signed in there"
    );
    assert!(!held.to_string().contains("private-account"));
    store.hold_activation_cause(row.id, None).unwrap();
    crate::store::testing::connection(&store).execute("UPDATE activations SET state = 'running', started_at = 1, stop_requested_at = 2 WHERE id = ?1", [row.id]).unwrap();
    assert_eq!(
        store
            .activation_machines(&store.activation(row.id).unwrap())
            .unwrap()["state"],
        "stop pending"
    );
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE activations SET stop_requested_at = NULL WHERE id = ?1",
            [row.id],
        )
        .unwrap();
    assert_eq!(
        store
            .activation_machines(&store.activation(row.id).unwrap())
            .unwrap()["state"],
        "unknown"
    );
}

#[test]
fn helpers_keep_their_own_host_and_starting_is_not_running() {
    let store = setup();
    let parent = queued(&store);
    store
        .bind_role_route(
            &parent,
            &RoleMapping {
                account: None,
                runner: None,
                remote: None,
                granted: true,
            },
            "lane-host",
        )
        .unwrap();
    store
        .mark_running(
            parent.id,
            &Started {
                key: parent.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    let store = store.with_activation(parent.id, "flywheel");
    let plain = store.new_helper("model-a").unwrap();
    let placed = store.new_helper("model-a").unwrap();
    store
        .place_helper(placed.id, "example/widgets", "helper-host")
        .unwrap();
    assert!(store.machine_job(placed.id.0).unwrap().unwrap()["actual_host"].is_null());
    assert_eq!(
        store.machine_job(placed.id.0).unwrap().unwrap()["status"],
        "starting"
    );
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE jobs SET handle = 'test-handle' WHERE id IN (?1, ?2)",
            params![plain.id.0, placed.id.0],
        )
        .unwrap();
    assert_eq!(
        store.machine_job(plain.id.0).unwrap().unwrap()["actual_host"],
        "lane-host"
    );
    assert_eq!(
        store.machine_job(placed.id.0).unwrap().unwrap()["actual_host"],
        "helper-host"
    );
    assert_eq!(
        store.machine_job(placed.id.0).unwrap().unwrap()["status"],
        "unknown"
    );
    assert!(store.machine_job(placed.id.0).unwrap().unwrap()["generation"].is_null());
    assert_eq!(
        store.session_machines(&plain.key).unwrap()["actual_host"],
        "lane-host"
    );
    assert_eq!(
        store.session_machines(&placed.key).unwrap()["actual_host"],
        "helper-host"
    );
    let members = store.role_machine_members("helper-host").unwrap();
    assert_eq!(members["helpers"][0]["job"], placed.id.0);
    assert_eq!(members["roles"], json!([]));
    assert_eq!(store.machine_jobs(1).unwrap()[0]["job"], placed.id.0);
    // Exercise the command boundary too: a helper without a ticket is readable,
    // and neither list nor show substitutes the parent's host for its own.
    let config = crate::config::Config::parse(
        &crate::config::testing::full("test.db"),
        std::path::Path::new("."),
    )
    .unwrap();
    {
        let command = crate::cli::JobCommand::List { limit: 1 };
        let output = crate::cli::execute_store(
            &crate::cli::Command::Job { command },
            &store,
            &config,
            &mut std::io::empty(),
        )
        .unwrap();
        assert!(
            output
                .text
                .contains("selected helper-host; actual helper-host")
        );
    }
    store
        .log_append(&plain.key, 0, &[json!({"type": "text", "text": "hello"})])
        .unwrap();
    assert_eq!(
        store
            .session_run(&plain.key)
            .unwrap()
            .unwrap()
            .host
            .as_deref(),
        Some("lane-host")
    );
}

#[test]
fn job_session_commands_do_not_restore_redacted_hosts() {
    use crate::cli::{Command, SessionCommand};
    let store = setup();
    let ticket = crate::store::testing::ticket(&store, "Session privacy", &[]).id;
    let run = store.start_run(ticket, "hidden-execution-host").unwrap();
    let build = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    store
        .log_append(
            &build.key,
            0,
            &[json!({"kind":"said", "at":1, "text":"hello"})],
        )
        .unwrap();
    let fix = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Fix)
        .unwrap();
    let store = store
        .with_caller(&format!("lane:{ticket}"))
        .with_caller_job(&fix.key);
    let config = crate::config::Config::parse(
        &crate::config::testing::full("test.db"),
        std::path::Path::new("."),
    )
    .unwrap();
    for command in [
        SessionCommand::Show {
            run: build.key,
            from: 0,
            kind: None,
        },
        SessionCommand::List {
            ticket: Some(ticket),
            role: None,
            since: None,
        },
    ] {
        let output = crate::cli::execute_store(
            &Command::Session { command },
            &store,
            &config,
            &mut std::io::empty(),
        )
        .unwrap();
        assert!(!output.text.contains("hidden-execution-host"));
        assert!(!output.text.contains('{'));
        assert!(!output.text.contains("selected "));
        assert!(!output.text.contains("actual "));
        assert!(!output.value.to_string().contains("hidden-execution-host"));
        let row = if output.value.is_array() {
            &output.value[0]
        } else {
            &output.value["run"]
        };
        assert!(row["machines"]["selected_host"].is_null());
        assert!(row["machines"]["actual_host"].is_null());
    }
}

#[test]
fn activation_and_role_commands_show_selected_separately_from_actual() {
    use crate::cli::{ActivationCommand, Command, RoleCommand};
    let store = setup();
    let row = queued(&store);
    let config = crate::config::Config::parse(
        &crate::config::testing::full("test.db"),
        std::path::Path::new("."),
    )
    .unwrap();
    for command in [
        ActivationCommand::List {
            role: Some("flywheel".into()),
            days: None,
        },
        ActivationCommand::Show { id: row.id },
    ] {
        let output = crate::cli::execute_store(
            &Command::Activation { command },
            &store,
            &config,
            &mut std::io::empty(),
        )
        .unwrap();
        assert!(
            output
                .text
                .contains("selected lane-host; actual unknown; queued")
        );
        let value = if output.value.is_array() {
            &output.value[0]
        } else {
            &output.value
        };
        assert!(value["machines"]["actual_host"].is_null());
    }
    let output = crate::cli::execute_store(
        &Command::Role {
            command: RoleCommand::Show {
                role: "flywheel".into(),
                host: None,
            },
        },
        &store,
        &config,
        &mut std::io::empty(),
    )
    .unwrap();
    assert_eq!(output.value[0]["machines"]["default_host"], "lane-host");
    assert!(output.text.contains("actual unknown"));
    assert!(!output.text.contains('{'));
}

fn thread(store: &Store, body: &str) -> i64 {
    store
        .new_post(&crate::store::NewPost {
            sender: "flywheel".into(),
            addressee: Some("owner".into()),
            kind: crate::store::PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: body.into(),
        })
        .unwrap()
        .id
}

#[test]
fn role_reads_bound_placements_to_current_work_and_keep_idle_thread_overrides() {
    fn read(history: usize) -> ((usize, usize), Value, Value) {
        let mut store = setup();
        for n in 0..history {
            let root = thread(&store, &format!("Ended {n}"));
            crate::store::testing::connection(&store).execute("INSERT INTO activations (role, subject_kind, subject_id, state, queued_at, ended_at, end_reason) VALUES ('flywheel', 'topic', ?1, 'ended', 1, 2, 'settled')", [root.to_string()]).unwrap();
            crate::store::testing::connection(&store)
                .execute(
                    "INSERT INTO role_placements VALUES ('flywheel', ?1, 'old-host', 2)",
                    [format!("topic:{root}")],
                )
                .unwrap();
        }
        let root = thread(&store, "Current work");
        store
            .start_activation(
                "flywheel",
                Subject::parse(&format!("topic:{root}")).unwrap(),
                "owner",
            )
            .unwrap();
        let config = crate::config::Config::parse(
            &crate::config::testing::full("test.db"),
            std::path::Path::new("."),
        )
        .unwrap();
        let counted = crate::store::testing::count_work(&mut store);
        let listed = crate::cli::execute_store(
            &crate::cli::Command::Role {
                command: crate::cli::RoleCommand::List,
            },
            &store,
            &config,
            &mut std::io::empty(),
        )
        .unwrap();
        assert!(!listed.text.contains('{'));
        let role = store.role_machines("flywheel").unwrap();
        let members = store.role_machine_members("lane-host").unwrap();
        let cost = counted.taken();
        assert_eq!(role["placements"].as_array().unwrap().len(), 1);
        assert_eq!(role["placements"][0]["subject"], format!("topic:{root}"));
        assert_eq!(members["roles"].as_array().unwrap().len(), 1);
        (cost, role, members)
    }
    let (small, _, _) = read(100);
    let (big, _, _) = read(1000);
    eprintln!(
        "100 versus 1000 ended threads: (SELECTs, SQL steps in thousands) {small:?} versus {big:?}"
    );
    assert_eq!(small.0, big.0, "statement count grows with history");
    assert!(big.1 <= small.1 + 1, "SQL steps grew: {small:?} to {big:?}");

    let store = setup();
    let root = thread(&store, "Idle moved thread");
    let subject = format!("topic:{root}");
    crate::store::testing::connection(&store)
        .execute(
            "INSERT INTO role_placements VALUES ('flywheel', ?1, 'previous-host', 2)",
            [&subject],
        )
        .unwrap();
    assert_eq!(
        store.role_machines("flywheel").unwrap()["placements"],
        json!([])
    );
    let detail = store.thread_machines(&["flywheel"], root).unwrap();
    assert_eq!(detail[0]["saved_override"], "previous-host");
    assert_eq!(detail[0]["generation"], 2);
    crate::store::testing::connection(&store).execute("INSERT INTO role_moves (role, subject, from_host, from_generation, to_host, requested_by, requested_at, state) VALUES ('flywheel', ?1, 'previous-host', 2, 'lane-host', 'owner', 1, 'pending')", [&subject]).unwrap();
    assert_eq!(
        store.role_machines("flywheel").unwrap()["placements"],
        json!([{"subject":subject,"host":"previous-host","generation":2}])
    );
}

#[test]
fn session_and_role_commands_write_words_not_machine_json() {
    use crate::cli::{Command, RoleCommand, SessionCommand};
    let mut store = setup();
    let root = thread(&store, "Queued thread");
    let row = store
        .start_activation(
            "flywheel",
            Subject::parse(&format!("topic:{root}")).unwrap(),
            "owner",
        )
        .unwrap();
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE activations SET key = ?1 WHERE id = ?2",
            params![row.job_key(), row.id],
        )
        .unwrap();
    store
        .log_append(
            &row.job_key(),
            0,
            &[json!({"kind":"said","at":1,"text":"hello"})],
        )
        .unwrap();
    let config = crate::config::Config::parse(
        &crate::config::testing::full("test.db"),
        std::path::Path::new("."),
    )
    .unwrap();
    for command in [
        Command::Role {
            command: RoleCommand::List,
        },
        Command::Role {
            command: RoleCommand::Show {
                role: "flywheel".into(),
                host: None,
            },
        },
        Command::Session {
            command: SessionCommand::List {
                ticket: None,
                role: Some("flywheel".into()),
                since: None,
            },
        },
        Command::Session {
            command: SessionCommand::Show {
                run: row.job_key(),
                from: 0,
                kind: None,
            },
        },
    ] {
        let output =
            crate::cli::execute_store(&command, &store, &config, &mut std::io::empty()).unwrap();
        assert!(!output.text.contains('{'), "{}", output.text);
        assert!(
            output.text.contains("selected lane-host"),
            "{}",
            output.text
        );
        assert!(output.text.contains("actual unknown"), "{}", output.text);
        assert!(output.text.contains("queued"), "{}", output.text);
    }

    // Both name the one default, then the list in its own order instead of it.
    let list = vec!["second".to_string(), "lane-host".to_string()];
    for (hosts, words, default, listed) in [
        (
            None,
            "flywheel: default lane-host",
            json!("lane-host"),
            Value::Null,
        ),
        (
            Some(list),
            "flywheel: new work on the first free of second, lane-host",
            Value::Null,
            json!(["second", "lane-host"]),
        ),
    ] {
        let mut routing = store.routing().clone();
        routing.role_lists = hosts
            .map(|h| ("flywheel".to_string(), h))
            .into_iter()
            .collect();
        store.set_routing(routing).unwrap();
        for command in [
            RoleCommand::List,
            RoleCommand::Show {
                role: "flywheel".into(),
                host: None,
            },
        ] {
            let command = Command::Role { command };
            let output =
                crate::cli::execute_store(&command, &store, &config, &mut std::io::empty())
                    .unwrap();
            let line = output.text.lines().find(|l| l.starts_with("flywheel: "));
            assert_eq!(line, Some(words), "{}", output.text);
            let rows = output.value.as_array().unwrap();
            let row = rows.iter().find(|r| r["name"] == "flywheel").unwrap();
            assert_eq!(row["machines"]["default_host"], default);
            assert_eq!(row["machines"]["hosts"], listed);
        }
    }
}

/// A cap counted from queued work or another machine's sessions would refuse a
/// machine with room, and one that missed a session would overfill it.
#[test]
fn a_hosts_role_sessions_are_the_running_ones_on_it() {
    let store = setup();
    let [routed, placed, _waiting] = ["t-1", "t-2", "t-3"].map(|ticket| {
        let id = crate::store::testing::ticket(&store, ticket, &[]).id;
        let subject = Subject::parse(&format!("due:{id}")).unwrap();
        store
            .start_activation("flywheel", subject, "owner")
            .unwrap()
    });
    let mapping = RoleMapping {
        account: Some("private-account".into()),
        runner: Some("private/socket".into()),
        remote: None,
        granted: true,
    };
    store
        .bind_role_route(&routed, &mapping, "lane-host")
        .unwrap();
    let connection = crate::store::testing::connection(&store);
    connection
        .execute(
            "UPDATE activation_placements SET host = 'old-host' WHERE activation = ?1",
            [placed.id],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE activations SET state = 'running', started_at = 1 WHERE id IN (?1, ?2)",
            [routed.id, placed.id],
        )
        .unwrap();
    let on = |host| store.role_sessions_on(host).unwrap();
    assert_eq!(["lane-host", "old-host", "empty-host"].map(on), [1, 1, 0]);
}

#[test]
fn role_show_with_a_host_names_what_ties_the_role_to_that_machine() {
    use crate::cli::{Command, RoleCommand};
    let mut store = setup();
    let idle = thread(&store, "idle thread");
    crate::store::testing::connection(&store)
        .execute(
            "INSERT INTO role_placements VALUES ('flywheel', ?1, 'previous-host', 2)",
            [format!("topic:{idle}")],
        )
        .unwrap();
    let row = queued(&store);
    let config = crate::config::Config::parse(
        &crate::config::testing::full("test.db"),
        std::path::Path::new("."),
    )
    .unwrap();
    let show_in = |store: &Store, host: &str| {
        crate::cli::execute_store(
            &Command::Role {
                command: RoleCommand::Show {
                    role: "flywheel".into(),
                    host: Some(host.into()),
                },
            },
            store,
            &config,
            &mut std::io::empty(),
        )
        .unwrap()
    };
    let show = |host: &str| show_in(&store, host);
    let output = show("lane-host");
    let on = &output.value[0]["on_host"];
    assert_eq!(on["default"], true);
    assert_eq!(on["listed"], false);
    assert!(output.text.contains("on lane-host: default; "));
    assert_eq!(on["sessions"][0]["activation"], row.id);
    assert_eq!(on["sessions"][0]["state"], "queued");
    assert_eq!(on["threads"], serde_json::json!([]));
    assert!(!output.text.contains('{'));

    crate::store::testing::connection(&store)
        .execute(
            "INSERT INTO jobs (kind, key, started_at, parent, caller, host) VALUES ('helper', 'there', 1, ?1, 'flywheel', 'previous-host')",
            [row.id],
        )
        .unwrap();
    let output = show("previous-host");
    let on = &output.value[0]["on_host"];
    assert_eq!(on["default"], false);
    assert_eq!(on["sessions"], serde_json::json!([]));
    assert_eq!(on["helpers"].as_array().unwrap().len(), 1);
    assert_eq!(on["threads"], serde_json::json!([format!("topic:{idle}")]));
    assert_eq!(on["moves"], serde_json::json!([]));
    assert_eq!(on["lost"], serde_json::json!([]));

    crate::store::testing::connection(&store)
        .execute_batch(
            "INSERT INTO role_moves (id, role, subject, from_host, from_generation, to_host, requested_by, requested_at, state) VALUES
             (101, 'flywheel', 'topic:901', 'previous-host', 1, 'lane-host', 'owner', 1, 'pending'),
             (102, 'flywheel', 'topic:902', 'third-host', 1, 'previous-host', 'owner', 1, 'pending'),
             (103, 'flywheel', 'topic:903', 'third-host', 1, 'lane-host', 'owner', 1, 'pending'),
             (104, 'flywheel', 'topic:904', 'previous-host', 1, 'lane-host', 'owner', 1, 'done'),
             (105, 'other', 'topic:905', 'previous-host', 1, 'lane-host', 'owner', 1, 'pending');
             INSERT INTO role_lost_jobs (key, move, reconciled_at) VALUES
             ('lost-here', 104, NULL), ('reconciled', 104, 5),
             ('lost-elsewhere', 103, NULL), ('of-another-role', 105, NULL);",
        )
        .unwrap();
    let on = show("previous-host").value[0]["on_host"].clone();
    assert_eq!(on["moves"], serde_json::json!(["topic:901", "topic:902"]));
    assert_eq!(on["lost"], serde_json::json!(["lost-here"]));

    // No machine of a list is the default, its first choice included.
    let mut routing = store.routing().clone();
    let list = vec!["lane-host".to_string(), "second".to_string()];
    routing.role_lists = [("flywheel".to_string(), list)].into();
    store.set_routing(routing).unwrap();
    for (host, listed) in [
        ("lane-host", true),
        ("second", true),
        ("previous-host", false),
    ] {
        let output = show_in(&store, host);
        let on = &output.value[0]["on_host"];
        assert_eq!(on["default"], false, "{host}");
        assert_eq!(on["listed"], listed, "{host}");
        let text = &output.text;
        assert!(!text.contains("default"), "{text}");
        let words = format!("on {host}: in its hosts list; ");
        assert_eq!(text.contains(&words), listed, "{text}");
    }
}
