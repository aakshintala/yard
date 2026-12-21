//! The Mac's install section of `deploy/INSTALL.md`, whose config is parsed
//! with the crate's own types. The rest of the shipped units and install
//! text is checked as plain text by `scripts/repo-checks.sh` (its `deploy`
//! check), which `tests/repo_checks_script.rs` runs.

use std::path::Path;

/// The Mac's install (worker.md, t-1254): the worker and runner are launchd
/// daemons as their own users, its `worker.toml` as written parses and takes
/// any ticket, reaches `yardd` by URL, refuses the harnesses that log in only
/// through a login session, and puts the runner's socket where macOS can make
/// it; and its clone stores no credential. The plists' own text is
/// `scripts/repo-checks.sh`'s to check.
#[test]
fn the_mac_runs_its_own_users_under_launchd_with_a_config_that_parses() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("deploy/INSTALL.md")).unwrap();
    let from = text
        .find("## 11. The Mac as a lane host")
        .expect("INSTALL.md has no section for the Mac");
    let section = &text[from..];
    let section = &section[..section[1..]
        .find("\n## ")
        .map_or(section.len(), |at| at + 1)];
    for needed in [
        "sudo sh deploy/macos/install-users.sh",
        "deploy/launchd/dev.yard.runner.plist",
        "deploy/launchd/dev.yard.fiber-hub.plist",
        "sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.fiber-hub.plist",
        "fiber hub serve --installed",
        "fiber login codex --device",
        "sh -s -- --no-path'",
        "~/.fiber/credentials/codex/",
        "sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.worker.plist",
        "sudo sh deploy/macos/check-lane.sh --app",
        "worker_token = \"/etc/yard/mac-worker.token\"",
        "yard ticket mark <id> host:mac",
        "-c credential.helper= -c \"credential.helper=!/usr/local/bin/yard credential\"",
        "CLAUDE_CODE_OAUTH_TOKEN=<token>",
        "Do not turn on auto-login",
    ] {
        assert!(section.contains(needed), "the Mac section lacks {needed:?}");
    }
    for script in [
        "deploy/macos/install-users.sh",
        "deploy/macos/check-lane.sh",
    ] {
        assert!(root.join(script).is_file(), "{script} is missing");
    }
    // Each fenced block the section gives, without the step's indent.
    let blocks = |fence: &str| -> Vec<String> {
        section
            .split(fence)
            .skip(1)
            .filter_map(|block| block.split_once("```").map(|(body, _)| body))
            .map(|body| {
                body.lines()
                    .map(|line| line.strip_prefix("   ").unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    };
    let tomls = blocks("```toml\n");
    // The network API the Mac's git and jobs call: enabled on the box, behind
    // HTTPS, with a token `yardd` issued, not one `openssl` made, since the
    // API accepts only issued tokens.
    let console = tomls
        .iter()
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
    // On the Mac: the binary is installed before the daemons start, the
    // users exist before the token is installed, and the clone's parent
    // exists before `git clone`.
    let at = |needle: &str| {
        section
            .find(needle)
            .unwrap_or_else(|| panic!("no {needle:?}"))
    };
    assert!(
        at("install -m 755 target/release/yard /usr/local/bin/yard")
            < at("launchctl bootstrap system")
    );
    assert!(at("install-users.sh") < at("/var/lib/yard-worker/worker.token\n"));
    assert!(
        at("install -d -o yard-lane -g yard-lane -m 0700 /var/lib/yard-lane/clones/owner")
            < at("clone https://github.com/owner/name.git")
    );
    // The lease binds on the Mac, and the worker's capacity says so.
    assert!(section.contains("outlives a lost worker by no more than the lease"));
    assert!(section.contains("(`split`)"));
    let toml = tomls
        .iter()
        .find(|body| body.starts_with("yardd = "))
        .expect("the Mac section has no worker.toml");
    let config = yard::worker::WorkerConfig::parse(toml, Path::new("/etc/yard")).unwrap();
    assert!(!config.only_marked);
    assert_eq!(config.refuse_harness, ["muse"]);
    let path: Vec<_> = config.path.split(':').collect();
    assert!(path.contains(&"/var/lib/yard-lane/.local/bin"));
    assert!(
        path.iter().position(|p| *p == "/usr/sbin").unwrap()
            < path.iter().position(|p| *p == "/usr/bin").unwrap()
    );
    assert!(config.url.is_some());
    assert_eq!(config.host, "mac");
    assert!(!config.runner.starts_with("/run"), "{:?}", config.runner);
    assert!(config.runner.starts_with("/var/lib/yard-lane/run"));
    assert_eq!(
        config.token_file,
        Path::new("/var/lib/yard-worker/worker.token")
    );
    assert_eq!(
        config.lease.as_deref(),
        Some(Path::new("/var/lib/yard-worker/lease"))
    );
    assert!(config.clones.starts_with("/var/lib/yard-lane"));
    // A clone made by the section's command keeps no helper, token or
    // password in its config: `-c` lasts for that one git process.
    assert!(!section.contains("git config credential"));
}

/// The hub stays in the foreground under launchd, as the lane account and
/// with the same Fiber home the driver and readiness probe use.
#[test]
fn the_mac_hub_daemon_needs_no_login_session() {
    let plist = include_str!("../deploy/launchd/dev.yard.fiber-hub.plist");
    for required in [
        "<key>Label</key>\n  <string>dev.yard.fiber-hub</string>",
        "<key>UserName</key>\n  <string>yard-lane</string>",
        "<key>GroupName</key>\n  <string>yard-worker</string>",
        "<string>/var/lib/yard-lane/.local/bin/fiber</string>",
        "<string>hub</string>\n    <string>serve</string>\n    <string>--installed</string>",
        "<key>HOME</key>\n    <string>/var/lib/yard-lane</string>",
        "<key>FIBER_HOME</key>\n    <string>/var/lib/yard-lane/.fiber</string>",
        "<key>RunAtLoad</key>\n  <true/>",
        "<key>KeepAlive</key>\n  <true/>",
        "<key>AbandonProcessGroup</key>\n  <true/>",
        "/usr/local/bin:/usr/sbin:/usr/bin:/bin",
        "/var/lib/yard-lane/log/fiber-hub.log",
    ] {
        assert!(plist.contains(required), "hub plist lacks {required:?}");
    }
}
