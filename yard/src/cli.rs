//! The `yard` command surface. Every command builds one JSON value and a
//! plain-text rendering of it; `--json` prints the value.
//!
//! Holds: Command dispatch and global options; one JSON value per command. `yard ticket mark <t>
//! run` and `run --clear` set and clear the `run` mark (`docs/design/parks.md`,
//! section 3, "Tickets no lane works"); `ticket show` prints `run: closed by
//! hand, no lane`.
//!
//! Edit it for: Command dispatch or global options. Declarations are in
//! `command.rs`, store execution in `execute.rs`, and service communication in `send.rs`.

use crate::StoreConfig;
use crate::conductor::pipeline_load::LoadedConfig;

use crate::ports::github::reader::reading;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::conductor::{self, Conductor, ConductorError, Event, Outcome, ParkReason, Report, Wait};
use crate::config::{Config, ConfigError};
use crate::dispatcher::Shares;
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::git::live::LiveGit;
use crate::ports::git::{Git, WorktreeState};
use crate::ports::github::live::{
    self as live_github, AppConfig, LiveGitHub, TokenCache, TokenSource,
};
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::github::{GitHub, PrWait};
#[cfg(test)]
use crate::ports::job_runner::live::SOCKET_URL;
use crate::ports::job_runner::live::{self as live_jobs, LiveJobRunner};
use crate::ports::job_runner::{JobKind, JobRunner, JobState};
use crate::service::server::{self, Request};
use crate::store::{
    Commitment, CommitmentState, Effective, EventRow, Hold, Moved, NewPost, NewReach, NewTicket,
    NewWork, OWNER, OwnerSaid, Post, PostFilter, PostKind, QuestionBody, ReachKind, Spent, Store,
    StoreError, Ticket, TicketEdit, TicketKind, Topic, Trigger, UNKNOWN_FILER,
};
use crate::types::{
    BadTicketId, FindingId, IssueNumber, JobId, Priority, TicketId, Tier, Timestamp,
};

mod archive;
mod backup;
pub mod check_perms;
mod command;
pub mod doctor;
mod entry;
mod execute;
pub(crate) mod file;
mod find;
mod gh;
pub(crate) use gh::GhRequest;
mod form_path;
mod guide;
mod job_end;
pub(crate) mod job_log;
mod journal;
mod ledger;
mod lessons;
mod repo;
mod search;
mod send;
mod shelf;
mod short_help;
pub mod slot_run;
pub(crate) use archive::ArchiveCommand;
pub use command::Command;
pub(crate) use entry::{EntryCommand, repo_role as entry_repo_role};
pub use execute::execute_store;
pub(crate) use execute::{
    Guard, OnBase, execute, execute_store_on, import_command, move_out, with_issue,
};
pub(crate) use journal::JournalCommand;
pub(crate) use ledger::LedgerCommand;
pub(crate) use lessons::{LessonCommand, SessionCommand};
pub use repo::{RepoCommand, RepoLookArgs};
pub(crate) use report::ReportCommand;
#[cfg(test)]
use send::api_url;
use send::{send, send_to, send_to_within, send_within};
pub(crate) use shelf::ShelfCommand;

mod activation;
mod args;
mod board;
pub(crate) mod command_forms;
mod outside;
pub use outside::OutsideCommand;
mod post_edits;
mod post_refs;
mod report;
pub(crate) use post_edits::PostEditArgs;
mod credentials;
mod finding;
mod live;
mod park;
mod roles;
pub(crate) mod skill;
mod stats;
mod stop;
mod thread_costs;
mod thread_export;
mod ticket_args;
mod tickets;
mod topic_list;
pub(crate) mod variant_args;
mod works;
pub use activation::*;
pub use args::*;
pub(crate) use board::*;
pub(crate) use credentials::*;
pub(crate) use finding::FindingCommand;
pub use live::*;
pub(crate) use park::*;
pub(crate) use roles::*;
pub(crate) use stats::StatsCommand;
pub use stop::*;
pub(crate) use thread_export::export_topic;
pub(crate) use ticket_args::*;
pub(crate) use tickets::*;
pub use variant_args::*;

/// Exit codes of `yard run`, one per outcome.
/// The refusal for `read --by` with a selector it does not take; the socket
/// skips clap's conflicts.
const BY_USAGE: &str = "--by takes no --for, --ticket, --repo or --topic";
const OWNER_USAGE: &str =
    "--owner goes with --decisions and takes no --for, --ticket, --repo, --topic or --by";

pub const EXIT_DONE: u8 = 0;
pub const EXIT_WAIT: u8 = 10;
pub(crate) const EXIT_PARK: u8 = 20;
/// `yard wait` whose `--timeout` ran out while `yardd` could not be reached.
pub(crate) const EXIT_UNREACHABLE: u8 = 3;
/// A command `yardd` refused because a deploy is not confirmed: nothing was
/// done, and it can be sent again once the deploy ends
/// (docs/design/worker.md, section 9a).
pub(crate) const EXIT_DEPLOYING: u8 = 30;

#[derive(Debug, Parser)]
#[command(
    name = "yard",
    version = env!("YARD_VERSION"),
    about = "Tickets and the conductor that runs them"
)]
pub struct Cli {
    /// The config file. Without one, the CLI asks the network API at
    /// `YARD_URL`, with the token in `YARD_TOKEN` or the file
    /// `YARD_TOKEN_FILE` names.
    #[arg(long, env = "YARD_CONFIG")]
    pub(crate) config: Option<PathBuf>,
    /// Print one JSON value instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    /// Open the database directly instead of asking yardd. For tests and
    /// recovery only: yardd is the one writer while it runs.
    #[arg(long, global = true)]
    pub(crate) direct: bool,
    /// Run a read (`read`, `ticket show`, `ticket list`, `journal list`,
    /// `journal show`, `entry show`, `entry list`, `entry history`) against a backup copy of the store, opened read-only,
    /// with yardd up or down: a `.db`, `.db.gz` or `.db.zst` copy, or a backup
    /// directory, whose newest copy is read. Any other command is refused
    /// (`docs/contracts.md`, Migrations, "Reading a copy").
    #[arg(long, global = true, value_name = "PATH")]
    pub(crate) backup: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

/// The stack clap builds the root parser on. clap's derive emits one
/// function for all of `Command`'s variants, and a debug build gives each
/// builder temporary its own stack slot, so building the parser and one parse
/// peak at about 1.6 MiB, most of a test thread's 2 MiB default. Each new
/// variant adds to it. The network-API tests built it on their own stack; with
/// the build on this thread they keep only their own frames.
///
/// Minimum `RUST_MIN_STACK` the test threads pass at, macOS arm64 debug
/// (t-493; found by halving, so within 16 KiB, 64 KiB for the child run):
///
/// | test | before | after |
/// | --- | --- | --- |
/// | `the_network_api_answers_each_command_as_the_socket_does` | 1619 KiB | 349 KiB |
/// | `a_remote_hosts_bundle_comes_back_over_the_network_api` | 1603 KiB | 238 KiB |
/// | the sccache test's child run, whose one cli test, `run_wires_the_live_adapters_from_the_config`, is the one run now | 1614 KiB | 364 KiB |
///
/// "Before" runs the build on the caller's thread; "after" is this code. The
/// parser thread itself needs 1593 KiB for the build and a parse, whichever
/// test calls it; 32 MiB is reserved, not committed (only the pages the build
/// touches are used), 20 times that. Not measured by hand: Linux, which this
/// session had no host for. CI measures its margin instead: the test
/// `the_overflowing_network_api_tests_pass_at_half_the_parser_stack` runs the
/// three tests above with the parser thread at 16 MiB, half the reservation,
/// and the test `the_command_tree_builds_in_a_quarter_of_the_parser_stack`
/// fails if the tree outgrows 8 MiB, so a Linux debug peak above 16 MiB fails
/// CI. To measure a peak, run the test binary with
/// `RUST_MIN_STACK=<bytes> <binary> --exact <test> --test-threads 2` and halve
/// the size until it aborts.
const PARSER_STACK: usize = 32 << 20;

/// Names the parser thread's stack, in bytes, for a test process another test
/// runs. Read only by test builds.
#[cfg(test)]
const PARSER_STACK_TEST_VAR: &str = "YARD_TEST_PARSER_STACK";

/// The stack the parser thread gets: [`PARSER_STACK`], or in a test build what
/// [`PARSER_STACK_TEST_VAR`] names.
fn parser_stack() -> usize {
    #[cfg(test)]
    // hermetic: a test sets it for the child test process it runs
    if let Some(bytes) = std::env::var(PARSER_STACK_TEST_VAR)
        .ok()
        .and_then(|bytes| bytes.parse().ok())
    {
        return bytes;
    }
    PARSER_STACK
}

/// Runs `build` on a thread with [`PARSER_STACK`], so building the parser
/// never draws on the caller's stack, whatever it has left.
fn on_parser_stack<T: Send>(build: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("yard-cli-parser".into())
            .stack_size(parser_stack())
            .spawn_scoped(scope, build)
            .unwrap_or_else(|error| panic!("start the parser thread: {error}"))
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// These shadow clap's `Parser::try_parse_from` and
/// `CommandFactory::command`, so `Cli::try_parse_from(..)` and
/// `Cli::command()` build the parser on [`on_parser_stack`].
impl Cli {
    /// Parses `args` as clap does, on the parser's own stack.
    pub fn try_parse_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let mut args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
        // `post edit` is a spelling of the existing edit command, not a post
        // creation request. Skip only root options, never another command's text.
        let mut i = 1;
        while let Some(arg) = args.get(i).and_then(|arg| arg.to_str()) {
            match arg {
                "--config" | "--backup" => i += 2,
                "--json" | "--direct" => i += 1,
                _ if arg.starts_with("--config=") || arg.starts_with("--backup=") => i += 1,
                "post" if args.get(i + 1).is_some_and(|arg| arg == "edit") => {
                    args.remove(i);
                    break;
                }
                _ => break,
            }
        }
        on_parser_stack(move || short_help::parse(args))
    }

    /// The root `clap::Command`, built on the parser's own stack.
    pub(crate) fn command() -> clap::Command {
        on_parser_stack(<Self as clap::CommandFactory>::command)
    }
}

/// A ticket id, written `t-<n>` or `<n>`.
/// `<n>h` or `<n>d`, with `n` at least 1, as milliseconds.
/// Where a `--since` starts: a span back from now, in ms, or a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Since {
    Span(i64),
    At(Timestamp),
}

impl Since {
    /// The instant it names, `now` being now.
    pub(crate) fn from(self, now: Timestamp) -> Timestamp {
        match self {
            Since::Span(span) => Timestamp(now.0.saturating_sub(span)),
            Since::At(at) => at,
        }
    }
}

/// `<n>h`, `<n>d` or `YYYY-MM-DDTHH:MMZ`.
pub(crate) fn parse_since_or_at(text: &str) -> Result<Since, String> {
    if let Some(at) = crate::store::parse_at(text) {
        return Ok(Since::At(at));
    }
    parse_since(text).map(Since::Span).map_err(|_| {
        format!("\"{text}\" is not a span or a time: write <n>h, <n>d or YYYY-MM-DDTHH:MMZ")
    })
}

pub(crate) fn parse_since(text: &str) -> Result<i64, String> {
    let bad = || format!("\"{text}\" is not a span: write <n>h or <n>d");
    let (digits, unit) = match text.char_indices().last() {
        Some((at, 'h')) => (&text[..at], 3_600_000),
        Some((at, 'd')) => (&text[..at], 86_400_000),
        _ => return Err(bad()),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(bad)
}

pub(crate) fn parse_ticket(text: &str) -> Result<TicketId, BadTicketId> {
    text.parse()
        .or_else(|error| format!("t-{text}").parse().map_err(|_| error))
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Conductor(#[from] ConductorError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("body: {0}")]
    Body(std::io::Error),
    #[error("the yard binary: {0}")]
    Exe(std::io::Error),
    #[error("repo {0} is not in the config")]
    UnknownRepo(String),
    #[error("repo {0} is not in the config; the config has: {1}")]
    NewTicketRepo(String, String),
    #[error("host {0} is not in the config")]
    UnknownHost(String),
    #[error("name the host with --host or YARD_HOST; the config has: {0}")]
    NoHost(String),
    #[error("{0}")]
    Service(String),
    /// Refused because a deploy is not confirmed: the command changed
    /// nothing. The text names the deploy.
    #[error("{0}")]
    Deploying(String),
    /// `yardd` gave no answer: the connection was refused, broke, or closed
    /// with nothing said, as when it restarts.
    #[error("{0}")]
    Unreachable(String),
    /// `yardd` was reached and gave no answer in the time the caller allowed,
    /// as a wait does at its `--timeout`.
    #[error("{0}")]
    TimedOut(String),
    /// `yard wait` gave up at its `--timeout` with `yardd` unreachable.
    #[error("{0}")]
    WaitUnreachable(String),
    #[error("{0} needs yardd: run it without --direct")]
    NeedsService(&'static str),
    #[error("{0}")]
    Usage(String),
    #[error("{source}\nSee `yard guide {topic}`.")]
    GuideRefusal {
        source: Box<CliError>,
        topic: &'static str,
    },
    #[error(transparent)]
    Import(#[from] crate::import::ImportError),
    #[error(transparent)]
    Export(#[from] crate::export::ExportError),
}

impl CliError {
    /// The exit code: 1, but [`EXIT_UNREACHABLE`] for a wait that never
    /// reached `yardd` by its timeout, and [`EXIT_DEPLOYING`] for a command
    /// refused only until a deploy ends.
    pub fn code(&self) -> u8 {
        match self {
            CliError::WaitUnreachable(_) => EXIT_UNREACHABLE,
            CliError::Deploying(_) => EXIT_DEPLOYING,
            CliError::GuideRefusal { source, .. } => source.code(),
            _ => 1,
        }
    }
}

/// What a command prints, and the exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub value: Value,
    pub text: String,
    pub code: u8,
    /// Print `text` exactly, with no newline added: a body from `read --id`.
    #[serde(default)]
    pub raw: bool,
    /// Lines for stderr beside a success, such as a post that started no
    /// one. They change neither `text` nor the exit code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Output {
    fn new(value: impl Serialize, text: String) -> Result<Output, CliError> {
        Ok(Output {
            value: serde_json::to_value(value)?,
            text,
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    }

    fn raw(value: impl Serialize, text: String) -> Result<Output, CliError> {
        Ok(Output {
            raw: true,
            ..Output::new(value, text)?
        })
    }
}

/// `yard host resume`: end the dispatch stops of `step` on `host`, as `by`.
pub(crate) fn host_resume(
    store: &Store,
    host: &str,
    step: &str,
    by: &str,
) -> Result<Output, CliError> {
    let ended = store.resume_dispatch(host, step, by)?;
    let text = ended
        .iter()
        .map(|stop| {
            format!(
                "{} resumed on {host}",
                stop.step(),
                host = crate::config::shown_host(host)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(json!({ "host": host, "resumed": ended, "by": by }), text)
}

/// What a command runs against: the store, the config and the ports.
pub(crate) struct Env<'a> {
    pub(crate) store: &'a Store,
    pub(crate) config: &'a Config,
    pub(crate) code_host: &'a dyn GitHub,
    pub(crate) jobs: &'a dyn JobRunner,
    pub(crate) git: &'a dyn Git,
}

/// A helper job runs with `YARD_DELEGATED` set (roles.md section 3, R11):
/// it reads, and the activation makes every write. Refuse any command that
/// is not a known read before a token is looked for, so the role user's own
/// token file is never the fallback.
fn delegated_refuses_writes(
    command: &Command,
    delegated: Option<&std::ffi::OsStr>,
    slot_helper: Option<&std::ffi::OsStr>,
) -> Result<(), CliError> {
    // Only a placed helper may use the slot command before token lookup.
    let builds = matches!(command, Command::Build(BuildCommand::Slot { .. }))
        && slot_helper.is_some_and(|value| !value.is_empty());
    if delegated.is_none_or(|value| value.is_empty()) || reads_only(command) || builds {
        return Ok(());
    }
    Err(CliError::Usage(
        "YARD_DELEGATED is set: a delegated job reads and computes, and the activation that \
         started it makes every write to the store itself"
            .to_string(),
    ))
}

/// Whether `command` only reads. A command not listed is a write.
pub(crate) fn reads_only(command: &Command) -> bool {
    match command {
        Command::Find(args) => args.only_reads(),
        Command::Page { command } => command.only_reads(),
        Command::Guide { .. }
        | Command::Read { .. }
        | Command::Export(ExportArgs { topic: Some(_), .. })
        | Command::Events(_)
        | Command::Wait(_)
        | Command::Waits(_)
        | Command::Query(_)
        | Command::Search { .. }
        | Command::Pipeline { .. }
        | Command::Stats { .. }
        | Command::Flake { .. }
        | Command::Repo {
            command: RepoCommand::Look(_),
        }
        | Command::Card(CardArgs {
            command: CardCommand::Check { .. },
        }) => true,
        Command::Status(StatusArgs { role, note, .. }) => role.is_none() && note.is_none(),
        Command::Deploy { command } => {
            matches!(command, DeployCommand::Pick { .. } | DeployCommand::Status)
        }
        Command::Ticket { command } => {
            matches!(
                command,
                TicketCommand::Show(_)
                    | TicketCommand::List(_)
                    | TicketCommand::Template(_)
                    | TicketCommand::Ready
            )
        }
        Command::Activation { command } => matches!(
            command,
            ActivationCommand::Brief { .. }
                | ActivationCommand::List { .. }
                | ActivationCommand::Show { .. }
                | ActivationCommand::Cost { .. }
        ),
        Command::Skill { .. } => true,
        Command::File { command } => {
            matches!(command, FileCommand::Get { .. } | FileCommand::Read { .. })
        }
        Command::Job { command } => {
            matches!(
                command,
                JobCommand::List { .. }
                    | JobCommand::Show { .. }
                    | JobCommand::Log { .. }
                    | JobCommand::Wait { .. }
                    | JobCommand::Output { .. }
            )
        }
        Command::Milestone { command } => matches!(command, MilestoneCommand::List { .. }),
        Command::Lesson { command } => matches!(command, LessonCommand::List { .. }),
        Command::Role {
            command: RoleCommand::List | RoleCommand::Show { .. },
        } => true,
        Command::Role {
            command: RoleCommand::Mark { glyph, colour, .. },
        } => glyph.is_none() && colour.is_none(),
        Command::Work { command } => matches!(command, WorkCommand::List),
        Command::Topic { command } => matches!(command, TopicCommand::List { .. }),
        Command::Commitment { command } => matches!(command, CommitmentCommand::List { .. }),
        Command::Session { command } => matches!(
            command,
            SessionCommand::List { .. }
                | SessionCommand::Show { .. }
                | SessionCommand::Search { .. }
        ),
        Command::Journal { command } => matches!(
            command,
            JournalCommand::List { .. } | JournalCommand::Show { .. }
        ),
        Command::Ledger { command } => matches!(command, LedgerCommand::List { .. }),
        Command::Shelf { command } => matches!(command, ShelfCommand::Ls { .. }),
        Command::Entry { command } => command.reads(),
        Command::Owner { command } => matches!(command, OwnerCommand::List),
        Command::Token { command } => matches!(command, TokenCommand::List),
        _ => false,
    }
}

/// `yard config check`: where each park reason goes under the config file,
/// set beside where it went before the repo's role, and who takes each repo's
/// CI wait, stall and churn alerts while their key is unset. Exit code 1 when
/// any park route moved. With `--against`, also what the file changes
/// against that one.
///
/// Reads the file `--config` names and nothing else, kept out of [`run_in`],
/// whose frame it would grow past clippy's stack limit.
#[inline(never)]
fn config_check(cli: &Cli, against: Option<&Path>) -> Result<Output, CliError> {
    let path = cli.config.as_deref().ok_or_else(|| {
        CliError::Usage("give --config <yard.toml>: the file to check".to_string())
    })?;
    let (config, file) = Config::load_with_file(path)?;
    let (mut text, found) = crate::config::route_check::report(&config);
    let alerts = crate::config::route_check::repo_alerts(&config);
    for alert in &alerts {
        text.push_str(&format!("\n{alert}"));
    }
    let mut value = json!({ "changed": found, "alerts": alerts });
    if let Some(live) = against {
        use crate::config::diff;
        let changes = diff::changes(&diff::read_live(live)?, &file);
        text.push('\n');
        text.push_str(&diff::text(&changes));
        value["against"] = serde_json::to_value(changes)?;
    }
    let mut output = Output::new(value, text)?;
    output.code = u8::from(!found.is_empty());
    Ok(output)
}

/// Run the command: by asking the yardd the config names, or with
/// `--direct` by opening the store and wiring the live adapters here.
pub fn run(cli: &Cli) -> Result<Output, CliError> {
    run_in(cli, &|name| std::env::var(name).ok())
}

/// Set the zone a `--direct` or `--backup` command prints its times in: the
/// config's `[console] time_zone`, else the host's. Every other command's
/// text is `yardd`'s, in its zone. Call it before any thread starts.
pub fn use_config_zone(cli: &Cli) -> Result<(), CliError> {
    if !cli.direct && cli.backup.is_none() {
        return Ok(());
    }
    // A config that does not load is for `run` to report.
    let config = cli.config.as_deref().map(Config::load);
    let config = config.and_then(Result::ok);
    let zone = config
        .as_ref()
        .and_then(|c| c.console.as_ref()?.time_zone.as_deref());
    crate::store::cards::set_process_zone(zone).map_err(CliError::Usage)
}

/// [`run`], with `env` standing for the process environment where it decides
/// how `yardd` is reached (`YARD_URL`, `YARD_TOKEN`), so a test passes its
/// own and never the one a lane's check runs under.
pub fn run_in(cli: &Cli, env: &dyn Fn(&str) -> Option<String>) -> Result<Output, CliError> {
    let result = run_in_inner(cli, env);
    match &cli.command {
        Command::Post(PostArgs { kind, .. }) => guide::post_result(*kind, result),
        _ => result,
    }
}

fn run_in_inner(cli: &Cli, env: &dyn Fn(&str) -> Option<String>) -> Result<Output, CliError> {
    check_arguments(&cli.command)?;
    delegated_refuses_writes(
        &cli.command,
        std::env::var_os("YARD_DELEGATED").as_deref(),
        std::env::var_os("YARD_JOB").as_deref(),
    )?;
    // A read over a backup copy never reaches yardd or the live store; a
    // write is refused before anything is opened.
    if let Some(path) = &cli.backup {
        backup::refuse_writes(&cli.command)?;
        if cli.direct {
            return Err(CliError::Usage(
                "--backup reads a copy, --direct the live store: give one".to_string(),
            ));
        }
        return backup::run(cli, path, env, &std::env::temp_dir());
    }
    // git runs the helper; it reads git's request and asks yardd itself.
    if let Command::Credential(CredentialArgs { action, socket }) = &cli.command {
        let config = cli.config.as_deref().map(Config::load).transpose()?;
        return credential_helper(
            action,
            *socket,
            config.as_ref(),
            env,
            &env_git_token,
            &mut std::io::stdin(),
        );
    }
    if let Command::Gh(args) = &cli.command {
        let config = cli.config.as_deref().map(Config::load).transpose()?;
        return gh::gh_command(args, config.as_ref(), env);
    }
    // Built into this binary: no store or yardd is needed to print it or
    // check a file. A check against the open tickets reads the store, so
    // it sends the file's text on.
    let mut read_pipeline = None;
    match &cli.command {
        Command::Guide { topic } => return guide::show(topic.as_deref()),
        Command::Pipeline {
            command:
                PipelineCommand::Check {
                    file,
                    against_open: true,
                    ..
                },
        } => {
            let text = std::fs::read_to_string(file)
                .map_err(|error| CliError::Usage(format!("{}: {error}", file.display())))?;
            pipeline_file(&text)?;
            let mut command = cli.command.clone();
            if let Command::Pipeline {
                command: PipelineCommand::Check { text: slot, .. },
            } = &mut command
            {
                *slot = Some(text);
            }
            read_pipeline = Some(command);
        }
        Command::Pipeline { command } => {
            let config = cli.config.as_deref().map(Config::load).transpose()?;
            return pipeline_command(command, None, config.as_ref());
        }
        Command::Card(CardArgs {
            command: command @ CardCommand::Check { .. },
        }) => return card_command(command),
        // Reads the file `--config` names and nothing else: the check runs
        // before a deploy, with no yardd, token or store, on a candidate
        // config (parks.md section 2, D-1064-3).
        Command::Config {
            command: ConfigCommand::Check { against },
        } => return config_check(cli, against.as_deref()),
        _ => {}
    }
    let sent;
    let cli = match read_pipeline {
        Some(command) => {
            sent = Cli {
                config: cli.config.clone(),
                json: cli.json,
                direct: cli.direct,
                backup: cli.backup.clone(),
                command,
            };
            &sent
        }
        None => cli,
    };
    // The finder runs here, in the caller's directory and as the caller;
    // only the record of it goes to yardd.
    if let Command::Find(args) = &cli.command
        && args.asks()
    {
        return find::ask(cli, args, env);
    }
    if cli.direct && matches!(cli.command, Command::Page { .. }) {
        return Err(CliError::Usage(
            "page commands require yardd authorization".into(),
        ));
    }
    if cli.direct {
        let yard = std::env::current_exe().map_err(CliError::Exe)?;
        let output = run_live(cli, &yard)?;
        return written(&cli.command, output);
    }
    run_remote(cli, env)
}

/// Send a command to yardd after the local-only commands are handled.
/// Keeping its config out of the local dispatch frame bounds the CLI stack.
fn run_remote(cli: &Cli, env: &dyn Fn(&str) -> Option<String>) -> Result<Output, CliError> {
    let config = cli.config.as_deref().map(Config::load).transpose()?;
    let token = token(config.as_ref(), env)?;
    let url = env("YARD_URL");
    let send = |config: Option<&Config>, request: &Request| send_to(config, request, url.clone());
    let mut ask = |command: Command, stdin: String| {
        let request = Request {
            command,
            stdin,
            token: token.clone(),
        };
        send(config.as_ref(), &request)
    };
    // A file goes in chunks and comes back in parts (D-318-1 part 1): the
    // client reads and writes the local file, never yardd.
    match &cli.command {
        Command::Build(BuildCommand::Slot {
            command: SlotCommand::Run { .. },
        }) => return slot_run::run_bounded(cli, config.as_ref(), &token),
        Command::File {
            command: FileCommand::Get { id, out, by },
        } => return file::get(*id, out, by.clone(), &mut ask),
        Command::Skill {
            command:
                SkillCommand::Show {
                    name,
                    out: Some(out),
                    ..
                },
        } => return skill::save(name, out, &mut ask),
        Command::Job {
            command:
                JobCommand::Log {
                    job,
                    out: Some(out),
                    ..
                },
        } => return job_log::write_out(*job, out, &mut ask),
        Command::Post(PostArgs {
            files,
            file_ids,
            from,
            ..
        }) if !files.is_empty() => {
            if files.len() + file_ids.len() > crate::store::FILES_PER_POST {
                return Err(CliError::Usage(format!(
                    "a post takes at most {} files",
                    crate::store::FILES_PER_POST
                )));
            }
            let mut command = cli.command.clone();
            let mut ids = file_ids.clone();
            for path in files {
                // Uploaded as the post's sender, so the post can take it
                // whoever's token carries it (t-837).
                ids.push(file::upload(path, Some(from), &mut ask)?);
            }
            if let Command::Post(PostArgs {
                files, file_ids, ..
            }) = &mut command
            {
                files.clear();
                *file_ids = ids;
            }
            let mut request = request(&command)?;
            request.token = token.clone();
            return send(config.as_ref(), &request);
        }
        _ => {}
    }
    let mut request = request(&cli.command)?;
    request.token = token;
    if let Command::Wait(_) = &cli.command {
        return wait_retrying(
            &Pace::real(),
            &request,
            &mut |request, within| send_to_within(config.as_ref(), request, url.clone(), within),
            &mut |line| eprintln!("yard: {line}"),
        );
    }
    if let Command::Job {
        command: JobCommand::End { .. },
    } = &cli.command
    {
        return job_end::retrying(
            &Pace::real(),
            &request,
            &mut |request, within| send_to_within(config.as_ref(), request, url.clone(), within),
            &mut |line| eprintln!("yard: {line}"),
        );
    }
    written(&cli.command, send(config.as_ref(), &request)?)
}

/// What yardd answered, with a file the command names written by the
/// caller: yardd is told no path.
fn written(command: &Command, output: Output) -> Result<Output, CliError> {
    match command {
        Command::Page {
            command: PageCommand::Fill { out: Some(out), .. },
        } => {
            std::fs::write(out, &output.text)
                .map_err(|error| CliError::Usage(format!("{}: {error}", out.display())))?;
            Ok(output)
        }
        Command::Park {
            command: ParkCommand::Bundle { out, .. },
        } => write_bundle(output, out),
        Command::Export(ExportArgs {
            out: Some(out),
            force,
            ..
        }) => thread_export::write_out(output, out, *force),
        _ => Ok(output),
    }
}

/// `yard park bundle`: write the bundle yardd answered with to `out`, and
/// print the commit and the ref to push it to in place of its bytes.
pub(crate) fn write_bundle(mut output: Output, out: &Path) -> Result<Output, CliError> {
    use base64::Engine as _;
    let data = output.value["bundle"].as_str().ok_or_else(|| {
        CliError::Service("yardd's answer to park bundle holds no bundle".to_string())
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| CliError::Service(format!("the bundle is not base64: {error}")))?;
    std::fs::write(out, bytes)
        .map_err(|error| CliError::Usage(format!("{}: {error}", out.display())))?;
    if let Value::Object(map) = &mut output.value {
        map.remove("bundle");
        map.insert("out".to_string(), json!(out.display().to_string()));
    }
    let field = |name: &str| output.value[name].as_str().unwrap_or_default().to_string();
    output.text = format!(
        "{} {}\nwrote {}, which holds {} at that commit: `git fetch {} {}`, then push the commit \
         to {}",
        field("commit"),
        field("ref"),
        out.display(),
        field("bundle_ref"),
        out.display(),
        field("bundle_ref"),
        field("ref"),
    );
    Ok(output)
}

/// The config file `--config` or `YARD_CONFIG` names, for a command that
/// needs one.
fn config_path(cli: &Cli) -> Result<&Path, CliError> {
    cli.config
        .as_deref()
        .ok_or_else(|| CliError::Usage("name the config with --config or YARD_CONFIG".to_string()))
}

/// `n` and `noun`, plural but for one.
fn plural(n: usize, noun: &str) -> String {
    match n {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}

/// The pipelines and forms of a file's text, or every refusal, one per
/// line.
fn pipeline_file(text: &str) -> Result<conductor::pipeline_load::Loaded, CliError> {
    conductor::pipeline_load::load(text).map_err(|faults| {
        CliError::Usage(format!(
            "{} refused:\n{}",
            plural(faults.len(), "rule"),
            faults.join("\n")
        ))
    })
}

/// `yard card check`: the verdict `yard post --card` gives the file, and
/// its text form.
fn card_command(command: &CardCommand) -> Result<Output, CliError> {
    let CardCommand::Check { file } = command else {
        return Err(CliError::NeedsService("card withdraw"));
    };
    let text = std::fs::read_to_string(file)
        .map_err(|error| CliError::Usage(format!("{}: {error}", file.display())))?;
    let card = crate::store::QuestionCard::parse_file(&text)
        .map_err(|why| CliError::Usage(format!("--card: {why}")))?;
    let form = card.text_form();
    Output::new(json!({ "ok": true, "card_text": form }), form)
}

/// `yard pipeline show`: the named pipeline as a table, and as JSON its
/// nodes with their type, edges, `when` and `limit`. `yard pipeline check`:
/// the file's pipelines refused or loaded, and with `--against-open` the
/// open tickets of `store` they would park.
fn pipeline_command(
    command: &PipelineCommand,
    store: Option<&Store>,
    config: Option<&Config>,
) -> Result<Output, CliError> {
    use conductor::pipeline::{NodeType, When};
    let name = match command {
        PipelineCommand::Show { name } => name,
        PipelineCommand::Check {
            file,
            against_open,
            text,
        } => {
            let text = match text {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(file)
                    .map_err(|error| CliError::Usage(format!("{}: {error}", file.display())))?,
            };
            let loaded = pipeline_file(&text)?;
            let names: Vec<&String> = loaded.pipelines.keys().collect();
            let mut lines = vec![format!(
                "{}: {} and {} load",
                file.display(),
                plural(loaded.pipelines.len(), "pipeline"),
                plural(loaded.forms.len(), "form")
            )];
            let mut parks = Vec::new();
            if *against_open {
                let (Some(store), Some(config)) = (store, config) else {
                    return Err(CliError::NeedsService("pipeline check --against-open"));
                };
                let settings = conductor::pipeline_load::repo_settings(&text)
                    .map_err(|faults| CliError::Usage(faults.join("\n")))?;
                for (repo, setting) in &settings {
                    let refused = loaded.refuse_choice(repo, setting);
                    if !refused.is_empty() {
                        return Err(CliError::Usage(refused.join("\n")));
                    }
                }
                let pipeline_of = |ticket: &Ticket| {
                    let setting = settings.get(&ticket.repo).cloned().or_else(|| {
                        config
                            .repos
                            .get(&ticket.repo)
                            .and_then(|repo| repo.pipeline.clone())
                    });
                    loaded.for_kind(setting.as_ref(), ticket.kind)
                };
                parks = conductor::pipeline_load::would_park(store, &pipeline_of)?;
                lines.push(match parks.len() {
                    0 => "no open ticket would park pipeline_changed".to_string(),
                    n => format!("{} would park pipeline_changed:", plural(n, "open ticket")),
                });
                lines.extend(parks.iter().map(|park| format!("  {}", park.line())));
            }
            let value = json!({"pipelines": names, "forms": loaded.forms.keys().collect::<Vec<_>>(), "parks": parks});
            return Output::new(value, lines.join("\n"));
        }
    };
    let name = name.as_deref().unwrap_or("default");
    let configured = config.map(|config| &config.pipelines);
    let Some(pipeline) = configured.map_or_else(
        || conductor::pipeline_load::Loaded::default().get(name),
        |loaded| loaded.get(name),
    ) else {
        let mut known = vec!["default".to_string()];
        known.extend(
            configured
                .into_iter()
                .flat_map(|loaded| loaded.pipelines.keys().cloned()),
        );
        known.dedup();
        return Err(CliError::Usage(format!(
            "no pipeline {name}: config gives {}",
            known.join(", ")
        )));
    };
    let nodes: Vec<Value> = pipeline
        .nodes
        .iter()
        .map(|node| {
            let edges: serde_json::Map<String, Value> = node
                .edges
                .iter()
                .map(|(outcome, to)| (outcome.clone(), json!(to)))
                .collect();
            let mut value = json!({
                "node": node.name,
                "type": node.kind.name(),
                "edges": edges,
            });
            match node.kind {
                NodeType::Job(brief) => value["brief"] = json!(brief.name()),
                NodeType::Review(kind) => value["kind"] = json!(kind),
                NodeType::Group => value["members"] = json!(node.members),
                _ => {}
            }
            if let Some(command) = &node.command {
                value["run"] = json!(command.run);
                value["receipt"] = json!(command.receipt);
                if let Some(secs) = command.timeout_secs {
                    value["timeout_secs"] = json!(secs);
                }
            }
            match node.when {
                Some(When::Diagnoses) => value["when"] = json!("diagnoses"),
                Some(When::Bug) => value["when"] = json!("bug"),
                Some(When::Label(label)) => value["when"] = json!({ "label": label }),
                Some(When::SecondReview) => value["when"] = json!("second_review"),
                None => {}
            }
            if let Some(limit) = node.limit {
                value["limit"] = json!({
                    "alert": limit.alert,
                    "park": limit.park,
                    "reason": limit.reason,
                });
            }
            value
        })
        .collect();
    let value = json!({
        "name": pipeline.name,
        "nodes": nodes,
        "rounds_node": pipeline.rounds_node,
        "unreviewed": pipeline.unreviewed,
    });
    Output::new(value, pipeline.table().trim_end().to_string())
}

/// Refuse the arguments that are wrong on their face, before the config or
/// yardd is needed to find out.
fn check_arguments(command: &Command) -> Result<(), CliError> {
    match command {
        Command::Read(ReadArgs {
            open_questions: true,
            kind: Some(kind),
            ..
        }) if *kind != PostKind::Question => Err(CliError::Usage(format!(
            "--open-questions keeps questions, so --kind must be question, not {}",
            kind.word()
        ))),
        _ => Ok(()),
    }
}

/// The command as yardd gets it. A body or answer file is read here, by
/// the caller, and sent as stdin, so yardd needs no access to the caller's
/// files.
pub(crate) fn request(command: &Command) -> Result<Request, CliError> {
    request_with_input(command, &mut std::io::stdin())
}

fn request_with_input(command: &Command, input: &mut dyn Read) -> Result<Request, CliError> {
    let mut command = command.clone();
    let mut stdin = String::new();
    if let Command::Page {
        command:
            PageCommand::Check { file } | PageCommand::Fill { file, .. } | PageCommand::Put { file, .. },
    } = &mut command
    {
        let mut bytes = Vec::new();
        std::fs::File::open(&*file)
            .map_err(CliError::Body)?
            .take(512 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(CliError::Body)?;
        if bytes.len() > 512 * 1024 {
            return Err(CliError::Usage("$: file exceeds 512 KiB".into()));
        }
        stdin = String::from_utf8(bytes)
            .map_err(|e| CliError::Usage(format!("$: invalid UTF-8: {e}")))?;
        *file = PathBuf::from("-");
    }
    if let Command::Page {
        command: PageCommand::Fill { out, .. },
    } = &mut command
    {
        *out = None;
    }
    // A park directory's files go as JSON `[[name, text], ...]`.
    if let Command::Import {
        command: ImportCommand::Github { parks, .. },
    } = &mut command
        && let Some(dir) = parks.take()
    {
        *parks = Some(PathBuf::from("-"));
        let files = crate::import::read_park_dir(&dir)?;
        stdin = serde_json::to_string(&files)?;
    }
    // A new role's charter goes as its text: yardd opens no caller's path.
    if let Command::Role {
        command: RoleCommand::Add { charter, .. },
    } = &mut command
    {
        stdin = match charter.as_os_str() == "-" {
            true => {
                let mut text = String::new();
                input.read_to_string(&mut text).map_err(CliError::Body)?;
                text
            }
            false => std::fs::read_to_string(&*charter).map_err(CliError::Body)?,
        };
        *charter = PathBuf::from("-");
    }
    // A picture is bytes, not text: it goes as base64, refused here when it
    // is over the limit, so it never outgrows the request.
    if let Command::Role {
        command: RoleCommand::Picture {
            file: Some(path), ..
        },
    } = &mut command
    {
        use base64::Engine as _;
        let bytes = match path.as_os_str() == "-" {
            true => {
                let mut bytes = Vec::new();
                input.read_to_end(&mut bytes).map_err(CliError::Body)?;
                bytes
            }
            false => std::fs::read(&*path).map_err(CliError::Body)?,
        };
        if bytes.len() > crate::store::PICTURE_MAX_BYTES {
            crate::store::check_picture(&bytes)?;
        }
        *path = PathBuf::from("-");
        stdin = base64::engine::general_purpose::STANDARD.encode(bytes);
    }
    // A compaction's hook input names the transcript, which only the
    // caller can read: what yardd records is read from it here.
    if let Command::Activation {
        command: ActivationCommand::Restore,
    } = &command
    {
        let mut hook_input = String::new();
        input
            .read_to_string(&mut hook_input)
            .map_err(CliError::Body)?;
        let hook: Value = serde_json::from_str(hook_input.trim()).unwrap_or(Value::Null);
        let (before, after, mark) = crate::activations::compaction_of(&hook);
        stdin = json!({ "before": before, "after": after, "mark": mark }).to_string();
    }
    // A bundle comes back in the answer and the caller writes it: yardd is
    // told no path.
    if let Command::Park {
        command: ParkCommand::Bundle { out, .. },
    } = &mut command
    {
        *out = PathBuf::from("-");
    }
    if let Command::Export(ExportArgs { out, .. }) = &mut command {
        *out = None;
    }
    // A card file is read here into the card's text, beside the body.
    if let Command::Post(PostArgs {
        card, card_body, ..
    }) = &mut command
        && let Some(path) = card.take()
    {
        *card_body = Some(
            std::fs::read_to_string(&path)
                .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?,
        );
    }
    let file = match &mut command {
        Command::Outside {
            command: OutsideCommand::Ask { text_file, .. },
        } => Some(text_file),
        Command::Ticket {
            command: TicketCommand::New(new),
        } => Some(&mut new.body_file),
        Command::Ticket {
            command:
                TicketCommand::Edit(EditArgs { body_file, .. })
                | TicketCommand::Capture(TicketCaptureArgs { body_file, .. }),
        } => Some(body_file),
        Command::Answer(AnswerArgs { text_file, .. })
        | Command::Edit(PostEditArgs { text_file, .. })
        | Command::Post(PostArgs { text_file, .. }) => Some(text_file),
        Command::Entry {
            command: EntryCommand::Set { file, .. },
        } => Some(file),
        Command::Report {
            command: ReportCommand::Write { file, .. },
        } => Some(file),
        Command::Job {
            command: JobCommand::End { form, .. },
        } => form_path::checked(form)?,
        Command::Job {
            command: JobCommand::Run { prompt_file, .. },
        } => Some(prompt_file),
        Command::Unpark(UnparkArgs {
            ruling,
            ruling_file,
            body,
            ..
        }) => {
            // Only one file goes as stdin: with a new body, that is the
            // body, and a ruling file is read here into the ruling.
            if body.is_some()
                && let Some(path) = ruling_file.take()
            {
                both_stdin(Some(&path), body.as_deref())?;
                *ruling = Some(read_text(&path, input)?);
            }
            match body.is_some() {
                true => Some(body),
                false => Some(ruling_file),
            }
        }
        _ => None,
    };
    // Only a file given becomes stdin: an unpark with no note reads none.
    if let Some(file) = file
        && let Some(path) = file.take()
    {
        *file = Some(PathBuf::from("-"));
        stdin = match path.as_os_str() == "-" {
            true => {
                let mut body = String::new();
                input.read_to_string(&mut body).map_err(CliError::Body)?;
                body
            }
            false => std::fs::read_to_string(path).map_err(CliError::Body)?,
        };
    }
    Ok(Request {
        command,
        stdin,
        token: None,
    })
}

/// [`run`], with `yard` as the binary the job runner starts supervisors with.
fn run_live(cli: &Cli, yard: &Path) -> Result<Output, CliError> {
    let config = Config::load(config_path(cli)?)?;
    set_command_zone(&config)?;
    crate::config::publish_host_names(None, &config.hosts);
    let store = Store::open_configured(&config, Arc::new(SystemClock))?;
    let repo = live_repo(&cli.command, &store)?;
    // The ports read the config in force, as yardd's do: a `yard set` value
    // is the file's here too.
    let in_force = crate::settings::in_force(&config, &store)?;
    let live = live_ports(&in_force, yard, repo.as_deref(), &TokenCache::default())?;
    let env = Env {
        store: &store,
        config: &config,
        code_host: &live.code_host,
        jobs: &live.jobs,
        git: &live.git,
    };
    // Only yardd's uid can open the database, and no token says who this is:
    // the record names the uid, whatever `--by` says.
    let mut command = cli.command.clone();
    set_by(&mut command, &direct_name(), true);
    execute(&command, &env, &mut std::io::stdin())
}

/// Count days in `config`'s zone, for a command that runs in this process.
fn set_command_zone(config: &Config) -> Result<(), CliError> {
    let console = config.console.as_ref();
    crate::store::cards::set_command_zone(console.and_then(|console| console.time_zone.as_deref()))
        .map_err(CliError::Usage)
}

/// The repo whose base branch and check a `--direct` command reads: the
/// ticket's, for the commands that run a lane or check a document on the base
/// branch.
fn live_repo(command: &Command, store: &Store) -> Result<Option<String>, CliError> {
    Ok(match command {
        Command::Run(RunArgs { ticket, .. })
        | Command::Adopt(AdoptArgs { ticket, .. })
        | Command::Park {
            command: ParkCommand::Bundle { ticket, .. },
        }
        | Command::Unpark(UnparkArgs { ticket, .. }) => Some(store.ticket(*ticket)?.repo),
        // `ci_ended` is refused on what the ticket's PR shows, `main:` on
        // what main's history does.
        command => match awaited_trigger(command).map(Trigger::parse) {
            Some(Ok(Trigger::Released { ticket, .. })) => Some(store.ticket(ticket)?.repo),
            Some(Ok(Trigger::CiEnded(ticket))) => Some(store.ticket(ticket)?.repo),
            Some(Ok(Trigger::MainGreen { repo, .. } | Trigger::RunEnded { repo, .. })) => {
                Some(repo)
            }
            _ => None,
        },
    })
}

/// The trigger a command is about to wait for, which may need GitHub to say
/// whether it has happened: a commitment's, or a merge hold's `--until`.
pub(crate) fn awaited_trigger(command: &Command) -> Option<&str> {
    match command {
        Command::Commitment {
            command: CommitmentCommand::Add { when, .. },
        } => Some(when),
        Command::Ticket {
            command:
                TicketCommand::Hold(HoldArgs {
                    merge_only: true,
                    clear: false,
                    until,
                    ..
                }),
        } => until.as_deref(),
        _ => None,
    }
}

/// `ticket ready` and `milestone list`, which read a repo's lane share, over
/// lanes already counted in `shares`: yardd counts them with the sets it
/// holds in memory.
pub(crate) fn share_read(
    command: &Command,
    store: &Store,
    config: &Config,
    shares: Shares,
    shared: Option<&crate::service::Shared>,
) -> Result<Output, CliError> {
    match command {
        Command::Ticket {
            command: TicketCommand::Ready,
        } => tickets::ready_shared(store, config, shares, shared),
        Command::Milestone {
            command: MilestoneCommand::List { repo, all },
        } => milestones_shared(store, repo.as_deref(), &shares, *all),
        _ => Err(not_this_command(command)),
    }
}

/// What a function split out of [`execute_store_on`]'s match returns when
/// handed a command it does not run: a bug in the dispatch, not the caller.
pub(crate) fn not_this_command(command: &Command) -> CliError {
    CliError::Service(format!("internal: no handler for {command:?}"))
}
// EXTRACT-HERE

/// The longest ruling `yard unpark --ruling` takes, in characters.
pub(crate) const NOTE_MAX: usize = 2_000;

/// The rows `yard adopt` appended, one line each. When `--rewritten` was
/// given and the head descends from the last pushed commit, one line more
/// says so: no rewrite was needed, and the head adopted as without the flag.
pub(crate) fn adopted(rows: &[EventRow], rewritten: bool) -> Result<Output, CliError> {
    let mut lines = rows.iter().map(event_line).collect::<Vec<_>>();
    let descends = rows
        .iter()
        .find(|row| row.name == "head.adopted")
        .filter(|row| row.payload["rewritten"] != Value::Bool(true));
    if let (true, Some(row)) = (rewritten, descends) {
        lines.push(format!(
            "the head {} descends from the last pushed commit {}: no rewrite was needed",
            row.payload["commit"].as_str().unwrap_or_default(),
            row.payload["from"].as_str().unwrap_or_default(),
        ));
    }
    Output::new(rows, lines.join("\n"))
}

/// The name a record carries as `by`. yardd and `--direct` set it with
/// [`set_by`] before a command runs, so none here is a caller that did not.
pub(crate) fn named(by: &Option<String>) -> Result<&str, CliError> {
    by.as_deref()
        .ok_or_else(|| CliError::Usage("give --by".to_string()))
}

#[cfg(test)]
mod page_tests;

#[cfg(test)]
mod tests;

/// Every `yard post` command in a charter or brief under `briefs/` parses,
/// and passes the headline rules (console-api.md, Headlines, ticket 13).
#[cfg(test)]
mod brief_posts;
