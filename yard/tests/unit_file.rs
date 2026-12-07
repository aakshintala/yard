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

/// The `[section]` of the shipped unit `name`, trimmed lines.
fn section_of(name: &str, section: &str) -> Vec<String> {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("deploy/systemd")
            .join(name),
    )
    .unwrap();
    text.lines()
        .skip_while(|line| line.trim() != format!("[{section}]"))
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// Starting the worker starts the runner, and the worker starts after it
/// (worker.md W6).
#[test]
fn the_worker_unit_requires_the_runner_and_starts_after_it() {
    let unit = section_of("yard-worker.service", "Unit");
    assert!(
        unit.contains(&"Requires=yard-runner.service".to_string()),
        "{unit:?}"
    );
    let after = unit.iter().find(|line| line.starts_with("After=")).unwrap();
    assert!(
        after
            .split(['=', ' '])
            .any(|name| name == "yard-runner.service")
    );
    let service = section_of("yard-worker.service", "Service");
    assert!(
        service.contains(&"User=yard-worker".to_string()),
        "{service:?}"
    );
    assert!(service.contains(&"ExecStart=/usr/local/bin/yard worker".to_string()));
    // On yardd's own host its bare repositories' git asks `yard credential`,
    // which reads this; with `url` set in worker.toml nothing does.
    assert!(
        service.contains(&"Environment=YARD_CONFIG=/etc/yard/yard.toml".to_string()),
        "{service:?}"
    );
}

/// The runner runs as the lane user in the lanes slice, and checks at start
/// that it cannot read the worker's token or write its lease.
#[test]
fn the_runner_unit_runs_confined_as_the_lane_user_in_the_lanes_slice() {
    let service = section_of("yard-runner.service", "Service");
    for line in [
        "User=yard-lane",
        "Group=yard-worker",
        "Slice=yard-lanes.slice",
        "RuntimeDirectory=yard-runner",
        "ExecStart=/usr/local/bin/yard runner --confined",
        "KillMode=process",
        "OOMPolicy=continue",
    ] {
        assert!(
            service.contains(&line.to_string()),
            "no {line}: {service:?}"
        );
    }
    // Jobs inherit the runner's PATH, and the toolchain installed as the
    // lane user (INSTALL.md section 9) is on it.
    let path = service
        .iter()
        .find_map(|line| line.strip_prefix("Environment=PATH="))
        .unwrap_or_else(|| panic!("no Environment=PATH=: {service:?}"));
    assert!(
        path.split(':')
            .any(|dir| dir == "/var/lib/yard-lane/.cargo/bin"),
        "{path}"
    );
    // yardd.service owns /run/yard; a second unit there would remove it.
    assert!(!service.contains(&"RuntimeDirectory=yard".to_string()));
    let slice = section_of("yard-lanes.slice", "Slice");
    assert_eq!(slice, ["MemoryHigh=70%", "MemoryMax=80%", "CPUWeight=50"]);
}

/// The install text sets the socket the runner unit makes, and enables both
/// units; the token file is the worker user's alone.
#[test]
fn the_install_steps_set_up_the_worker_and_the_runner() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    for needed in [
        "useradd --system",
        "yard-worker",
        "yard-lane",
        "/etc/yard/worker.toml",
        "runner = \"/run/yard-runner/runner.sock\"",
        "lease = \"/var/lib/yard-worker/lease\"",
        "install -m 400 -o yard-worker -g yard-worker",
        "systemctl enable --now yard-runner yard-worker",
        "loginctl enable-linger yard-lane",
    ] {
        assert!(text.contains(needed), "INSTALL.md lacks {needed:?}");
    }
    // `useradd -g yard-review` gives the runner user no group of its own, so
    // the directories it owns are installed in `yard-review`.
    assert!(
        text.contains("--shell /usr/sbin/nologin -g yard-review yard-review-run"),
        "the runner user's group changed"
    );
    assert!(
        text.contains("install -d -o yard-review-run -g yard-review -m 0700")
            && !text.contains("-g yard-review-run"),
        "INSTALL.md names a group `yard-review-run` that no command creates"
    );
}

/// On the box the socket is 0660 in `yard-clients`, in a `/run/yard` a
/// member passes through and nobody lists; yardd, the worker and the runner
/// are each in the group (identities.md ticket 5, D-62-1 5). yardd's side is
/// a drop-in installed only where `socket_group` is set: the unit alone
/// names no group that may not exist and keeps today's directory mode.
#[test]
fn yardd_the_worker_and_the_runner_are_in_the_socket_group() {
    let yardd = section_of("yardd.service", "Service");
    assert!(
        yardd.contains(&"RuntimeDirectoryMode=0750".to_string()),
        "{yardd:?}"
    );
    assert!(
        !yardd
            .iter()
            .any(|line| line.starts_with("SupplementaryGroups")),
        "{yardd:?}"
    );
    let drop_in = section_of("yardd.service.d/socket-group.conf", "Service");
    assert!(
        drop_in.contains(&"RuntimeDirectoryMode=0711".to_string()),
        "{drop_in:?}"
    );
    assert!(
        drop_in.contains(&"SupplementaryGroups=yard-clients".to_string()),
        "{drop_in:?}"
    );
    for unit in ["yard-worker.service", "yard-runner.service"] {
        let service = section_of(unit, "Service");
        assert!(
            service.contains(&"SupplementaryGroups=yard-clients".to_string()),
            "{unit}: {service:?}"
        );
    }
    // The runner holds no token: nothing in its unit names one.
    let runner = section_of("yard-runner.service", "Service");
    assert!(
        !runner
            .iter()
            .any(|line| line.contains("TOKEN") || line.contains("token")),
        "{runner:?}"
    );
}

/// The install gives the box's host a worker token, so no job runs in
/// yardd, sets the socket group, and lists and checks every path's owner
/// and mode (D-62-1 2 and 4).
#[test]
fn the_install_keeps_jobs_off_yardds_user_and_checks_the_paths() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    for needed in [
        "groupadd --system yard-clients",
        "| `[service] socket_group` | `yard-clients` |",
        "| `[hosts.<name>] worker_token` | `/etc/yard/yardd-worker.token`",
        "install -m 600 -o yard -g yard <token-file> /etc/yard/yardd-worker.token",
        "## 10. Paths, owners and modes",
        "| `/etc/yard/worker.token`: the worker's token | `token_file` in `worker.toml` | `yard-worker` | 0400 |",
        "| `/var/lib/yard-worker/bare`: the worker's bare repositories | `bare` in `worker.toml` | `yard-worker` | 0700 |",
        "bare = \"/var/lib/yard-worker/bare\"",
        "sudo yard check-perms --config /etc/yard/yard.toml --worker-config /etc/yard/worker.toml",
        "for user in yard yard-worker yard-lane; do sudo usermod -aG yard-clients \"$user\"; done",
        "deploy/systemd/yardd.service.d/socket-group.conf /etc/systemd/system/yardd.service.d/",
    ] {
        assert!(text.contains(needed), "INSTALL.md lacks {needed:?}");
    }
}

/// The move off `yardd`'s user makes the group before it installs the units
/// that name it, stops every lane first, and ends by revoking every token
/// and issuing fresh ones before lanes run (identities.md section 6, step 5).
#[test]
fn the_move_off_yardds_user_orders_the_group_before_the_units_and_voids_old_tokens() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    let from = text
        .find("### Moving an install off `yardd`'s user")
        .expect("INSTALL.md has no section for the move");
    let section = &text[from..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let at = |needle: &str| {
        section
            .find(needle)
            .unwrap_or_else(|| panic!("the move lacks {needle:?}"))
    };
    // A reader of the plain upgrade is sent here before its first command.
    let plain = text.find("## Upgrade").unwrap();
    assert!(
        text[plain..]
            .find("Moving an install off `yardd`'s user")
            .unwrap()
            < text[plain..].find("sudo systemctl stop yardd").unwrap()
    );
    let stop = at("sudo systemctl stop yardd");
    assert!(at("yard lane stop") < stop);
    assert!(stop < at("pgrep -u yard"));
    assert!(at("pgrep -u yard") < at("Make the group and users, with"));
    assert!(
        at("Make the group and users, with") < at("Install the new binaries, briefs and units")
    );
    assert!(at("Install the new binaries, briefs and units") < at("Start `yardd`"));
    assert!(at("Start `yardd`") < at("yard token revoke --all"));
    assert!(at("yard token revoke --all") < at("yard token issue --identity role:<name>"));
    assert!(at("yard token issue --identity role:<name>") < at("then let lanes run"));
}

/// The Mac's install (worker.md, ticket W7): the worker and runner are started
/// by hand with the commands given, its `worker.toml` as written parses and
/// takes only marked tickets, reaches `yardd` by URL and puts the runner's
/// socket where macOS can make it; its clone stores no credential; and no
/// launchd plist ships.
#[test]
fn the_mac_is_started_by_hand_with_a_config_that_parses_and_no_plist_ships() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("deploy/INSTALL.md")).unwrap();
    let from = text
        .find("## 11. The Mac as a second lane host")
        .expect("INSTALL.md has no section for the Mac");
    let section = &text[from..];
    let section = &section[..section[1..]
        .find("\n## ")
        .map_or(section.len(), |at| at + 1)];
    for needed in [
        "yard runner --config ~/yard/worker.toml",
        "yard worker --config ~/yard/worker.toml",
        "worker_token = \"/etc/yard/mac-worker.token\"",
        "yard ticket mark <id> host:mac",
        "-c credential.helper= -c 'credential.helper=!yard credential'",
    ] {
        assert!(section.contains(needed), "the Mac section lacks {needed:?}");
    }
    // The network API the Mac's git and jobs call: enabled on the box, behind
    // HTTPS, with a token `yardd` issued, not one `openssl` made, since the
    // API accepts only issued tokens.
    let console = section
        .split("```toml\n")
        .filter_map(|block| block.split_once("```").map(|(body, _)| body))
        .find(|body| body.starts_with("[console]"))
        .expect("the Mac section does not enable [console] listen");
    let table: toml::Table = toml::from_str(console).unwrap();
    let console: yard::config::Console = table["console"].clone().try_into().unwrap();
    assert!(console.listen.ip().is_loopback());
    assert!(
        console
            .origin
            .as_deref()
            .is_some_and(|o| o.starts_with("https://"))
    );
    assert!(section.contains("tailscale serve"));
    assert!(section.contains("yard token issue --identity worker:mac"));
    assert!(
        !section.contains("openssl"),
        "an unissued token is refused by the network API"
    );
    // On the Mac: the binary is installed where the config names it, and the
    // clone's parent exists before `git clone`.
    let at = |needle: &str| {
        section
            .find(needle)
            .unwrap_or_else(|| panic!("no {needle:?}"))
    };
    assert!(
        at("install -m 755 target/release/yard /usr/local/bin/yard") < at("yard runner --config")
    );
    assert!(at("mkdir -p ~/yard/clones/owner") < at("clone https://github.com/owner/name.git"));
    // The lease can be written by a job on the Mac, and the guide says so.
    assert!(section.contains("outlives a lost worker"));
    assert!(section.contains(
        "the lease is a timer for an honest job and not a control. The box's two users make it binding there."
    ));
    let toml = section
        .split("```toml\n")
        .filter_map(|block| block.split_once("```").map(|(body, _)| body))
        .find(|body| body.starts_with("yardd = "))
        .expect("the Mac section has no worker.toml");
    let config = yard::worker::WorkerConfig::parse(toml, Path::new("/Users/owner/yard")).unwrap();
    assert!(config.only_marked);
    assert!(config.url.is_some());
    assert_eq!(config.host, "mac");
    assert!(!config.runner.starts_with("/run"), "{:?}", config.runner);
    assert_eq!(
        config.token_file,
        Path::new("/Users/owner/yard/worker.token")
    );
    // A clone made by the section's command keeps no helper, token or
    // password in its config: `-c` lasts for that one git process.
    assert!(!section.contains("git config credential"));
    let plists: Vec<_> = walk(&root.join("deploy"))
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "plist"))
        .collect();
    assert!(plists.is_empty(), "{plists:?}");
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// The review worker runs as `yard-review` with its 0600 token file, and its
/// runner as `yard-review-run` with no token (identities.md ticket 6).
#[test]
fn the_review_worker_and_its_runner_run_as_their_own_users() {
    let unit = section_of("yard-review-worker.service", "Unit");
    assert!(
        unit.contains(&"Requires=yard-review-runner.service".to_string()),
        "{unit:?}"
    );
    let worker = section_of("yard-review-worker.service", "Service");
    for line in [
        "User=yard-review",
        "Environment=YARD_WORKER_CONFIG=/etc/yard/review-worker.toml",
        "ExecStart=/usr/local/bin/yard worker",
    ] {
        assert!(worker.contains(&line.to_string()), "no {line}: {worker:?}");
    }
    let runner = section_of("yard-review-runner.service", "Service");
    for line in [
        "User=yard-review-run",
        "Group=yard-review",
        "RuntimeDirectory=yard-review-runner",
        "ExecStart=/usr/local/bin/yard runner --confined",
    ] {
        assert!(runner.contains(&line.to_string()), "no {line}: {runner:?}");
    }
    assert!(
        !runner
            .iter()
            .any(|line| line.contains("TOKEN") || line.contains("token")),
        "{runner:?}"
    );
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    for needed in [
        "yard review trust-on",
        "yard token issue --identity worker:review",
        "install -m 600 -o yard-review -g yard-review <token-file> /etc/yard/review.token",
        "runner = \"/run/yard-review-runner/runner.sock\"",
    ] {
        assert!(text.contains(needed), "INSTALL.md lacks {needed:?}");
    }
}

/// A check opens more files than systemd's default soft limit of 1024: yard's
/// own store and worker tests fail with "Too many open files" under it.
#[test]
fn the_worker_and_the_runner_raise_the_open_file_limit() {
    for unit in ["yard-worker.service", "yard-runner.service"] {
        let service = section_of(unit, "Service");
        assert!(
            service.contains(&"LimitNOFILE=65536:524288".to_string()),
            "{unit}: {service:?}"
        );
    }
}

/// A lane host whose `yardd` is elsewhere has no `yard.toml`: the section
/// for it issues the worker's token through `yardd`, keeps the socket group
/// empty, gives the worker a git identity, opens the lane home to the
/// worker's group for `statvfs`, clones with a read token passed on stdin,
/// and checks by hand.
#[test]
fn a_lane_host_with_yardd_elsewhere_is_installed_in_one_place() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"))
            .unwrap();
    let from = text
        .find("### A lane host with `yardd` elsewhere")
        .expect("INSTALL.md has no section for a lane host with yardd elsewhere");
    let section = &text[from..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let at = |needle: &str| {
        section
            .find(needle)
            .unwrap_or_else(|| panic!("the section lacks {needle:?}"))
    };
    for needed in [
        "sudo groupadd --system yard-clients",
        "sudo -u \"$user\" -H git config --global user.name",
        "sudo chmod 710 /var/lib/yard-lane",
        "--shell /bin/bash yard-lane",
        "sudo passwd -l yard-lane",
        "Environment=TMPDIR=",
        "check_env",
        "stat -f /var/lib/yard-lane/worktrees",
        "ls /var/lib/yard-lane/clones",
    ] {
        at(needed);
    }
    assert!(
        !section.contains("usermod -aG yard-clients"),
        "the group stays empty"
    );
    // Issue, write both files, start the worker, then revoke the old id.
    assert!(at("yard token issue --identity worker:<host>") < at("/etc/yard/<host>-worker.token"));
    assert!(at("/etc/yard/<host>-worker.token") < at("/etc/yard/worker.token"));
    assert!(at("/etc/yard/worker.token") < at("systemctl enable --now yard-runner yard-worker"));
    // The read token is minted as the worker and read from stdin by the lane
    // user's shell, never put in argv.
    let mint = at("yard gh-token --read-only --repo owner/name");
    let read = at("read -r YARD_GIT_TOKEN");
    assert!(mint < read);
    assert!(section[mint..read].contains('|'), "the token is not piped");
    assert!(!section.contains("credential.helper=!yard --config"));
    // Section 10's table takes the lane home's mode.
    assert!(text.contains(
        "| `/var/lib/yard-lane`: the lane user's home | the lane user's home (section 2) | `yard-lane`, group `yard-worker` | 0710 |"
    ));
    assert!(!text.contains("chmod 700 /var/lib/yard /var/lib/yard-lane"));
}
