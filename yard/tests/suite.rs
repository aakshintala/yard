//! Yard's integration tests, built and linked as one program: each file of
//! `tests/` is a module here. The exception is `lane_uid.rs`, a program of
//! its own, which CI runs by name as other users.
//!
//! What files share is declared here once, and each uses it from `crate::`.
//! Tests here share one process under `cargo test`: one that changes what is
//! the process's runs in a child (`support/own_process.rs`).
//!
//! Edit it for: a new file under `tests/`, or what more than one file uses.

#[path = "support/freer.rs"]
mod freer_support;
#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[path = "support/own_process.rs"]
mod own_process;
#[path = "support/roles_d.rs"]
mod roles_d;
#[path = "support/team.rs"]
mod team;
#[cfg(debug_assertions)]
#[path = "support/test_clock.rs"]
mod test_clock;

mod binary_version;
mod build_script;
mod build_version;
mod canary_run;
mod card_zone;
mod check_lane_script;
mod check_tests_script;
mod ci_split_script;
mod commitment_time;
mod console_contract;
mod copy_role_conversations;
mod count_check;
mod credential_socket;
mod descriptions;
mod end_to_end;
mod fiber_role_flags;
mod file_size_report_script;
mod host_zone;
mod install_first_build;
mod job_cost;
#[path = "job_end/main.rs"]
mod job_end;
mod job_lease;
mod job_stop;
mod lane_check_script;
mod macos_due_script;
mod macos_install_services;
mod macos_install_users;
mod masked_post;
mod merge_check_script;
mod position_fold;
mod previous_store;
mod process_clock;
mod quarantine_check_script;
mod quarantine_skips_script;
mod rehearse;
mod repo_checks_script;
mod reports_zone;
mod restarts;
mod runner_units;
mod service;
mod slot_restart_window;
mod slow_job_script;
mod test_isolated_script;
mod ticket_journeys;
mod time_zone;
mod tools_gone;
mod two_machines;
mod unit_file;
mod wait_reconnect;
mod yardd_check_path;
mod yardd_check_sweep;
mod yardd_clones;
mod yardd_fiber_end;
mod yardd_memory;
mod yardd_push;
mod yardd_standup_chair;
mod yardd_start;
mod yielding;

/// A file in `tests/`, or in `harness/tests/`, that no program names would be
/// built by nothing: `autotests` is off in both crates.
#[test]
fn every_test_file_is_in_a_program() {
    let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for package in [crate_dir.to_path_buf(), crate_dir.join("harness")] {
        let read = |file: &str| std::fs::read_to_string(package.join(file)).unwrap();
        let (suite, cargo) = (read("tests/suite.rs"), read("Cargo.toml"));
        let mut left_out = Vec::new();
        for entry in std::fs::read_dir(package.join("tests")).unwrap() {
            let path = entry.unwrap().path();
            let file = if path.join("main.rs").is_file() {
                true
            } else {
                path.extension().is_some_and(|e| e == "rs")
            };
            if !file {
                continue;
            }
            let name = path.file_stem().unwrap().to_str().unwrap();
            let module = suite.lines().any(|line| line == format!("mod {name};"));
            let program = cargo.contains(&format!("[[test]]\nname = \"{name}\"\n"));
            if !module && !program {
                left_out.push(name.to_string());
            }
        }
        assert!(
            left_out.is_empty(),
            "{}: add to tests/suite.rs: {left_out:?}",
            package.display()
        );
    }
}
