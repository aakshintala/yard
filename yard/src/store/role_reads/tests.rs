//! These reads prevent false running and delivery claims, and hidden host holds.
use super::*;
use crate::store::{Activating, ParkRouting, RoleMapping, Started, Subject};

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
    store.conn.execute("UPDATE activations SET state = 'ended', ended_at = 100, end_reason = 'stopped' WHERE id = ?1", [row.id]).unwrap();
    store
        .conn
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
    store.conn.execute("INSERT INTO sends (job, activation, item, kind, text, state, at) VALUES (?1, ?2, 'P-1', 'post', 'hello', 'pending', 1)", params![row.job_key(), row.id]).unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["delivery_state"], "pending");
    assert_eq!(read["deliveries"][0]["state"], "pending");
    store
        .conn
        .execute("UPDATE sends SET sending = 1", [])
        .unwrap();
    let read = store.activation_machines(&row).unwrap();
    assert_eq!(read["delivery_state"], "uncertain");
    assert_eq!(read["deliveries"][0]["state"], "uncertain");
    store.conn.execute("INSERT OR REPLACE INTO activation_hosts (host, failures, held) VALUES ('lane-host', 3, 1), ('other-host', 0, 0)", []).unwrap();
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
    store
        .conn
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
        .conn
        .execute(
            "UPDATE activations SET held = 'target login unavailable' WHERE id = ?1",
            [row.id],
        )
        .unwrap();
    let held = store
        .activation_machines(&store.activation(row.id).unwrap())
        .unwrap();
    assert_eq!(held["state"], "blocked");
    assert_eq!(held["blocking_reason"], "target login unavailable");
    store
        .conn
        .execute("UPDATE activations SET held = NULL WHERE id = ?1", [row.id])
        .unwrap();
    store.conn.execute("UPDATE activations SET state = 'running', started_at = 1, stop_requested_at = 2 WHERE id = ?1", [row.id]).unwrap();
    assert_eq!(
        store
            .activation_machines(&store.activation(row.id).unwrap())
            .unwrap()["state"],
        "stop pending"
    );
    store
        .conn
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
    store
        .conn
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
            },
        },
        &store,
        &config,
        &mut std::io::empty(),
    )
    .unwrap();
    assert_eq!(output.value[0]["machines"]["default_host"], "lane-host");
    assert!(output.text.contains("actual unknown"));
}
