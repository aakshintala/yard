//! The start a rehearsal runs, in a process of its own whose working
//! directory is the rehearsal's (`docs/contracts.md`, Migrations). It opens
//! the copy as `yardd` opens the live store, checks it, and answers a few
//! reads on a private socket.
//!
//! Holds: The unpacking, the config a rehearsal starts with, the start's
//! steps, and lanes that reach nothing. What acts outside (the dispatcher,
//! the deliverer, the pushes, the deployer, the console and worker listeners,
//! the live lanes) is not built here at all.
//!
//! Edit it for: What a rehearsed start does, when `daemon.rs` starts
//! differently; which reads it answers.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;

use super::{Failure, Line, Reason, Step};
use crate::StoreConfig;
use crate::cli::Cli;
use crate::conductor::{ConductorError, Report};
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::clock::{Clock, SystemClock};
use crate::service::daemon::{bind, named_thread, pipeline_parks, started};
use crate::service::server::{self, Request};
use crate::service::{Lanes, Shared, quick_check};
use crate::store::Store;
use crate::types::TicketId;

/// The copy's name in the rehearsal's directory.
const DATABASE: &str = "yard.db";
/// The private socket, named from the working directory: the whole path of a
/// store's directory may be longer than a socket's address can be.
const SOCKET: &str = "./sock";

#[derive(Debug, Parser)]
#[command(name = "yardd rehearse-start")]
struct Args {
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    backup: PathBuf,
    /// The copy's unpacked bytes.
    #[arg(long)]
    size: u64,
    #[arg(long)]
    accept_pipeline_parks: bool,
}

/// The bytes the copy at `path` unpacks to. A zstd copy's header says it. A
/// gzip copy is read through: its trailer has the size modulo 4 GiB only.
pub(super) fn unpacked_size(path: &Path) -> std::io::Result<u64> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if !crate::store::is_compressed(path) {
        return Ok(size);
    }
    if path.extension().is_some_and(|ending| ending == "gz") {
        return std::io::copy(&mut crate::store::copy_reader(path)?, &mut std::io::sink());
    }
    // The longest header of a zstd frame.
    let mut header = Vec::new();
    file.take(18).read_to_end(&mut header)?;
    match zstd::zstd_safe::get_frame_content_size(&header) {
        Ok(Some(size)) => Ok(size),
        _ => Err(std::io::Error::other("it does not say its unpacked size")),
    }
}

/// Unpack `copy` to a new file only its owner can read, `size` bytes long.
fn unpack(copy: &Path, size: u64, to: &Path) -> Result<(), Failure> {
    let failed = |error| Failure::io(Reason::BadBackup, "the backup does not unpack", &error);
    let input: Box<dyn Read> = match crate::store::is_compressed(copy) {
        true => crate::store::copy_reader(copy).map_err(failed)?,
        false => Box::new(File::open(copy).map_err(failed)?),
    };
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(|error| Failure::io(Reason::Setup, "making the private copy", &error))?;
    // No more than the space that was checked for.
    let mut input = input.take(size.saturating_add(1));
    let written = std::io::copy(&mut input, &mut output).map_err(failed)?;
    match written == size {
        true => Ok(()),
        false => Err(Failure::new(
            Reason::BadBackup,
            format!("the backup does not unpack to the {size} bytes it names"),
        )),
    }
}

/// `config`, with every path a start writes inside `dir`, and without what
/// reaches out or names a secret's file.
fn cut_off(config: &Config, dir: &Path) -> Config {
    let mut config = config.clone();
    config.database = dir.join(DATABASE);
    config.service.backup_dir = dir.join("backups");
    config.service.socket = PathBuf::from(SOCKET);
    config.service.socket_group = None;
    config.service.worker_listen = None;
    config.service.backup_push.clear();
    config.service.backup_push_hourly.clear();
    config.github = None;
    config.tools = None;
    config.client.token_file = None;
    for host in config.hosts.values_mut() {
        // Kept set, at a file that is not there: it is what makes a host's
        // jobs run in a worker.
        if host.worker_token.is_some() {
            host.worker_token = Some(dir.join("no-token"));
        }
    }
    config
}

/// Lanes for a server that only reads: each answers that it is not there.
struct NoLanes;

fn no_lane<T>() -> Result<T, ConductorError> {
    Err(ConductorError::Port(PortError::Failed {
        port: "rehearsal",
        message: "a rehearsal has no lanes".to_string(),
    }))
}

impl Lanes for NoLanes {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        no_lane()
    }

    fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
        no_lane()
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        no_lane()
    }
}

fn say(line: &Line) {
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, line);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

/// The process a rehearsal starts. Says each step as it begins, then how the
/// start ended.
pub fn main(args: &[std::ffi::OsString]) -> u8 {
    let args = Args::parse_from([super::CHILD_ARG.into()].iter().chain(args));
    // SAFETY: umask has no memory effects, and no other thread runs yet.
    unsafe { libc::umask(0o077) };
    let ended = start(&args);
    say(&match &ended {
        Ok(()) => Line::Passed,
        Err(failure) => Line::Failed(failure.clone()),
    });
    u8::from(ended.is_err())
}

/// The steps of `daemon::main` on the copy, in its order. Left out besides
/// the parts that act outside: the checks of the live install's own files
/// (`check_install`, the keys and the worker tokens), which the copy says
/// nothing about.
fn start(args: &Args) -> Result<(), Failure> {
    let refused = |error: &dyn std::fmt::Display| Failure::new(Reason::Start, error);
    let dir = std::env::current_dir()
        .map_err(|error| Failure::io(Reason::Setup, "the rehearsal's directory", &error))?;
    let (config, file) = loaded(args, &dir)?;

    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let store = open_copy(args, &config, clock.clone())?;

    say(&Line::Step(Step::Start));
    if store.review_trusted().map_err(|e| refused(&e))?
        && let Some(why) = config.review_trust_refusal()
    {
        return Err(refused(&why));
    }
    let parks = pipeline_parks(&config, &store).map_err(|e| refused(&e))?;
    if !parks.is_empty() && !args.accept_pipeline_parks {
        return Err(refused(&crate::service::ServiceError::PipelineParks(parks)));
    }
    crate::settings::at_start(&config, &store).map_err(|e| refused(&e))?;
    let shared = started(&config, &store, Vec::new()).map_err(|e| refused(&e))?;

    check(&config, &store)?;

    say(&Line::Step(Step::Reads));
    let newest = store
        .list_tickets()
        .map_err(|error| Failure::new(Reason::Reads, error))?
        .iter()
        .map(|ticket| ticket.id)
        .max();
    drop(store);
    let chief = config.chief().unwrap_or("owner").to_string();
    let listener = bind(&config.service.socket, None).map_err(|e| refused(&e))?;
    let server = server::Server {
        config: crate::config::Live::loaded(*config, file),
        clock,
        lanes: Arc::new(NoLanes),
        shared,
        request_timeout: server::REQUEST_TIMEOUT,
        response_timeout: server::RESPONSE_TIMEOUT,
    };
    named_thread("server", move || server.serve(listener));
    answers(newest, &chief)
}

/// The config cut off from everything outside `dir`, with its file's keys,
/// and the process set up as it says. Apart from [`start`], whose stack frame
/// is near clippy's limit.
fn loaded(args: &Args, dir: &Path) -> Result<(Box<Config>, toml::Table), Failure> {
    let (live, file) =
        Config::load_with_file(&args.config).map_err(|e| Failure::new(Reason::Config, e))?;
    // Before any thread starts, as `yardd` does both.
    crate::store::cards::set_process_zone(
        live.console
            .as_ref()
            .and_then(|console| console.time_zone.as_deref()),
    )
    .map_err(|e| Failure::new(Reason::Start, e))?;
    // SAFETY: no other thread runs yet, so nothing else reads or writes the
    // environment while it changes.
    unsafe { std::env::set_var("PATH", &live.jobs.path) };
    named_thread("rehearsal", super::die_with_the_rehearsal);
    Ok((Box::new(cut_off(&live, dir)), file))
}

/// Unpack the copy and open it as a real start opens the live store.
fn open_copy(args: &Args, config: &Config, clock: Arc<dyn Clock>) -> Result<Store, Failure> {
    say(&Line::Step(Step::Unpack));
    unpack(&args.backup, args.size, &config.database)?;

    say(&Line::Step(Step::QuickCheck));
    Store::own(&config.database).map_err(|e| Failure::new(Reason::Start, e))?;
    quick_check::at_start(&config.database, SystemClock.now()).map_err(|_| {
        // Its message names a marker that goes with this directory.
        let found = match Store::quick_check(&config.database) {
            Ok(rows) => rows.into_iter().next().unwrap_or_default(),
            Err(error) => error.to_string(),
        };
        Failure::new(
            Reason::BadBackup,
            format!("the backup fails quick_check: {found}"),
        )
    })?;

    say(&Line::Step(Step::Migrate));
    Store::open_marking_migration(config, clock)
        .map_err(|error| not_opened(&config.database, &error))
}

/// The database's own checks, and that of the kept state when the start
/// filled it.
fn check(config: &Config, store: &Store) -> Result<(), Failure> {
    say(&Line::Step(Step::DatabaseCheck));
    let found = Store::full_check(&config.database)
        .map_err(|error| Failure::new(Reason::DatabaseCheck, error))?;
    if let Some(first) = found.first() {
        let more = match found.len() {
            1 => String::new(),
            many => format!(" (and {} more)", many - 1),
        };
        return Err(Failure::new(
            Reason::DatabaseCheck,
            format!("{first}{more}"),
        ));
    }

    // A deploy checks it too when its start filled it.
    if store
        .state_unchecked()
        .map_err(|error| Failure::new(Reason::KeptState, error))?
    {
        say(&Line::Step(Step::KeptState));
        crate::service::deploy::check_states(store, &|| false)
            .map_err(|why| Failure::new(Reason::KeptState, why))?;
    }
    Ok(())
}

/// Why the store did not open: the migration that is still to run, or a step
/// after the last one.
fn not_opened(database: &Path, error: &crate::store::StoreError) -> Failure {
    match Store::next_migration(database) {
        Ok(Some(name)) => Failure::new(Reason::Migration, format!("migration {name}: {error}")),
        Err(_) => Failure::new(Reason::Migration, error),
        Ok(None) => Failure::new(
            Reason::DataStep,
            format!("after the migrations, opening the store: {error}"),
        ),
    }
}

/// Ask the server the reads a person starts with: the ticket list, a ticket,
/// the board and the status.
fn answers(ticket: Option<TicketId>, reader: &str) -> Result<(), Failure> {
    let ticket = ticket.map(|id| id.to_string());
    let mut reads = vec![vec!["ticket", "list"]];
    reads.extend(ticket.as_deref().map(|id| vec!["ticket", "show", id]));
    reads.push(vec!["read", "--for", reader]);
    reads.push(vec!["status"]);
    for read in reads {
        let failed = |error: &dyn std::fmt::Display| {
            Failure::new(Reason::Reads, format!("yard {}: {error}", read.join(" ")))
        };
        let cli = Cli::try_parse_from([&["yard"], &read[..]].concat()).map_err(|e| failed(&e))?;
        let request = Request {
            command: cli.command,
            stdin: String::new(),
            token: None,
        };
        let answer = server::ask(Path::new(SOCKET), &request).map_err(|e| failed(&e))?;
        if answer.code != 0 {
            return Err(failed(&answer.text));
        }
    }
    Ok(())
}
