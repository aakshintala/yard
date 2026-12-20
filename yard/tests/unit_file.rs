//! The Mac's install section of `deploy/INSTALL.md`, whose config is parsed
//! with the crate's own types. The rest of the shipped units and install
//! text is checked as plain text by `scripts/repo-checks.sh` (its `deploy`
//! check), which `tests/repo_checks_script.rs` runs.

use std::path::Path;

/// The Mac's install (worker.md, ticket W7): the worker and runner are started
/// by hand with the commands given, its `worker.toml` as written parses and
/// takes only marked tickets, reaches `yardd` by URL and puts the runner's
/// socket where macOS can make it; and its clone stores no credential. That
/// no launchd plist ships is `scripts/repo-checks.sh`'s to check.
#[test]
fn the_mac_is_started_by_hand_with_a_config_that_parses() {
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
        "the lease is a timer for an honest job and not a control. yardd's host's two users make it binding there."
    ));
    let toml = section
        .split("```toml\n")
        .filter_map(|block| block.split_once("```").map(|(body, _)| body))
        .find(|body| body.starts_with("yardd = "))
        .expect("the Mac section has no worker.toml");
    let config = yard::worker::WorkerConfig::parse(toml, Path::new("/Users/owner/yard")).unwrap();
    // D-1253-1: the Mac is a full worker barred from outside text by its
    // account, not by the mark.
    assert!(config.owner_account);
    assert!(!config.only_marked);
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
}
