//! What the runner units under `deploy/systemd/` must say (`docs/design/worker.md`,
//! section 7).

use std::fs;
use std::path::Path;

/// Whether the unit's effective `RuntimeDirectoryPreserve=` is `yes`: the
/// last one under `[Service]`, as systemd reads it.
fn preserves_runtime_directory(unit: &str) -> bool {
    let mut section = "";
    let mut value = "";
    for line in unit.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if let Some((key, set)) = line.split_once('=')
            && section == "[Service]"
            && key.trim_end() == "RuntimeDirectoryPreserve"
        {
            value = set.trim_start();
        }
    }
    value == "yes"
}

#[test]
fn only_an_effective_yes_preserves_a_runtime_directory() {
    let preserve = |lines: &str| preserves_runtime_directory(&format!("[Service]\n{lines}\n"));
    assert!(preserve("RuntimeDirectoryPreserve=yes"));
    assert!(preserve(
        "RuntimeDirectoryPreserve=no\nRuntimeDirectoryPreserve=yes"
    ));
    assert!(!preserve(
        "RuntimeDirectoryPreserve=yes\nRuntimeDirectoryPreserve=no"
    ));
    assert!(!preserve("RuntimeDirectoryPreserve=yesfoo"));
    assert!(!preserve("RuntimeDirectoryPreserve=restart"));
    assert!(!preserve("# RuntimeDirectoryPreserve=yes"));
    assert!(!preserves_runtime_directory(
        "[Unit]\nRuntimeDirectoryPreserve=yes\n[Service]\n"
    ));
}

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
            !has("RuntimeDirectory=") || preserves_runtime_directory(&unit),
            "{name} has a RuntimeDirectory= and no RuntimeDirectoryPreserve=yes"
        );
        checked.push(name);
    }
    // Both runner units must be found, so the loop cannot pass by checking nothing.
    for name in ["yard-runner.service", "yard-review-runner.service"] {
        assert!(checked.iter().any(|c| c == name), "{name} was not checked");
    }
}
