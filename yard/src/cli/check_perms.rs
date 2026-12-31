//! `yard check-perms`: every path `yardd` relies on, with its owner and
//! mode against what `deploy/INSTALL.md`'s table of paths says. Meant to
//! run as root on the box; on a single-host install, or a Mac that only does
//! work, the box-only lines print as skipped. A Mac home (identities.md
//! section 3) is checked in full.
//!
//! Holds: `yard check-perms`: each path's owner and mode against
//! `deploy/INSTALL.md` section 10.
//!
//! Edit it for: A path `yardd` relies on to keep lanes out.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use clap::Parser;

use crate::config::Config;
use crate::worker::WorkerConfig;

/// Where the box keeps the App keys systemd loads (INSTALL.md section 5).
pub(crate) const CREDENTIALS: &str = "/etc/yard/credentials";

/// The users INSTALL.md makes. `yard-role-<name>` is matched by prefix.
pub const YARD: &str = "yard";
pub const LANE: &str = "yard-lane";
pub const WORKER: &str = "yard-worker";
pub const ROOT: &str = "root";
/// The folder of a Mac home's socket (identities.md section 3).
const CLIENTS: &str = "yard-clients";
/// Groups a role account of a Mac home is never in, beside other roles'.
const MAC_FORBIDDEN: [&str; 8] = [
    YARD,
    WORKER,
    LANE,
    "yard-review",
    "yard-review-run",
    "staff",
    "admin",
    "wheel",
];

/// Whether `path` carries an access list, asked only on a Mac home.
pub type AccessList<'a> = &'a dyn Fn(&Path) -> Result<bool, String>;

/// Ask `ls -lde`, which prints each entry of an access list on a line of its
/// own, numbered, under the file's.
fn has_access_list(path: &Path) -> Result<bool, String> {
    let output = std::process::Command::new("/bin/ls")
        .arg("-lde")
        .arg(path)
        .output()
        .map_err(|error| format!("cannot run ls: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .skip(1)
        .any(|line| {
            line.trim_start()
                .split_once(':')
                .is_some_and(|(n, _)| n.parse::<u32>().is_ok())
        }))
}
pub(crate) const ROLE_PREFIX: &str = "yard-role-";

/// Users and groups by name and id: the system's, or a test's.
pub trait Accounts {
    /// A user's uid and primary gid.
    fn user(&self, name: &str) -> Option<(u32, u32)>;
    fn group(&self, name: &str) -> Option<u32>;
    fn user_name(&self, uid: u32) -> Option<String>;
    fn group_name(&self, gid: u32) -> Option<String>;
    fn home(&self, _name: &str) -> Option<PathBuf> {
        None
    }
    fn groups(&self, _name: &str) -> Option<Vec<u32>> {
        None
    }
}

/// The system's users and groups.
pub(crate) struct System;

impl Accounts for System {
    fn user(&self, name: &str) -> Option<(u32, u32)> {
        crate::accounts::user(name)
    }
    fn group(&self, name: &str) -> Option<u32> {
        crate::accounts::group(name)
    }
    fn user_name(&self, uid: u32) -> Option<String> {
        crate::accounts::user_name(uid)
    }
    fn group_name(&self, gid: u32) -> Option<String> {
        crate::accounts::group_name(gid)
    }
    fn home(&self, name: &str) -> Option<PathBuf> {
        crate::accounts::home(name)
    }
    fn groups(&self, name: &str) -> Option<Vec<u32>> {
        crate::accounts::groups(name)
    }
}

/// What one path's check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// What the path has, where it differs from what is expected.
    Mismatch(String),
    /// Why it could not be checked: no such path, no access, no such user.
    CannotCheck(String),
    /// An optional path that is not configured, and why.
    Skipped(String),
}

/// One printed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub(crate) path: Option<PathBuf>,
    /// `owner mode`, or `owner:group mode` for the socket.
    pub(crate) expected: String,
    pub outcome: Outcome,
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = match &self.path {
            Some(path) => format!("{} {}", self.label, path.display()),
            None => self.label.clone(),
        };
        match &self.outcome {
            Outcome::Ok => write!(f, "ok    {at}: {}", self.expected),
            Outcome::Mismatch(found) => {
                write!(f, "FAIL  {at}: {found}, expected {}", self.expected)
            }
            Outcome::CannotCheck(why) => write!(f, "cannot check: {at}: {why}"),
            Outcome::Skipped(why) => write!(f, "skip  {at}: {why}"),
        }
    }
}

/// Who a path must belong to.
enum Owner {
    User(&'static str),
    Named(String),
    /// Any `yard-role-<name>`.
    Role,
}

impl Owner {
    fn shown(&self) -> String {
        match self {
            Owner::User(name) => name.to_string(),
            Owner::Named(name) => name.clone(),
            Owner::Role => format!("{ROLE_PREFIX}<name>"),
        }
    }
}

/// One path and what it should be.
struct Want {
    label: String,
    path: PathBuf,
    owner: Owner,
    /// The group, by gid, and how it is shown; only the socket has one.
    group: Option<(u32, String)>,
    mode: u32,
    /// A path the caller may not be able to see: one it cannot stat is
    /// skipped, not a check it could not make.
    skip_unreadable: bool,
    /// The path must be a socket: a regular file there is no yardd.
    socket: bool,
    /// A Mac home fails an access list on it: a key, the store or a token.
    secret: bool,
}

fn skipped(label: &str, path: Option<&Path>, expected: String, why: &str) -> Line {
    Line {
        label: label.to_string(),
        path: path.map(Path::to_path_buf),
        expected,
        outcome: Outcome::Skipped(why.to_string()),
    }
}

/// Every path, in INSTALL.md's order. `worker` is the box's worker config,
/// when given; `credentials` is the directory the keys are loaded from.
/// `mac_home` is given on a Mac home, where the keys are `yard`'s.
pub fn lines(
    config: &Config,
    worker: Option<&WorkerConfig>,
    credentials: &Path,
    accounts: &dyn Accounts,
    mac_home: Option<AccessList>,
) -> Vec<Line> {
    let user = |name: &'static str| Owner::User(name);
    let plain = |label: &str, path: &Path, owner: Owner, mode: u32| Want {
        label: label.to_string(),
        path: path.to_path_buf(),
        owner,
        group: None,
        mode,
        skip_unreadable: false,
        socket: false,
        secret: false,
    };
    let secret = |label: &str, path: &Path, owner: Owner, mode: u32| Want {
        secret: true,
        ..plain(label, path, owner, mode)
    };
    let check = |want: Want, accounts: &dyn Accounts| check(want, accounts, mac_home);
    let mut out = Vec::new();
    let store_dir = config.database.parent().unwrap_or(Path::new("/"));
    out.push(check(
        secret("store directory", store_dir, user(YARD), 0o700),
        accounts,
    ));
    out.push(check(
        secret("store", &config.database, user(YARD), 0o600),
        accounts,
    ));
    out.push(check(
        secret("backups", &config.service.backup_dir, user(YARD), 0o700),
        accounts,
    ));

    // The socket's group is `socket_group`, else `yard`'s own.
    let socket = &config.service.socket;
    let group = match &config.service.socket_group {
        Some(name) => accounts
            .group(name)
            .map(|gid| (gid, name.clone()))
            .ok_or_else(|| format!("no group {name} ([service] socket_group)")),
        None => accounts
            .user(YARD)
            .map(|(_, gid)| (gid, accounts.group_name(gid).unwrap_or(gid.to_string())))
            .ok_or_else(|| format!("no {YARD} user")),
    };
    out.push(match group {
        Ok(group) => check(
            Want {
                group: Some(group),
                socket: true,
                ..plain("socket", socket, user(YARD), 0o660)
            },
            accounts,
        ),
        Err(why) => Line {
            label: "socket".to_string(),
            path: Some(socket.clone()),
            expected: format!("{YARD}:<group> 0660"),
            outcome: Outcome::CannotCheck(why),
        },
    });

    if let Some(access_list) = mac_home {
        // SQLite's log holds the latest writes.
        let mut log = config.database.clone().into_os_string();
        log.push("-wal");
        let log = PathBuf::from(log);
        if log.exists() {
            let want = secret("store log", &log, user(YARD), 0o600);
            out.push(self::check(want, accounts, Some(access_list)));
        }
    }

    let label = "credentials source directory";
    let loaded = config.github.iter().any(|github| {
        [&github.agents, &github.reviewer]
            .iter()
            .any(|app| app.key_credential.is_some())
    });
    let keys_owner = if mac_home.is_some() { YARD } else { ROOT };
    let apns = config
        .console
        .as_ref()
        .and_then(|console| console.apns_key_file.as_ref())
        .filter(|path| path.starts_with(credentials));
    out.push(match loaded || (mac_home.is_some() && apns.is_some()) {
        true => check(
            secret(label, credentials, user(keys_owner), 0o700),
            accounts,
        ),
        false => skipped(
            label,
            Some(credentials),
            format!("{keys_owner} 0700"),
            "no App has key_credential",
        ),
    });
    if mac_home.is_some() {
        // Every key the config names, and whatever else was put beside them.
        let mut keys: BTreeSet<PathBuf> = config
            .github
            .iter()
            .flat_map(|github| [&github.agents, &github.reviewer])
            .filter_map(|app| app.key_credential.as_ref())
            .map(|name| credentials.join(name))
            .chain(apns.cloned())
            .collect();
        match std::fs::read_dir(credentials) {
            Ok(entries) => keys.extend(entries.flatten().map(|entry| entry.path())),
            // With no key to look for, the line above says all there is.
            Err(_) if keys.is_empty() => {}
            Err(error) => out.push(Line {
                label: "keys".to_string(),
                path: Some(credentials.to_path_buf()),
                expected: format!("{YARD} 0400"),
                outcome: Outcome::CannotCheck(format!("cannot list them: {error}")),
            }),
        }
        for key in keys {
            let name = key.file_name().unwrap_or_default().to_string_lossy();
            out.push(check(
                secret(&format!("key {name}"), &key, user(YARD), 0o400),
                accounts,
            ));
        }
    }
    if config.github.is_none() {
        out.push(skipped("GitHub", None, String::new(), "not connected yet"));
    }

    out.push(check(
        plain(
            "worktrees root (yardd's worktrees)",
            &config.worktrees,
            user(YARD),
            0o750,
        ),
        accounts,
    ));
    let label = "worktrees root (the runner's)";
    out.push(match worker {
        Some(worker) => check(plain(label, &worker.worktrees, user(LANE), 0o700), accounts),
        None => skipped(
            label,
            None,
            format!("{LANE} 0700"),
            "no worker config given",
        ),
    });

    let mut hosts = false;
    for (name, host) in &config.hosts {
        if let Some(token) = &host.worker_token {
            hosts = true;
            let label = format!("worker token (yardd's copy, host {name})");
            // The file need not exist: the host's worker registers with its
            // issued token (identities.md, amendment 2026-12-06).
            out.push(match token.exists() {
                true => check(secret(&label, token, user(YARD), 0o600), accounts),
                false => skipped(
                    &label,
                    Some(token),
                    format!("{YARD} 0600"),
                    "not written: the worker registers with its issued token",
                ),
            });
        }
    }
    if !hosts {
        out.push(skipped(
            "worker token (yardd's copy)",
            None,
            format!("{YARD} 0600"),
            "no host has worker_token",
        ));
    }
    let label = "worker token (the worker's)";
    out.push(match worker {
        Some(worker) => check(
            secret(label, &worker.token_file, user(WORKER), 0o400),
            accounts,
        ),
        None => skipped(
            label,
            None,
            format!("{WORKER} 0400"),
            "no worker config given",
        ),
    });
    // The worker renames a rotated token over its own, so the directory
    // is the worker's: `/var/lib/yard-worker` in INSTALL.md, 0750 so the
    // runner, in the worker's group, reads the lease beside the token.
    let label = "worker token directory";
    out.push(match worker {
        Some(worker) => check(
            plain(
                label,
                worker.token_file.parent().unwrap_or(Path::new("/")),
                user(WORKER),
                0o750,
            ),
            accounts,
        ),
        None => skipped(
            label,
            None,
            format!("{WORKER} 0750"),
            "no worker config given",
        ),
    });
    let label = "worker's bare repositories";
    out.push(match worker {
        Some(worker) => check(plain(label, &worker.bare(), user(WORKER), 0o700), accounts),
        None => skipped(
            label,
            None,
            format!("{WORKER} 0700"),
            "no worker config given",
        ),
    });
    let label = "role token ([client] token_file)";
    out.push(match &config.client.token_file {
        Some(path) => check(
            Want {
                skip_unreadable: true,
                ..secret(label, path, Owner::Role, 0o600)
            },
            accounts,
        ),
        None => skipped(label, None, format!("{ROLE_PREFIX}<name> 0600"), "not set"),
    });
    for (name, role) in config.roles.iter().flatten() {
        let Some(account) = &role.account else {
            continue;
        };
        let label = format!("role {name} home");
        match accounts.home(account) {
            Some(home) => out.push(check(
                plain(&label, &home, Owner::Named(account.clone()), 0o700),
                accounts,
            )),
            None => out.push(Line {
                label,
                path: None,
                expected: format!("{account} 0700"),
                outcome: Outcome::CannotCheck(format!("no home for {account}")),
            }),
        }
        let label = format!("role {name} runner socket");
        let Some(socket) = role.runner_socket() else {
            continue;
        };
        if let (Some(_), Some(folder)) = (mac_home, socket.parent()) {
            let label = format!("role {name} socket folder");
            match accounts.group(account) {
                Some(gid) => out.push(check(
                    Want {
                        group: Some((gid, account.clone())),
                        ..plain(&label, folder, Owner::Named(account.clone()), 0o750)
                    },
                    accounts,
                )),
                None => out.push(Line {
                    label,
                    path: Some(folder.to_path_buf()),
                    expected: format!("{account}:{account} 0750"),
                    outcome: Outcome::CannotCheck(format!("no group {account}")),
                }),
            }
        }
        match accounts.group(account) {
            Some(gid) => out.push(check(
                Want {
                    group: Some((gid, account.clone())),
                    socket: true,
                    ..plain(&label, &socket, Owner::Named(account.clone()), 0o660)
                },
                accounts,
            )),
            None => out.push(Line {
                label,
                path: Some(socket),
                expected: format!("{account}:{account} 0660"),
                outcome: Outcome::CannotCheck(format!("no group {account}")),
            }),
        }
        let label = format!("role {name} groups");
        let expected = match mac_home {
            // macOS adds groups of its own, so only the wrong ones are named.
            Some(_) => format!("{account}, {CLIENTS} and none of yard's, staff or admin"),
            None => format!("{account}, yard-clients only"),
        };
        let others: Vec<u32> = config
            .roles
            .iter()
            .flatten()
            .filter_map(|(_, other)| other.account.as_ref())
            .filter(|other| *other != account)
            .filter_map(|other| accounts.group(other))
            .collect();
        let allowed = |group: u32, own: u32, clients: u32| match mac_home {
            Some(_) => {
                !others.contains(&group)
                    && !MAC_FORBIDDEN
                        .iter()
                        .any(|name| accounts.group(name) == Some(group))
            }
            None => group == own || group == clients,
        };
        let outcome = match (
            accounts.groups(account),
            accounts.group(account),
            accounts.group("yard-clients"),
        ) {
            (Some(groups), Some(own), Some(clients)) => {
                if groups.contains(&own)
                    && groups.contains(&clients)
                    && !accounts
                        .group("yard")
                        .is_some_and(|gid| groups.contains(&gid))
                    && !accounts
                        .group("yard-worker")
                        .is_some_and(|gid| groups.contains(&gid))
                    && groups.iter().all(|g| allowed(*g, own, clients))
                {
                    Outcome::Ok
                } else {
                    Outcome::Mismatch(format!(
                        "groups {:?}",
                        groups
                            .iter()
                            .map(|g| accounts.group_name(*g).unwrap_or_else(|| g.to_string()))
                            .collect::<Vec<_>>()
                    ))
                }
            }
            _ => Outcome::CannotCheck("cannot resolve account or required groups".to_string()),
        };
        out.push(Line {
            label,
            path: None,
            expected,
            outcome,
        });
    }
    out
}

fn check(want: Want, accounts: &dyn Accounts, mac_home: Option<AccessList>) -> Line {
    let expected = match &want.group {
        Some((_, group)) => format!("{}:{group} {:04o}", want.owner.shown(), want.mode),
        None => format!("{} {:04o}", want.owner.shown(), want.mode),
    };
    let line = |outcome| Line {
        label: want.label.clone(),
        path: Some(want.path.clone()),
        expected: expected.clone(),
        outcome,
    };
    let uid = match &want.owner {
        Owner::User(name) => match accounts.user(name) {
            Some((uid, _)) => Some(uid),
            None => return line(Outcome::CannotCheck(format!("no {name} user"))),
        },
        Owner::Named(name) => match accounts.user(name) {
            Some((uid, _)) => Some(uid),
            None => return line(Outcome::CannotCheck(format!("no {name} user"))),
        },
        Owner::Role => None,
    };
    let meta = match std::fs::symlink_metadata(&want.path) {
        Ok(meta) => meta,
        Err(error) if want.skip_unreadable && error.kind() != std::io::ErrorKind::NotFound => {
            return line(Outcome::Skipped(format!(
                "cannot read its owner and mode: {error}"
            )));
        }
        Err(error) => return line(Outcome::CannotCheck(error.to_string())),
    };
    if want.socket && !meta.file_type().is_socket() {
        return line(Outcome::CannotCheck(
            "not a socket: yardd is not running".to_string(),
        ));
    }
    let owner = accounts.user_name(meta.uid());
    let owner_ok = match uid {
        Some(uid) => meta.uid() == uid,
        None => owner.as_ref().is_some_and(|name| {
            name.strip_prefix(ROLE_PREFIX)
                .is_some_and(|role| !role.is_empty())
        }),
    };
    let group_ok = want
        .group
        .as_ref()
        .is_none_or(|(gid, _)| meta.gid() == *gid);
    let mode = meta.mode() & 0o7777;
    if owner_ok && group_ok && mode == want.mode {
        return match mac_home.filter(|_| want.secret).map(|ask| ask(&want.path)) {
            Some(Ok(true)) => line(Outcome::Mismatch("an access list".to_string())),
            Some(Err(why)) => line(Outcome::CannotCheck(format!("access list: {why}"))),
            Some(Ok(false)) | None => line(Outcome::Ok),
        };
    }
    let owner = owner.unwrap_or(meta.uid().to_string());
    let found = match &want.group {
        Some(_) => {
            let group = accounts
                .group_name(meta.gid())
                .unwrap_or(meta.gid().to_string());
            format!("{owner}:{group} {mode:04o}")
        }
        None => format!("{owner} {mode:04o}"),
    };
    line(Outcome::Mismatch(found))
}

/// 1 on any mismatch, else 2 on any path that could not be checked, else 0.
pub(crate) fn exit_code(lines: &[Line]) -> u8 {
    let any = |pick: fn(&Outcome) -> bool| lines.iter().any(|line| pick(&line.outcome));
    if any(|outcome| matches!(outcome, Outcome::Mismatch(_))) {
        1
    } else if any(|outcome| matches!(outcome, Outcome::CannotCheck(_))) {
        2
    } else {
        0
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "yard check-perms",
    about = "Check the owner and mode of every path yardd relies on; \
             exits 1 on a mismatch, 2 when a path could not be checked"
)]
struct Args {
    /// yardd's config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
    /// The box's worker config, for the runner's worktrees and the worker's
    /// token file. Absent, those lines are skipped.
    #[arg(long, env = "YARD_WORKER_CONFIG")]
    worker_config: Option<PathBuf>,
    /// The directory the App keys are loaded from.
    #[arg(long, default_value = CREDENTIALS)]
    credentials: PathBuf,
}

/// `yard check-perms`: print one line per path and return the exit code.
pub fn cli(args: impl IntoIterator<Item = OsString>) -> u8 {
    let args = Args::parse_from(args);
    let mut out = std::io::stdout();
    let config = match Config::load(&args.config) {
        Ok(config) => config,
        Err(error) => {
            let _ = writeln!(out, "cannot check: config: {error}");
            return 2;
        }
    };
    let worker = match args.worker_config.as_deref().map(WorkerConfig::load) {
        None => None,
        Some(Ok(worker)) => Some(worker),
        Some(Err(error)) => {
            let _ = writeln!(out, "cannot check: {error}");
            return 2;
        }
    };
    // A Mac that only does work has no account `yard`.
    let mac_home = cfg!(target_os = "macos") && System.user(YARD).is_some();
    let lines = lines(
        &config,
        worker.as_ref(),
        &args.credentials,
        &System,
        mac_home.then_some(&has_access_list as AccessList),
    );
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    exit_code(&lines)
}

#[cfg(test)]
mod tests;
