//! The systemd unit as shipped.

use std::path::Path;

fn service_section() -> String {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/systemd/yardd.service"),
    )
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

/// An upgrade that only replaces the binaries leaves the installed unit as it
/// was, without the settings the new unit ships.
#[test]
fn the_upgrade_steps_install_the_unit_and_reload_systemd() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    let upgrade = text
        .split("\n## ")
        .find(|section| section.starts_with("Upgrade"))
        .expect("INSTALL.md has an Upgrade section");
    assert!(upgrade.contains("deploy/systemd/yardd.service /etc/systemd/system/"));
    assert!(upgrade.contains("systemctl daemon-reload"));
}

/// An installation from before the briefs directory existed has none: the
/// upgrade stops the service, so a failed copy would leave it stopped.
#[test]
fn the_upgrade_creates_the_briefs_directory_before_it_copies_into_it() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    let upgrade = text
        .split("\n## ")
        .find(|section| section.starts_with("Upgrade"))
        .expect("INSTALL.md has an Upgrade section");
    let make = upgrade.find("install -d -m 755 /usr/local/share/yard/briefs");
    let copy = upgrade.find("briefs/*.md /usr/local/share/yard/briefs/");
    assert!(
        make.is_some() && make < copy,
        "Upgrade does not create the briefs directory first"
    );
}

/// yardd runs as `yard` and gets both App keys from systemd, never from a
/// file `yard` can read (`docs/design/identities.md`, section 5).
#[test]
fn yardd_runs_as_yard_and_loads_both_app_keys_as_credentials() {
    let service = service_section();
    let lines: Vec<&str> = service.lines().map(str::trim).collect();
    assert!(lines.contains(&"User=yard"), "{service}");
    for key in ["agents.pem", "reviewer.pem"] {
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(&format!("LoadCredential={key}:"))),
            "no LoadCredential= for {key}"
        );
    }
}

/// With the old relative `briefs`, the start fails: the upgrade tells the
/// operator to edit the config before it starts yardd, and to run
/// `yard doctor` the way section 8 does (as `yard`, with `YARD_CONFIG`).
#[test]
fn the_upgrade_fixes_the_briefs_path_before_it_starts_yardd() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    let upgrade = text
        .split("\n## ")
        .find(|section| section.starts_with("Upgrade"))
        .expect("INSTALL.md has an Upgrade section");
    let edit = upgrade.find("briefs = \"/usr/local/share/yard/briefs\"");
    let start = upgrade.find("systemctl start yardd");
    assert!(
        edit.is_some() && edit < start,
        "Upgrade starts yardd before the briefs edit"
    );
    assert!(upgrade.contains("sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor"));
}
