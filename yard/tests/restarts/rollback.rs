//! A deploy of a second build and a rollback of it, from the `yard` command to
//! the real update helper on the stand-in host of `host.py`, with a ticket
//! open throughout (t-2596). Linux only: the helper on yardd's host is.
//!
//! Edit it for: a case that changes the build yardd and its worker run.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::Duration;

use yard::ports::job_runner::JobKind;

use super::deploy::yard;
use super::hermetic;
use super::pass::{Held, Model, Pass};

/// How long one deploy or rollback may take before the case fails.
const ENDS_WITHIN: Duration = Duration::from_secs(120);

/// `host.py serve`: closing its stdin stops the services it started.
struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn script() -> std::process::Command {
    let mut command = hermetic::command("python3");
    command.arg("-I").arg(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/restarts/host.py"
    ));
    command
}

/// A second commit on the remote's main, to deploy; its hash.
fn second_commit(clone: &Path) -> String {
    let git = |args: &[&str]| {
        let out = hermetic::command(hermetic::git())
            .arg("-C")
            .arg(clone)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    fs::write(clone.join("NEWS"), "a second build\n").unwrap();
    git(&["add", "NEWS"]);
    git(&["commit", "-q", "-m", "second"]);
    git(&["push", "-q", "origin", "main"]);
    git(&["rev-parse", "HEAD"])
}

/// The build the yardd on `socket` says it runs.
fn running(socket: &Path) -> Option<String> {
    let mut peer = UnixStream::connect(socket).ok()?;
    peer.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    peer.write_all(b"{\"build\":true}\n").ok()?;
    let mut line = String::new();
    BufReader::new(peer).read_line(&mut line).ok()?;
    let answer: serde_json::Value = serde_json::from_str(&line).ok()?;
    Some(answer["build"].as_str()?.to_string())
}

/// `yard <args>`, which must succeed; what it printed.
fn said(pass: &Pass, args: &[&str]) -> String {
    let out = yard(pass, args);
    assert!(out.status.success(), "yard {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Run the deploy command `args`, wait for that deploy to end, and check that
/// yardd and the host's worker are then of `build`. The last status.
fn moves_to(pass: &Pass, args: &[&str], name: &str, build: &str) -> String {
    said(pass, args);
    let root = pass.rig.yard.root.path();
    let mut status = String::new();
    let ended = pass.rig.yard.wait_for(
        ENDS_WITHIN,
        || {
            let out = yard(pass, &["deploy", "status"]);
            status = String::from_utf8_lossy(&out.stdout).into_owned();
            status.starts_with(name) && status.contains("ended: ")
        },
        || {},
    );
    let logs = || {
        let helper = fs::read_to_string(root.join("host/host.log")).unwrap_or_default();
        let result = fs::read_to_string(root.join("host/update/result.json")).unwrap_or_default();
        format!(
            "{status}\nhelper:\n{helper}\nresult: {result}\n{}",
            pass.logs()
        )
    };
    assert!(ended, "{args:?} never ended\n{}", logs());
    assert_eq!(
        running(&root.join("yardd.sock")).as_deref(),
        Some(build),
        "yardd after {args:?}\n{}",
        logs()
    );
    let worker = format!("lane-host: build {build}");
    assert!(status.contains(&worker), "no `{worker}` in\n{}", logs());
    status
}

#[test]
fn a_rollback_after_a_deploy_leaves_an_open_ticket_to_finish_on_the_old_build() {
    let mut pass = Pass::new("rollback", Held::Check, Model::default());
    let root = pass.rig.yard.root.path().to_path_buf();
    let commit = second_commit(&pass.rig.dir().join("clones/example/widgets"));

    let laid = script()
        .arg("lay")
        .arg(&root)
        .arg(env!("CARGO_BIN_EXE_yard"))
        .arg(env!("CARGO_BIN_EXE_yardd"))
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/briefs"))
        .arg(&commit)
        .output()
        .unwrap();
    assert!(laid.status.success(), "host.py lay: {laid:?}");
    let digest = String::from_utf8(laid.stdout).unwrap().trim().to_string();
    pass.code_host
        .release(&commit, &root.join("host/release/yard.zip"), &digest);

    // yardd and the worker read the installed briefs and run the installed
    // `yard`, which the helper replaces.
    let briefs = concat!(env!("CARGO_MANIFEST_DIR"), "/briefs");
    pass.rig.yard.edit_config(|text| {
        assert!(text.contains(briefs));
        text.replace(briefs, root.join("host/briefs").to_str().unwrap())
    });
    let config = pass.rig.dir().join("worker.toml");
    let text = fs::read_to_string(&config).unwrap();
    let installed = root.join("host/bin/yard");
    let mut text = text.replace(env!("CARGO_BIN_EXE_yard"), installed.to_str().unwrap());
    text += &format!("url = \"http://{}\"\n", pass.rig.yard.listen());
    fs::write(&config, text).unwrap();
    let gitconfig = root.join("host/gitconfig");
    fs::write(
        &gitconfig,
        "[user]\n\tname = yard worker\n\temail = worker@example.invalid\n",
    )
    .unwrap();

    let log = fs::File::create(root.join("host/host.log")).unwrap();
    let _host = Host(
        script()
            .arg("serve")
            .arg(&root)
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/deploy/yard-update.py"
            ))
            .arg(&pass.code_host.url)
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .env(
                "YARD_TEST_START_SPACING_MS",
                super::START_SPACING.as_millis().to_string(),
            )
            .env(
                "YARD_TEST_UPDATE_RESULT",
                root.join("host/update/result.json"),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    pass.wait("yardd to listen", || {
        pass.rig.yard.log().contains("console listening on")
    });
    pass.rig.wait_registered();

    let old = running(&root.join("yardd.sock")).unwrap();
    let ticket = pass.ticket();
    pass.held(ticket, JobKind::Check);

    let mut backup = String::new();
    pass.wait("a backup to rehearse on", || {
        // One that yardd makes by itself may be running.
        let out = yard(&pass, &["backup", "now"]);
        backup = String::from_utf8_lossy(&out.stdout).into_owned();
        out.status.success()
    });
    let deployed = moves_to(
        &pass,
        &["deploy", "start", &commit, "--units-by-hand"],
        "deploy-1",
        &commit[..12],
    );
    let passed = "\nRehearsal passed: total ";
    assert!(deployed.contains(passed), "{deployed}");
    let backup = backup.lines().next().unwrap();
    assert!(deployed.contains(backup), "no {backup} in {deployed}");
    assert!(!root.join("yard-rehearsal").exists());
    let back = moves_to(
        &pass,
        &["deploy", "rollback", "--units-by-hand"],
        "deploy-2",
        &old,
    );
    assert!(!back.contains("ehears"), "{back}");
    assert_eq!(pass.standing(ticket), None, "{}", pass.report(ticket));

    pass.open();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
}
