//! Doctor checks that each activating role's tools are installed and signed
//! in where its activations run (`docs/design/harness.md`, "How config names
//! a tool, and what it refuses"), and that a role on Fiber has a home it can
//! start from ("A role on Fiber" there).

use std::io::{BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::Check;
use crate::activations::machine_key;
use crate::config::{Config, Role, role_tools};
use crate::store::Store;
use crate::worker::protocol::{Message, ToolReport};
use crate::worker::runner::probe_tool;

/// How long to wait for a runner's answer: longer than its login command may
/// take.
const WAIT: Duration = Duration::from_secs(60);

/// One line per activating role and tool it can reach. A role with an
/// `account` asks its own runner; another asks `lane`, this host's runner.
/// Without either, doctor probes locally only when it runs as yardd's user.
/// `store`, when yardd has made one, says which tools have a passing
/// activation check on this host.
pub(super) fn checks(config: &Config, lane: Option<&Path>, store: Option<&Store>) -> Vec<Check> {
    checks_with_daemon_user(config, lane, store, || daemon_user(config))
}

fn daemon_user(config: &Config) -> Result<u32, String> {
    let stream = UnixStream::connect(&config.service.socket)
        .map_err(|e| format!("cannot reach yardd: {e}"))?;
    crate::worker::runner::peer_ids(stream.as_raw_fd())
        .map(|(uid, _)| uid)
        .ok_or_else(|| "cannot determine yardd's user".to_string())
}

fn checks_with_daemon_user(
    config: &Config,
    lane: Option<&Path>,
    store: Option<&Store>,
    daemon_user: impl Fn() -> Result<u32, String>,
) -> Vec<Check> {
    let mut checks = Vec::new();
    for (name, role) in config.activating_roles() {
        let socket = role.runner_socket().or(lane.map(Path::to_path_buf));
        for (harness, _) in role_tools::reached(config, role) {
            let Some(settings) = config.harness.get(harness) else {
                continue;
            };
            let program = &settings.program;
            let models = match harness::Driver::named(harness) {
                Some(harness::Driver::Fiber) => role_tools::models_on(config, role, harness),
                _ => Vec::new(),
            };
            let label = format!("[roles.{name}] {harness} tool");
            let whose = match (&role.account, &socket) {
                (Some(account), _) => format!("the account {account}"),
                (None, Some(_)) => "the lane runner's account".to_string(),
                (None, None) => "this user's account".to_string(),
            };
            let report = match &socket {
                Some(socket) => ask(socket, harness, program, &models)
                    .map_err(|e| format!("cannot check: {}: {e}", socket.display())),
                None => match daemon_user() {
                    // SAFETY: geteuid cannot fail.
                    Ok(uid) if uid == unsafe { libc::geteuid() } => Ok(probe_tool(
                        harness,
                        program,
                        &config.jobs.path,
                        &models,
                        None,
                    )),
                    Ok(_) => Err("tool unknown: doctor is not running as yardd's user".to_string()),
                    Err(why) => Err(format!("tool unknown: {why}")),
                },
            };
            let mut check = line(label, harness, program, &whose, report);
            let extras = unpassed_notes(config, store, role, harness);
            if !extras.is_empty() {
                let extra = extras.join("; ");
                check.note = Some(match check.note.take() {
                    Some(note) => format!("{note}; {extra}"),
                    None => extra,
                });
            }
            checks.push(check);
        }
    }
    checks
}

/// What doctor says when no activation check has passed `harness` where the
/// role may run, so a role switched there is held until one does: on this
/// host (a role with no placement runs here, with or without an account), and
/// for the account of each other machine the role may be placed on, whose
/// pass is stored under its own key (`activations::machine_key`). Nothing is
/// said when no check is set, since none runs.
fn unpassed_notes(
    config: &Config,
    store: Option<&Store>,
    role: &Role,
    harness: &str,
) -> Vec<String> {
    let Some(store) = store else {
        return Vec::new();
    };
    if !config
        .jobs
        .activation_check
        .as_deref()
        .is_some_and(|check| !check.is_empty())
    {
        return Vec::new();
    }
    let unpassed = |key: &str| match store.tool_check(key, harness) {
        Ok(kept) => kept.passed.is_none(),
        Err(_) => false,
    };
    let mut notes = Vec::new();
    if unpassed(&config.service.host) {
        notes.push(format!(
            "no activation check has passed {harness} on this host: a role on it is held until one does"
        ));
    }
    for (host, machine) in &role.machines {
        let key = machine_key(host, &machine.account, &machine.policy_digest);
        if unpassed(&key) {
            notes.push(format!(
                "no activation check has passed {harness} for account {} on {host}: a role placed there is held until one does",
                machine.account
            ));
        }
    }
    notes
}

fn line(
    label: String,
    harness: &str,
    program: &str,
    whose: &str,
    report: Result<ToolReport, String>,
) -> Check {
    let (result, note) = match report {
        Err(why) => (Ok(()), why),
        Ok(ToolReport { found: false, .. }) => (
            Err(format!("program {program} is missing in {whose}")),
            String::new(),
        ),
        Ok(ToolReport {
            home: Some(Err(why)),
            ..
        }) => (Err(format!("in {whose}: {why}")), String::new()),
        Ok(ToolReport {
            home: Some(Ok(())), ..
        }) => (
            Ok(()),
            format!("clean Fiber home with a login and a hub, in {whose}"),
        ),
        Ok(ToolReport {
            signed_in: Some(false),
            ..
        }) => (
            Err(format!("{harness}'s login is missing in {whose}")),
            String::new(),
        ),
        Ok(ToolReport {
            signed_in: Some(true),
            ..
        }) => (Ok(()), format!("signed in, in {whose}")),
        Ok(ToolReport {
            signed_in: None, ..
        }) => (
            Ok(()),
            format!("login unknown: {harness} could not be asked"),
        ),
    };
    Check {
        note: Some(note).filter(|note| !note.is_empty()),
        ..Check::new(label, result)
    }
}

fn ask(
    socket: &Path,
    harness: &str,
    program: &str,
    models: &[String],
) -> Result<ToolReport, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(WAIT))
        .map_err(|e| e.to_string())?;
    let call = Message::Tool {
        id: 1,
        harness: harness.to_string(),
        program: program.to_string(),
        models: models.to_vec(),
    };
    stream
        .write_all(call.line().as_bytes())
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    loop {
        match crate::worker::read(&mut reader).map_err(|e| e.to_string())? {
            Some(Message::Reply { id: 1, ok }) => {
                return serde_json::from_value(ok).map_err(|e| e.to_string());
            }
            Some(Message::Error { id: 1, error }) => return Err(error.message),
            Some(_) => continue,
            None => return Err("the runner closed the connection".to_string()),
        }
    }
}

#[cfg(test)]
mod tests;
