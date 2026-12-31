//! The CPU totals `yard status --history` gives for work outside console
//! requests (contracts/service.md).

use std::os::unix::net::UnixListener;
use std::path::Path;

use super::*;
use crate::cli::{Cli, Output};
use crate::ports::clock::SystemClock;
use crate::service::server::{Request, Server};
use crate::testing::wait::wait_until;

fn ask(socket: &Path, argv: &[&str]) -> Output {
    let args = ["yard", "--config", "unused.toml"].iter().chain(argv);
    let cli = Cli::try_parse_from(args).unwrap();
    let request: Request = crate::cli::request(&cli.command).unwrap();
    crate::service::server::ask(socket, &request).unwrap()
}

#[test]
fn history_counts_a_tick_a_pass_and_a_socket_command_each_under_its_kind() {
    let (config, dir) = config("cpu-totals");
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        shared.clone(),
    )
    .unwrap();
    dispatcher.backup_write = Some(Arc::new(|_: &backup::Copier, _: Timestamp| Ok(no_copy())));
    let id = ticket(&dispatcher.store, "counted", &[]).id;
    let socket = dir.join("yard.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = Server {
        config: config.into(),
        clock,
        lanes: Arc::new(Failing),
        shared,
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || server.serve(listener));

    dispatcher.tick().unwrap();
    dispatcher.settle();
    ask(&socket, &["status"]);

    // A socket command is counted just after its answer is written.
    let mut history = None;
    let kinds = |output: &Output| {
        output.value["work_cpu"]["kinds"]
            .as_array()
            .unwrap()
            .clone()
    };
    wait_until("the socket command to be counted", || {
        let output = ask(&socket, &["status", "--history"]);
        let counted = kinds(&output)
            .iter()
            .any(|row| row["kind"] == "socket command");
        history = Some(output);
        counted
    });
    let history = history.unwrap();
    let rows = kinds(&history);
    for kind in ["dispatcher tick", "dispatcher pass", "socket command"] {
        let row = rows
            .iter()
            .find(|row| row["kind"] == kind)
            .unwrap_or_else(|| panic!("no {kind}: {}", history.text));
        assert!(row["count"].as_u64().unwrap() >= 1, "{row}");
        assert!(row["cpu_ms"].is_number(), "{row}");
        assert!(row["max_cpu_ms"].is_number(), "{row}");
        assert!(
            history.text.contains(&format!("\n{kind}: ")),
            "{}",
            history.text
        );
    }
    let step = rows
        .iter()
        .find_map(|row| {
            row["kind"]
                .as_str()
                .filter(|kind| kind.starts_with("tick: "))
        })
        .expect("a step of the tick");
    assert!(history.text.contains(&format!("\n{step}: ")));
    assert!(history.value["work_cpu"]["remainder_cpu_ms"].is_number());
    assert!(history.text.contains("\nremainder: "));
    assert!(
        !history.value["work_cpu"]
            .to_string()
            .contains(&id.to_string())
    );
}
