//! `yard --backup <path> <read>`: the CLI's reads over a backup copy of the
//! store, opened read-only, so a role outside yard reads the store with
//! yardd stopped (t-1206, D-1206-1; `docs/contracts.md`, Migrations,
//! "Reading a copy").
//!
//! Holds: which commands run over a copy (`read`, `ticket show`, `ticket
//! list`, `journal list`, `journal show`, `entry show`, `entry list`,
//! `entry history`) and the refusal of every other
//! before anything is opened; picking the copy (a file, or a directory's
//! newest by the time it was taken); unpacking a `.db.zst` or `.db.gz` into
//! a private temporary file removed when the command ends; resolving the caller's
//! token against the copy's own token hashes to the role whose filters
//! apply; the header line naming the copy and when it was taken.
//!
//! Edit it for: A read that should also run over a backup copy.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::{
    Cli, CliError, Command, EntryCommand, JournalCommand, Output, TicketCommand, TicketListArgs,
    TicketShowArgs, board, entry, journal, tickets, token,
};
use crate::config::{BARE_TOKEN_ROLES, Config};
use crate::ports::clock::SystemClock;
use crate::service::actor;
use crate::store::{Store, copy_reader, hourly_copy_time, is_compressed, pre_migration_copy_time};
use crate::types::Timestamp;

/// The reads that run over a copy. Every other command is refused.
const READS: &str = "read, ticket show, ticket list, journal list, journal show, \
                     entry show, entry list, entry history";

/// Whether `command` runs over a copy: a read that writes nothing to a
/// store with no activation and no routing.
fn over_a_copy(command: &Command) -> bool {
    match command {
        Command::Read(_) => true,
        Command::Ticket { command } => {
            matches!(command, TicketCommand::Show(_) | TicketCommand::List(_))
        }
        Command::Journal { command } => {
            matches!(
                command,
                JournalCommand::List { .. } | JournalCommand::Show { .. }
            )
        }
        Command::Entry { command } => {
            matches!(
                command,
                EntryCommand::Show { .. }
                    | EntryCommand::List { .. }
                    | EntryCommand::History { .. }
            )
        }
        _ => false,
    }
}

/// Refuse, before any file is opened or token read, a command that does not
/// run over a copy.
pub(super) fn refuse_writes(command: &Command) -> Result<(), CliError> {
    match over_a_copy(command) {
        true => Ok(()),
        false => Err(refusal()),
    }
}

fn refusal() -> CliError {
    CliError::Usage(format!(
        "--backup runs only the reads ({READS}) over a copy of the store, opened read-only; \
         run this command without --backup, through yardd"
    ))
}

/// The copy a command reads, and when it was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Copy {
    pub(super) path: PathBuf,
    pub(super) taken: Timestamp,
}

/// When the copy named `name` was taken, from its name: an hourly copy's
/// ms or a pre-migration copy's UTC time.
fn taken_by_name(name: &str) -> Option<Timestamp> {
    hourly_copy_time(name)
        .map(Timestamp)
        .or_else(|| pre_migration_copy_time(name))
}

fn unreadable(path: &Path, error: impl std::fmt::Display) -> CliError {
    CliError::Usage(format!("--backup {}: {error}", path.display()))
}

/// The copy `path` names: the file itself, its time from its name or else
/// its modification time; or, for a directory, its newest copy by the time
/// in the name, hourly and `yard-before-*` copies alike. A `.partial`
/// name and any other name are passed over.
pub(super) fn pick(path: &Path) -> Result<Copy, CliError> {
    let meta = std::fs::metadata(path).map_err(|error| unreadable(path, error))?;
    if !meta.is_dir() {
        let by_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(taken_by_name);
        let taken = match by_name {
            Some(taken) => taken,
            None => {
                let modified = meta.modified().map_err(|error| unreadable(path, error))?;
                let ms = modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| {
                        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
                    });
                Timestamp(ms)
            }
        };
        return Ok(Copy {
            path: path.to_path_buf(),
            taken,
        });
    }
    let mut newest: Option<(Timestamp, String)> = None;
    for entry in std::fs::read_dir(path).map_err(|error| unreadable(path, error))? {
        let entry = entry.map_err(|error| unreadable(path, error))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(taken) = taken_by_name(&name) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        // The later time wins; the name breaks a tie, so the pick is the
        // same on every run.
        if newest
            .as_ref()
            .is_none_or(|best| (taken, name.as_str()) > (best.0, best.1.as_str()))
        {
            newest = Some((taken, name));
        }
    }
    let (taken, name) = newest.ok_or_else(|| {
        unreadable(
            path,
            "no copy of the store here (yard-<ms>.db.zst or yard-before-*.db.zst, .db.gz or .db)",
        )
    })?;
    Ok(Copy {
        path: path.join(name),
        taken,
    })
}

/// A private directory holding an unpacked copy, removed with what it holds
/// when dropped: when the command ends, on an error or a panic too.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Unpack `from` into a fresh directory under `root` (mode 0700) as a file
/// of mode 0600, so no other user reads the copy while it is open.
fn unpack(from: &Path, root: &Path) -> Result<(Scratch, PathBuf), CliError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let dir = root.join(format!(
        "yard-backup-{}-{nanos}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    // `create` fails on a name that exists: the directory is fresh.
    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| unreadable(&dir, error))?;
    let scratch = Scratch(dir);
    let file = scratch.0.join("yard.db");
    let written = (|| -> std::io::Result<()> {
        let mut input = copy_reader(from)?;
        let mut output = BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file)?,
        );
        std::io::copy(&mut input, &mut output)?;
        output.flush()
    })();
    written.map_err(|error| unreadable(from, format!("unpacking it: {error}")))?;
    Ok((scratch, file))
}

/// The role `token` resolves to in the copy: a live role token, bound to
/// this uid when bound at all, whose role the config (when one is given)
/// still names, as yardd resolves it. Anything else is refused: there is no
/// view of a copy wider than a role's.
fn role_in_copy(
    store: &Store,
    config: Option<&Config>,
    token: Option<&str>,
) -> Result<String, CliError> {
    let token = token.ok_or_else(|| {
        CliError::Usage(
            "--backup needs your token (YARD_TOKEN, YARD_TOKEN_FILE or [client] token_file): \
             the copy's own tokens decide what you read"
                .to_string(),
        )
    })?;
    let identity = store
        .token_by_hash(&actor::hash(token))?
        .filter(|row| {
            row.live(store.now()) && row.bind_uid.is_none_or(|uid| uid == actor::own_uid())
        })
        .map(
            |row| match BARE_TOKEN_ROLES.contains(&row.identity.as_str()) {
                true => format!("role:{}", row.identity),
                false => row.identity,
            },
        );
    identity
        .as_deref()
        .and_then(actor::role_of)
        .filter(|role| config.is_none_or(|config| config.grants(role).is_some()))
        .map(str::to_string)
        .ok_or_else(|| {
            CliError::Usage(
                "--backup: your token is not a live role token in this copy of the store"
                    .to_string(),
            )
        })
}

/// Run `cli`'s read over the copy `path` names, an unpacked one under
/// `scratch_root`, and put the header line first.
pub(super) fn run(
    cli: &Cli,
    path: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    scratch_root: &Path,
) -> Result<Output, CliError> {
    refuse_writes(&cli.command)?;
    let config = cli.config.as_deref().map(Config::load).transpose()?;
    let token = token(config.as_ref(), env)?;
    if let Some(config) = &config {
        crate::config::publish_host_names(None, &config.hosts);
    }
    match &config {
        Some(config) => super::set_command_zone(config)?,
        None => crate::store::cards::set_command_zone(None).map_err(CliError::Usage)?,
    }
    let copy = pick(path)?;
    // Declared before the store, so the store's connection closes first.
    let _scratch;
    let file = match is_compressed(&copy.path) {
        true => {
            let (scratch, file) = unpack(&copy.path, scratch_root)?;
            _scratch = scratch;
            file
        }
        false => copy.path.clone(),
    };
    let store = Store::open_read_only(&file, Arc::new(SystemClock))?;
    let role = role_in_copy(&store, config.as_ref(), token.as_deref())?;
    // No activation: a `read --decisions` moves no `seen_at`.
    let store = store.with_caller(&role);
    let output = match &cli.command {
        Command::Read(_) => board::read_command(&cli.command, &store)?,
        Command::Journal { command } => journal::journal_command(command, &store)?,
        Command::Entry { command } if command.reads() => entry::read(command, &store)?,
        Command::Ticket {
            command: TicketCommand::Show(TicketShowArgs { ticket, short }),
        } => {
            let mut output = tickets::show(&store, *ticket)?;
            if *short {
                output.text = tickets::short_show(&store, *ticket)?;
            }
            output
        }
        Command::Ticket {
            command: TicketCommand::List(TicketListArgs { label, milestone }),
        } => tickets::tickets(store.list_tickets_where(label, milestone.as_deref())?)?,
        _ => return Err(refusal()),
    };
    Ok(headed(output, &copy))
}

/// `output` with the copy's line first: its path and when it was taken. The
/// JSON value is `{"backup": {"path", "taken_at"}, "value": <the read's>}`.
fn headed(mut output: Output, copy: &Copy) -> Output {
    let line = format!(
        "backup: {}, taken {}",
        copy.path.display(),
        crate::store::shown_at(copy.taken)
    );
    output.text = match output.text.is_empty() {
        true => line,
        false => format!("{line}\n{}", output.text),
    };
    output.value = json!({
        "backup": { "path": copy.path, "taken_at": copy.taken },
        "value": output.value,
    });
    output
}

#[cfg(test)]
mod tests;
