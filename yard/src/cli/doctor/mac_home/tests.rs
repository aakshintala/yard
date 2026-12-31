use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::thread;

use super::*;
use crate::config::testing;

/// yardd's build socket, answering one asker with `build`.
fn yardd(path: &Path, build: &'static str) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        reader.read_line(&mut String::new()).unwrap();
        writeln!(reader.get_mut(), "{{\"build\":\"{build}\"}}").unwrap();
    })
}

fn uid(name: &str) -> Option<u32> {
    match name {
        "root" => Some(0),
        "yard" => Some(301),
        "yard-worker" => Some(302),
        "yard-lane" => Some(303),
        "yard-review" => Some(304),
        "yard-review-run" => Some(305),
        _ => None,
    }
}

/// launchd with every service loaded and in its account, but for: the lane
/// runner, not loaded; the worker, running as the lane user; and the review
/// pair's runner, which cannot be asked.
fn launchd(program: &str, args: &[&str]) -> Result<String, String> {
    if program == "ps" {
        // The worker's process.
        return Ok("  303\n".to_string());
    }
    let label = args[1].strip_prefix("system/").unwrap();
    let user = match label {
        "dev.yard.yardd" => "yard",
        "dev.yard.worker" => return Ok("x = {\n\tpid = 42\n}\n".to_string()),
        "dev.yard.runner" => {
            return Err("Could not find service \"dev.yard.runner\" in domain".to_string());
        }
        "dev.yard.review-worker" => "yard-review",
        "dev.yard.review-runner" => return Err("Operation not permitted".to_string()),
        "dev.yard.update" => return Ok("x = {\n\tstate = waiting\n}\n".to_string()),
        other => panic!("unexpected {other}"),
    };
    Ok(format!("x = {{\n\tusername = {user}\n}}\n"))
}

fn line<'a>(checks: &'a [Check], name: &str) -> &'a Check {
    let found = checks.iter().find(|check| check.name == name);
    found.unwrap_or_else(|| panic!("no line {name}"))
}

#[test]
fn services_builds_and_tools_of_a_mac_home() {
    let dir = crate::cli::doctor::tests::temp_dir("mac-home-checks");
    let path = crate::cli::doctor::tests::install(&dir);
    let mut config = Config::load(&path).unwrap();
    config.service.socket = dir.join("d.sock");
    config.roles = None;
    let host = Host {
        run: &launchd,
        uid: &uid,
        daemons: dir.join("daemons"),
        review_config: dir.join("no-review-worker.toml"),
    };
    let status = Ok(serde_json::json!({"hosts": []}));
    let server = yardd(&config.service.socket, "123456789abc");
    let found = checks(&config, None, &status, &host);
    server.join().unwrap();

    let problem = |name: &str| line(&found, name).problem.as_deref();
    assert_eq!(problem("service dev.yard.yardd"), None);
    assert_eq!(problem("service dev.yard.update"), None);
    assert_eq!(problem("service dev.yard.runner"), Some("not loaded"));
    assert_eq!(
        problem("service dev.yard.worker"),
        Some("runs as user 303, not yard-worker (302)")
    );
    for name in ["service dev.yard.review-runner", "review runner build"] {
        let check = line(&found, name);
        assert_eq!(check.problem, None);
        let note = check.note.as_deref().unwrap();
        assert!(note.starts_with("cannot check: "), "{note}");
    }
    assert!(!found.iter().any(|check| check.name.contains("fiber-hub")));

    // A worker on another build, and a role on a tool a Mac home does not
    // support.
    let other = Ok("abcdef012345");
    let daemon = Ok("123456789abc".to_string());
    assert_eq!(
        compared("worker".to_string(), other, &daemon)
            .problem
            .as_deref(),
        Some("build abcdef012345 differs from yardd's 123456789abc")
    );
    std::fs::write(
        dir.join("charter.md"),
        format!("# Coordinator\n{}", testing::MAY_DECIDE),
    )
    .unwrap();
    testing::authority_file(&dir);
    testing::rules_file(&dir);
    let mut toml = std::fs::read_to_string(&path).unwrap();
    for key in [
        "authority = \"authority.md\"",
        "auto_mode_rules = \"auto-mode.json\"",
    ] {
        toml = toml.replacen(&format!("\n# {key}\n"), &format!("\n{key}\n"), 1);
    }
    toml.push_str(
        "\n[roles.coordinator]\ncharter = \"charter.md\"\nmodel = { model = \"model-a\", \
         effort = \"medium\", family = \"family-a\" }\nactivations = true\n",
    );
    std::fs::write(&path, toml).unwrap();
    let mut config = Config::load(&path).unwrap();
    // The role's model, served by a tool that cannot sign in on a Mac home.
    let tool = config.harness.remove("claude").unwrap();
    config.harness.insert("grok".to_string(), tool);
    let found = unsupported(&config);
    let found = crate::cli::doctor::failures(&found).unwrap();
    assert!(found.contains("grok is not supported there"), "{found}");
    let _ = std::fs::remove_dir_all(dir);
}
