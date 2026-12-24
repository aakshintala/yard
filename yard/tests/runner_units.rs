//! What the runner units under `deploy/systemd/` must say (`docs/design/worker.md`,
//! section 7).

use std::fs;
use std::path::Path;

/// t-1734: a stopped unit loses its `RuntimeDirectory`, and with it the send
/// sockets of the jobs still running.
#[test]
fn a_runner_unit_keeps_its_runtime_directory_over_a_stop() {
    let units = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/systemd");
    let mut checked = Vec::new();
    for entry in fs::read_dir(&units).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.ends_with(".service") {
            continue;
        }
        let unit = fs::read_to_string(units.join(&name)).unwrap();
        // A runner unit is one whose ExecStart runs `yard runner`.
        let runs_runner = unit
            .lines()
            .any(|line| line.starts_with("ExecStart=") && line.contains(" runner"));
        if !runs_runner {
            continue;
        }
        let has = |start: &str| unit.lines().any(|line| line.starts_with(start));
        assert!(
            !has("RuntimeDirectory=") || has("RuntimeDirectoryPreserve=yes"),
            "{name} has a RuntimeDirectory= and no RuntimeDirectoryPreserve=yes"
        );
        checked.push(name);
    }
    // Both runner units must be found, so the loop cannot pass by checking nothing.
    for name in ["yard-runner.service", "yard-review-runner.service"] {
        assert!(checked.iter().any(|c| c == name), "{name} was not checked");
    }
}
