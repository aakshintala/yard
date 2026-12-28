//! The `yard` command surface. Every command builds one JSON value and a
//! plain-text rendering of it; `--json` prints the value.
//!
//! Holds: The `yard` command; one JSON value per command. `yard ticket mark <t>
//! run` and `run --clear` set and clear the `run` mark (`docs/design/parks.md`,
//! section 3, "Tickets no lane works"); `ticket show` prints `run: closed by
//! hand, no lane`.
//!
//! Edit it for: A new subcommand or a change to the command's global options.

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
use crate::ports::job_runner::live::{self as live_jobs, LiveJobRunner, SOCKET_URL};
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
pub mod doctor;
mod entry;
pub(crate) mod file;
mod find;
mod form_path;
mod guide;
mod job_end;
pub(crate) mod job_log;
mod journal;
mod ledger;
mod lessons;
mod search;
mod shelf;
mod short_help;
pub mod slot_run;
pub use archive::ArchiveCommand;
pub use entry::{EntryCommand, repo_role as entry_repo_role};
pub use journal::JournalCommand;
pub use ledger::LedgerCommand;
pub use lessons::{LessonCommand, SessionCommand};
pub use report::ReportCommand;
pub use shelf::ShelfCommand;

mod activation;
mod args;
mod board;
pub(crate) mod command_forms;
mod post_edits;
mod post_refs;
mod report;
pub use post_edits::PostEditArgs;
mod credentials;
mod finding;
mod live;
mod park;
mod roles;
mod stats;
mod stop;
mod thread_export;
mod ticket_args;
mod tickets;
mod topic_list;
pub mod variant_args;
mod works;
pub use activation::*;
pub use args::*;
pub use board::*;
pub use credentials::*;
pub use finding::FindingCommand;
pub use live::*;
pub use park::*;
pub use roles::*;
pub use stats::StatsCommand;
pub use stop::*;
pub use thread_export::export_topic;
pub use ticket_args::*;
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
pub const EXIT_PARK: u8 = 20;
/// `yard wait` whose `--timeout` ran out while `yardd` could not be reached.
pub const EXIT_UNREACHABLE: u8 = 3;
/// A command `yardd` refused because a deploy is not confirmed: nothing was
/// done, and it can be sent again once the deploy ends
/// (docs/design/worker.md, section 9a).
pub const EXIT_DEPLOYING: u8 = 30;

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
    pub config: Option<PathBuf>,
    /// Print one JSON value instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    /// Open the database directly instead of asking yardd. For tests and
    /// recovery only: yardd is the one writer while it runs.
    #[arg(long, global = true)]
    pub direct: bool,
    /// Run a read (`read`, `ticket show`, `ticket list`, `journal list`,
    /// `journal show`, `entry show`, `entry list`, `entry history`) against a backup copy of the store, opened read-only,
    /// with yardd up or down: a `.db`, `.db.gz` or `.db.zst` copy, or a backup
    /// directory, whose newest copy is read. Any other command is refused
    /// (`docs/contracts.md`, Migrations, "Reading a copy").
    #[arg(long, global = true, value_name = "PATH")]
    pub backup: Option<PathBuf>,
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
    pub fn command() -> clap::Command {
        on_parser_stack(<Self as clap::CommandFactory>::command)
    }
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Print role guidance for a topic, or list the available guides.
    Guide { topic: Option<String> },
    /// Create, show, list, close and link tickets.
    Ticket {
        #[command(subcommand)]
        command: TicketCommand,
    },
    /// Claim a ticket for a holder. Fails while a live claim exists.
    Claim(ClaimArgs),

    /// Run one conductor pass over a ticket. Exits 0 when done, 10 on a wait,
    /// 20 on a park.
    Run(RunArgs),

    /// Print a ticket's events, oldest first.
    Events(EventsArgs),

    /// Acknowledge a ticket's round alert, so round 6 does not stop it.
    Ack(AckArgs),

    /// Approve a ticket's pushed head for merge as its repo's
    /// `second_review.role`: it stands in for the second review for named
    /// paths, and is the only approval a change to a required check takes.
    /// A new head needs a new approval.
    Approve(ApproveArgs),

    /// Let yardd launch a ticket whose last record is a park or a spend stop.
    ///
    /// An unpark of a `job_failed` park at the check runs the check again
    /// with no repair job: the repair's park limit is spent. To get a
    /// repair after a ruling, run `yard ticket place <ticket> repair
    /// --decision <id>` first, then unpark.
    Unpark(UnparkArgs),
    /// Leave guidance for a ticket's next job: a `ticket` decision, which
    /// every later brief on the ticket carries. It goes to the park's taker
    /// when the ticket is parked, and otherwise to the caller, so nobody is
    /// woken. Prints the post's id.
    Note(NoteArgs),

    /// Hand a parked ticket to another taker.
    Park {
        #[command(subcommand)]
        command: ParkCommand,
    },
    /// Run a bug's diagnosis once more after it found no cause.
    Diagnose {
        #[command(subcommand)]
        command: DiagnoseCommand,
    },
    /// Adopt a head pushed by hand to a ticket parked `head_moved`: the
    /// worktree must be clean and its head the PR's head on GitHub,
    /// descending from the last pushed commit unless `--rewritten`. The
    /// ticket runs again, with the check, the CI wait and the first review
    /// on that head.
    Adopt(AdoptArgs),

    /// Answer the questions a ticket parked on: record the answer as a
    /// decision its briefs carry, and let it run again.
    Answer(AnswerArgs),
    /// Record a decision.
    Decision {
        #[command(subcommand)]
        command: DecisionCommand,
    },
    /// The order of a repo's milestones: the dispatcher starts work in an
    /// earlier milestone first (`docs/design/order.md` section 3).
    Milestone {
        #[command(subcommand)]
        command: MilestoneCommand,
    },
    /// Settle open findings, held for surveyor or not: close them and
    /// record the ruling as a decision the briefs carry. Settling the last
    /// open finding lifts a `round_limit` or `surveyor` park, and settling
    /// the last stuck finding a `finding_stuck` park: `unparked` follows.
    Settle(SettleArgs),
    /// Correct what a verify said about findings: `yard finding cause <id>...
    /// <cause> --decision D-<ticket>-<n>` gives open findings another cause,
    /// and lifts an `environment` park once no environment finding is left.
    Finding {
        #[command(subcommand)]
        command: FindingCommand,
    },
    /// Write a post to a name, or to `all`. Prints the post's id.
    ///
    /// From a configured role it also prints `starts:` and `reads later:`
    /// (`starts` and `reads_later` with `--json`). `starts` is the roles the
    /// rule makes the post start, whatever they are doing now: a running,
    /// queued, capped or attached role is in it. The thread's other
    /// subscribed roles read the post on a later run. A role's thread post
    /// starts a subscriber when it names it with `--ask`, replies with
    /// `--reply-to` to its question or decision or to its post naming the
    /// writer, or answers its declared wait on the writer.
    /// Use `yard post edit` to edit an existing post.
    Post(PostArgs),
    /// Edit your post's text at the revision you read. Keeps its history.
    Edit(PostEditArgs),
    /// Print the posts for a name, or for `all`, oldest first: one tab-separated
    /// line each. With `--id`, print one post's body unescaped instead.
    Read(ReadArgs),
    /// Resolve an alert sent to you when its cause ends, or, as its chair,
    /// a stand-up: `yardd` writes the resolving line in the thread
    /// (console-api.md, The board). A thread never closes.
    Resolve(ResolveArgs),

    /// React to a post in a thread with one emoji, or `+1` to agree
    /// (console-api.md Amendment 22): the post's author gets one item for
    /// the reactions of 5 seconds. Reacting twice with one emoji does
    /// nothing.
    React(ReactArgs),
    /// Open, edit, list, hide and show channels.
    Work {
        #[command(subcommand)]
        command: WorkCommand,
    },
    /// Place, rename, subscribe to or list topics.
    Topic {
        #[command(subcommand)]
        command: TopicCommand,
    },
    /// A role's mark on the console.
    Role {
        #[command(subcommand)]
        command: RoleCommand,
    },
    /// A file on a post: get it, remove it, or purge the bytes no post uses.
    File {
        #[command(subcommand)]
        command: FileCommand,
    },
    /// Block until a post for a name, or for `all`, has an id above `--after`,
    /// then print every such post in the `read` format, and a line `seen:
    /// <topic> <id>` for each topic they are in, with the newest printed.
    /// Prints nothing at the timeout.
    Wait(WaitArgs),

    /// Stop yardd launching passes. Passes running go on.
    Pause(PauseArgs),

    /// Let yardd launch passes again. A pause the owner set is the owner's
    /// to lift; a role's resume of it is refused. A red main's hold is not
    /// a pause: it ends when main is green.
    Resume(ResumeArgs),

    /// Set a host's lane, build and job caps while yardd runs. A cap never
    /// takes effect above the host's ceiling: its worker's `capacity`, or
    /// for a host in this process its `[hosts.<name>]` lanes, builds and
    /// jobs. Prints the effective caps beside the asked ones when they
    /// differ.
    Caps(CapsArgs),

    /// Set an operating setting while yardd runs, over the config file's
    /// value (docs/design/settings.md): the next use takes it. `yard
    /// settings` lists the keys. A value admin set is changed only by admin.
    Set(SetArgs),
    /// Every operating setting: the value in force, the file's, and who set
    /// it, when and why; then what each host runs with: for a connected
    /// worker, its version and ceilings as it registered them, and every
    /// host's `test_threads` (`docs/design/settings.md`, "Worker files").
    Settings,
    /// Print yardd's state: paused, red mains, running passes, build slots.
    /// With `--role`, set that role's status for the console instead.
    Status(StatusArgs),

    /// Issue, list, revoke and rotate tokens.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Enrol, list and revoke the owner's passkeys. Admin only.
    Owner {
        #[command(subcommand)]
        command: OwnerCommand,
    },
    /// Notifications to the owner's devices. Admin only.
    Push {
        #[command(subcommand)]
        command: PushCommand,
    },
    /// Add, list, mark done and drop a role's commitments: "when <trigger>
    /// then <text>". yardd posts a `due` post to the role when one fires.
    Commitment {
        #[command(subcommand)]
        command: CommitmentCommand,
    },
    /// Add, rescope, retire and list a role's lessons: short operational
    /// facts, each scoped to the activations it reaches.
    Lesson {
        #[command(subcommand)]
        command: LessonCommand,
    },
    /// Mark a post as a miss: an answer wrong for lack of context, or a
    /// commitment missed.
    Miss(MissArgs),

    /// The session log (list, show, search; harness.md section 3), a
    /// role's session reset, and a long session's usage (record).
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Write and read a role's journal: short lines a session leaves for
    /// the role's other sessions (roles.md, section 10).
    Journal {
        #[command(subcommand)]
        command: JournalCommand,
    },
    /// Set, show, list, trace and end a long-lived entry: text a role
    /// keeps current in place, every version kept (roles.md, section 2d).
    Entry {
        #[command(subcommand)]
        command: EntryCommand,
    },
    /// Read a channel's or a role's Direct shelf, and put, pin, unpin or remove its items
    /// (console-api.md, The channel's shelf).
    Shelf {
        #[command(subcommand)]
        command: ShelfCommand,
    },
    /// Write a repo's standing report (console-api.md, Standing reports).
    Report {
        #[command(subcommand)]
        command: ReportCommand,
    },
    /// Full-text search over the text of posts, decisions, journal lines,
    /// lessons and commitments, newest first (roles.md, section 10). A
    /// role finds only its own journal lines. Not for a lane.
    Search(SearchArgs),
    /// Run one read-only SELECT over the tables `--schema` lists: at most
    /// 500 rows and 5 seconds (roles.md, section 10). A role reads its
    /// journal lines through the view `journal_own`. Not for a lane.
    Query(QueryArgs),
    /// Ask a cheap model to look something up in yard's records and a clone
    /// at main: a short answer with the lines it rests on, or "not found"
    /// (roles.md, section 10). Not for a lane.
    Find(find::FindArgs),

    /// A role's activations. `brief` prints the brief one would get.
    Activation {
        #[command(subcommand)]
        command: ActivationCommand,
    },
    /// The self-improvement run's inputs.
    Improve {
        #[command(subcommand)]
        command: ImproveCommand,
    },
    /// The stand-up's ledger: each change, the figure it should move and
    /// whether it did (roles.md section 4).
    Ledger {
        #[command(subcommand)]
        command: LedgerCommand,
    },
    /// Stop a ticket's running jobs, move a job to other tools, or show a
    /// job. yardd only.
    Job {
        #[command(subcommand)]
        command: JobCommand,
    },
    /// `slot` and `cache`, in an enum of their own: clap builds each
    /// subcommand of this one inside a single function, and a debug build
    /// gives it a stack frame for every variant, which a test thread's 2 MiB
    /// stack has little room left for.
    #[command(flatten)]
    Build(BuildCommand),
    /// Back the store up now and push the copy off the host. yardd only.
    Backup {
        #[command(subcommand)]
        command: BackupCommand,
    },
    /// Deploy the tools repo to every worker. yardd only.
    Tools {
        #[command(subcommand)]
        command: ToolsCommand,
    },
    /// Deploy yardd and its workers from a commit of main whose full run
    /// passed: start, watch, stop or roll back a deploy, or name the commit
    /// to use (worker.md, section 9a). yardd only.
    Deploy {
        #[command(subcommand)]
        command: DeployCommand,
    },
    /// Give up a lane host that will not return. yardd only.
    Host {
        #[command(subcommand)]
        command: HostCommand,
    },
    /// An alert from yardd that a role acts on (console-api.md Amendment 15).
    Alert {
        #[command(subcommand)]
        command: AlertCommand,
    },
    /// The review worker's switch (identities.md ticket 6). yardd only.
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// yardd's config file (`docs/design/settings.md`). yardd only.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// The console's restart buttons, from the CLI: a role's session, or
    /// every connected worker. yardd only.
    Restart {
        #[command(subcommand)]
        command: RestartCommand,
    },
    /// The console's stop-lane button, from the CLI. yardd only.
    Lane {
        #[command(subcommand)]
        command: LaneCommand,
    },
    /// Bring a repo's open issues in as tickets
    /// (`docs/design/move.md`, section 3).
    Import {
        #[command(subcommand)]
        command: ImportCommand,
    },
    /// Send a repo's open tickets back to their issues for the old tools
    /// (`docs/design/move.md`, section 8), or with `--topic` print a thread
    /// as Markdown (contracts.md, Board). A subcommand or `--topic`, never
    /// both.
    #[command(args_conflicts_with_subcommands = true, arg_required_else_help = true)]
    Export(ExportArgs),

    /// Search and read the closed issues and comments the import archived
    /// (`docs/design/move.md`, section 3). Read-only; never a ticket.
    Archive {
        #[command(subcommand)]
        command: ArchiveCommand,
    },
    /// A 1-hour token of the agents App for one repo, limited to what the
    /// caller may do. Prints the token; `--json` prints `{token,
    /// expires_at}`. yardd only.
    GhToken(GhTokenArgs),

    /// git's credential helper: answers `get` for a GitHub repo the config
    /// names with a token from `gh-token`, and nothing else. `store` and
    /// `erase` do nothing.
    Credential(CredentialArgs),

    /// Where waiting went over the last `--days` days
    /// (`docs/design/worker.md`, section 6b): each reason and host's time,
    /// most first, and the time no run of yardd recorded.
    Waits(WaitsArgs),

    /// The pipelines a ticket's steps follow (`docs/design/pipeline.md`).
    Pipeline {
        #[command(subcommand)]
        command: PipelineCommand,
    },
    /// Cards on a question to the owner (`docs/design/console-cards.md`).
    Card(CardArgs),
    /// The local check's receipts (`docs/design/pipeline.md`, section 5).
    Check {
        #[command(subcommand)]
        command: CheckCommand,
    },
    /// The flaky tests yard has seen (`docs/contracts.md`, `flake.seen`).
    Flake {
        #[command(subcommand)]
        command: FlakeCommand,
    },
    /// Measures read from the store (`docs/design/pipeline.md`, section 6).
    Stats {
        #[command(subcommand)]
        command: StatsCommand,
    },
}

/// A ticket id, written `t-<n>` or `<n>`.
/// `<n>h` or `<n>d`, with `n` at least 1, as milliseconds.
/// Where a `--since` starts: a span back from now, in ms, or a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Since {
    Span(i64),
    At(Timestamp),
}

impl Since {
    /// The instant it names, `now` being now.
    pub fn from(self, now: Timestamp) -> Timestamp {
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
pub fn host_resume(store: &Store, host: &str, step: &str, by: &str) -> Result<Output, CliError> {
    let ended = store.resume_dispatch(host, step, by)?;
    let text = ended
        .iter()
        .map(|stop| format!("{} resumed on {host}", stop.step()))
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(json!({ "host": host, "resumed": ended, "by": by }), text)
}

/// What a command runs against: the store, the config and the ports.
pub struct Env<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    pub code_host: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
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
        Command::File { command } => {
            matches!(command, FileCommand::Get { .. } | FileCommand::Read { .. })
        }
        Command::Job { command } => {
            matches!(
                command,
                JobCommand::Show { .. }
                    | JobCommand::Log { .. }
                    | JobCommand::Wait { .. }
                    | JobCommand::Output { .. }
            )
        }
        Command::Milestone { command } => matches!(command, MilestoneCommand::List { .. }),
        Command::Lesson { command } => matches!(command, LessonCommand::List { .. }),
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
    if cli.direct {
        let yard = std::env::current_exe().map_err(CliError::Exe)?;
        let output = run_live(cli, &yard)?;
        return written(&cli.command, output);
    }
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
pub fn write_bundle(mut output: Output, out: &Path) -> Result<Output, CliError> {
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

/// Send `request` to `yardd`: to the network API at [`api_url`], else on the
/// config's socket.
fn send(config: Option<&Config>, request: &Request) -> Result<Output, CliError> {
    send_within(config, request, None)
}

/// [`send`], giving up on an answer that takes longer than `within`.
fn send_within(
    config: Option<&Config>,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    // A test names its own address, by `config` or `send_to`: the `YARD_URL`
    // it inherited is a lane's, which names the live `yardd` (t-905).
    let inherited = if cfg!(test) {
        None
    } else {
        std::env::var("YARD_URL").ok()
    };
    send_to_within(config, request, inherited, within)
}

/// [`send`], with `env` standing for `YARD_URL`.
fn send_to(
    config: Option<&Config>,
    request: &Request,
    env: Option<String>,
) -> Result<Output, CliError> {
    send_to_within(config, request, env, None)
}

/// [`send_within`], with `env` standing for `YARD_URL`.
fn send_to_within(
    config: Option<&Config>,
    request: &Request,
    env: Option<String>,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    match (api_url(config, env), config) {
        (Some(url), _) => server::ask_url_within(&url, request, within),
        (None, Some(config)) => server::ask_within(&config.service.socket, request, within),
        (None, None) => Err(CliError::Usage(
            "name the config with --config or YARD_CONFIG, or the network API with YARD_URL"
                .to_string(),
        )),
    }
}

/// The network API address a command is sent to, or `None` for the socket:
/// `YARD_URL` (`env`) when set and not empty, else the config's `[client]
/// url`, whether or not a config is named (t-350, D27). The URL needs a
/// token: with none, [`server::ask_url`] fails naming `YARD_TOKEN`.
/// `YARD_URL` as [`SOCKET_URL`] is the socket whatever the config says.
fn api_url(config: Option<&Config>, env: Option<String>) -> Option<String> {
    if env.as_deref() == Some(SOCKET_URL) {
        return None;
    }
    env.filter(|url| !url.is_empty())
        .or_else(|| config.and_then(|config| config.client.url.clone()))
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

/// Run a command and return what it prints. `stdin` is read only for a body
/// given as `-`.
pub fn execute(command: &Command, env: &Env<'_>, stdin: &mut dyn Read) -> Result<Output, CliError> {
    if let Some(when) = awaited_trigger(command) {
        let config = Arc::new(env.config.clone());
        conductor::check_ci_ended_add(env.store, &config, when, |repo, pr| {
            Ok::<_, CliError>(Some(
                env.code_host
                    .fetch_pr(repo, pr)
                    .map_err(ConductorError::from)?,
            ))
        })?;
        conductor::check_main_green_add(&config, when, |repo, shas, counted| {
            Ok::<_, CliError>(
                conductor::main_since(env.code_host, repo, shas, counted)
                    .map_err(ConductorError::from)?,
            )
        })?;
        // A hold refuses a run wait itself, without reading GitHub.
        if matches!(command, Command::Commitment { .. }) {
            conductor::check_run_ended_add(&config, when, |repo, run| {
                Ok::<_, CliError>(
                    env.code_host
                        .workflow_run(repo, run)
                        .map_err(ConductorError::from)?,
                )
            })?;
        }
    }
    match command {
        Command::Run(RunArgs {
            ticket,
            host,
            holder,
        }) => run_pass(*ticket, host.as_deref(), holder.as_deref(), env),
        Command::Adopt(AdoptArgs {
            ticket,
            by,
            note,
            rewritten,
        }) => {
            let by = named(by)?;
            let rows = conductor::adopt(
                env.store,
                env.git,
                env.code_host,
                *ticket,
                by,
                note,
                *rewritten,
            )?;
            adopted(&rows, *rewritten)
        }
        Command::Import { command } => {
            import_command(command, env.store, env.config, env.code_host, stdin)
        }
        Command::Export(ExportArgs {
            command: Some(_), ..
        })
        | Command::Ticket {
            command: TicketCommand::Return(_),
        } => move_out(command, env.store, env.config, env.git, env.code_host),
        Command::Ticket {
            command: TicketCommand::Hold(args),
        } if args.reads_github() => hold_external(env.store, env.code_host, args),
        command => {
            let on_base = |repo: &str, path: &str| -> Result<bool, CliError> {
                Ok(env
                    .git
                    .exists_on_base(repo, path)
                    .map_err(ConductorError::from)?)
            };
            let made =
                execute_store_on(command, env.store, env.config, stdin, &|| Ok(()), &on_base)?;
            match command {
                Command::Ticket {
                    command: TicketCommand::New(new),
                } => with_issue(env.store, new, made, || file_issues(env, &new.repo)),
                // With no yardd, no queue holds a slot: the runner stops it.
                Command::Ticket {
                    command: TicketCommand::Place(place),
                } => {
                    end_superseded_checks(
                        env.store,
                        place.ticket,
                        &|_| false,
                        &|key| Ok(env.jobs.stop(key)?),
                        &|key, error| {
                            eprintln!("yard: stopping {}'s check {key}: {error}", place.ticket)
                        },
                    )?;
                    Ok(made)
                }
                _ => Ok(made),
            }
        }
    }
}

/// File the issues the repo's new tickets want, through the redactor, as
/// yardd's tick does.
fn file_issues(env: &Env<'_>, repo: &str) -> Result<(), String> {
    let store = env.store;
    let issued = move |word: &str| {
        !matches!(
            store.token_by_hash(&crate::service::actor::hash(word)),
            Ok(None)
        )
    };
    let redactor = Redactor::from_config(env.config, Box::new(issued));
    let github = Redacting {
        code_host: env.code_host,
        redactor: &redactor,
    };
    let clean = |text: &str| github.clean(text);
    crate::sync::publish(store, env.config, &github, repo, &clean)
        .map_err(|error| error.to_string())
}

/// After `yard ticket new`: the ticket's issue is filed now, unless the
/// ticket is `--internal` or has one (`docs/design/move.md`, section 5).
/// `file` files the issues the repo wants. When it fails the ticket still
/// wants its issue, which yardd's next tick files, and the command says so
/// on stderr: the ticket exists, and a retry would make a second one.
pub fn with_issue(
    store: &Store,
    new: &NewArgs,
    made: Output,
    file: impl FnOnce() -> Result<(), String>,
) -> Result<Output, CliError> {
    if new.internal {
        return Ok(made);
    }
    let id: TicketId = serde_json::from_value(made.value["id"].clone())?;
    if store.ticket(id)?.github_issue.is_some() {
        return Ok(made);
    }
    let mut made = made;
    if let Err(error) = file() {
        made.notes.push(format!(
            "{id}: its issue is not filed yet ({error}); yardd files it on its next tick"
        ));
        return Ok(made);
    }
    let ticket = store.ticket(id)?;
    if ticket.github_issue.is_none() {
        made.notes.push(format!(
            "{id}: its issue is not filed yet; yardd files it on its next tick"
        ));
    }
    Ok(Output {
        value: serde_json::to_value(&ticket)?,
        text: ticket_line(&ticket),
        ..made
    })
}

/// `yard export github` and `yard ticket return` (move.md sections 6 and
/// 8), through `git` on the repo's clone and `github`.
pub fn move_out(
    command: &Command,
    store: &Store,
    config: &Config,
    git: &dyn Git,
    github: &dyn GitHub,
) -> Result<Output, CliError> {
    let report = match command {
        Command::Export(ExportArgs {
            command: Some(ExportCommand::Github { repo, .. }),
            ..
        }) => crate::export::github(store, config, git, github, repo)?,
        Command::Ticket {
            command: TicketCommand::Return(TicketReturnArgs { ticket, why, by }),
        } => crate::export::return_ticket(store, config, git, github, *ticket, why, named(by)?)?,
        _ => return Err(CliError::Usage("not an export or a return".to_string())),
    };
    let text = report.text.trim_end().to_string();
    Output::new(report, text)
}

/// `yard import github`. Park files come from the directory named, or, for
/// `--parks -`, from `stdin` as JSON `[[name, text], ...]`: what the client
/// sends yardd.
pub fn import_command(
    command: &ImportCommand,
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let ImportCommand::Github {
        repo,
        parks,
        dry_run,
        by,
    } = command;
    let files: Vec<(String, String)> = match parks {
        None => Vec::new(),
        Some(path) if path.as_os_str() == "-" => {
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            serde_json::from_str(&text)?
        }
        Some(dir) => crate::import::read_park_dir(dir)?,
    };
    let report = crate::import::github(store, config, github, repo, &files, *dry_run, named(by)?)?;
    let text = report.text.trim_end().to_string();
    Output::new(report, text)
}

/// Run a command that needs only the store: every command but `run` and
/// yardd's own (pause, resume, status).
pub fn execute_store(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    execute_store_guarded(command, store, config, stdin, &|| Ok(()))
}

/// A check a write repeats inside its own transaction: yardd's table check,
/// for the rows that read the store.
pub type Guard<'a> = &'a dyn Fn() -> Result<(), String>;

/// [`execute_store`] for yardd. `unpark` and `ticket close`, whose rows in
/// the identities table depend on the ticket's record and claim, run `guard`
/// in the transaction that writes, so a record that changed after yardd
/// admitted the request refuses it.
pub fn execute_store_guarded(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let on_base = |_: &str, _: &str| -> Result<bool, CliError> {
        Err(CliError::Service(
            "--not-a-gap reads the base branch: run it through yardd or with --direct".to_string(),
        ))
    };
    execute_store_on(command, store, config, stdin, guard, &on_base)
}

/// Whether a path is a file on a repo's base branch, after a fetch
/// ([`crate::ports::git::Git::exists_on_base`]): what `yard unpark
/// --not-a-gap` asks of the document it names.
pub type OnBase<'a> = &'a dyn Fn(&str, &str) -> Result<bool, CliError>;

/// [`execute_store_guarded`] with `on_base`, the git read `yard unpark
/// --not-a-gap` needs.
pub fn execute_store_on(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
    on_base: OnBase<'_>,
) -> Result<Output, CliError> {
    match command {
        Command::Guide { topic } => guide::show(topic.as_deref()),
        Command::Ticket { command } => ticket_command(command, store, config, stdin, guard),
        Command::Commitment { command } => commitment_command(command, store, config),
        Command::Lesson { command } => lessons::lesson_command(command, store, config),
        Command::Archive { command } => archive::archive_command(command, store),
        Command::Miss(MissArgs {
            post,
            kind,
            why,
            by,
        }) => lessons::miss(store, *post, kind, named(by)?, why),
        Command::Session { command } => lessons::session_command(command, store),
        Command::File { command } => file::file_command(command, store, config, stdin),
        Command::Journal { command } => journal::journal_command(command, store),
        Command::Shelf { command } => shelf::shelf_command(command, store, config),
        Command::Report { command } => report::report_command(command, store, config, stdin),
        Command::Entry { command } => entry::entry_command(command, store, config, stdin),
        Command::Ledger { command } => ledger::ledger_command(command, store),
        Command::Search(SearchArgs {
            words,
            kind,
            role,
            ticket,
            since,
            limit,
        }) => {
            let filter = crate::store::SearchFilter {
                kind: kind.clone(),
                role: role.clone(),
                ticket: *ticket,
                since: since.map(|span| Timestamp(store.now().0.saturating_sub(span))),
                limit: *limit,
            };
            search::search(store, &words.join(" "), &filter)
        }
        Command::Query(QueryArgs {
            select,
            schema,
            full,
        }) => search::query(store, select.as_deref(), *schema, *full),
        Command::Find(args) => find::stored(store, &find::known(config), args),
        Command::Activation {
            command: ActivationCommand::Restore,
        } => restore_command(store, config, stdin),
        Command::Activation { command } => activation_command(command, store, config),
        Command::Improve {
            command: ImproveCommand::Inputs { role, input },
        } => {
            let text = crate::improve::input_text(store, role, input).map_err(CliError::Usage)?;
            Output::raw(json!({ "role": role, "input": input, "text": text }), text)
        }
        Command::Job {
            command: JobCommand::Stop { .. },
        } => Err(CliError::NeedsService("job stop")),
        Command::Job {
            command: JobCommand::End { .. },
        } => Err(CliError::NeedsService("job end")),
        Command::Job { .. } => Err(CliError::NeedsService("job")),
        Command::Build(BuildCommand::Slot { .. }) => Err(CliError::NeedsService("slot")),
        Command::Build(BuildCommand::Cache { .. }) => Err(CliError::NeedsService("cache clear")),
        Command::Backup { .. } => Err(CliError::NeedsService("backup now")),
        Command::Tools { .. } => Err(CliError::NeedsService("tools deploy")),
        Command::Deploy { .. } => Err(CliError::NeedsService("deploy")),
        Command::Host {
            command: HostCommand::Resume { host, step, by },
        } => host_resume(store, host, step, by.as_deref().unwrap_or("admin")),
        Command::Host { .. } => Err(CliError::NeedsService("host forget")),
        Command::Review { .. } => Err(CliError::NeedsService("review trust-on")),
        Command::Config { .. } => Err(CliError::NeedsService("config reload")),
        Command::Restart { .. } => Err(CliError::NeedsService("restart")),
        Command::Lane { .. } => Err(CliError::NeedsService("lane stop")),
        Command::Claim(ClaimArgs {
            ticket,
            holder,
            lease_secs,
        }) => {
            let holder = holder
                .as_deref()
                .ok_or_else(|| CliError::Usage("give --holder".to_string()))?;
            let claim = store.claim(*ticket, holder, Duration::from_secs(*lease_secs))?;
            let text = format!(
                "{} claimed by {} until {}",
                claim.ticket, claim.holder, claim.expires_at.0
            );
            Output::new(claim, text)
        }
        Command::Run(_) => Err(CliError::NeedsService("run")),
        Command::Adopt(_) => Err(CliError::NeedsService("adopt")),
        Command::Import { .. } => Err(CliError::NeedsService("import")),
        Command::Export(ExportArgs {
            topic: Some(topic), ..
        }) => export_topic(store, *topic),
        Command::Export(ExportArgs { command: None, .. }) => Err(CliError::Usage(
            "yard export takes a subcommand or --topic".to_string(),
        )),
        Command::Export(_) => Err(CliError::NeedsService("export")),
        Command::Pause(_) => Err(CliError::NeedsService("pause")),
        Command::Resume(_) => Err(CliError::NeedsService("resume")),
        Command::Caps(_) => Err(CliError::NeedsService("caps")),
        Command::Set(_) | Command::Settings => {
            settings_command(command, store, config, crate::store::ADMIN)
        }
        Command::Status(StatusArgs {
            note: Some(repo),
            by,
            ..
        }) => {
            let id = store.note_status(repo, named(by)?)?;
            let preparation = store.is_status_prep(id)?;
            let text = match preparation {
                true => format!(
                    "A-{id}, the preparation run: {repo}'s status note follows when it ends"
                ),
                false => format!("A-{id}"),
            };
            Output::new(
                json!({ "activation": id, "repo": repo, "preparation": preparation }),
                text,
            )
        }
        Command::Status(StatusArgs {
            role: Some(role),
            doing,
            waiting,
            ..
        }) => {
            let status = store.set_role_status(
                &config.role_names(),
                role,
                doing.as_deref().unwrap_or_default(),
                waiting,
            )?;
            let text = format!("{}: {}", status.name, status.doing);
            Output::new(status, text)
        }
        Command::Status(_) => Err(CliError::NeedsService("status")),
        Command::Token { .. } => Err(CliError::NeedsService("token")),
        Command::Owner { .. } => Err(CliError::NeedsService("owner")),
        Command::Push { .. } => Err(CliError::NeedsService("push")),
        Command::GhToken(_) => Err(CliError::NeedsService("gh-token")),
        Command::Credential(_) => Err(CliError::Usage(
            "credential is git's helper and runs in the client".to_string(),
        )),
        Command::Pipeline { command } => pipeline_command(command, Some(store), Some(config)),
        Command::Card(CardArgs {
            command: CardCommand::Withdraw { id, by, why },
        }) => {
            let post = store.withdraw_question(*id, named(by)?, why)?;
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Card(CardArgs { command }) => card_command(command),
        Command::Waits(WaitsArgs { days }) => waits(store, *days),
        Command::Stats { command } => stats::stats_command(command, store, config),
        Command::Flake {
            command: FlakeCommand::List,
        } => flake_list(store),
        Command::Check {
            command: CheckCommand::Forget { ticket },
        } => {
            let forgotten = store.forget_receipts(*ticket)?;
            let text = format!("{ticket}: {forgotten} check receipts deleted");
            Output::new(
                serde_json::json!({"ticket": ticket, "forgotten": forgotten}),
                text,
            )
        }
        Command::Edit(args) => post_edits::edit(store, config, args, stdin),
        Command::Post(PostArgs { kind, .. }) => {
            let result = post_command(command, store, config, stdin);
            guide::post_result_store(*kind, result)
        }
        Command::Read(ReadArgs { .. }) => read_command(command, store),
        Command::React(ReactArgs {
            post,
            emoji,
            from,
            remove,
        }) => {
            let (done, word) = match remove {
                true => (store.unreact(*post, from, emoji), "removed"),
                false => (store.react(*post, from, emoji), "reacted"),
            };
            done?;
            Output::new(
                serde_json::json!({ "post": post, "emoji": emoji, "by": from, "removed": remove }),
                format!("{word} {emoji} on {post}"),
            )
        }
        Command::Resolve(ResolveArgs { id, by, text, seen }) => {
            let post = match store.resolve_topic_seen(*id, by, text.as_deref(), *seen) {
                Err(StoreError::Stale {
                    seen,
                    newest,
                    newer,
                }) => return stale_output(store, seen, newest, &newer),
                resolved => resolved?,
            };
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Alert {
            command: AlertCommand::Hand { post, why, by },
        } => {
            let by = by
                .as_deref()
                .ok_or_else(|| CliError::Usage("--by names the role handing it on".into()))?;
            let card = store.hand_alert(*post, by, why)?;
            let text = card.id.to_string();
            Output::new(card, text)
        }
        Command::Work {
            command:
                WorkCommand::Open {
                    name,
                    slug,
                    scope,
                    keeper,
                    by,
                },
        } => {
            let work = store.open_work(&NewWork {
                slug: slug.clone(),
                name: name.clone(),
                scope: scope.clone(),
                keeper: keeper.clone(),
                by: named(by)?.to_string(),
            })?;
            let text = work.slug.clone();
            Output::new(work, text)
        }
        Command::Work {
            command: command @ WorkCommand::Edit { .. },
        } => works::edit(command, store),
        Command::Role {
            command:
                RoleCommand::Mark {
                    role,
                    glyph,
                    colour,
                    list,
                    by,
                },
        } => role_mark(
            store,
            config,
            role.as_deref().or(by.as_deref()),
            glyph.as_deref(),
            colour.as_deref(),
            *list,
            by.as_deref(),
        ),
        Command::Role {
            command: RoleCommand::Picture { file, clear, by },
        } => role_picture(store, config, file.as_deref(), *clear, by.as_deref(), stdin),
        Command::Role {
            command: RoleCommand::Name { text, clear, by },
        } => roles::role_name(store, config, text.as_deref(), *clear, by.as_deref()),
        Command::Role { command } => roles::role_rest(command, store, config),
        Command::Work {
            command: command @ (WorkCommand::Hide { slug, by } | WorkCommand::Show { slug, by }),
        } => {
            let hide = matches!(command, WorkCommand::Hide { .. });
            let work = store.set_hidden(slug, hide, named(by)?)?;
            let text = format!(
                "{} {}",
                work.slug,
                if work.hidden { "hidden" } else { "shown" }
            );
            Output::new(work, text)
        }
        Command::Work {
            command: WorkCommand::List,
        } => {
            let works = store.works()?;
            let text = works
                .iter()
                .map(|work| {
                    format!(
                        "{}\t{}\t{}\t{}\t{}",
                        work.slug,
                        if work.current { "current" } else { "finished" },
                        work.open,
                        work.keeper.as_deref().unwrap_or("-"),
                        escape(&work.name)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(works, text)
        }
        Command::Topic {
            command:
                TopicCommand::Place {
                    topic,
                    work,
                    general,
                    by,
                },
        } => {
            // The socket skips clap's `required_unless_present` and
            // `conflicts_with`, so check the destination here.
            if work.is_some() == *general {
                return Err(CliError::Usage(format!(
                    "place needs exactly one of work and general: work is {}, general is {general}",
                    if work.is_some() { "set" } else { "unset" }
                )));
            }
            let event = store.place_topic(*topic, work.as_deref(), named(by)?)?;
            let text = event.body.clone();
            Output::new(event, text)
        }
        Command::Topic {
            command: TopicCommand::List { between, before },
        } => topic_list::topic_list(store, config, between, *before),
        Command::Topic {
            command: TopicCommand::Rename { topic, title, by },
        } => {
            let event = store.rename_topic(*topic, named(by)?, title)?;
            let text = event.body.clone();
            Output::new(event, text)
        }
        Command::Topic {
            command:
                TopicCommand::Attach {
                    topic,
                    new,
                    to,
                    kind,
                    text,
                    by,
                },
        } => {
            let by = named(by)?;
            let root = match (topic, new, to, text) {
                (None, true, Some(to), Some(text)) => {
                    let new = NewPost {
                        sender: by.to_string(),
                        addressee: Some(to.clone()),
                        kind: *kind,
                        ticket: None,
                        reply_to: None,
                        body: text.clone(),
                    };
                    store.open_attached(&new)?.id
                }
                (Some(topic), false, _, _) => store.attach_topic(*topic, by)?,
                // The socket skips clap's checks.
                _ => {
                    return Err(CliError::Usage(
                        "attach needs a topic, or --new with --to and --text".to_string(),
                    ));
                }
            };
            Output::new(
                json!({ "topic": root, "role": by }),
                format!("topic {root} attached to {by}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Pass { post, why },
        } => {
            let pass = store.pass_post(*post, why)?;
            let text = format!("passed post {}: {}", pass.post, pass.why);
            Output::new(pass, text)
        }
        Command::Topic {
            command: TopicCommand::Subscribe { topic, by },
        } => {
            let by = named(by)?;
            let root = store.subscribe_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "name": by, "subscribed": true }),
                format!("{by} subscribed to topic {root}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Unsubscribe { topic, by },
        } => {
            let by = named(by)?;
            let root = store.unsubscribe_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "name": by, "subscribed": false }),
                format!("{by} unsubscribed from topic {root}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Detach { topic, by },
        } => {
            let by = named(by)?;
            let root = store.detach_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "role": by }),
                format!("topic {root} detached"),
            )
        }
        Command::Wait(WaitArgs {
            for_name,
            after,
            timeout,
        }) => wait_output(
            store,
            &Pace::real(),
            for_name,
            *after,
            *timeout,
            &mut || false,
        ),
        Command::Note(NoteArgs {
            ticket,
            text,
            replaces,
            by,
        }) => {
            let post = store.note(*ticket, named(by)?, text, *replaces)?;
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Park {
            command:
                ParkCommand::Move {
                    ticket,
                    to,
                    ruling,
                    by,
                },
        } => {
            let by = named(by)?;
            ruling_given(config, by, "park move", ruling.is_some())?;
            let row = store.move_park(*ticket, to, by, ruling.as_deref(), guard)?;
            let mut text = event_line(&row);
            if let Some(trigger) = row.payload["dropped_until"].as_str() {
                let trigger = crate::store::shown_trigger(trigger);
                text +=
                    &format!("\nthe stop's `--until {trigger}` is dropped: the new taker decides");
            }
            Output::new(row, text)
        }
        // The bundle is written by the runner on the ticket's host, which
        // only yardd reaches.
        Command::Park {
            command: ParkCommand::Bundle { .. },
        } => Err(CliError::NeedsService("park bundle")),
        Command::Unpark(UnparkArgs {
            ticket,
            by,
            overrides: true,
            decision,
            ran,
            ran_as,
            ..
        }) => {
            check_unpark_flags(command)?;
            // The decision it runs under is the reason.
            ruling_given(config, named(by)?, "unpark", decision.is_some())?;
            // yardd reads the pushed commits before it calls here; a store
            // run alone cannot, and so refuses a push recorded as run.
            let pushed = Err("only yardd reads a worktree's commits".to_string());
            unpark_override(
                store,
                config,
                (*ticket, named(by)?),
                (decision, ran_as.as_deref(), None),
                *ran,
                &pushed,
                guard,
            )
        }
        Command::Unpark(UnparkArgs { model: Some(_), .. }) => {
            unpark_to_model(command, store, config, guard)
        }
        Command::Unpark(UnparkArgs { .. }) => {
            unpark_command(command, store, config, stdin, (guard, on_base))
        }
        Command::Diagnose {
            command: DiagnoseCommand::Again { ticket, by },
        } => {
            let by = named(by)?;
            let again = Event::DiagnoseAgain { by: by.to_string() }.to_row()?;
            let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
            let check = |rows: &[EventRow]| {
                guard()?;
                diagnose_again_refusal(store, config, *ticket, rows)
            };
            let rows = store.append_events_if(*ticket, check, &[again, unparked])?;
            let text = format!(
                "{ticket} diagnoses again on the deep list; {}",
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            Output::new(rows, text)
        }
        Command::Events(EventsArgs { ticket }) => {
            let events = store.events(*ticket)?;
            let text = events.iter().map(event_line).collect::<Vec<_>>().join("\n");
            Output::new(events, text)
        }
        Command::Approve(ApproveArgs { ticket, head, by }) => {
            approve(store, config, *ticket, head, named(by)?)
        }
        Command::Ack(AckArgs { ticket, by }) => {
            let by = named(by)?.to_string();
            let event = Event::RoundsAcknowledged { by }.to_row()?;
            let current = Some(store.ticket(*ticket)?)
                .map(|row| config.shape(&row).pipeline.rounds_limit().max_round);
            let check =
                |rows: &[EventRow]| crate::store::past_max_round_refusal(*ticket, rows, current);
            let row = store.append_events_if(*ticket, check, &[event])?.remove(0);
            let text = event_line(&row);
            Output::new(row, text)
        }
        Command::Decision {
            command: DecisionCommand::Record { .. },
        } => decision_record(command, store, config),
        Command::Decision {
            command: DecisionCommand::Use { id, did, by },
        } => {
            let by = named(by)?;
            let done = store.use_decision(id, by, did)?;
            let text = format!("{} used by {by}: {}", done.decision, done.state.word());
            Output::new(done, text)
        }
        Command::Milestone {
            command:
                MilestoneCommand::Rank {
                    name,
                    n,
                    why,
                    repo,
                    by,
                },
        } => {
            let by = named(by)?;
            let ranked = store.rank_milestone(
                repo.as_deref(),
                name,
                *n,
                by,
                why.as_deref().unwrap_or(""),
            )?;
            let text = format!(
                "{} in {} moved from {} to {}",
                ranked.name, ranked.repo, ranked.from, ranked.to
            );
            Output::new(ranked, text)
        }
        Command::Milestone {
            command: MilestoneCommand::List { repo },
        } => milestones_direct(store, config, repo.as_deref()),
        Command::Decision {
            command: DecisionCommand::End { id, why, by },
        } => {
            let by = named(by)?;
            let done = store.end_decision(id, by, why)?;
            let text = format!("{} ended", done.decision);
            Output::new(done, text)
        }
        Command::Answer(AnswerArgs { .. }) => answer_command(command, store, config, stdin),
        Command::Settle(_) => settle_command(command, store, config),
        Command::Finding { .. } => finding::finding_command(command, store),
    }
}

/// `milestone list` with no service: no dispatcher runs, so the sets a share
/// counts over are empty (order.md section 3).
fn milestones_direct(
    store: &Store,
    config: &Config,
    repo: Option<&str>,
) -> Result<Output, CliError> {
    let none = BTreeSet::new();
    let config = crate::settings::in_force(config, store)?;
    let shares = Shares::count(store, &config, &none, &none)?;
    milestones_shared(store, repo, &shares)
}

/// `ticket ready` and `milestone list`, which read a repo's lane share, over
/// lanes already counted in `shares`: yardd counts them with the sets it
/// holds in memory.
pub fn share_read(
    command: &Command,
    store: &Store,
    config: &Config,
    shares: Shares,
) -> Result<Output, CliError> {
    match command {
        Command::Ticket {
            command: TicketCommand::Ready,
        } => tickets::ready_shared(store, config, shares),
        Command::Milestone {
            command: MilestoneCommand::List { repo },
        } => milestones_shared(store, repo.as_deref(), &shares),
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

/// `yard approve`: record `second_review.approved` by `by` for `head`, when
/// `by` is the ticket's repo's `second_review.role` or admin and `head` the ticket's
/// current head, pushed, read in the transaction that writes.
fn approve(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    head: &str,
    by: &str,
) -> Result<Output, CliError> {
    let repo = store.ticket(ticket)?.repo;
    let Some(second) = config
        .repos
        .get(&repo)
        .and_then(|repo| repo.second_review.as_ref())
    else {
        return Err(CliError::Service(format!(
            "{repo} sets no second_review: no approval is asked for"
        )));
    };
    // Admin passes every role check (identities.md, section 1): on the Mac
    // every role session reaches yardd as admin.
    if by != second.role && by != crate::store::ADMIN {
        return Err(CliError::Service(format!(
            "{by} is not {repo}'s second_review role: only {} approves",
            second.role
        )));
    }
    let head = crate::types::CommitSha(head.trim().to_string());
    let check = |rows: &[EventRow]| {
        // A row that does not parse is logged and counted, and left out.
        let events = conductor::event_read::lenient(rows);
        let facts = conductor::Facts::fold(&events);
        match (facts.head, facts.pushed) {
            (Some(current), _) if current != head => Err(format!(
                "{head} is not {ticket}'s head: its current head is {current}"
            )),
            (Some(_), Some(pushed)) if pushed == head => Ok(()),
            (Some(_), _) => Err(format!("{head} is not pushed yet: push it, then approve")),
            (None, _) => Err(format!("{ticket} has no head to approve")),
        }
    };
    let event = Event::SecondReviewApproved {
        role: by.to_string(),
        head: head.clone(),
    };
    let rows = store.append_events_if(ticket, check, &[event.to_row()?])?;
    // The alert that woke the role is settled by the approval (t-1158).
    store.resolve_second_review_of(ticket, &head.0, &format!("{by} approved {head}"))?;
    let text = rows.iter().map(event_line).collect::<Vec<_>>().join("\n");
    Output::new(rows, text)
}

#[cfg(test)]
mod tests;

/// Every `yard post` command in a charter or brief under `briefs/` parses,
/// and passes the headline rules (console-api.md, Headlines, ticket 13).
#[cfg(test)]
mod brief_posts;
