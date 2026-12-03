//! The systemd unit as shipped.

use std::path::Path;

fn service_section() -> String {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/yardd.service"))
            .unwrap();
    text.lines()
        .skip_while(|line| line.trim() != "[Service]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .collect::<Vec<_>>()
        .join("\n")
}

/// systemd stops the whole unit when the kernel kills one process of it for
/// memory, unless the unit says to continue: a killed compiler would take
/// every lane's job down with `yardd`.
#[test]
fn an_oom_kill_of_one_job_does_not_stop_yardd() {
    assert!(
        service_section()
            .lines()
            .any(|line| line.trim() == "OOMPolicy=continue"),
        "yardd.service sets no OOMPolicy=continue"
    );
}
