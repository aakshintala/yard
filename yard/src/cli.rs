//! The `yard` command surface. Every command builds one JSON value and a
//! plain-text rendering of it; `--json` prints the value.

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
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::git::live::LiveGit;
use crate::ports::git::{Git, WorktreeState};
use crate::ports::github::live::{
    self as live_github, AppConfig, LiveGitHub, TokenCache, TokenSource,
};
use crate::ports::github::redact::{Redacting, Redactor};
use crate::ports::github::{GitHub, PrWait};
use crate::ports::job_runner::live::{self as live_jobs, LiveJobRunner};
use crate::ports::job_runner::{JobKind, JobRunner, JobState};
use crate::service::server::{self, Request};
use crate::store::{
    Commitment, CommitmentState, Effective, EventRow, Hold, Moved, NewPost, NewReach, NewTicket,
    NewWork, OWNER, OwnerSaid, Post, PostFilter, PostKind, QuestionBody, ReachKind, Spent, Store,
    StoreError, Ticket, TicketEdit, TicketKind, Topic, UNKNOWN_FILER, WorkKind, format_at,
};
use crate::types::{
    BadTicketId, FindingId, IssueNumber, JobId, Priority, TicketId, Tier, Timestamp,
};

mod archive;
pub mod check_perms;
pub mod doctor;
pub(crate) mod file;
mod form_path;
mod journal;
mod ledger;
mod lessons;
mod permission;
mod search;
pub mod slot_run;
pub use archive::ArchiveCommand;
pub use journal::JournalCommand;
pub use ledger::LedgerCommand;
pub use lessons::{LessonCommand, SessionCommand};

/// Exit codes of `yard run`, one per outcome.
/// The refusal for `read --by` with a selector it does not take; the socket
/// skips clap's conflicts.
const BY_USAGE: &str = "--by takes no --for, --ticket, --repo or --topic";

pub const EXIT_DONE: u8 = 0;
pub const EXIT_WAIT: u8 = 10;
pub const EXIT_PARK: u8 = 20;
/// `yard wait` whose `--timeout` ran out while `yardd` could not be reached.
pub const EXIT_UNREACHABLE: u8 = 3;

#[derive(Debug, Parser)]
#[command(
    name = "yard",
    version,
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
        let args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
        on_parser_stack(move || <Self as Parser>::try_parse_from(args))
    }

    /// The root `clap::Command`, built on the parser's own stack.
    pub fn command() -> clap::Command {
        on_parser_stack(<Self as clap::CommandFactory>::command)
    }
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Create, show, list, close and link tickets.
    Ticket {
        #[command(subcommand)]
        command: TicketCommand,
    },
    /// Claim a ticket for a holder. Fails while a live claim exists.
    Claim {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Who is taking the ticket. Admin only: a worker gives none, and its
        /// claim is held as `run@<host>` for its own host.
        #[arg(long)]
        holder: Option<String>,
        /// How long the claim lasts unless renewed, in seconds.
        #[arg(long)]
        lease_secs: u64,
    },
    /// Run one conductor pass over a ticket. Exits 0 when done, 10 on a wait,
    /// 20 on a park.
    Run {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The configured host this pass runs on. Defaults to the config's
        /// only host when it names one.
        #[arg(long, env = "YARD_HOST")]
        host: Option<String>,
        /// The name the claim is held under. Defaults to `run@<host>`.
        #[arg(long)]
        holder: Option<String>,
    },
    /// Print a ticket's events, oldest first.
    Events {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
    /// Acknowledge a ticket's round alert, so round 6 does not stop it.
    Ack {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The role acknowledging. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Approve a ticket's pushed head for merge as its repo's
    /// `second_review.role`: it stands in for the second review for named
    /// paths, and is the only approval a change to a required check takes.
    /// A new head needs a new approval.
    Approve {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The head approved: the ticket's current pushed head, in full.
        #[arg(long)]
        head: String,
        /// The role approving. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Let yardd launch a ticket whose last record is a park or a spend stop.
    Unpark(UnparkArgs),
    /// Leave guidance for a ticket's next job: a `ticket` decision, which
    /// every later brief on the ticket carries. It goes to the park's taker
    /// when the ticket is parked, and otherwise to the caller, so nobody is
    /// woken. Prints the post's id.
    Note {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The guidance.
        #[arg(long, value_parser = parse_text)]
        text: String,
        /// An earlier note this one withdraws, `P-<n>`: later briefs leave it out.
        #[arg(long, value_parser = lessons::parse_post)]
        replaces: Option<i64>,
        /// The role leaving it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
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
    /// descending from the last pushed commit. The ticket runs again, with
    /// the check, the CI wait and the first review on that head.
    Adopt {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The role adopting the head. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why the head was pushed by hand.
        #[arg(long)]
        note: String,
    },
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
    Settle {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The role ruling. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// The findings settled, by id.
        #[arg(required = true)]
        findings: Vec<i64>,
        /// The ruling.
        #[arg(long)]
        text: String,
    },
    /// Write a post to a name, or to `all`. Prints the post's id.
    Post(PostArgs),
    /// Print the posts for a name, or for `all`, oldest first: one tab-separated
    /// line each. With `--id`, print one post's body unescaped instead.
    Read(ReadArgs),
    /// Close the topic a post is in, appending a post of kind `closed`.
    Close {
        /// The topic's root, or any post in it.
        id: i64,
        /// Who closes it: the root's author or recipient. Checked against the caller's token: it must
        /// be the caller's own name.
        #[arg(long)]
        by: String,
        /// Why it closes.
        #[arg(long)]
        text: Option<String>,
        /// The newest post in the thread you have read (`seen:` of `yard
        /// read --topic`): the close is refused, exit 3, while a newer post
        /// by someone else is there.
        #[arg(long)]
        seen: Option<i64>,
    },
    /// React to a post in a thread with one emoji, or `+1` to agree
    /// (console-api.md Amendment 22): the post's author gets one item for
    /// the reactions of 5 seconds. Reacting twice with one emoji does
    /// nothing.
    React(ReactArgs),
    /// Open and list pieces of work and streams.
    Work {
        #[command(subcommand)]
        command: WorkCommand,
    },
    /// Place a topic in a piece of work or stream.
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
    Wait {
        /// The name waiting.
        #[arg(long = "for")]
        for_name: String,
        /// Only posts with an id above this.
        #[arg(long)]
        after: i64,
        /// Seconds to wait. Default: none, so it blocks.
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Stop yardd launching passes. Passes running go on.
    Pause {
        /// Why, in one line of at most 200 bytes. yardd holds it with the
        /// pause, in memory, until a resume; a resume from the console asks
        /// the owner to confirm while one is held.
        #[arg(long)]
        reason: Option<String>,
        /// Who paused. Under `enforce = "on"` it must be the caller's own
        /// name; until then what is given here is what
        /// `launching.paused_by` reports; with none, the caller (`admin`
        /// for the box's own user).
        #[arg(long)]
        by: Option<String>,
    },
    /// Let yardd launch passes again. A pause the owner set is the owner's
    /// to lift; a role's resume of it is refused. A red main's hold is not
    /// a pause: it ends when main is green.
    Resume {
        /// Why, when the pause is another name's: required then, and sent
        /// to that name when it is a role.
        #[arg(long)]
        why: Option<String>,
    },
    /// Set a host's lane, build and job caps while yardd runs. A cap never
    /// takes effect above the host's ceiling: its worker's `capacity`, or
    /// for a host in this process its `[hosts.<name>]` lanes, builds and
    /// jobs. Prints the effective caps beside the asked ones when they
    /// differ.
    Caps {
        /// The configured host.
        #[arg(long)]
        host: String,
        /// Lanes at once. Default: the host's cap now.
        #[arg(long)]
        lanes: Option<u32>,
        /// Builds at once. Default: the host's cap now.
        #[arg(long)]
        builds: Option<u32>,
        /// Model jobs at once (a check is not one). Default: the cap set
        /// before, else `[hosts.<name>] jobs`, else the lane cap.
        #[arg(long)]
        jobs: Option<u32>,
    },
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
    Status {
        /// The role whose status this sets.
        #[arg(long, requires = "doing")]
        role: Option<String>,
        /// What the role is doing, in one line.
        #[arg(long, requires = "role")]
        doing: Option<String>,
        /// Something the role waits on; repeat for each.
        #[arg(long, requires = "role")]
        waiting: Vec<String>,
    },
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
    Miss {
        /// `P-<n>` or `<n>`.
        #[arg(value_parser = lessons::parse_post)]
        post: i64,
        /// context or commitment.
        #[arg(long, value_parser = ["context", "commitment"])]
        kind: String,
        #[arg(long)]
        why: String,
        /// Who marks it. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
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
    /// Full-text search over the text of posts, decisions, journal lines,
    /// lessons and commitments, newest first (roles.md, section 10). A
    /// role finds only its own journal lines. Not for a lane.
    Search(SearchArgs),
    /// Run one read-only SELECT over the tables `--schema` lists: at most
    /// 500 rows and 5 seconds (roles.md, section 10). A role reads its
    /// journal lines through the view `journal_own`. Not for a lane.
    Query {
        /// The SELECT.
        #[arg(required_unless_present = "schema", conflicts_with = "schema")]
        select: Option<String>,
        /// Print the tables a query may read and their columns.
        #[arg(long)]
        schema: bool,
    },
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
    /// Deploy the tools repo to every worker. yardd only.
    Tools {
        #[command(subcommand)]
        command: ToolsCommand,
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
    /// (`docs/design/move.md`, section 8).
    Export {
        #[command(subcommand)]
        command: ExportCommand,
    },
    /// Search and read the closed issues and comments the import archived
    /// (`docs/design/move.md`, section 3). Read-only; never a ticket.
    Archive {
        #[command(subcommand)]
        command: ArchiveCommand,
    },
    /// A 1-hour token of the agents App for one repo, limited to what the
    /// caller may do. Prints the token; `--json` prints `{token,
    /// expires_at}`. yardd only.
    GhToken {
        /// The repo, `owner/name`, as the config names it.
        #[arg(long)]
        repo: String,
        /// Add `workflows` to the conductor's set, to push a change under
        /// `.github/workflows/`: only a role holding the `workflows` grant
        /// gets it; anyone else is refused.
        #[arg(long)]
        #[serde(default)]
        workflows: bool,
        /// Limit the token to reading the repo's contents, whoever asks: a
        /// caller whose own set is wider (a lane host's worker) takes this
        /// for a fetch that needs no more.
        #[arg(long, conflicts_with = "workflows")]
        #[serde(default)]
        read_only: bool,
        /// The review worker's job the token is for, by its key: the review
        /// worker gets a token only for a job with a receipt that has not
        /// ended, and only for the receipt's repo (identities.md, the
        /// amendment of 2026-12-06). Read by no other caller's check.
        #[arg(long)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
    },
    /// git's credential helper: answers `get` for a GitHub repo the config
    /// names with a token from `gh-token`, and nothing else. `store` and
    /// `erase` do nothing.
    Credential {
        /// What git asks: `get`, `store` or `erase`.
        action: String,
        /// Ask `yardd` on the config's socket, whatever `[client] url` or
        /// `YARD_URL` say: `yardd`'s own git, which holds no token for the
        /// network API.
        #[arg(long)]
        #[serde(default)]
        socket: bool,
    },
    /// Where waiting went over the last `--days` days
    /// (`docs/design/worker.md`, section 6b): each reason and host's time,
    /// most first, and the time no run of yardd recorded.
    Waits {
        /// Days of the window, from 1 to 90.
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// The pipelines a ticket's steps follow (`docs/design/pipeline.md`).
    Pipeline {
        #[command(subcommand)]
        command: PipelineCommand,
    },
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
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlakeCommand {
    /// One line per test ever seen flaky: its open flake ticket or `-`, its
    /// sightings over the last 7 days by host, and its total, most recent
    /// sightings first.
    List,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckCommand {
    /// Delete the receipts a ticket's passed checks left, so no later check
    /// of the same tree is taken as passed without running. A role's.
    Forget {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineCommand {
    /// Print a pipeline as a table of node, type and edges: the built-in
    /// `default`, today's order, or one config gives as
    /// `[pipeline.<name>]`.
    Show {
        /// The pipeline. Default: `default`.
        name: Option<String>,
    },
    /// Run the load rules of `docs/design/pipeline.md`, section 1, on the
    /// `[pipeline.<name>]` and `[forms.<name>]` tables of a file, and print
    /// each refusal. Exits non-zero when one is refused.
    Check {
        /// A config file, or one holding only those tables.
        file: PathBuf,
        /// Also list the open tickets the file's pipelines would park
        /// `pipeline_changed`, as `yardd` would refuse to start on it. A
        /// repo the file gives no `pipeline` keeps the one config gives it.
        /// A role's.
        #[arg(long)]
        #[serde(default)]
        against_open: bool,
        /// The file's text, which the client reads and sends.
        #[arg(skip)]
        #[serde(default)]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportCommand {
    /// For each open ticket of the repo: push its saved head to its branch,
    /// write its blockers, park, decisions and notes as one comment on its
    /// issue, and put back a process label the old tools read. Refuses, and
    /// writes nothing, while any ticket runs or any state has no label. A
    /// second run edits the same comments.
    Github {
        /// The repo, `owner/name`, as the config names it.
        repo: String,
        /// The role exporting. Checked against the caller's token. Default:
        /// the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportCommand {
    /// Make a ticket of each open issue of the repo that has none, with
    /// its kind, labels, holds, edges, gates, park, rulings and plan. A
    /// second run writes nothing; a stopped run, run again, finishes.
    Github {
        /// The repo, `owner/name`, as the config names it.
        repo: String,
        /// A directory of park files, `<issue number>.md`: `for:`, `round:`
        /// and `branch:` lines, a blank line, then what the ticket waits on.
        #[arg(long)]
        parks: Option<PathBuf>,
        /// Print every ticket the run would make, and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// The role importing: the tickets' filer. Checked against the
        /// caller's token. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneCommand {
    /// Move a milestone to place `n` of its repo's order; those between
    /// shift by one. A place past the end moves it to the end. The next
    /// dispatcher tick reads the new order; no running ticket stops.
    Rank {
        name: String,
        n: i64,
        /// Why the order changes.
        #[arg(long)]
        why: Option<String>,
        /// The repo, as `<owner>/<name>`: needed only when more than one
        /// repo has a milestone of that name.
        #[arg(long)]
        repo: Option<String>,
        /// The role ranking. Checked against the caller's token: it must be
        /// the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print each repo's milestones in order, with open and done counts.
    List {
        /// Only this repo, as `<owner>/<name>`.
        #[arg(long)]
        repo: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionCommand {
    /// Record an answer the owner gave in this role's session as the
    /// owner's (kind `owner_session`), on a ticket or a board topic. Of two
    /// owner answers on one subject, the one the owner said later holds.
    /// yardd reports each record to the owner, who can retract it.
    Record {
        /// The owner's words, quoted, with nothing added.
        #[arg(long)]
        owner_said: String,
        /// When the owner said it: RFC 3339 with an offset, or Unix
        /// milliseconds. Default: now.
        #[arg(long)]
        said_at: Option<String>,
        /// What the owner was asked, in a line.
        #[arg(long)]
        asked: String,
        /// What the answer covers: the actions it plainly allows.
        #[arg(long)]
        covers: String,
        /// How long it holds: `once` (until used, its ticket closes, or
        /// `[owner] once_days` pass on a topic), `until:<time>` (RFC 3339
        /// with an offset, or Unix milliseconds), or `standing` (until
        /// ended or replaced: only the owner's stated rule).
        #[arg(long)]
        life: String,
        /// What ends a `standing` record, in the owner's words.
        #[arg(long)]
        ends_when: Option<String>,
        /// The keep-list item it approves: credentials, spend, deletion,
        /// permissions, merge_override, user_visible, persistent or
        /// owner_rules. The record is pending, and approves nothing, until
        /// the owner confirms it on the console.
        #[arg(long)]
        keep_list: Option<String>,
        /// A role that acts on it: alerted when it is written, or when the
        /// owner confirms a pending record. Repeat for each role.
        #[arg(long = "for")]
        for_roles: Vec<String>,
        /// Open a topic with this title for it, as its subject.
        #[arg(long, conflicts_with_all = ["ticket", "topic"])]
        title: Option<String>,
        /// The ticket it is about.
        #[arg(long, value_parser = parse_ticket, required_unless_present_any = ["topic", "title"])]
        ticket: Option<TicketId>,
        /// Any post in the topic it answers.
        #[arg(long)]
        topic: Option<i64>,
        /// The role recording it. Checked against the caller's token: it
        /// must be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Say that this role ran a `once` record: what it did. The record is
    /// used when every role it is for has run it, or at its first use when
    /// it names none.
    Use {
        /// The record, `D-<ticket>-<n>` or `D-P<topic>-<n>`.
        id: String,
        /// What the role did under it.
        #[arg(long)]
        did: String,
        /// The role. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// End a record that holds or is replaced: it no longer counts.
    End {
        /// The record, `D-<ticket>-<n>` or `D-P<topic>-<n>`.
        id: String,
        /// Why it ends.
        #[arg(long)]
        why: String,
        /// The role. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobCommand {
    /// Stop every job of the ticket that has not ended. Its pass then parks
    /// the ticket `stopped` for flywheel, or the role whose `parks` list
    /// holds `stopped`, who gets a `report` with the reason; `yard unpark`
    /// lets it run again. `job cancel` is the same.
    #[command(visible_alias = "cancel")]
    Stop {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Who stops it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why: recorded on `job.stopped` and sent to the role that takes the park.
        #[arg(long)]
        why: String,
    },
    /// Move a running job to another tools version: the host's current one,
    /// or `--to`. Appends `tools.changed` and reports to flywheel.
    Retool {
        /// The job's id.
        job: i64,
        /// The version to move to. Default: the host's current one.
        #[arg(long)]
        to: Option<String>,
        /// Why: recorded on `tools.changed`.
        #[arg(long)]
        why: String,
        /// Who moves it. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// A job's record: its ticket, host, state and tools version.
    Show {
        /// The job's id.
        job: i64,
    },
    /// End the job you are running with an outcome and its handoff form, a
    /// JSON file (`docs/design/pipeline.md`, sections 2 and 3). yardd checks
    /// the form against the job's node and stores it, or refuses with one
    /// line per fault: correct the file and run it again. It runs once per
    /// job, and only for the lane's own job.
    End {
        /// `done`, `question` or `blocked` for an author's job.
        outcome: String,
        /// The form, a JSON file; `-` reads it from stdin.
        #[arg(long, required = true)]
        form: Option<PathBuf>,
        /// The job, by the key it was started under. Default: `YARD_JOB`,
        /// which yard sets in every model job's environment.
        #[arg(long, env = "YARD_JOB")]
        job: String,
    },
    /// Start a helper job from an activation: a model session that reads
    /// and computes for you and writes nothing to the store
    /// (`docs/design/harness.md`, section 1). Prints its id and returns;
    /// `yard job wait <id>` reads its answer. It runs on the control host
    /// as your role's user, with `YARD_ACTIVATION`, `YARD_DELEGATED=1` and
    /// no token, counts against your role's day and is stopped when your
    /// activation ends. Refused outside an activation, and for a model
    /// whose harness does not carry the environment (`carries_env =
    /// false`).
    Run {
        /// The model it runs on, as a model list names it.
        #[arg(long)]
        model: String,
        /// Its prompt, a file; `-` reads it from stdin.
        #[arg(long = "prompt-file", required = true)]
        prompt_file: Option<PathBuf>,
        /// The directory it runs in, on the control host. Default: the
        /// one your activation runs in.
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Wait for a helper job of your role to end. Done: prints its final
    /// text and exits 0; with no text, prints nothing and says so on
    /// stderr. Failed or cancelled: prints nothing, exits 1 and says on
    /// stderr `failed: <reason>` or `cancelled: <why>`.
    Wait {
        /// The id `yard job run` printed.
        job: i64,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildCommand {
    /// Run a build in one of the host's build slots (repos.md section 3).
    Slot {
        #[command(subcommand)]
        command: SlotCommand,
    },
    /// A repo's build cache on a host. yardd only.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotCommand {
    /// Run `<command>` in a build slot of the caller's host, waiting while
    /// every slot is held. Its environment gets the repo's `check_env`, filled
    /// for the slot by its `job_build_dir`. The slot is freed when the
    /// command exits; at the repo's check timeout, or when this process dies,
    /// the command's process group is killed and the slot freed once it is
    /// gone.
    Run {
        /// The job it runs for, by the key it was started under. Default:
        /// `YARD_JOB`.
        #[arg(long, env = "YARD_JOB")]
        job: String,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Take a slot for `slot run`, waiting a while for one. yardd only.
    #[command(hide = true)]
    Take {
        #[arg(long, env = "YARD_JOB")]
        job: String,
    },
    /// Claim the slot `slot run` took, as its guard; refused once it was
    /// given back. yardd only.
    #[command(hide = true)]
    Claim {
        key: String,
        /// The guard's process id, or its command's group once it runs,
        /// kept so a restart of yardd can tell a build still running from
        /// one gone.
        #[arg(long)]
        pid: Option<u32>,
    },
    /// Free the slot `slot run` took. yardd only.
    #[command(hide = true)]
    Free { key: String },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheCommand {
    /// Remove the repo's whole build cache on a host. Refused while a build
    /// of the repo runs there.
    Clear {
        /// The repo, `owner/name`.
        #[arg(long)]
        repo: String,
        /// The host. Default: `[service] host`.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolsCommand {
    /// Ask every worker to install the tools repo at `sha`, a commit on its
    /// base branch, and make it the version new jobs start with.
    Deploy {
        sha: String,
        /// Who deploys. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartCommand {
    /// Cancel a role's running session; the next tag, note or commitment
    /// starts a fresh one. Nothing runs through yardd until roles.md R5, so
    /// it says the role has nothing running.
    Role { role: String },
    /// Send `restart` to the worker of every connected host: each re-execs
    /// itself and its jobs keep running.
    Workers,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneCommand {
    /// Park a ticket that holds a live claim with `stopped` for flywheel, or
    /// the role whose `parks` list holds `stopped`, then cancel its running job, if one runs. A ticket waiting on CI can
    /// be stopped; `yard job stop` needs a job.
    Stop {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Who stops it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why: recorded on `job.stopped` and sent to the role that takes the park.
        #[arg(long)]
        why: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCommand {
    /// Read yard.toml again and put it in force with no restart. A file
    /// that fails to load changes nothing and prints why; one that changes
    /// `database`, `[service] socket` or `worker_listen`, or `[console]
    /// listen` is refused, naming the key: those take a restart. Appends
    /// `config.reloaded`, naming the keys that changed. Admin only.
    Reload,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCommand {
    /// From now on, count only the review worker's review and verify
    /// records, run those jobs on it, and post `yard/review` only from its
    /// records. Refused while `[identity] enforce` is not `on`, while yardd
    /// runs jobs as its own children, or while the store holds any
    /// `worker:review` token or record. It is never turned off. Admin only.
    TrustOn,
    /// Read, for each configured repo, whether it allows GitHub's
    /// auto-merge: what `yard doctor` reports, asked of `yardd` because the
    /// agents App's key is its to read. Admin only.
    AutoMerge,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertCommand {
    /// Hand yardd's alert to the owner: their card opens with your words,
    /// and you join its thread, so their reply reaches you. Only for the
    /// host, GitHub, queued-check, token-cap and failed-activation alerts,
    /// while the cause is open and the owner does not have it yet.
    Hand {
        /// The alert yardd posted to a role.
        post: i64,
        /// Why the owner should have it, one line: what you need of them.
        #[arg(long)]
        why: String,
        /// The role handing it on. Checked against the caller's token: it must be the caller's own
        /// name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCommand {
    /// Park every open ticket placed on the host with `host_lost`, and run
    /// their later git calls on this box's clone. Refused while the host's
    /// worker is connected, and until its lease has ended: `worker_lease_secs`
    /// plus 60 s after the last heartbeat yardd answered, or after yardd
    /// started.
    Forget {
        host: String,
        /// Who forgets it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushCommand {
    /// Make a new key pair for notifications and remove every subscribed
    /// device: the answer to a leaked key. Each device turns notifications
    /// on again.
    Rotate,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerCommand {
    /// Print a one-time code, good for 10 minutes, that enrols one passkey
    /// on the console's /enrol page.
    Enroll {
        /// What to call the passkey: phone, mac.
        #[arg(long)]
        label: String,
    },
    /// Print the live passkeys.
    List,
    /// Revoke a passkey by its id.
    Revoke { id: i64 },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentCommand {
    /// Add an open commitment. Prints its id, `C-<n>`.
    Add {
        /// The role that owns it.
        #[arg(long)]
        role: String,
        /// ticket:<id>:closed, ticket:<id>:merged, ticket:<id>:parked,
        /// ticket:<id>:parked:<reason>, post:<kind>, post:<kind>:<ticket>,
        /// topic:<id>:closed, at:<YYYY-MM-DDTHH:MMZ> (UTC), or in:<n>m,
        /// in:<n>h, in:<n>d (stored as at:). With --repeat: ticket:*:new,
        /// ticket:*:closed, ticket:*:merged, ticket:*:parked[:<reason>],
        /// post:<kind> (not post:due), every:<n>h or every:<n>d.
        #[arg(long)]
        when: String,
        /// What to do when it fires, at most 400 bytes.
        #[arg(long)]
        then: String,
        /// Fire on every match and stay open until dropped. Needs the
        /// role's max_tokens_per_day; every: is at least 1 hour; at most
        /// 10 per role.
        #[arg(long)]
        repeat: bool,
    },
    /// Print commitments, oldest first. Default: open and fired.
    List {
        /// Only this role's.
        #[arg(long)]
        role: Option<String>,
        /// open, fired or all.
        #[arg(long, value_parser = ["open", "fired", "all"])]
        state: Option<String>,
    },
    /// Mark an open or fired commitment done.
    Done {
        /// `C-<n>` or `<n>`.
        #[arg(value_parser = parse_commitment)]
        id: i64,
        /// What was done.
        #[arg(long)]
        text: Option<String>,
    },
    /// Drop an open or fired commitment.
    Drop {
        /// `C-<n>` or `<n>`.
        #[arg(value_parser = parse_commitment)]
        id: i64,
        /// Why it is dropped.
        #[arg(long)]
        why: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenCommand {
    /// Issue a token and print it. It is shown this once; yardd keeps only
    /// its hash. Admin only.
    Issue {
        /// surveyor, flywheel, switchyard, worker:<host> or worker:review.
        #[arg(long)]
        identity: String,
        /// The only Unix uid the token is accepted from.
        #[arg(long)]
        bind_uid: Option<u32>,
        /// Days until it expires. Default from [identity] in the config.
        #[arg(long)]
        expires_days: Option<u32>,
    },
    /// Print the live tokens, never their hashes. Admin only.
    List,
    /// Revoke a token by id, every live token of an identity, or all. Admin only.
    Revoke {
        #[arg(required_unless_present_any = ["identity", "all"], conflicts_with_all = ["identity", "all"])]
        id: Option<i64>,
        #[arg(long, conflicts_with = "all")]
        identity: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Replace the token this request carries with a new one and print it.
    Rotate,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketCommand {
    /// Create a ticket.
    #[command(visible_alias = "file")]
    New(NewArgs),
    /// Print one ticket and the open tickets that block it.
    Show {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
    /// Print the parts a ticket's body opens with: the repo's `ticket.md`
    /// with `--repo`, else the one in `[jobs] templates`.
    Template {
        /// `<owner>/<name>`, a configured repo.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Print every ticket, or those that carry every `--label` and the
    /// `--milestone`. Exact matches.
    List {
        /// A label the ticket carries. Repeat for several: all must match.
        #[arg(long)]
        label: Vec<String>,
        #[arg(long)]
        milestone: Option<String>,
    },
    /// Add a label to a ticket, or take it off with --remove.
    Label {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        label: String,
        #[arg(long)]
        remove: bool,
    },
    /// Set a ticket's milestone, or clear it with --clear.
    Milestone {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        milestone: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Hold a ticket off the ready list until a condition that ends by
    /// itself. --clear alone removes every such hold; with a kind, that one.
    /// --merge-only instead lets every step run and holds the merge until
    /// --merge-only --clear; a plain --clear leaves it.
    Hold(HoldArgs),
    /// Rule on a `cause_not_found` park that more evidence is needed
    /// (`docs/design/move.md`, section 4a): file an internal task for the
    /// change that captures it, whose PR says `Refs` the ticket's issue and
    /// closes none, and hold the ticket until the next sighting, when it
    /// diagnoses again. Refused, writing nothing, unless the ticket's open
    /// park is `cause_not_found`.
    Capture {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The capture ticket's title.
        #[arg(long)]
        title: String,
        /// A file holding the capture ticket's body, or `-` for stdin: what
        /// to capture and why. yardd adds the ticket's id, `Refs #<issue>`
        /// and what the diagnoses ruled out.
        #[arg(long, required = true)]
        body_file: Option<PathBuf>,
        /// The role ruling. Checked against the caller's token: it must be
        /// the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Put a ticket at a node of its pipeline (`docs/design/pipeline.md`,
    /// "How the position is derived"): the walk starts there from now on.
    /// The remedy for a `pipeline_changed` park, which it releases. A role's,
    /// under a decision recorded on the ticket. The merge guard still reads
    /// the head: a ticket placed at the merge merges only a reviewed head
    /// with no open finding.
    Place {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// A node of the ticket's pipeline (`yard pipeline show`).
        node: String,
        /// The decision on this ticket that says why, `D-<ticket>-<n>`.
        #[arg(long)]
        decision: String,
        /// The role placing it. Checked against the caller's token: it must
        /// be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print the ready list: open tickets with no open blocker and no live claim.
    Ready,
    /// Send a ticket back to the old tools (`docs/design/move.md`, section
    /// 6): its saved head pushed to its branch, one comment on its issue with
    /// its blockers, park, decisions and notes, a process label put back and
    /// the trial label taken off. Then the ticket closes, reason `returned`;
    /// its issue stays open. Refused on a running ticket and one with no
    /// issue.
    Return {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Why it goes back. Written into the comment.
        #[arg(long, value_parser = parse_why)]
        why: String,
        /// The role sending it back. Checked against the caller's token: it
        /// must be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Ask for a ticket to close with no merge, and drop any claim on it.
    /// The next `yard run` posts the note on the issue and closes it.
    Close {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Why it closes: won't-do, duplicate, split, abandoned.
        #[arg(long, value_parser = parse_note)]
        note: String,
        /// The role deciding the close. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Set a ticket's review tier. The conductor may raise it to deep later,
    /// when the diff touches a deep path; a tier here never lowers that.
    Tier {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// small, normal or deep.
        #[arg(value_parser = parse_tier)]
        tier: Tier,
        /// The role setting the tier. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Change an open ticket's title or body. Any role or admin may, whoever
    /// filed it; the event keeps the text it replaced. Blockers, holds and
    /// marks keep their own commands.
    Edit(EditArgs),
    /// Set a ticket's priority: urgent starts before every ticket that is
    /// not, low only when no other ticket of its repo is ready. A level the
    /// owner set is changed only by the owner.
    Priority {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// urgent, normal or low.
        #[arg(value_parser = parse_priority)]
        level: Priority,
        /// Why, one line of at most 200 bytes. Required for urgent.
        #[arg(long)]
        why: Option<String>,
        /// The role setting it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Mark a ticket as the fix for its repo's red main, or clear the mark.
    /// While main is red a marked ticket is urgent, starts, and merges in
    /// spite of the hold; while main is green the mark adds nothing. The
    /// mark is cleared when the ticket closes.
    FixesMain {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Clear the mark instead of setting it.
        #[arg(long)]
        clear: bool,
        /// Why, one line of at most 200 bytes. Required when setting.
        #[arg(long)]
        why: Option<String>,
        /// The role setting it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Mark a ticket for the one host it runs on, `host:<name>`, replacing
    /// any host mark it had; `host --clear` removes it. A marked ticket runs
    /// on no other host, and a host whose worker sets `only_marked` takes
    /// only tickets marked for it whose text came from inside the team. A
    /// host not in [hosts], one that does not list the ticket's repo, and an
    /// `outside` ticket for an `only_marked` host are refused.
    ///
    /// `not-harness:<name>` keeps every job of the ticket, reviews and
    /// verifies included, off the model list entries whose `harness` is that
    /// name; with none left the ticket waits. A name no entry carries is
    /// refused. `--clear` removes it from the ticket, and `--clear
    /// not-harness:<name> --all <repo>` from every ticket of the repo.
    ///
    /// `run` marks a ticket roles work by hand: it is never placed, no job
    /// of it starts, and it closes only by hand. Refused while a job of it
    /// has not ended; setting it releases the ticket's claim and lane.
    /// `run --clear` puts it back on the ready list.
    Mark(MarkArgs),
    /// Make a ticket wait on another. Refuses a cycle.
    Block {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The ticket that must close first.
        #[arg(long, value_parser = parse_ticket)]
        by: TicketId,
    },
    /// Remove a ticket's wait on another.
    Unblock {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        #[arg(long, value_parser = parse_ticket)]
        by: TicketId,
    },
}

/// The flags of `yard react`, in a struct of their own so clap's builder for
/// them gets a frame of its own (see `a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReactArgs {
    /// The post reacted to.
    pub post: i64,
    /// One emoji, or `+1`.
    pub emoji: String,
    /// Who reacts: a member of the post's thread. Checked against the
    /// caller's token: it must be the caller's own name.
    #[arg(long)]
    pub from: String,
    /// Take the reaction back; one that is not there does nothing.
    #[arg(long)]
    pub remove: bool,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PostArgs {
    /// Who writes it: a name.
    #[arg(long)]
    pub from: String,
    /// Who it is for: a name, or `all`. A reply or answer goes to the
    /// other party of its topic, so needs none; when given it must be
    /// that party. `lane` with `--kind note --ticket <id>` is a note for
    /// the job doing the ticket's work now: sent to it while it runs, or
    /// put in the next author-side job's brief, once. A role or the
    /// owner writes one, never a lane.
    #[arg(long)]
    pub to: Option<String>,
    /// question, answer, decision, alert, report, note or reply.
    #[arg(long, value_parser = parse_post_kind)]
    pub kind: PostKind,
    /// The ticket it is about.
    #[arg(long, value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// The post it replies to. A reply must name a post in a topic, and
    /// an answer one in a question's topic.
    #[arg(long)]
    pub reply_to: Option<i64>,
    /// The body, in Markdown: a diagram, a table aligned by spaces or a
    /// command goes inside a ``` fence.
    #[arg(
        long,
        required_unless_present = "text_file",
        conflicts_with = "text_file"
    )]
    pub text: Option<String>,
    /// A file holding the body, or `-` for stdin. The body is Markdown: a
    /// diagram, a table aligned by spaces or a command goes inside a ```
    /// fence.
    #[arg(long, conflicts_with = "text")]
    pub text_file: Option<PathBuf>,
    /// A decision's reach: ticket (default), which settles its ticket,
    /// or repo, a rule every ticket in the repo must follow.
    #[arg(long, value_parser = parse_reach)]
    pub reach: Option<ReachKind>,
    /// A repo decision's repo, `owner/name`. Default: the ticket's.
    #[arg(long)]
    pub repo: Option<String>,
    /// The document a repo decision's rule belongs in, from the repo
    /// root. Required with --reach repo.
    #[arg(long)]
    pub doc: Option<String>,
    /// The open ticket whose PR writes the rule into --doc. Without it,
    /// yardd files one.
    #[arg(long, value_parser = parse_ticket)]
    pub doc_ticket: Option<TicketId>,
    /// The decision this one supersedes, `P-<n>`.
    #[arg(long, value_parser = lessons::parse_post)]
    pub replaces: Option<i64>,
    /// A major decision: it takes effect when the role --to names
    /// ratifies it. A repo decision and a charter diff are major
    /// without it. With no --to, the default ratifier of roles.md
    /// section 2b, when the author has one.
    #[arg(long)]
    pub major: bool,
    /// Tag a configured role or `owner`: it must answer, and becomes a
    /// member of the topic. Repeat for each. Only a role or the owner,
    /// as a member, may tag; nothing in the body tags.
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Copy in a configured role or `owner`: it becomes a member and owes
    /// nothing. Repeat for each.
    #[arg(long = "cc")]
    pub cc: Vec<String>,
    /// On a topic root: the piece of work or stream, by slug, the topic
    /// opens in, current or finished.
    #[arg(long)]
    pub work: Option<String>,
    /// With `--work` naming a stream: what the thread is about, such as
    /// a test id or a PR number. Refused while the stream holds an open
    /// thread with the same key, which the refusal names.
    #[arg(long)]
    pub key: Option<String>,
    /// One line of at most 140 bytes saying in plain words what the post
    /// changes for its reader. Needed on a role's post unless the body
    /// is one such line. A question's headline is its title, and the
    /// owner's posts carry none: both refuse it.
    #[arg(long)]
    pub headline: Option<String>,
    /// A reply that asks nothing: addressed to `all`, it makes no one
    /// owe and starts no one. Only a role's `--kind reply`, with no
    /// `--tag`, not to a question, and not while a question to the
    /// writer in the topic is unanswered.
    #[arg(long)]
    pub quiet: bool,
    /// The newest post in the thread you have read (`seen:` of `yard
    /// read --topic` or `yard wait`): a reply, answer or question in a
    /// thread is refused, exit 3, while a newer post by someone else
    /// is there.
    #[arg(long)]
    pub seen: Option<i64>,
    /// A file to put on the post: an image or PDF, or UTF-8 text such as
    /// HTML, SVG, Markdown, CSV or JSON. Repeat for each, at most 10.
    /// Each is uploaded first; the post is written only if every one
    /// was taken.
    #[arg(long = "file")]
    #[serde(default)]
    pub files: Vec<PathBuf>,
    /// Uploads to put on the post, by id: what `--file` becomes once its
    /// files are sent.
    #[arg(long = "file-id", hide = true)]
    #[serde(default)]
    pub file_ids: Vec<i64>,
    /// An earlier post of the same thread that this one answers, shown
    /// above it as a quote line. Only for a post inside a thread; use it
    /// when the post answered is not the latest in a long thread.
    #[arg(long)]
    #[serde(default)]
    pub quote: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct UnparkArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The role unparking it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
    /// The ruling the ticket goes on with: recorded as a `role` decision
    /// the briefs and the PR body carry, naming the open `spec_gap`
    /// findings it answers. Required on a `spec_gap` park. On a `surveyor`
    /// park it also closes the open findings held for
    /// surveyor whose text starts `UNDECIDED:`, as `yard settle` does: no
    /// fix round runs for them and the ticket goes on. A ruling that needs a
    /// code change is kept as the decision; send the ticket back to fix
    /// citing it, as from any park. Other open findings stay open. At most
    /// 2,000 characters. `--note` is its older name.
    #[arg(long, visible_alias = "note", conflicts_with = "ruling_file")]
    pub ruling: Option<String>,
    /// A file holding the ruling, or `-` for stdin. `--note-file` is its
    /// older name.
    #[arg(long, visible_alias = "note-file")]
    pub ruling_file: Option<PathBuf>,
    /// The document that settles the question, relative to the repo:
    /// recorded on the ruling's decision. Needs a ruling.
    #[arg(long)]
    pub doc: Option<String>,
    /// A file holding the ticket's new body, or `-` for stdin: the
    /// ruling changes what the ticket asks. The old body is kept in
    /// `ticket.body_changed`, and every later brief is built from the
    /// new one. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub body: Option<PathBuf>,
    /// On a `spec_gap` park: `--doc` already settled the question, so it
    /// was no gap and the review gave the wrong cause. The findings take
    /// cause `implementation`, and the miss counts against the review.
    /// Needs `--doc`, a file on the repo's base branch. Refused on a
    /// `surveyor` park: rule it with `--ruling` alone.
    #[arg(long, requires = "doc")]
    pub not_a_gap: bool,
    /// On a `no_ci_job` park: the CI job whose `success` on the head
    /// proves the fix, by the name GitHub shows for its check run. It
    /// must run on the pull request. Letters, digits, `.`, `_`, ` ` and
    /// `-`, at most 100 bytes. Needs a ruling.
    #[arg(long, value_parser = parse_ci_job, conflicts_with = "waive_proof")]
    #[serde(default)]
    pub ci_job: Option<String>,
    /// On a `no_ci_job` park: the fix may merge with no CI job proving
    /// it; the ruling says why. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub waive_proof: bool,
    /// On a `job_failed` park at the check step: the host, not the
    /// change, failed the check, so it runs again before any repair. A
    /// pass goes on to push and leaves a ruling unused; a failure sends
    /// the job that made the head to repair it, with the ruling. Refused
    /// on any other park.
    #[arg(long)]
    #[serde(default)]
    pub recheck: bool,
    /// Override a `denied` park: a guard refused the command and a
    /// ratified team decision, `--decision`, rules the refusal false.
    /// The next job runs the recorded command once, word for word.
    #[arg(
        long = "override",
        id = "override",
        requires = "decision",
        conflicts_with_all = ["ruling", "ruling_file", "doc", "body", "ci_job", "waive_proof", "recheck"]
    )]
    #[serde(default)]
    pub overrides: bool,
    /// The decision, `D-<ticket>-<n>`: a team decision on this ticket,
    /// ratified by a role other than the one that made it, whose text
    /// holds the refused command byte for byte.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub decision: Option<String>,
    /// The role ran the command itself, from outside the lane's
    /// worktree: recorded as `override.ran`, and the job goes on
    /// without running it.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub ran: bool,
    /// What the role ran, when it differs from the park's recorded
    /// command (a push from its own clone names the commit by its
    /// hash): recorded in `override.ran` as `ran`, and never checked.
    #[arg(long, requires = "ran", value_parser = parse_text)]
    #[serde(default)]
    pub ran_as: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReadArgs {
    /// The name reading.
    #[arg(long = "for", required_unless_present_any = ["id", "topic", "work", "ticket", "repo", "by"])]
    pub for_name: Option<String>,
    /// Only posts with an id above this.
    #[arg(long)]
    pub after: Option<i64>,
    /// Only posts of this kind.
    #[arg(long, value_parser = parse_post_kind)]
    pub kind: Option<PostKind>,
    /// Only questions whose topic is open.
    #[arg(long)]
    pub open_questions: bool,
    /// The open topics the name takes part in, oldest first: root id,
    /// kind, ticket, the other party, who owes the next post and the
    /// root's first line.
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions"])]
    pub open_topics: bool,
    /// With `--open-topics`: every open topic in this piece of work or
    /// stream, whoever its members are. `--for` is then optional, and
    /// sorts the ones it owes in first.
    #[arg(long, requires = "open_topics")]
    pub work: Option<String>,
    /// The owner's answers to the name's questions, oldest first: each in
    /// the `read` format, then `signed`, `session` or `unsigned` and the
    /// label of the passkey behind it, or `-`, then `holds` or
    /// `replaced`. A `signed` or `session` answer approves the keep-list
    /// item its question asks about; `session` is one the console made
    /// with `[console] signed_writes` off. An answer to a question
    /// without `keep_list` approves nothing. Then the owner's answers
    /// recorded in a role's session that the name recorded or that
    /// answer its questions, not retracted, oldest said first: name,
    /// said at, `owner`, the recording role, `owner_session`, ticket,
    /// topic and words, then `in_session` and `holds` or `replaced`.
    /// From an activation, every form first prints each `repo` decision
    /// recorded in any repo since it last read decisions, marked `new:`,
    /// and moves that point to now, so a decision the guard refused can
    /// be made again (roles.md section 5).
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions", "open_topics"])]
    pub decisions: bool,
    /// With `--decisions`: every live decision on this ticket and on
    /// the tickets joined to it, newest recorded first, one line each,
    /// with every owner answer on them, whoever asked and whichever
    /// role recorded it, at the time the owner gave it and marked
    /// `holds` or `replaced`. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name", value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// With `--decisions`: every live `repo` decision of this repo,
    /// newest first, one line each. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name")]
    pub repo: Option<String>,
    /// Without `--decisions`: every write of this role's activations a
    /// headline reports, newest first, one line each (roles.md, section
    /// 10): its decisions, journal lines (a role reads only its own),
    /// commitments added, done or dropped, lessons added, replaced or
    /// retired, and topics opened. With `--decisions`: every decision
    /// this role recorded, newest first, one line each, marked `holds`,
    /// `replaced` or `awaiting its ratifier`: its decision posts and its
    /// rulings on tickets. An owner answer it recorded in session is not
    /// listed; that is `--for`. Takes no `--for`, `--ticket`, `--repo`
    /// or `--topic`.
    #[arg(long, conflicts_with_all = ["for_name", "ticket", "repo", "topic", "id", "after", "kind", "open_questions", "open_topics"])]
    pub by: Option<String>,
    /// With `--by`: only what was recorded in the last `<n>h` or `<n>d`,
    /// or at or after a time, `YYYY-MM-DDTHH:MMZ`.
    #[arg(long, requires = "by", value_parser = parse_since_or_at)]
    pub since: Option<Since>,
    /// One post by id, unfiltered.
    #[arg(long, conflicts_with_all = ["for_name", "after", "kind", "open_questions", "open_topics", "decisions"])]
    pub id: Option<i64>,
    /// The topic this post is in: a line with its root, state and who
    /// owes the next post, then the root and every reply in order, then
    /// `seen: <id>`, the newest post's id, to pass as `--seen`. With
    /// `--decisions`: every owner answer on that topic, console or in
    /// session, whoever asked and whichever role recorded it, newest
    /// recorded first, one line each, at the time the owner gave it and
    /// marked `holds` or `replaced`. Takes no `--for`.
    #[arg(long, conflicts_with_all = ["for_name", "after", "kind", "open_questions", "open_topics", "id"])]
    pub topic: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct AnswerArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The role answering. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
    /// The answer.
    #[arg(
        long,
        required_unless_present_any = ["text_file", "owner_said"],
        conflicts_with_all = ["text_file", "owner_said"]
    )]
    pub text: Option<String>,
    /// A file holding the answer, or `-` for stdin.
    #[arg(long, conflicts_with = "owner_said")]
    pub text_file: Option<PathBuf>,
    /// The owner's answer, given in this role's session: their words,
    /// quoted, with nothing added. Recorded as the owner's answer
    /// (kind `owner_session`), with the caller as `recorded_by`. A role
    /// only.
    #[arg(long)]
    pub owner_said: Option<String>,
    /// When the owner said it: RFC 3339 with an offset, or Unix
    /// milliseconds. Default: now.
    #[arg(long, requires = "owner_said")]
    pub said_at: Option<String>,
    /// For a job's `question` park: the earlier job node of the
    /// ticket's pipeline to run next, as when the answer shows the
    /// diagnosis was wrong. Default: the node that asked runs again.
    #[arg(long)]
    pub then: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SearchArgs {
    /// The words; a record matches when it holds every one.
    #[arg(required = true)]
    pub words: Vec<String>,
    #[arg(long, value_parser = ["post", "decision", "journal", "lesson", "commitment"])]
    pub kind: Option<String>,
    /// Records written by this role: a post's sender, a decision's maker.
    #[arg(long)]
    pub role: Option<String>,
    #[arg(long, value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// Only records written within `<n>h` or `<n>d`.
    #[arg(long, value_parser = parse_since)]
    pub since: Option<i64>,
    /// At most this many. Default 50.
    #[arg(long)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("text").required(true).multiple(true).args(["title", "body_file", "work", "labels"])))]
pub struct EditArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The revision the edit was written from, as `yard ticket show`
    /// prints it. Required: an edit from another revision, or with none,
    /// is refused, and the refusal names the current one.
    #[arg(long)]
    pub at: Option<i64>,
    /// The new title.
    #[arg(long)]
    pub title: Option<String>,
    /// A file holding the new body, or `-` for stdin.
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    /// Edit while a job of the ticket runs. That job keeps the brief it
    /// started with; the next job reads the new text.
    #[arg(long)]
    pub running: bool,
    /// Put the ticket in this piece of work, by slug (console-api.md,
    /// Amendment 13). Alone, it changes no text and needs no --at.
    #[arg(long)]
    #[serde(default)]
    pub work: Option<String>,
    /// A label to add, free text such as `area:console`. Repeat for
    /// each. Alone, it changes no text and needs no --at.
    #[arg(long = "label")]
    #[serde(default)]
    pub labels: Vec<String>,
    /// The role editing it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct MarkArgs {
    /// The ticket, then the mark: `host:<name>`, `host` with --clear,
    /// `not-harness:<name>` or `run`. With --all, the mark alone.
    #[arg(required = true, num_args = 1..=2, value_names = ["TICKET", "MARK"])]
    pub args: Vec<String>,
    /// Remove the mark.
    #[arg(long)]
    pub clear: bool,
    /// On a placed ticket: move it even though its last job's work is not
    /// saved, giving that work up. The new host starts from the pushed
    /// branch, else the newest save, else fresh from the base.
    #[arg(long, conflicts_with = "clear")]
    pub from_branch: bool,
    /// With --clear and a `not-harness:` mark: remove it from every
    /// ticket of this repo.
    #[arg(long, requires = "clear", value_name = "REPO")]
    pub all: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct HoldArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// Until 00:00 UTC of this day, YYYY-MM-DD; replaces any date hold.
    /// With --clear, no day.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub until: Option<String>,
    /// Until a sighting comment lands on the ticket's issue.
    #[arg(long)]
    pub sighting: bool,
    /// Until this issue of the repo closes. Repeat for several.
    #[arg(long)]
    pub issue: Vec<i64>,
    #[arg(long)]
    pub clear: bool,
    /// Hold the merge only: jobs, checks, reviews and fix rounds run, and
    /// the ticket waits at merge until --merge-only --clear. Takes
    /// --why when set; may be set on a running ticket.
    #[arg(long, conflicts_with_all = ["until", "sighting", "issue"])]
    pub merge_only: bool,
    /// Why the merge waits, one line of at most 200 bytes. With
    /// --merge-only only.
    #[arg(long)]
    pub why: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

/// `yard set`'s arguments, in their own struct so the subcommands' parser
/// keeps its stack frame (a debug build's is near a test thread's stack).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SetArgs {
    /// The key, such as `models.fix` or `waits.ci_minutes`.
    pub key: String,
    /// The value, as TOML: `3`, `"x"`, `["model-a", "model-b"]`. A model
    /// list names models only; each entry is the file's.
    #[arg(required_unless_present = "clear", conflicts_with = "clear")]
    pub value: Option<String>,
    /// Put the file's value back.
    #[arg(long)]
    pub clear: bool,
    /// Why, at most 200 bytes. Required.
    #[arg(long)]
    pub why: String,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("why_for").args(["priority", "fixes_main"]).multiple(true)))]
pub struct NewArgs {
    /// The repository the ticket's change lands in, as owner/name.
    #[arg(long)]
    pub repo: String,
    #[arg(long)]
    pub title: String,
    /// A file holding the body, or `-` for stdin. No file means no body.
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    /// task, bug or sweep.
    #[arg(long, default_value = "task", value_parser = parse_kind)]
    pub kind: TicketKind,
    /// small, normal or deep. Default normal.
    #[arg(long, value_parser = parse_tier)]
    pub tier: Option<Tier>,
    /// urgent, normal or low. Default normal, set by nobody.
    #[arg(long, value_parser = parse_priority)]
    pub priority: Option<Priority>,
    /// Why the priority or the mark, one line of at most 200 bytes.
    /// Required for urgent and for --fixes-main.
    #[arg(long, requires = "why_for")]
    pub why: Option<String>,
    /// Mark the ticket as the fix for its repo's red main.
    #[arg(long)]
    #[serde(default)]
    pub fixes_main: bool,
    /// Never publish this ticket to GitHub.
    #[arg(long)]
    pub internal: bool,
    /// The ticket's GitHub issue, when it has one.
    #[arg(long)]
    pub github_issue: Option<i64>,
    /// A ticket that must close first. Repeat for several.
    #[arg(long = "blocked-by", value_parser = parse_ticket)]
    pub blocked_by: Vec<TicketId>,
    /// Diagnose before the build, whatever the kind.
    #[arg(long)]
    #[serde(default)]
    pub diagnose_first: bool,
    /// The piece of work the ticket belongs to, by slug (console-api.md,
    /// Amendment 13). An unknown slug is refused and nothing is filed.
    #[arg(long)]
    #[serde(default)]
    pub work: Option<String>,
    /// A label to give it, free text such as `area:console`. Repeat for
    /// each.
    #[arg(long = "label")]
    #[serde(default)]
    pub labels: Vec<String>,
    /// Who files it, recorded as the ticket's filer. Checked against the
    /// caller's token: it must be the caller's own name. Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkCommand {
    /// Open a piece of work, or with `--stream` a stream. Any role opens a
    /// piece of work; the triage role opens a stream.
    Open {
        /// Its name, in one line of at most 140 bytes.
        #[arg(long)]
        name: String,
        /// `[a-z][a-z0-9-]*`, unique.
        #[arg(long)]
        slug: String,
        /// What belongs in it, in one line of at most 140 bytes.
        #[arg(long)]
        scope: String,
        /// Open a stream: a standing flow of like threads that never ends.
        #[arg(long, requires = "keeper")]
        stream: bool,
        /// A stream's keeper: the role that moves a thread out of it when it
        /// stops being routine.
        #[arg(long, requires = "stream")]
        keeper: Option<String>,
        /// The role opening it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// List every piece of work, then every stream: slug, kind, `current` or
    /// `finished`, open threads, keeper or `-`, and name.
    List,
    /// Hide a channel: it leaves the console's Channels list and every
    /// count, and stays readable. By the owner (console-api.md, Amendment
    /// 2026-12-06 (10)); General cannot be hidden.
    Hide {
        /// The piece of work or stream.
        slug: String,
        /// Who hides it: the owner. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Show a hidden channel in the console's Channels list again. By the
    /// owner.
    Show {
        /// The piece of work or stream.
        slug: String,
        /// Who shows it: the owner. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

/// `yard file` (console-api.md, Amendment 2026-12-06 (12)). `begin`,
/// `chunk`, `end` and `read` are the messages a file travels in on the
/// socket (contracts.md, Board): the client sends them for `yard post
/// --file` and `yard file get`.
#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileCommand {
    /// Write a file's bytes to `--out`: a file of any post, or the caller's
    /// own upload.
    Get {
        id: i64,
        /// Where to write it.
        #[arg(long)]
        out: PathBuf,
        /// Who reads it: the caller. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Remove a file from its post: the owner any, a role one on its own
    /// post. It is no longer served; the bytes stay until `purge`.
    Rm {
        id: i64,
        /// Who removes it: the caller. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// List the stored hashes no file uses, with their sizes; delete them
    /// with `--yes`. An upload waiting for its post keeps its bytes. The
    /// owner's.
    Purge {
        #[arg(long)]
        yes: bool,
    },
    /// Begin an upload of `--size` bytes named `--name`: its id.
    #[command(hide = true)]
    Begin {
        #[arg(long)]
        name: String,
        #[arg(long)]
        size: u64,
        #[arg(long)]
        by: Option<String>,
    },
    /// Add the bytes on stdin, base64, at `--offset` of an upload: at most
    /// 512 KiB of bytes, in order.
    #[command(hide = true)]
    Chunk {
        upload: i64,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        by: Option<String>,
    },
    /// End an upload whose bytes hash to `--hash` (SHA-256, hex): checked
    /// as the console's upload is, it waits an hour for its post.
    #[command(hide = true)]
    End {
        upload: i64,
        #[arg(long)]
        hash: String,
        #[arg(long)]
        by: Option<String>,
    },
    /// Read `--length` bytes of a file from `--offset`, as base64.
    #[command(hide = true)]
    Read {
        id: i64,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        length: u64,
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleCommand {
    /// Print a role's mark, or set it with `--glyph`, `--colour` or both:
    /// the part not given stays as the mark has it now, and the whole pair
    /// is stored as picked. A pair another role holds is refused with its
    /// name. `--list` prints the glyphs and colours to pick from.
    Mark {
        /// The role. Default: the caller. A role sets only its own; admin
        /// any role's.
        #[arg(long)]
        role: Option<String>,
        /// A glyph name from `--list`.
        #[arg(long, conflicts_with = "list")]
        glyph: Option<String>,
        /// A colour name from `--list`.
        #[arg(long, conflicts_with = "list")]
        colour: Option<String>,
        /// Print the glyphs and colours of the set.
        #[arg(long)]
        list: bool,
        /// Who sets it. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Set the caller's own picture from a PNG, JPEG or WebP file, or clear
    /// it with `--clear`. The file is told by its leading bytes, not its
    /// name; at most 512 KB, 64 to 1024 pixels a side. The console draws it
    /// in place of the mark.
    #[command(group(clap::ArgGroup::new("picture").required(true).args(["file", "clear"])))]
    Picture {
        /// The picture file; `-` reads it from stdin.
        file: Option<PathBuf>,
        /// Clear the picture: the console draws the mark again.
        #[arg(long)]
        clear: bool,
        /// Whose picture: the caller's own name, checked against its token.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Add a role with no restart: write `roles.d/<name>.toml` and
    /// `roles.d/<name>.md` beside yard.toml, check the whole config and
    /// reload it. A failed check leaves no file. Issues no token. Appends
    /// `role.added`. Admin only.
    Add {
        /// 1 to 32 bytes of a-z, 0-9 and -, starting with a letter: not a
        /// configured role, nor owner, admin, yardd, all, lane, worker or
        /// review.
        name: String,
        /// The charter file, with a `## May decide` section; copied to
        /// `roles.d/<name>.md`. `-` reads it from stdin.
        #[arg(long)]
        charter: PathBuf,
        /// A model name `[models]` lists or `[[models.pool]]` holds: its
        /// entry becomes the role's `model`.
        #[arg(long)]
        model: String,
        /// The role's `max_tokens_per_day`. Required.
        #[arg(long)]
        max_tokens_per_day: u64,
    },
    /// Remove a role whose table is in `roles.d`, with no restart: move its
    /// two files to `roles.d/removed/`, reload, revoke its tokens and close
    /// the open topics addressed to it. Refused while it has a running
    /// activation, takes an open park or holds an open commitment. Appends
    /// `role.removed`. Admin only.
    Remove {
        /// The role.
        name: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicCommand {
    /// Set the piece of work or stream of the topic a post is in, and write
    /// an event in it naming who placed it. The triage role places any
    /// thread; any role places one out of a stream.
    Place {
        /// The topic's root, or any post in it.
        topic: i64,
        /// The piece of work or stream, by slug.
        #[arg(long, required_unless_present = "general", conflicts_with = "general")]
        work: Option<String>,
        /// Put it in General: out of any piece of work, or a thread not
        /// yet placed.
        #[arg(long)]
        general: bool,
        /// The role placing it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Rename the thread a post is in: store the title on its root and
    /// write an event naming who renamed it. A role renames a thread it is
    /// a member of.
    Rename {
        /// The topic's root, or any post in it.
        topic: i64,
        /// The new title: one line, 1 to 120 bytes after trimming.
        #[arg(long)]
        title: String,
        /// The role renaming it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Attach a live session to a topic: no activation starts for it while
    /// the session's heartbeat is fresh. Run it again as the heartbeat.
    /// With `--new`, open the topic first.
    Attach {
        /// The topic's root, or any post in it.
        #[arg(required_unless_present = "new", conflicts_with = "new")]
        topic: Option<i64>,
        /// Open a topic with `--to`, `--kind` and `--text`, and attach to it.
        #[arg(long, requires_all = ["to", "text"])]
        new: bool,
        /// The new topic's addressee.
        #[arg(long)]
        to: Option<String>,
        /// The new topic's kind: question or note.
        #[arg(long, value_parser = parse_post_kind, default_value = "note")]
        kind: PostKind,
        /// The new topic's text.
        #[arg(long)]
        text: Option<String>,
        /// The role whose session attaches. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Reopen a closed topic you are a member of: every post and member
    /// stays, an event says who reopened it and why, and nobody owes a reply
    /// but the asked party of a question still unanswered.
    Reopen {
        /// The topic's root, or any post in it.
        topic: i64,
        /// Why it is open again: required, and written in the event.
        #[arg(long)]
        why: String,
        /// The role reopening it. Checked against the caller's token: it must be the caller's
        /// own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Detach a live session from a topic: a later reply starts an
    /// activation again.
    Detach {
        /// The topic's root, or any post in it.
        topic: i64,
        /// The role whose session detaches. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParkCommand {
    /// Hand a parked ticket to another role: appends `park.moved`, closes
    /// the park's topic and opens one to the new taker.
    Move {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The new taker: a role, or `owner`.
        #[arg(long)]
        to: String,
        /// Why it moves.
        #[arg(long)]
        why: String,
        /// The role moving it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Get the commit a `workflow_edit` park holds, for its taker to push
    /// (parks.md section 3b): the held head, or what a close saves. The
    /// runner on the ticket's host writes a git bundle holding one ref at
    /// that commit; it lands at `--out`. Prints the commit and the ref to
    /// push it to, and records `park.bundled`. Only the park's taker may,
    /// and `admin` while roles share `yardd`'s user (identities.md section 5).
    Bundle {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Where to write the bundle.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnoseCommand {
    /// Release a `cause_not_found` park by running the diagnosis once more,
    /// on the `deep` list of `[models.diagnose]`: appends `diagnose.again`
    /// and `unparked`. Once per ticket; refused when no deep list other than
    /// the one the first diagnosis used is configured.
    Again {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The role asking. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

/// A note's text: refused when blank.
/// The longest CI job name `yard unpark --ci-job` takes, in bytes.
const CI_JOB_MAX: usize = 100;

/// A `yard unpark --ci-job` name: letters, digits, `.`, `_`, ` ` and `-`,
/// at most [`CI_JOB_MAX`] bytes (review-rounds.md, section 2c).
fn parse_ci_job(name: &str) -> Result<String, String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-');
    if name.is_empty() || !name.chars().all(allowed) {
        return Err(format!(
            "the CI job name {name:?} may hold only letters, digits, `.`, `_`, ` ` and `-`"
        ));
    }
    if name.len() > CI_JOB_MAX {
        return Err(format!("the CI job name is over {CI_JOB_MAX} bytes"));
    }
    Ok(name.to_string())
}

fn parse_text(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("the text is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

/// A resolution note: refused when blank.
fn parse_note(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("the resolution note is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

fn parse_why(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("--why is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

fn parse_kind(text: &str) -> Result<TicketKind, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

fn parse_post_kind(text: &str) -> Result<PostKind, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImproveCommand {
    /// Print one input of the role's self-improvement run for the current
    /// period, whole, with no budget: what a "left out" line leaves out.
    Inputs {
        #[arg(long)]
        role: String,
        /// owner, misses, parks, retries, refusals, cost, activations,
        /// repeating, commitments, cross, reach, lessons or report.
        #[arg(long)]
        input: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationCommand {
    /// Print the brief an activation of the role would get for the subject,
    /// starting nothing and recording nothing.
    Brief {
        #[arg(long)]
        role: String,
        /// topic:<root>, post:<id>, park:<event seq>, due:<commitment> or improve.
        #[arg(long)]
        subject: String,
    },
    /// List activations, newest first.
    List {
        #[arg(long)]
        role: Option<String>,
        /// Only those queued in the last this many days.
        #[arg(long)]
        days: Option<u32>,
    },
    /// One activation, with its log path.
    Show {
        #[arg(value_parser = parse_activation)]
        id: i64,
    },
    /// Queue an activation by hand. Not held by `max_tokens_per_day`.
    Start {
        #[arg(long)]
        role: String,
        /// topic:<root>, post:<id>, park:<event seq> or due:<commitment>.
        #[arg(long)]
        subject: String,
        /// Who starts it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// End an activation: a queued one now, a running one once yardd stops
    /// its job. End reason `stopped`; nothing starts again for it.
    Stop {
        #[arg(value_parser = parse_activation)]
        id: i64,
    },
    /// Print the instruction the harness's summary follows at a compaction
    /// (roles.md, section 10). Run by the `PreCompact` hook yardd writes.
    CompactNote,
    /// After a compaction: print the brief as built now, with the subject
    /// header in place of part 6 and its newest posts, and record the
    /// compaction. Run by the `SessionStart` hook yardd writes, from the
    /// activation, with the hook's input on stdin.
    Restore,
    /// Record the compaction `restore` printed the brief for. Run by
    /// `yard activation restore` itself once its text is out, so a restore
    /// that never reached the harness is not recorded as one that did.
    #[command(hide = true)]
    Restored {
        #[arg(long)]
        before: Option<u64>,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long)]
        mark: Option<String>,
        /// The store sequence number the printed brief was built at.
        #[arg(long)]
        shown_seq: i64,
        /// The hash of the fixed part the printed brief carried.
        #[arg(long)]
        fixed_hash: Option<String>,
    },
    /// Per role and UTC day: the activations' tokens, wall time and cost,
    /// the count of unprompted notes, and the long session's recorded day
    /// beside them.
    Cost {
        #[arg(long)]
        role: Option<String>,
        /// How many days back, today included. Default: 7.
        #[arg(long, default_value_t = 7)]
        days: u32,
        /// Print the ruling-quality figures instead (roles.md section 9):
        /// review rounds after the role's answers and unparks, its decisions
        /// replaced or corrected within 7 days, and those the owner replaced.
        #[arg(long)]
        quality: bool,
        /// With --quality, only this UTC day (`YYYY-MM-DD`), in place of
        /// --days.
        #[arg(long, requires = "quality")]
        day: Option<String>,
    },
    /// A tool call a role's session asks the owner for: run by `yard
    /// supervise` with the activation's token (harness.md, H12). It sits
    /// here, not at the top: a variant of the root `Command` adds its
    /// builder's whole frame to the one clap builds the parser in, and a
    /// debug test thread's stack has no room left for it.
    #[command(hide = true)]
    Permission {
        #[command(subcommand)]
        command: permission::PermissionCommand,
    },
}

/// An activation id: `A-<n>` or `<n>`.
fn parse_activation(text: &str) -> Result<i64, String> {
    text.strip_prefix("A-")
        .unwrap_or(text)
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not an activation: write A-<n>"))
}

/// One line of `yard activation cost`: the activations' figures, then the
/// long session's recorded day. An unknown figure prints as `-`.
pub fn cost_line(day: &crate::store::CostDay) -> String {
    let n = |figure: Option<i64>| figure.map_or("-".to_string(), |figure| figure.to_string());
    let usd = |cost: Option<f64>| cost.map_or("-".to_string(), |cost| format!("${cost:.2}"));
    let session = match &day.session {
        Some(session) => format!(
            "in {} cache read {} cache write {} out {} wall {} ms {} turns cost {}",
            session.tokens_in,
            session.cache_read,
            session.cache_write,
            session.tokens_out,
            session.wall_ms,
            session.turns,
            usd(session.cost_usd)
        ),
        None => "none recorded".to_string(),
    };
    let late = match day.late_wakes.as_slice() {
        [] => "none".to_string(),
        wakes => wakes
            .iter()
            .map(|wake| format!("A-{} cache write {}", wake.activation, n(wake.cache_write)))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let kinds = match day.cost_by_kind.is_empty() {
        true => "-".to_string(),
        false => day
            .cost_by_kind
            .iter()
            .map(|(kind, cost)| format!("{kind} ${cost:.2}"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let by_session = match day.compactions_by_session.as_slice() {
        [] => String::new(),
        each => format!(
            " ({})",
            each.iter()
                .map(|each| match each.session {
                    Some(session) => format!("session {session}: {}", each.compactions),
                    None => format!("no session: {}", each.compactions),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let park = day
        .park_answer_median_ms
        .map_or("-".to_string(), |ms| format!("{:.0} s", ms / 1000.0));
    let per = match day.activations {
        0 => "-".to_string(),
        n => format!("{:.1}", day.journal_lines as f64 / n as f64),
    };
    format!(
        "{} {}\tactivations {}\tin {} cache read {} cache write {} out {} wall {} ms\t\
         helpers {} tokens in {} jobs ({} with no usage)\t\
         cost {} ({} with no cost)\tunprompted notes {}\tmisses {} by itself, {} by others\t\
         journal {} lines, {per} per activation, {} activations wrote none\t\
         lookups {} searches, {} queries, {} found nothing, {} session shows\t\
         compactions {} in {} sessions{by_session}\tlate wakes {late}\tcost by kind {kinds}\t\
         park to answer median {park}\t\
         improve runs {} tokens, stand-up {} tokens\t\
         long session: {session}",
        day.role,
        day.day,
        day.activations,
        n(day.tokens_in),
        n(day.cache_read),
        n(day.cache_write),
        n(day.tokens_out),
        n(day.wall_ms),
        n(day.delegated_tokens),
        day.delegated_jobs,
        day.delegated_missing,
        usd(day.cost_usd),
        day.cost_missing,
        day.unprompted_notes,
        day.misses_by_role,
        day.misses_by_others,
        day.journal_lines,
        day.journal_none,
        day.searches,
        day.queries,
        day.lookups_empty,
        day.session_shows,
        day.compactions,
        day.sessions,
        day.improve_tokens,
        day.standup_tokens,
    )
}

/// The GitHub API budget left for each App as of `yardd`'s last call that
/// reported one: the model quota and this budget are what the two roles
/// that operate lanes share (roles.md section 1, "Areas").
fn github_budget_lines(budgets: &[(String, i64, crate::types::Timestamp)]) -> Vec<String> {
    if budgets.is_empty() {
        return vec!["GitHub API budget: no call has reported one".to_string()];
    }
    budgets
        .iter()
        .map(|(app, remaining, at)| {
            format!(
                "GitHub API budget of App {app}: {remaining} requests left as of {}",
                crate::store::format_at(*at)
            )
        })
        .collect()
}

/// One day of `yard activation cost --quality`: a heading line, then each
/// figure with the ids it counted.
fn quality_lines(day: &crate::store::QualityDay) -> String {
    let ids = |ids: &[String]| match ids {
        [] => String::new(),
        ids => format!(": {}", ids.join(" ")),
    };
    let median = day
        .rounds_median
        .map_or("-".to_string(), |median| format!("{median}"));
    let counted: Vec<String> = day
        .rounds
        .iter()
        .map(|ruling| format!("{} ({})", ruling.id, ruling.rounds))
        .collect();
    let open = match day.rounds_open.as_slice() {
        [] => String::new(),
        open => format!("; open: {}", open.join(" ")),
    };
    format!(
        "{} {}\n\
         \x20 review rounds after a ruling, median {median} of {}{}{open}\n\
         \x20 replaced by another role or the owner within 7 days {}{}\n\
         \x20 replaced by itself (corrections) {}{}\n\
         \x20 replaced by the owner {}{}\n\
         \x20 (decision posts only: a D- ruling has no replace path, so none is counted)\n\
         \x20 objections to its decisions {}{}\n\
         \x20 ratifications with conditions {}{}\n\
         \x20 major decisions replaced after an objection {}{}",
        day.role,
        day.day,
        counted.len(),
        ids(&counted),
        day.replaced.len(),
        ids(&day.replaced),
        day.corrected.len(),
        ids(&day.corrected),
        day.overridden.len(),
        ids(&day.overridden),
        day.objections.len(),
        ids(&day.objections),
        day.conditioned.len(),
        ids(&day.conditioned),
        day.replaced_after_objection.len(),
        ids(&day.replaced_after_objection),
    )
}

/// One line of `yard activation list`.
pub(crate) fn activation_line(row: &crate::store::Activation) -> String {
    let state = match row.end_reason {
        Some(reason) => format!("ended {}", word(&reason).unwrap_or_default()),
        None => word(&row.state).unwrap_or_default(),
    };
    let tokens = match (&row.usage, row.tokens) {
        (Some(_), _) => " tokens unknown".to_string(),
        (None, Some(tokens)) => format!(" {tokens} tokens"),
        (None, None) => String::new(),
    };
    // Requests refused past `[owner] permission_open` (D-283-1, 2).
    let refused = match row.permissions_refused {
        0 => String::new(),
        n => format!(" {n} permission requests refused"),
    };
    // Its helper jobs (harness.md section 1), when it started any.
    let delegated = match row.delegated.jobs {
        0 => String::new(),
        _ => format!(" delegated {}", row.delegated.words()),
    };
    format!(
        "A-{} {} {} {}{tokens}{delegated} queued {}{refused}",
        row.id,
        row.role,
        row.subject,
        state,
        crate::store::format_at(row.queued_at)
    )
}

/// `yard activation restore`: for the caller's activation, the brief put
/// back after a compaction. `stdin` is the hook's input, or the caller's
/// reading of it (see [`request`]).
fn restore_command(
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let id = store.caller_activation().ok_or_else(|| {
        CliError::Usage("yard activation restore runs from an activation's token".to_string())
    })?;
    let mut input = String::new();
    stdin.read_to_string(&mut input).map_err(CliError::Body)?;
    let hook: Value = match input.trim() {
        "" => Value::Null,
        text => serde_json::from_str(text)
            .map_err(|error| CliError::Usage(format!("the hook's input is not JSON: {error}")))?,
    };
    let (text, shown_seq, fixed_hash) =
        crate::activations::restore(store, config, id).map_err(CliError::Usage)?;
    // What the caller records once the text is out: `yardd` records nothing
    // until then (see [`restored_after`]).
    let (before, after, mark) = crate::activations::compaction_of(&hook);
    Output::raw(
        json!({ "brief": text, "brief_bytes": text.len(), "shown_seq": shown_seq,
                "fixed_hash": fixed_hash, "before": before, "after": after, "mark": mark }),
        text,
    )
}

/// After `yard activation restore` printed its text: the command that
/// records the compaction, built from what `yardd` answered with.
pub fn restored_after(cli: &Cli, output: &Output) -> Option<Cli> {
    let Command::Activation {
        command: ActivationCommand::Restore,
    } = &cli.command
    else {
        return None;
    };
    Some(Cli {
        config: cli.config.clone(),
        json: cli.json,
        direct: cli.direct,
        command: Command::Activation {
            command: ActivationCommand::Restored {
                before: output.value["before"].as_u64(),
                after: output.value["after"].as_u64(),
                mark: output.value["mark"].as_str().map(str::to_string),
                shown_seq: output.value["shown_seq"].as_i64()?,
                fixed_hash: output.value["fixed_hash"].as_str().map(str::to_string),
            },
        },
    })
}

fn activation_command(
    command: &ActivationCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let (role, subject) = match command {
        ActivationCommand::Permission { command } => {
            return permission::permission_command(command, store, config, stdin);
        }
        ActivationCommand::Brief { role, subject } => (role, subject),
        ActivationCommand::List { role, days } => {
            let since = days.map(|days| {
                crate::types::Timestamp(store.now().0 - i64::from(days) * 24 * 60 * 60 * 1000)
            });
            let rows = store.activations(role.as_deref(), since)?;
            let text = rows
                .iter()
                .map(activation_line)
                .collect::<Vec<_>>()
                .join("\n");
            return Output::new(rows, text);
        }
        ActivationCommand::Cost {
            role,
            days,
            quality,
            day,
        } => {
            let roles = match role {
                Some(role) => vec![role.as_str()],
                None => config.role_names(),
            };
            if *quality {
                let window = match day {
                    Some(day) => vec![day.clone()],
                    None => store.last_days(*days)?,
                };
                let rows = store.quality_days(&roles, &config.role_names(), &window)?;
                let text = rows
                    .iter()
                    .map(quality_lines)
                    .collect::<Vec<_>>()
                    .join("\n");
                return Output::new(rows, text);
            }
            let rows = store.cost_days(&roles, *days)?;
            let mut lines: Vec<String> = rows.iter().map(cost_line).collect();
            lines.extend(github_budget_lines(&store.github_budgets()?));
            return Output::new(rows, lines.join("\n"));
        }
        ActivationCommand::CompactNote => {
            let text = crate::brief::COMPACT_NOTE.trim_end().to_string();
            return Output::raw(json!({ "note": text }), text);
        }
        ActivationCommand::Restore => {
            return restore_command(store, config, &mut std::io::empty());
        }
        ActivationCommand::Restored {
            before,
            after,
            mark,
            shown_seq,
            fixed_hash,
        } => {
            let id = store.caller_activation().ok_or_else(|| {
                CliError::Usage("a compaction is recorded from an activation's token".to_string())
            })?;
            let hook = json!({ "before": before, "after": after, "mark": mark });
            let added =
                crate::activations::restored(store, id, &hook, *shown_seq, fixed_hash.as_deref())
                    .map_err(CliError::Usage)?;
            return Output::new(json!({ "recorded": added }), String::new());
        }
        ActivationCommand::Show { id } => {
            let row = store.activation(*id)?;
            let text = format!(
                "{}\nlog: {}",
                activation_line(&row),
                row.log.as_deref().unwrap_or("-")
            );
            return Output::new(row, text);
        }
        ActivationCommand::Start { role, subject, by } => {
            let subject = crate::store::Subject::parse(subject)?;
            let row = store.start_activation(role, subject, named(by)?)?;
            let text = activation_line(&row);
            return Output::new(row, text);
        }
        ActivationCommand::Stop { id } => {
            let row = store.stop_activation(*id)?;
            let text = match row.state {
                crate::store::ActivationState::Ended => format!("A-{id} stopped"),
                _ => format!("A-{id} stops once yardd stops its job"),
            };
            return Output::new(row, text);
        }
    };
    if !config.role_names().contains(&role.as_str()) {
        return Err(CliError::Usage(format!(
            "{role} is not a role in the config"
        )));
    }
    let settings = config.role(role);
    let charter_path = settings.charter.as_ref().ok_or_else(|| {
        CliError::Usage(format!(
            "[roles.{role}] names no charter, so it has no brief"
        ))
    })?;
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))
    };
    let charter = read(charter_path)?;
    let subject = crate::store::Subject::parse(subject)?;
    if subject.kind == crate::store::SubjectKind::Improve {
        let preamble = read(&config.jobs.briefs.join(crate::improve::PREAMBLE_FILE))?;
        let brief = crate::improve::build(store, role, &settings, &preamble, &charter)
            .map_err(CliError::Usage)?;
        let text = brief.text();
        let value = json!({
            "brief": text,
            "brief_bytes": text.len(),
            "stable_bytes": brief.stable_bytes,
            "lessons_applied": brief.lessons_applied,
            "lessons_left_out": brief.lessons_left_out,
        });
        return Output::raw(value, text);
    }
    let preamble = read(&config.jobs.briefs.join(crate::brief::PREAMBLE_FILE))?;
    let triage = crate::brief::triage_for(store, config, role, subject).map_err(CliError::Usage)?;
    let mut brief = crate::brief::build(
        store, role, &settings, subject, &preamble, &charter, &triage,
    )
    .map_err(|error| match error {
        crate::brief::BriefError::Store(error) => CliError::from(error),
        other => CliError::Usage(other.to_string()),
    })?;
    // A stand-up's topic ends on the stand-up's text and ask (roles.md
    // section 4), as its activation's brief does.
    if subject.kind == crate::store::SubjectKind::Topic
        && let Some(id) = subject.id
        && let Some(standup) = store.standup_of_topic(id)?
    {
        let text = read(&config.jobs.briefs.join(crate::standup::BRIEF_FILE))?;
        let chair = role == store.standup_chair();
        let ask = read(&config.jobs.briefs.join(crate::standup::ask_file(chair)))?;
        let part = crate::standup::part(&text, &ask, standup, id).map_err(CliError::Usage)?;
        crate::standup::into_brief(&mut brief, part);
    }
    let text = brief.text();
    let value = json!({
        "brief": text,
        "brief_bytes": text.len(),
        "stable_bytes": brief.stable_bytes,
        "lessons_applied": brief.lessons_applied,
        "lessons_left_out": brief.lessons_left_out,
    });
    Output::raw(value, text)
}

fn parse_reach(text: &str) -> Result<ReachKind, String> {
    serde_json::from_value(Value::String(text.to_string()))
        .map_err(|_| format!("`{text}` is not a reach: ticket or repo"))
}

fn parse_tier(text: &str) -> Result<Tier, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

fn parse_priority(text: &str) -> Result<Priority, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

/// A commitment id, written `C-<n>` or `<n>`.
fn parse_commitment(text: &str) -> Result<i64, String> {
    text.strip_prefix("C-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a commitment id (expected C-<n>)"))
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
    #[error(transparent)]
    Import(#[from] crate::import::ImportError),
    #[error(transparent)]
    Export(#[from] crate::export::ExportError),
}

impl CliError {
    /// The exit code: 1, but [`EXIT_UNREACHABLE`] for a wait that never
    /// reached `yardd` by its timeout.
    pub fn code(&self) -> u8 {
        match self {
            CliError::WaitUnreachable(_) => EXIT_UNREACHABLE,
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

/// What a command runs against: the store, the config and the ports.
pub struct Env<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    pub github: &'a dyn GitHub,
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
) -> Result<(), CliError> {
    if delegated.is_none_or(|value| value.is_empty()) || reads_only(command) {
        return Ok(());
    }
    Err(CliError::Usage(
        "YARD_DELEGATED is set: a delegated job reads and computes, and the activation that \
         started it makes every write to the store itself"
            .to_string(),
    ))
}

/// Whether `command` only reads. A command not listed is a write.
fn reads_only(command: &Command) -> bool {
    match command {
        Command::Read { .. }
        | Command::Events { .. }
        | Command::Wait { .. }
        | Command::Waits { .. }
        | Command::Query { .. }
        | Command::Search { .. }
        | Command::Pipeline { .. } => true,
        Command::Status { role, .. } => role.is_none(),
        Command::Ticket { command } => matches!(
            command,
            TicketCommand::Show { .. } | TicketCommand::List { .. }
        ),
        Command::Activation { command } => !matches!(
            command,
            ActivationCommand::Start { .. } | ActivationCommand::Stop { .. }
        ),
        Command::Job { command } => {
            matches!(command, JobCommand::Show { .. } | JobCommand::Wait { .. })
        }
        Command::Work { command } => matches!(command, WorkCommand::List),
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
        Command::Owner { command } => matches!(command, OwnerCommand::List),
        Command::Token { command } => matches!(command, TokenCommand::List),
        _ => false,
    }
}

/// Run the command: by asking the yardd the config names, or with
/// `--direct` by opening the store and wiring the live adapters here.
pub fn run(cli: &Cli) -> Result<Output, CliError> {
    check_arguments(&cli.command)?;
    delegated_refuses_writes(&cli.command, std::env::var_os("YARD_DELEGATED").as_deref())?;
    // git runs the helper; it reads git's request and asks yardd itself.
    if let Command::Credential { action, socket } = &cli.command {
        let config = cli.config.as_deref().map(Config::load).transpose()?;
        return credential_helper(
            action,
            *socket,
            config.as_ref(),
            &env_token,
            &env_git_token,
            &mut std::io::stdin(),
        );
    }
    // Built into this binary: no store or yardd is needed to print it or
    // check a file. A check against the open tickets reads the store, so
    // it sends the file's text on.
    let mut read_pipeline = None;
    match &cli.command {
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
        _ => {}
    }
    let sent;
    let cli = match read_pipeline {
        Some(command) => {
            sent = Cli {
                config: cli.config.clone(),
                json: cli.json,
                direct: cli.direct,
                command,
            };
            &sent
        }
        None => cli,
    };
    if cli.direct {
        let yard = std::env::current_exe().map_err(CliError::Exe)?;
        let output = run_live(cli, &yard)?;
        return match &cli.command {
            Command::Park {
                command: ParkCommand::Bundle { out, .. },
            } => write_bundle(output, out),
            _ => Ok(output),
        };
    }
    let config = cli.config.as_deref().map(Config::load).transpose()?;
    let token = token(config.as_ref(), &env_token)?;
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
            command: SlotCommand::Run { job, command },
        }) => return slot_run::run(job, command, cli.config.as_deref(), &mut ask),
        Command::File {
            command: FileCommand::Get { id, out, by },
        } => return file::get(*id, out, by.clone(), &mut ask),
        Command::Activation {
            command:
                ActivationCommand::Permission {
                    command: permission::PermissionCommand::Ask,
                },
        } => {
            let mut stdin = String::new();
            std::io::stdin()
                .read_to_string(&mut stdin)
                .map_err(CliError::Body)?;
            return permission::ask(stdin, &mut ask);
        }
        Command::Post(PostArgs {
            files, file_ids, ..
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
                ids.push(file::upload(path, None, &mut ask)?);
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
    if let Command::Wait { .. } = &cli.command {
        return wait_retrying(
            &Pace::real(),
            &request,
            &mut |request, within| send_within(config.as_ref(), request, within),
            &mut |line| eprintln!("yard: {line}"),
        );
    }
    let output = send(config.as_ref(), &request)?;
    match &cli.command {
        Command::Park {
            command: ParkCommand::Bundle { out, .. },
        } => write_bundle(output, out),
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
    let env = std::env::var("YARD_URL").ok();
    match (api_url(config, &request.command, env), config) {
        (Some(url), _) => server::ask_url_within(&url, request, within),
        (None, Some(config)) => server::ask_within(&config.service.socket, request, within),
        (None, None) => Err(CliError::Usage(
            "name the config with --config or YARD_CONFIG, or the network API with YARD_URL"
                .to_string(),
        )),
    }
}

/// The network API address a command is sent to, or `None` for the socket.
/// `YARD_URL` (`env`) applies to the whole CLI when there is no config. With
/// one, the config's `[client] url` decides, and `YARD_URL` still comes first
/// for `gh-token`, which is what `yard credential` asks and which a host
/// reached by URL runs under a config of its own (identities.md, ticket 7).
fn api_url(config: Option<&Config>, command: &Command, env: Option<String>) -> Option<String> {
    let env = env.filter(|url| !url.is_empty());
    let env_first = config.is_none() || matches!(command, Command::GhToken { .. });
    env.filter(|_| env_first)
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

/// `yard credential`: read git's request from `input` and answer it through
/// `yardd`. The caller's token is read only for a request that will use it:
/// git sends `store` and `erase` to every helper, and other hosts' requests.
fn credential_helper(
    action: &str,
    socket: bool,
    config: Option<&Config>,
    env_token: &dyn Fn() -> Option<String>,
    held: &dyn Fn() -> Option<String>,
    input: &mut dyn std::io::Read,
) -> Result<Output, CliError> {
    let mut text = String::new();
    input
        .read_to_string(&mut text)
        .map_err(|error| CliError::Usage(format!("reading git's request: {error}")))?;
    let gh_token = |repo: &str| {
        // A GitHub token the caller already holds, for one git process (a
        // tools fetch the worker's runner makes): it asks `yardd` for none,
        // so no `yard` token is in that process.
        if let Some(held) = held().filter(|token| !token.is_empty()) {
            return Ok(held);
        }
        let request = Request {
            command: Command::GhToken {
                repo: repo.to_string(),
                workflows: false,
                read_only: false,
                job: None,
            },
            stdin: String::new(),
            token: token(config, env_token)?,
        };
        if socket {
            let config = config.ok_or_else(|| {
                CliError::Usage("credential --socket needs the config: --config".to_string())
            })?;
            return Ok(server::ask(&config.service.socket, &request)?.text);
        }
        Ok(send(config, &request)?.text)
    };
    credential(action, &text, config.map(|config| &config.repos), &gh_token)
}

/// `YARD_GIT_TOKEN` from the environment, if set: a GitHub token held for
/// one git process.
fn env_git_token() -> Option<String> {
    std::env::var("YARD_GIT_TOKEN").ok()
}

/// `YARD_TOKEN` from the environment, if set. Passed as a function so the
/// environment is read only when a token is needed.
fn env_token() -> Option<String> {
    std::env::var("YARD_TOKEN").ok()
}

/// The caller's token: `env_token()` (`YARD_TOKEN`) if non-empty, else the
/// file `YARD_TOKEN_FILE` names, else the config's `[client] token_file`,
/// else none. A job on a harness that does not carry its environment is
/// told to name its token file so (`docs/design/harness.md`, section 1).
fn token(
    config: Option<&Config>,
    env_token: &dyn Fn() -> Option<String>,
) -> Result<Option<String>, CliError> {
    if let Some(token) = env_token().filter(|token| !token.is_empty()) {
        return Ok(Some(token));
    }
    let named = std::env::var_os("YARD_TOKEN_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let Some(path) = named
        .as_ref()
        .or_else(|| config.and_then(|config| config.client.token_file.as_ref()))
    else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Usage(format!("token file {}: {error}", path.display())))?;
    Ok(Some(text.trim().to_string()).filter(|token| !token.is_empty()))
}

/// git's credential helper protocol (`gitcredentials(7)`): for `get` with
/// `protocol=https`, `host=github.com` and a `path` of `owner/name` or
/// `owner/name.git` naming a repo in the config, a token from `gh_token`.
/// Anything else, and `store` and `erase`, get no output, so git falls
/// through and gets no token. With no config (`repos` is `None`), on a host
/// that reaches `yardd` by its URL alone, `yardd` says which repos it has.
pub fn credential(
    action: &str,
    input: &str,
    repos: Option<&BTreeMap<String, crate::config::Repo>>,
    gh_token: &dyn Fn(&str) -> Result<String, CliError>,
) -> Result<Output, CliError> {
    let nothing = Output {
        value: serde_json::Value::Null,
        text: String::new(),
        code: 0,
        raw: true,
        notes: Vec::new(),
    };
    if action != "get" {
        return Ok(nothing);
    }
    let field = |key: &str| {
        input
            .lines()
            .take_while(|line| !line.is_empty())
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    if field("protocol") != Some("https") || field("host") != Some("github.com") {
        return Ok(nothing);
    }
    let Some(path) = field("path") else {
        return Ok(nothing);
    };
    let repo = path.strip_suffix(".git").unwrap_or(path);
    let named = repo
        .split_once('/')
        .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'));
    if !named || repos.is_some_and(|repos| !repos.contains_key(repo)) {
        return Ok(nothing);
    }
    let token = gh_token(repo)?;
    Ok(Output {
        text: format!("username=x-access-token\npassword={token}\n"),
        ..nothing
    })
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
                std::io::stdin()
                    .read_to_string(&mut text)
                    .map_err(CliError::Body)?;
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
                std::io::stdin()
                    .read_to_end(&mut bytes)
                    .map_err(CliError::Body)?;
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
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(CliError::Body)?;
        let hook: Value = serde_json::from_str(input.trim()).unwrap_or(Value::Null);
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
    let file = match &mut command {
        Command::Ticket {
            command: TicketCommand::New(new),
        } => Some(&mut new.body_file),
        Command::Ticket {
            command:
                TicketCommand::Edit(EditArgs { body_file, .. })
                | TicketCommand::Capture { body_file, .. },
        } => Some(body_file),
        Command::Answer(AnswerArgs { text_file, .. })
        | Command::Post(PostArgs { text_file, .. }) => Some(text_file),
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
                *ruling = Some(read_text(&path, &mut std::io::stdin())?);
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
                std::io::stdin()
                    .read_to_string(&mut body)
                    .map_err(CliError::Body)?;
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
    let store = Store::open_configured(&config, Arc::new(SystemClock))?;
    let repo = live_repo(&cli.command, &store)?;
    let live = live_ports(&config, yard, repo.as_deref(), &TokenCache::default())?;
    let env = Env {
        store: &store,
        config: &config,
        github: &live.github,
        jobs: &live.jobs,
        git: &live.git,
    };
    // Only yardd's uid can open the database, and no token says who this is:
    // the record names the uid, whatever `--by` says.
    let mut command = cli.command.clone();
    set_by(&mut command, &direct_name(), true);
    execute(&command, &env, &mut std::io::stdin())
}

/// The repo whose base branch and check a `--direct` command reads: the
/// ticket's, for the commands that run a lane or check a document on the base
/// branch.
fn live_repo(command: &Command, store: &Store) -> Result<Option<String>, CliError> {
    Ok(match command {
        Command::Run { ticket, .. }
        | Command::Adopt { ticket, .. }
        | Command::Park {
            command: ParkCommand::Bundle { ticket, .. },
        }
        | Command::Unpark(UnparkArgs { ticket, .. }) => Some(store.ticket(*ticket)?.repo),
        _ => None,
    })
}

/// The name records written with `--direct` carry: `direct:<uid>`.
pub fn direct_name() -> String {
    format!("direct:{}", crate::service::actor::own_uid())
}

/// The live adapters for a ticket in `repo`.
pub struct LivePorts {
    pub git: LiveGit,
    pub github: LiveGitHub,
    pub jobs: LiveJobRunner,
}

/// Wire the live adapters from the config for a ticket in `repo`, with
/// `yard` as the binary the job runner starts supervisors with. GitHub calls
/// are logged through a connection of their own, and use the tokens in
/// `tokens`, which a long-lived caller passes on every call.
pub fn live_ports(
    config: &Config,
    yard: &Path,
    repo: Option<&str>,
    tokens: &TokenCache,
) -> Result<LivePorts, StoreError> {
    // The base branch and check are the ticket's repo's; with no ticket, or
    // one in a repo the config does not name, nothing runs that reads them.
    let repo = repo.and_then(|repo| config.repos.get(repo).cloned());
    let repo = repo.unwrap_or_else(|| crate::config::Repo {
        merge_check: None,
        migrations: None,
        base_branch: "main".to_string(),
        check: "false".to_string(),
        check_tests: None,
        format: None,
        check_timeout_secs: None,
        base_timeout_secs: None,
        check_env: None,
        failed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        deep_paths: Vec::new(),
        ci_start_minutes: crate::config::DEFAULT_CI_START_MINUTES,
        required_checks: Vec::new(),
        main_checks: Vec::new(),
        environment_hints: Vec::new(),
        docs: Default::default(),
        merge_full_review_lines: crate::config::DEFAULT_MERGE_FULL_REVIEW_LINES,
        merge_uncounted: Vec::new(),
        merge_always_full: Vec::new(),
        labels: Vec::new(),
        ci_labels: Vec::new(),
        only_label: None,
        team_logins: Vec::new(),
        sighting_logins: Vec::new(),
        quiet_close: None,
        milestones: Vec::new(),
        import: crate::config::Import::default(),
        export: crate::config::Export::default(),
        release_hold: None,
        red_main_holds_merges: true,
        pull_requests: Default::default(),
        second_review: None,
        lanes: None,
        builds: None,
        build_mem_gb: 0,
        build_free_gb: 0,
        receipt_days: 3,
        pipeline: None,
        ticket_template: None,
        pr_template: None,
        briefs: None,
        job_build_dir: crate::config::JobBuildDir::Slot,
        cache_max_gb: None,
    });
    let mut git = LiveGit::new(&config.clones, &config.worktrees);
    git.main = repo.base_branch.clone();
    git.credential_config = config.source.clone();
    git.credential_socket = true;
    git.yard = Some(crate::ports::git::live::cli_binary(yard));
    let github = live_github(config, &repo.base_branch, tokens)?;
    let jobs = LiveJobRunner::new(live_jobs::LiveConfig {
        builds: None,
        yard: yard.to_path_buf(),
        path: config.jobs.path.clone().into(),
        state: config.jobs.state.clone(),
        briefs: crate::briefs::Briefs::new(&config.jobs.briefs, repo.briefs.as_deref()),
        models: models(&config.models),
        base_branch: repo.base_branch.clone(),
        clones: config.clones.clone(),
        worktrees: config.worktrees.clone(),
        check_env: config.repo_check_env(&repo),
        check: repo.check.clone(),
        check_tests: repo.check_tests.clone(),
        format: repo.format.clone(),
        check_tmp: config.jobs.check_tmp.clone(),
        check_timeout: config.repo_check_timeout(&repo),
        base_timeout: config.repo_base_timeout(&repo),
        failed_test_pattern: repo.failed_test_pattern.clone(),
        cache_max_gb: repo.cache_max_gb,
        running_test_pattern: repo.running_test_pattern.clone(),
        test_report: repo.test_report.clone(),
        job_timeout: Some(config.job_timeout()),
        session_keep_days: config.jobs.session_keep_days,
        lease: None,
        harness: live_jobs::Harnesses {
            table: config.harness.clone(),
            idle_secs: config.jobs.idle_secs,
            tool_idle_secs: config.jobs.tool_idle_secs,
            refuse: Vec::new(),
            session_log: config.session_log.rules(),
        },
        credential_config: config.source.clone(),
        url: None,
        token: None,
        api_url: Some(config.job_api_url()),
        // yardd runs these jobs itself, as their own user: a one-user host.
        own_uid_sends: true,
        send_dir: None,
        // The service host's; a pass on another host in this process sets
        // that host's (`LiveJobRunner::with_test_threads`).
        test_threads: crate::config::Host::test_threads_of(config, &config.service.host),
    });
    Ok(LivePorts { git, github, jobs })
}

/// The GitHub adapter with both App keys, opening PRs against
/// `base_branch`. Calls are logged through a connection of their own to the
/// same database. Its tokens are kept in `tokens`.
pub fn live_github(
    config: &Config,
    base_branch: &str,
    tokens: &TokenCache,
) -> Result<LiveGitHub, StoreError> {
    let log = Store::open_configured(config, Arc::new(SystemClock))?;
    let app = |app: &crate::config::App| AppConfig {
        app_id: app.app_id,
        key_path: app.key_file(),
    };
    Ok(LiveGitHub::new(
        live_github::LiveConfig {
            api: config.github.api.clone(),
            base_branch: base_branch.to_string(),
            agents: TokenSource::Key(app(&config.github.agents)),
            reviewer: app(&config.github.reviewer),
        },
        Arc::new(SystemClock),
        Box::new(move |call| log.record_github_call(call)),
    )
    .with_cache(tokens.clone())
    .with_failed_test_patterns(
        config
            .repos
            .iter()
            .filter_map(|(name, repo)| {
                let patterns = repo.failed_test_pattern.as_ref()?;
                Some((name.clone(), patterns.compile().ok()?))
            })
            .collect(),
    ))
}

/// The list of each model job kind at each ticket tier.
pub(crate) fn models(
    models: &crate::config::Models,
) -> HashMap<(JobKind, Tier), Vec<live_jobs::Model>> {
    let model = |model: &crate::config::Model| live_jobs::Model {
        model: model.model.clone(),
        effort: model.effort.clone(),
        family: model.family.clone(),
        provider: model.provider(),
        harness: model.harness.clone(),
    };
    let steps = [
        (JobKind::Diagnose, &models.diagnose),
        (JobKind::Build, &models.build),
        (JobKind::Questions, &models.questions),
        (JobKind::Fix, &models.fix),
        (JobKind::Review, &models.review),
        (JobKind::Behaviour, &models.behaviour),
        (JobKind::Verify, &models.verify),
        (JobKind::Summarise, models.summarise()),
    ];
    let mut map = HashMap::new();
    for tier in Tier::ALL {
        for (kind, step) in steps {
            map.insert((kind, tier), step.get(tier).iter().map(model).collect());
        }
    }
    map
}

/// Run a command and return what it prints. `stdin` is read only for a body
/// given as `-`.
pub fn execute(command: &Command, env: &Env<'_>, stdin: &mut dyn Read) -> Result<Output, CliError> {
    match command {
        Command::Run {
            ticket,
            host,
            holder,
        } => run_pass(*ticket, host.as_deref(), holder.as_deref(), env),
        Command::Adopt { ticket, by, note } => {
            let by = named(by)?;
            let rows = conductor::adopt(env.store, env.git, env.github, *ticket, by, note)?;
            adopted(&rows)
        }
        Command::Import { command } => {
            import_command(command, env.store, env.config, env.github, stdin)
        }
        Command::Export { .. }
        | Command::Ticket {
            command: TicketCommand::Return { .. },
        } => move_out(command, env.store, env.config, env.git, env.github),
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
        github: env.github,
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
        Command::Export {
            command: ExportCommand::Github { repo, .. },
        } => crate::export::github(store, config, git, github, repo)?,
        Command::Ticket {
            command: TicketCommand::Return { ticket, why, by },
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
        Command::Ticket { command } => ticket_command(command, store, config, stdin, guard),
        Command::Commitment { command } => commitment_command(command, store, config),
        Command::Lesson { command } => lessons::lesson_command(command, store, config),
        Command::Archive { command } => archive::archive_command(command, store),
        Command::Miss {
            post,
            kind,
            why,
            by,
        } => lessons::miss(store, *post, kind, named(by)?, why),
        Command::Session { command } => lessons::session_command(command, store),
        Command::File { command } => file::file_command(command, store, config, stdin),
        Command::Journal { command } => journal::journal_command(command, store),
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
        Command::Query { select, schema } => search::query(store, select.as_deref(), *schema),
        Command::Activation {
            command: ActivationCommand::Restore,
        } => restore_command(store, config, stdin),
        Command::Activation { command } => activation_command(command, store, config, stdin),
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
        Command::Tools { .. } => Err(CliError::NeedsService("tools deploy")),
        Command::Host { .. } => Err(CliError::NeedsService("host forget")),
        Command::Review { .. } => Err(CliError::NeedsService("review trust-on")),
        Command::Config { .. } => Err(CliError::NeedsService("config reload")),
        Command::Restart { .. } => Err(CliError::NeedsService("restart")),
        Command::Lane { .. } => Err(CliError::NeedsService("lane stop")),
        Command::Claim {
            ticket,
            holder,
            lease_secs,
        } => {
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
        Command::Run { .. } => Err(CliError::NeedsService("run")),
        Command::Adopt { .. } => Err(CliError::NeedsService("adopt")),
        Command::Import { .. } => Err(CliError::NeedsService("import")),
        Command::Export { .. } => Err(CliError::NeedsService("export")),
        Command::Pause { .. } => Err(CliError::NeedsService("pause")),
        Command::Resume { .. } => Err(CliError::NeedsService("resume")),
        Command::Caps { .. } => Err(CliError::NeedsService("caps")),
        Command::Set(_) | Command::Settings => {
            settings_command(command, store, config, crate::store::ADMIN)
        }
        Command::Status {
            role: Some(role),
            doing,
            waiting,
        } => {
            let status = store.set_role_status(
                &config.role_names(),
                role,
                doing.as_deref().unwrap_or_default(),
                waiting,
            )?;
            let text = format!("{}: {}", status.name, status.doing);
            Output::new(status, text)
        }
        Command::Status { .. } => Err(CliError::NeedsService("status")),
        Command::Token { .. } => Err(CliError::NeedsService("token")),
        Command::Owner { .. } => Err(CliError::NeedsService("owner")),
        Command::Push { .. } => Err(CliError::NeedsService("push")),
        Command::GhToken { .. } => Err(CliError::NeedsService("gh-token")),
        Command::Credential { .. } => Err(CliError::Usage(
            "credential is git's helper and runs in the client".to_string(),
        )),
        Command::Pipeline { command } => pipeline_command(command, Some(store), Some(config)),
        Command::Waits { days } => waits(store, *days),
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
        Command::Post(PostArgs { .. }) => post_command(command, store, config, stdin),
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
        Command::Close { id, by, text, seen } => {
            let post = match store.close_topic_seen(*id, by, text.as_deref(), *seen) {
                Err(StoreError::Stale {
                    seen,
                    newest,
                    newer,
                }) => return stale_output(store, seen, newest, &newer),
                closed => closed?,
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
                    stream,
                    keeper,
                    by,
                },
        } => {
            // The socket skips clap's `requires`, so check the pair here.
            if *stream != keeper.is_some() {
                return Err(CliError::Usage(format!(
                    "stream is {stream} but keeper is {}: a stream needs a keeper, and a keeper a stream",
                    if keeper.is_some() { "set" } else { "unset" }
                )));
            }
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
            command: RoleCommand::Add { .. },
        } => Err(CliError::NeedsService("role add")),
        Command::Role {
            command: RoleCommand::Remove { .. },
        } => Err(CliError::NeedsService("role remove")),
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
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        work.slug,
                        match work.kind {
                            WorkKind::Work => "work",
                            WorkKind::Stream => "stream",
                        },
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
            command: TopicCommand::Reopen { topic, why, by },
        } => {
            let event = store.reopen_topic(*topic, named(by)?, Some(why))?;
            let text = event.body.clone();
            Output::new(event, text)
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
        Command::Wait {
            for_name,
            after,
            timeout,
        } => wait_output(
            store,
            &Pace::real(),
            for_name,
            *after,
            *timeout,
            &mut || false,
        ),
        Command::Note {
            ticket,
            text,
            replaces,
            by,
        } => {
            let post = store.note(*ticket, named(by)?, text, *replaces)?;
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Park {
            command:
                ParkCommand::Move {
                    ticket,
                    to,
                    why,
                    by,
                },
        } => {
            let row = store.move_park(*ticket, to, named(by)?, why, guard)?;
            let text = event_line(&row);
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
        Command::Unpark(UnparkArgs { .. }) => unpark_command(command, store, stdin, guard, on_base),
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
        Command::Events { ticket } => {
            let events = store.events(*ticket)?;
            let text = events.iter().map(event_line).collect::<Vec<_>>().join("\n");
            Output::new(events, text)
        }
        Command::Approve { ticket, head, by } => approve(store, config, *ticket, head, named(by)?),
        Command::Ack { ticket, by } => {
            let by = named(by)?.to_string();
            let event = Event::RoundsAcknowledged { by };
            let (name, payload) = event.to_row()?;
            let row = store.append_event(*ticket, &name, &payload)?;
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
        } => {
            let rows = store.milestone_list(repo.as_deref())?;
            Output::new(&rows, milestone_lines(&rows))
        }
        Command::Decision {
            command: DecisionCommand::End { id, why, by },
        } => {
            let by = named(by)?;
            let done = store.end_decision(id, by, why)?;
            let text = format!("{} ended", done.decision);
            Output::new(done, text)
        }
        Command::Answer(AnswerArgs { .. }) => answer_command(command, store, config, stdin),
        Command::Settle { .. } => settle_command(command, store),
    }
}

/// What a function split out of [`execute_store_on`]'s match returns when
/// handed a command it does not run: a bug in the dispatch, not the caller.
pub(crate) fn not_this_command(command: &Command) -> CliError {
    CliError::Service(format!("internal: no handler for {command:?}"))
}
// EXTRACT-HERE

fn post_command(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let Command::Post(PostArgs {
        from,
        to,
        kind,
        ticket,
        reply_to,
        text,
        text_file,
        reach,
        repo,
        doc,
        doc_ticket,
        replaces,
        major,
        tags,
        cc,
        work,
        key,
        headline,
        quiet,
        seen,
        files,
        file_ids,
        quote,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    // A quote is a post of the reply's own thread; a new root has
    // none (D-289-1, 2).
    if quote.is_some() && reply_to.is_none() {
        return Err(CliError::Usage(
            "--quote needs --reply-to: a post quotes only one of its own thread, \
             and a new thread has none"
                .into(),
        ));
    }
    if files.len() + file_ids.len() > crate::store::FILES_PER_POST {
        return Err(CliError::Usage(format!(
            "a post takes at most {} files",
            crate::store::FILES_PER_POST
        )));
    }
    let body = match (text, text_file.as_deref()) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => read_text(path, stdin)?,
        (None, None) => return Err(CliError::Usage("give --text or --text-file".into())),
    };
    if *kind == PostKind::Question {
        QuestionBody::parse_new(&body).map_err(|error| {
            CliError::Usage(format!(
                "a question's body is a JSON object with topic, keep_list, title, \
                     context, options (key, label, recommended, and body, the option's \
                     prose as paragraphs) and recommendation: {error}"
            ))
        })?;
    }
    let asked = (reach.is_some()
        || *major
        || repo.is_some()
        || doc.is_some()
        || doc_ticket.is_some()
        || replaces.is_some())
    .then(|| NewReach {
        reach: *reach,
        repo: repo.clone(),
        doc: doc.clone(),
        doc_ticket: *doc_ticket,
        replaces: *replaces,
        major: *major,
        repos: config.repos.keys().cloned().collect(),
    });
    let new = NewPost {
        sender: from.clone(),
        addressee: to.clone(),
        kind: *kind,
        ticket: *ticket,
        reply_to: *reply_to,
        body,
    };
    // `--direct` stores the files here; through yardd the client
    // uploaded them first and sends their ids.
    let mut ids = file_ids.clone();
    for path in files {
        let bytes = std::fs::read(path)
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let row = store
            .add_file(
                &name,
                &bytes,
                from,
                &crate::settings::file_limits(config, store),
            )
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))?;
        ids.push(row.id);
    }
    // The quote is checked in the post's transaction: a refused one
    // leaves no post behind.
    let written = store.joined(|| {
        let post = store.write_post_seen(
            &new,
            tags,
            cc,
            headline.as_deref(),
            (work.as_deref(), key.as_deref()),
            asked.as_ref(),
            *quiet,
            *seen,
            &[],
        )?;
        store.attach_files(post.id, &ids, from)?;
        if let Some(quoted) = quote {
            store.quote_post(&post, *quoted)?;
        }
        Ok::<_, StoreError>(post)
    });
    // A refused `--seen` stores nothing: not even the post's files (t-606).
    if let Err(StoreError::Stale { .. } | StoreError::BadSeen(_)) = written {
        store.discard_uploads(&ids, from)?;
    }
    let post = match written {
        Err(StoreError::Stale {
            seen,
            newest,
            newer,
        }) => return stale_output(store, seen, newest, &newer),
        written => written?,
    };
    let mut notes: Vec<String> = store
        .post_activations(&post)
        .into_iter()
        .filter_map(|activation| match activation {
            crate::store::PostActivation::Unbudgeted(role) => Some(format!(
                "{role} was not started: it has activations on and no \
                 max_tokens_per_day in [roles.{role}]; it reads this post when \
                 something else starts it"
            )),
            crate::store::PostActivation::Starts(_) => None,
        })
        .collect();
    notes.extend(plain_text_layout(&post.body));
    // A reply that asks the owner something tags the owner
    // (console-api.md): a question mark is not always a question, so
    // this only says so.
    if post.kind == PostKind::Reply
        && !post.quiet
        && post.body.contains('?')
        && !post.tags.iter().any(|tag| tag == OWNER)
        && config.role_names().contains(&post.sender.as_str())
        && let Some(root) = post.topic
        && store.members(root)?.iter().any(|name| name == OWNER)
    {
        notes.push(
            "this reply holds a question mark and does not tag the owner, so the \
             owner will not be shown as owing an answer; if it asks the owner \
             anything, post it with --tag owner"
                .to_string(),
        );
    }
    let text = post.id.to_string();
    Ok(Output {
        notes,
        ..Output::new(post, text)?
    })
}

fn read_command(command: &Command, store: &Store) -> Result<Output, CliError> {
    let Command::Read(ReadArgs {
        for_name,
        after,
        kind,
        open_questions,
        open_topics,
        work,
        decisions,
        ticket,
        repo,
        by,
        since,
        id,
        topic,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    match (id, topic, for_name) {
        (None, None, name) if let Some(slug) = work => {
            let mut topics = store.open_topics_in(slug)?;
            let name = name.as_deref().unwrap_or_default();
            topics.sort_by_key(|topic| !topic.owed_by(name));
            let text = topics
                .iter()
                .map(|topic| open_topic_line(topic, name))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(topics, text)
        }
        (Some(id), _, _) => {
            let post = store.post(*id)?;
            store.pick_up_as_caller(&[post.id])?;
            let text = post.body.clone();
            let id = post.id;
            file::with_files(store, Output::raw(post, text)?, &[id])
        }
        (None, Some(_), _) if by.is_some() => Err(CliError::Usage(BY_USAGE.into())),
        (None, None, None) if let Some(role) = by => {
            // The socket skips clap's `requires` and conflicts.
            if ticket.is_some() || repo.is_some() {
                return Err(CliError::Usage(BY_USAGE.into()));
            }
            let from = since.map_or(Timestamp(0), |since| since.from(store.now()));
            if !*decisions {
                // What a headline's left-out line names (roles.md,
                // section 10).
                let writes = store.role_writes_since(role, from)?;
                let now = store.now();
                let text = writes
                    .iter()
                    .map(|write| crate::brief::write_line(write, now))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Output::new(writes, text);
            }
            // The read and the move of `seen_at` stand or fall together.
            store.atomically(|| {
                let listed = store.decisions_by(role, from)?;
                let new = new_decisions(store)?;
                let text = new
                    .iter()
                    .cloned()
                    .chain(
                        listed
                            .iter()
                            .map(|decision| crate::brief::role_decision_line(role, decision)),
                    )
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut value = serde_json::to_value(&listed)?;
                if let Value::Array(items) = &mut value {
                    items.splice(..0, new.into_iter().map(Value::String));
                }
                Output::new(value, text)
            })
        }
        (None, topic, None)
            if *decisions && (ticket.is_some() || repo.is_some() || topic.is_some()) =>
        {
            // What is asked is read first and the new decisions after, in
            // one transaction: a read that fails moves nothing.
            store.atomically(|| {
                let mut lines = Vec::new();
                if let Some(ticket) = ticket {
                    lines.extend(crate::brief::ticket_decision_lines(store, *ticket)?);
                }
                if let Some(repo) = repo {
                    lines.extend(crate::brief::repo_decision_lines(store, repo)?);
                }
                if let Some(topic) = topic {
                    lines.extend(crate::brief::topic_decision_lines(store, *topic)?);
                }
                lines.splice(..0, new_decisions(store)?);
                let text = lines.join("\n");
                Output::new(lines, text)
            })
        }
        (None, Some(id), _) => {
            let topic = store.topic(*id)?;
            let ids: Vec<i64> = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .map(|post| post.id)
                .collect();
            store.pick_up_as_caller(&ids)?;
            let newest = ids.iter().copied().max().unwrap_or(topic.root.id);
            let text = format!("{}\nseen: {newest}", topic_lines(&topic));
            let mut value = serde_json::to_value(&topic)?;
            value["seen"] = json!(newest);
            file::with_files(store, Output::new(value, text)?, &ids)
        }
        (None, None, Some(name)) if *decisions => store.atomically(|| {
            let answers = store.owner_answers(name)?;
            let session = store.session_answers(name)?;
            let new = new_decisions(store)?;
            let lines = new.iter().cloned().chain(answers.iter().map(|answer| {
                let signed = answer.how();
                let passkey = answer.passkey.as_deref().unwrap_or("-");
                let holds = if answer.holds { "holds" } else { "replaced" };
                format!("{}\t{signed}\t{passkey}\t{holds}", post_line(&answer.post))
            }));
            let text = lines
                .chain(session.iter().map(session_answer_line))
                .collect::<Vec<_>>()
                .join("\n");
            let mut value = serde_json::to_value(&answers)?;
            if let Value::Array(items) = &mut value {
                items.splice(..0, new.into_iter().map(Value::String));
                items.extend(session.iter().map(|answer| json!(answer)));
            }
            Output::new(value, text)
        }),
        (None, None, Some(name)) if *open_topics => {
            let mut topics = store.open_topics(name)?;
            // The ones the name owes in first.
            topics.sort_by_key(|topic| !topic.owed_by(name));
            let text = topics
                .iter()
                .map(|topic| open_topic_line(topic, name))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(topics, text)
        }
        (None, None, Some(name)) => {
            let posts = store.read_posts(&PostFilter {
                addressee: name,
                after: after.unwrap_or(0),
                kind: *kind,
                open_questions: *open_questions,
            })?;
            let ids: Vec<i64> = posts.iter().map(|post| post.id).collect();
            store.pick_up_for(name, &ids)?;
            file::with_files(store, Output::new(posts.clone(), post_lines(&posts))?, &ids)
        }
        (None, None, None) => Err(CliError::Usage("read needs --for, --id or --topic".into())),
    }
}

fn unpark_command(
    command: &Command,
    store: &Store,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
    on_base: OnBase<'_>,
) -> Result<Output, CliError> {
    let Command::Unpark(UnparkArgs {
        ticket,
        by,
        ruling,
        ruling_file,
        doc,
        body,
        not_a_gap,
        ci_job,
        waive_proof,
        recheck,
        ..
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    check_unpark_flags(command)?;
    if let Some(doc) = doc {
        doc_path(doc)?;
    }
    both_stdin(ruling_file.as_deref(), body.as_deref())?;
    if *not_a_gap && ruling.is_none() && ruling_file.is_none() {
        return Err(CliError::Usage("--not-a-gap needs --ruling".to_string()));
    }
    let ruling = match (ruling, ruling_file.as_deref()) {
        (Some(ruling), _) => ruling.clone(),
        (None, Some(path)) => read_text(path, stdin)?,
        (None, None) if doc.is_some() => {
            return Err(CliError::Usage("--doc needs --ruling".to_string()));
        }
        (None, None) => {
            let row = store.unpark_rechecking(*ticket, by, *recheck, guard)?;
            let text = event_line(&row);
            return Output::new(row, text);
        }
    };
    // The limit is on the text as given, whitespace included.
    if ruling.chars().count() > NOTE_MAX {
        return Err(CliError::Service(format!(
            "the ruling is over {NOTE_MAX} characters"
        )));
    }
    let ruling = ruling.trim();
    if ruling.is_empty() {
        return Err(CliError::Service("the ruling is blank".to_string()));
    }
    let body = match body {
        Some(path) => {
            let body = read_text(path, stdin)?;
            if body.trim().is_empty() {
                return Err(CliError::Service("the new body is blank".to_string()));
            }
            Some(body)
        }
        None => None,
    };
    // The document must have settled the question before the
    // ticket's change: a file on the base branch, not the lane's.
    if *not_a_gap {
        let doc = doc.as_deref().unwrap_or_default();
        let repo = store.ticket(*ticket)?.repo;
        if !on_base(&repo, doc)? {
            return Err(CliError::Service(format!(
                "--not-a-gap: {doc} is not a file on {repo}'s base branch, \
                 so it did not settle the question before this change"
            )));
        }
    }
    // After a brake or a CI failure, one fix round runs with the
    // ruling; on a `spec_gap` park it answers the open gaps.
    let ruled = crate::store::Ruled {
        kind: crate::store::DecisionKind::Role,
        ruling,
        doc: doc.as_deref(),
        body: body.as_deref(),
        not_a_gap: *not_a_gap,
        proof: match (ci_job, waive_proof) {
            (Some(job), _) => Some(crate::store::Proof::CiJob(job)),
            (None, true) => Some(crate::store::Proof::Waived),
            (None, false) => None,
        },
    };
    let decision = store.unpark_with_ruling_rechecking(*ticket, by, ruled, *recheck, guard)?;
    let text = format!("{} recorded; {ticket} may run again", decision.name());
    Output::new(decision, text)
}

fn decision_record(command: &Command, store: &Store, config: &Config) -> Result<Output, CliError> {
    let Command::Decision {
        command:
            DecisionCommand::Record {
                owner_said,
                said_at,
                asked,
                covers,
                life,
                ends_when,
                keep_list,
                for_roles,
                title,
                ticket,
                topic,
                by,
            },
    } = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    let said_at = owner_said_at(store, config, by, said_at)?;
    let (life, until) = parse_life(life).map_err(CliError::Usage)?;
    if ends_when.is_some() && life != crate::store::Life::Standing {
        return Err(CliError::Usage(
            "--ends-when goes with --life standing only".into(),
        ));
    }
    for (flag, text) in [("--asked", asked), ("--covers", covers)] {
        if text.trim().is_empty() {
            return Err(CliError::Usage(format!("{flag} is blank")));
        }
    }
    let roles = config.role_names();
    if let Some(role) = for_roles
        .iter()
        .find(|role| !roles.contains(&role.as_str()))
    {
        return Err(CliError::Usage(format!(
            "--for {role}: not a role; the roles are {}",
            roles.join(", ")
        )));
    }
    let keep_list = keep_list
        .as_deref()
        .map(crate::store::KeepItem::parse)
        .transpose()
        .map_err(CliError::Usage)?;
    let mut named_roles: Vec<String> = Vec::new();
    for role in for_roles {
        if !named_roles.contains(role) {
            named_roles.push(role.clone());
        }
    }
    let decision = store.record_owner_said_with(
        &OwnerSaid {
            ticket: *ticket,
            topic: *topic,
            text: owner_said,
            recorded_by: by,
            said_at,
        },
        &crate::store::Terms {
            asked: Some(asked),
            covers: Some(covers),
            life,
            until,
            ends_when: ends_when.as_deref(),
            keep_list,
            for_roles: named_roles,
            title: title.as_deref(),
        },
    )?;
    let answer = store.session_answer(decision)?;
    let text = format!(
        "{} recorded as the owner's answer: {}, {}",
        answer.decision.name(),
        answer.record.life_line(),
        answer.state.word()
    );
    Output::new(answer, text)
}

fn answer_command(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let Command::Answer(AnswerArgs {
        ticket,
        by,
        text,
        text_file,
        owner_said,
        said_at,
        then,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    let said = match owner_said {
        Some(words) => Some((words, owner_said_at(store, config, by, said_at)?)),
        None => None,
    };
    let answer = match (text, text_file.as_deref(), &said) {
        (Some(text), _, _) => text.clone(),
        (None, Some(path), _) => read_text(path, stdin)?,
        (None, None, Some((words, _))) => (*words).clone(),
        (None, None, None) => String::new(),
    };
    if answer.trim().is_empty() {
        return Err(CliError::Service("the answer is blank".to_string()));
    }
    // Only a ticket whose last record is the question pass's park,
    // or a job's `question` park, takes an answer: the park and
    // `questions.done` go in together, so an answer cannot land
    // between them and be parked over.
    let last_park = |rows: &[EventRow]| match crate::store::last_record(rows).map(Event::from_row) {
        Some(Ok(Event::Parked(report)))
            if matches!(report.reason, ParkReason::Questions | ParkReason::Question) =>
        {
            Ok(report.reason)
        }
        _ => Err(format!(
            "{ticket} has no unanswered questions: its last record is not a questions \
             or question park"
        )),
    };
    let reason = last_park(&store.events(*ticket)?).map_err(CliError::Service)?;
    // A default answer runs the node that asked again: it is
    // recorded as that node, so a head an earlier send-back left
    // standing cannot read the node as done.
    let mut then = then.clone();
    if let (None, ParkReason::Question) = (&then, reason) {
        let asked = store
            .newest_question(*ticket)?
            .map_or_else(String::new, |asked| asked.node);
        let pipeline = crate::conductor::Pipeline::default_pipeline();
        if !asked.is_empty() && pipeline.refuse_then(&asked, &asked).is_none() {
            then = Some(asked);
        }
    }
    if let Some(then) = &then {
        if reason != ParkReason::Question {
            return Err(CliError::Service(format!(
                "`--then {then}`: only a job's `question` park sends the ticket to \
                 another node"
            )));
        }
        let asked = store
            .newest_question(*ticket)?
            .map_or_else(String::new, |asked| asked.node);
        let pipeline = crate::conductor::Pipeline::default_pipeline();
        if let Some(refused) = pipeline.refuse_then(then, &asked) {
            return Err(CliError::Service(refused));
        }
    }
    let answered = match reason {
        ParkReason::Question => Event::QuestionAnswered {
            by: by.to_string(),
            then,
        },
        _ => Event::QuestionsAnswered { by: by.to_string() },
    }
    .to_row()?;
    let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
    // Checked again in the write's transaction: the park read above
    // may have been released since.
    let before = |rows: &[EventRow]| match last_park(rows) {
        Ok(now) if now == reason => Ok(Vec::new()),
        Ok(_) => Err(format!(
            "{ticket}'s park changed while the answer was written"
        )),
        Err(error) => Err(error),
    };
    let events = |_: &crate::store::Decision| vec![answered, unparked];
    let decision = match said {
        Some((_, said_at)) => store.record_owner_answer(
            &OwnerSaid {
                ticket: Some(*ticket),
                topic: None,
                text: &answer,
                recorded_by: by,
                said_at,
            },
            before,
            events,
        )?,
        None => store.record_answer(
            *ticket,
            crate::store::DecisionKind::Role,
            by,
            answer.trim(),
            before,
            events,
        )?,
    };
    let text = format!("{} recorded; {ticket} may run again", decision.name());
    Output::new(decision, text)
}

fn settle_command(command: &Command, store: &Store) -> Result<Output, CliError> {
    let Command::Settle {
        ticket,
        by,
        findings,
        text,
    } = command
    else {
        return Err(not_this_command(command));
    };
    if text.trim().is_empty() {
        return Err(CliError::Service("the ruling is blank".to_string()));
    }
    let findings: Vec<FindingId> = findings.iter().copied().map(FindingId).collect();
    let by = named(by)?;
    let event = Event::FindingsSettled {
        findings: findings.clone(),
        by: by.to_string(),
        cause: Some(crate::store::Cause::Disputed),
    };
    let settled = event.to_row()?;
    let settle = event;
    // A settle that leaves no open finding lifts a `round_limit` or
    // `surveyor` park, and one that leaves no stuck finding a
    // `finding_stuck` park (D-129-1): `unparked` by `by` follows the
    // settle, so the dispatcher runs the ticket again from where its
    // events put it. Any other stop stays the last record. `held`
    // says what still holds a stop the settle does not lift.
    let mut held: Option<String> = None;
    let mut lifted = false;
    let stop = |rows: &[EventRow], left: bool| {
        // The latest stop with no release after it, as the dispatcher
        // reads it: a `tier.set` or an ack after the park leaves it
        // parked.
        let Some(last) = crate::dispatcher::stopped(rows).and_then(|_| {
            rows.iter()
                .rev()
                .find(|row| crate::dispatcher::STOPS.contains(&row.name.as_str()))
        }) else {
            return Ok(None);
        };
        let event = Event::from_row(last).map_err(|error| format!("{ticket}'s record: {error}"))?;
        let kept = Some((last.name.clone(), last.payload.clone()));
        let Event::Parked(report) = event else {
            held = Some(format!("{ticket} stays stopped by {}", last.name));
            return Ok(kept);
        };
        let reason = last.payload["reason"].as_str().unwrap_or("?").to_string();
        let still = match report.reason {
            ParkReason::RoundLimit | ParkReason::Surveyor => {
                left.then_some("an open finding is left")
            }
            ParkReason::FindingStuck | ParkReason::SpecGap => {
                let mut events: Vec<Event> = rows
                    .iter()
                    .map(|row| {
                        Event::from_row(row).unwrap_or_else(|_| Event::Other {
                            name: row.name.clone(),
                            payload: row.payload.clone(),
                        })
                    })
                    .collect();
                events.push(settle.clone());
                let facts = conductor::Facts::fold(&events);
                if report.reason == ParkReason::SpecGap {
                    (!facts.spec_gaps().is_empty()).then_some("a spec gap is left")
                } else {
                    (!facts.stuck().is_empty()).then_some("a stuck finding is left")
                }
            }
            _ => Some("a settle does not release this park"),
        };
        match still {
            Some(why) => {
                held = Some(format!("{ticket} stays parked {reason}: {why}"));
                Ok(kept)
            }
            None => {
                lifted = true;
                let unparked = json!({ "by": by });
                Ok(Some((crate::dispatcher::UNPARKED.to_string(), unparked)))
            }
        }
    };
    let decision =
        store.settle_findings_with_ruling(*ticket, &findings, stop, text.trim(), by, &settled)?;
    let mut text = format!("{} recorded; findings settled on {ticket}", decision.name());
    if lifted {
        text.push_str(&format!("; {ticket} may run again"));
    } else if let Some(held) = held {
        text.push_str(&format!("; {held}"));
    }
    Output::new(decision, text)
}

/// For an activation's `yard read --decisions`, in any form: the `repo`
/// decisions recorded in any repo since it last read decisions, marked new,
/// with its `seen_at` moved to now (roles.md section 5). Empty for any
/// other caller.
fn new_decisions(store: &Store) -> Result<Vec<String>, CliError> {
    Ok(crate::brief::new_repo_decision_lines(
        &store.read_new_decisions()?,
    ))
}

/// The body of a capture ticket: the taker's `body`, then the parent's id,
/// `Refs #<issue>` and what its diagnoses ruled out (move.md, section 4a).
fn capture_body(body: &str, parent: &Ticket, ruled_out: &[String]) -> String {
    let mut text = format!(
        "{}\n\nCaptures evidence for {}.",
        body.trim_end(),
        parent.id
    );
    if let Some(issue) = parent.github_issue {
        text.push_str(&format!("\n\nRefs #{issue}"));
    }
    text.push_str("\n\nRuled out by its diagnoses:");
    if ruled_out.is_empty() {
        text.push_str(" nothing recorded.");
    }
    for cause in ruled_out {
        text.push_str(&format!("\n- {cause}"));
    }
    text
}

/// `Ok` when `ticket`'s open park, in its record `rows`, is
/// `cause_not_found`.
fn cause_not_found_parked(ticket: TicketId, rows: &[EventRow]) -> Result<(), String> {
    match crate::store::open_stop(rows).map(|at| Event::from_row(&rows[at])) {
        Some(Ok(Event::Parked(report))) if report.reason == ParkReason::CauseNotFound => Ok(()),
        _ => Err(format!(
            "{ticket} is not parked `cause_not_found`: a capture rules on a diagnosis that \
             found no cause"
        )),
    }
}

/// Why `yard diagnose again` may not run on `ticket`, whose record is
/// `rows`: its last record is not a `cause_not_found` park, the record holds a
/// `diagnose.again` already, or the `diagnose` step's `deep` list is the list
/// the first diagnosis used, so a second run would take the same models
/// (review-rounds.md, section 2b; D-155-1).
fn diagnose_again_refusal(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    rows: &[EventRow],
) -> Result<(), String> {
    let events = rows
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("{ticket}'s record: {error}"))?;
    // The latest stop nothing released: a tier change after it leaves it open.
    if cause_not_found_parked(ticket, rows).is_err() {
        return Err(format!(
            "{ticket} is not parked `cause_not_found`: only a diagnosis that found no cause runs again"
        ));
    }
    if events
        .iter()
        .any(|event| matches!(event, Event::DiagnoseAgain { .. }))
    {
        return Err(format!(
            "{ticket}'s diagnosis already ran again once: rule with `yard unpark {ticket} \
             --ruling <cause>`, or close it with `yard ticket close {ticket} --reason <why>`"
        ));
    }
    let first = events.iter().find_map(|event| match event {
        Event::Diagnosed { job, .. } => Some(*job),
        _ => None,
    });
    let diagnose = &config.models.diagnose;
    // The list the first job walked, as its pick recorded it: the configured
    // lists may have changed since. Effort is left out, since a bigger model
    // is what a second run is for, not a higher effort on the same one.
    let walked: Option<Vec<(String, String)>> = first.and_then(|job| {
        events.iter().rev().find_map(|event| match event {
            Event::JobModelPicked { job: id, list, .. } if *id == job && !list.is_empty() => Some(
                list.iter()
                    .map(|entry| (entry.model.clone(), entry.provider.clone()))
                    .collect(),
            ),
            _ => None,
        })
    });
    let walked = match walked {
        Some(list) => list,
        None => {
            // A job recorded before its list was kept used the list of the
            // tier it recorded, as configured now; before its tier was kept,
            // the ticket's tier.
            let recorded = match first {
                Some(job) => store
                    .jobs(ticket)
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .find(|row| row.id == job)
                    .and_then(|row| row.tier),
                None => None,
            };
            let used = match recorded {
                Some(tier) => tier,
                None => {
                    let set = store
                        .ticket(ticket)
                        .map_err(|error| error.to_string())?
                        .tier;
                    conductor::Facts::fold(&events).tier(set)
                }
            };
            models_of(diagnose.get(used))
        }
    };
    let same = models_of(diagnose.get(Tier::Deep)) == walked;
    if same {
        return Err(format!(
            "no deep diagnose list is configured: the `deep` list of `[models.diagnose]` is the \
             one {ticket}'s diagnosis used. Configure `[models.diagnose]` by tier, or use one of \
             the park's other two moves: `yard unpark {ticket} --ruling <cause>` or `yard ticket \
             close {ticket} --reason <why>`"
        ));
    }
    Ok(())
}

/// The `(model, provider)` of each entry of a model list, effort left out.
fn models_of(list: &[crate::config::Model]) -> Vec<(String, String)> {
    list.iter()
        .map(|entry| (entry.model.clone(), entry.provider()))
        .collect()
}

/// When the owner said an answer `by` records with `--owner-said`: the
/// `--said-at` given, or now. Refused unless `by` is a configured role: a
/// lane, a worker, admin and `--direct` record no owner answer
/// (`docs/design/identities.md`, section 4a). A time more than a minute
/// ahead of yardd's clock is refused.
/// `--life`: `once`, `standing`, or `until:<time>` with the time as
/// `--said-at` takes it.
fn parse_life(text: &str) -> Result<(crate::store::Life, Option<Timestamp>), String> {
    use crate::store::Life;
    match text {
        "once" => Ok((Life::Once, None)),
        "standing" => Ok((Life::Standing, None)),
        _ => match text.strip_prefix("until:") {
            Some(time) => crate::store::parse_said_at(time)
                .map(|at| (Life::Until, Some(at)))
                .map_err(|error| error.replace("--said-at", "--life until:")),
            None => Err(format!(
                "--life {text:?}: write once, until:<time> or standing"
            )),
        },
    }
}

fn owner_said_at(
    store: &Store,
    config: &Config,
    by: &str,
    said_at: &Option<String>,
) -> Result<Timestamp, CliError> {
    if !config.role_names().contains(&by) {
        return Err(CliError::Service(format!(
            "{by} may not record an owner answer: only a role records what the owner said in \
             its own session"
        )));
    }
    let now = store.now();
    let at = match said_at {
        Some(text) => crate::store::parse_said_at(text).map_err(CliError::Usage)?,
        None => now,
    };
    if at.0 > now.0 + crate::store::SAID_AT_SLACK_MS {
        return Err(CliError::Usage(format!(
            "--said-at {} is in the future: the owner has not said it yet",
            said_at.as_deref().unwrap_or_default()
        )));
    }
    Ok(at)
}

/// `yard unpark --override --decision <D> [--ran]`: see
/// [`Store::unpark_override`]. `pushed` is the paths the commits a `--ran`
/// push would push change, or why they could not be read; `read_park` is the
/// `seq` of the park they were read for.
pub fn unpark_override(
    store: &Store,
    config: &Config,
    (ticket, by): (TicketId, &str),
    (decision, ran_as, read_park): (&Option<String>, Option<&str>, Option<i64>),
    ran: bool,
    pushed: &Result<Vec<String>, String>,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let decision = decision
        .as_deref()
        .ok_or_else(|| CliError::Usage("give --decision".to_string()))?;
    let roles = config.role_names();
    let request = crate::store::OverrideRequest {
        by,
        decision,
        ran,
        ran_as,
        read_park,
        roles: &roles,
    };
    let row = store.unpark_override(ticket, &request, pushed, guard)?;
    let text = match ran {
        true => format!("{by} ran the refused command under {decision}; {ticket} may go on"),
        false => format!(
            "{ticket} may run again: its next job runs the refused command once, under {decision}"
        ),
    };
    Output::new(row, text)
}

/// A `yard unpark --doc` path: relative, non-empty, and with no `..`. Only
/// `--not-a-gap` asks that it be on the base branch (review-rounds.md, 1f).
fn doc_path(doc: &str) -> Result<(), CliError> {
    let path = Path::new(doc);
    let parent = path
        .components()
        .any(|part| part == std::path::Component::ParentDir);
    if doc.trim().is_empty() || path.has_root() || path.is_absolute() || parent {
        return Err(CliError::Usage(format!(
            "--doc {doc:?} is not a path inside the repo: give a relative path with no `..`"
        )));
    }
    Ok(())
}

/// The longest ruling `yard unpark --ruling` takes, in characters.
pub(crate) const NOTE_MAX: usize = 2_000;

/// What `yard adopt` prints: the rows it appended.
pub(crate) fn adopted(rows: &[EventRow]) -> Result<Output, CliError> {
    let text = rows.iter().map(event_line).collect::<Vec<_>>().join("\n");
    Output::new(rows, text)
}

/// The name a record carries as `by`. yardd and `--direct` set it with
/// [`set_by`] before a command runs, so none here is a caller that did not.
pub(crate) fn named(by: &Option<String>) -> Result<&str, CliError> {
    by.as_deref()
        .ok_or_else(|| CliError::Usage("give --by".to_string()))
}

/// `yard approve`: record `second_review.approved` by `by` for `head`, when
/// `by` is the ticket's repo's `second_review.role` and `head` the ticket's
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
    if by != second.role {
        return Err(CliError::Service(format!(
            "{by} is not {repo}'s second_review role: only {} approves",
            second.role
        )));
    }
    let head = crate::types::CommitSha(head.trim().to_string());
    let check = |rows: &[EventRow]| {
        let events: Vec<Event> = rows
            .iter()
            .filter_map(|row| Event::from_row(row).ok())
            .collect();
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
    let text = rows.iter().map(event_line).collect::<Vec<_>>().join("\n");
    Output::new(rows, text)
}

/// The `by` of a command whose record carries one: `ack`, `unpark`,
/// `adopt`, `answer`, `settle`, `ticket close`, `ticket tier`, `ticket edit`,
/// `ticket priority`, `miss` and `session record`.
pub fn by_of(command: &mut Command) -> Option<&mut Option<String>> {
    match command {
        Command::Miss { by, .. }
        | Command::Milestone {
            command: MilestoneCommand::Rank { by, .. },
        }
        | Command::Session {
            command: SessionCommand::Record { by, .. } | SessionCommand::Reset { by, .. },
        }
        | Command::Ack { by, .. }
        | Command::Approve { by, .. }
        | Command::Pause { by, .. }
        | Command::Unpark(UnparkArgs { by, .. })
        | Command::Adopt { by, .. }
        | Command::Import {
            command: ImportCommand::Github { by, .. },
        }
        | Command::Export {
            command: ExportCommand::Github { by, .. },
        }
        | Command::Answer(AnswerArgs { by, .. })
        | Command::Settle { by, .. }
        | Command::Decision {
            command:
                DecisionCommand::Record { by, .. }
                | DecisionCommand::Use { by, .. }
                | DecisionCommand::End { by, .. },
        }
        | Command::Job {
            command: JobCommand::Stop { by, .. } | JobCommand::Retool { by, .. },
        }
        | Command::Tools {
            command: ToolsCommand::Deploy { by, .. },
        }
        | Command::Host {
            command: HostCommand::Forget { by, .. },
        }
        | Command::Alert {
            command: AlertCommand::Hand { by, .. },
        }
        | Command::Lane {
            command: LaneCommand::Stop { by, .. },
        }
        | Command::Ticket {
            command:
                TicketCommand::Close { by, .. }
                | TicketCommand::Return { by, .. }
                | TicketCommand::Tier { by, .. }
                | TicketCommand::Edit(EditArgs { by, .. })
                | TicketCommand::Capture { by, .. }
                | TicketCommand::Place { by, .. }
                | TicketCommand::Priority { by, .. }
                | TicketCommand::FixesMain { by, .. }
                | TicketCommand::Hold(HoldArgs { by, .. })
                | TicketCommand::Mark(MarkArgs { by, .. }),
        }
        | Command::Park {
            command: ParkCommand::Move { by, .. },
        }
        | Command::Diagnose {
            command: DiagnoseCommand::Again { by, .. },
        }
        | Command::Note { by, .. }
        | Command::Work {
            command:
                WorkCommand::Open { by, .. }
                | WorkCommand::Hide { by, .. }
                | WorkCommand::Show { by, .. },
        }
        | Command::Topic {
            command:
                TopicCommand::Place { by, .. }
                | TopicCommand::Rename { by, .. }
                | TopicCommand::Attach { by, .. }
                | TopicCommand::Reopen { by, .. }
                | TopicCommand::Detach { by, .. },
        }
        | Command::Activation {
            command: ActivationCommand::Start { by, .. },
        }
        | Command::Role {
            command: RoleCommand::Mark { by, .. } | RoleCommand::Picture { by, .. },
        }
        | Command::Ledger {
            command: LedgerCommand::Measure { by, .. } | LedgerCommand::Outcome { by, .. },
        }
        | Command::File {
            command:
                FileCommand::Get { by, .. }
                | FileCommand::Rm { by, .. }
                | FileCommand::Begin { by, .. }
                | FileCommand::Chunk { by, .. }
                | FileCommand::End { by, .. }
                | FileCommand::Read { by, .. },
        } => Some(by),
        Command::Ticket {
            command: TicketCommand::New(new),
        } => Some(&mut new.by),
        _ => None,
    }
}

/// A blank `--label` is refused before anything is written.
fn no_blank_label(labels: &[String]) -> Result<(), CliError> {
    match labels.iter().any(|label| label.trim().is_empty()) {
        true => Err(CliError::Usage("the label is blank".to_string())),
        false => Ok(()),
    }
}

/// `yard milestone list`: each repo under its name, its milestones in
/// order with their open and done counts.
fn milestone_lines(rows: &[crate::store::MilestoneRow]) -> String {
    let mut lines = Vec::new();
    let mut repo = None;
    for row in rows {
        if repo != Some(&row.repo) {
            lines.push(row.repo.clone());
            repo = Some(&row.repo);
        }
        lines.push(format!(
            "  {}. {}  {} open, {} done",
            row.rank, row.name, row.open, row.done
        ));
    }
    if lines.is_empty() {
        lines.push("no milestones".to_string());
    }
    lines.join("\n")
}

/// `yard role mark`: print the set with `list`, print `role`'s mark with
/// neither `glyph` nor `colour`, else set it as `role` itself.
fn role_mark(
    store: &Store,
    config: &Config,
    role: Option<&str>,
    glyph: Option<&str>,
    colour: Option<&str>,
    list: bool,
    by: Option<&str>,
) -> Result<Output, CliError> {
    let set = crate::store::mark_set();
    if list {
        let names = serde_json::json!({
            "glyphs": set.glyphs.iter().map(|g| &g.name).collect::<Vec<_>>(),
            "colours": set.colours.iter().map(|c| &c.name).collect::<Vec<_>>(),
        });
        return Output::new(names, set.listing());
    }
    let role = role.ok_or_else(|| CliError::Usage("give --role".to_string()))?;
    let roles = config.role_names();
    if glyph.is_none() && colour.is_none() {
        let marks = store.marks(&roles)?;
        let mark = marks
            .get(role)
            .ok_or_else(|| CliError::Usage(format!("{role} is not a configured role")))?;
        let text = format!(
            "{} {}{}",
            mark.mark.colour,
            mark.mark.glyph,
            if mark.picked { "" } else { " (derived)" }
        );
        return Output::new(mark.clone(), text);
    }
    let change = store.set_mark(&roles, role, glyph, colour, by.unwrap_or(role))?;
    let text = format!(
        "{}: {} {} (was {} {})",
        change.role, change.new.colour, change.new.glyph, change.old.colour, change.old.glyph
    );
    Output::new(change, text)
}

/// `yard role picture`: set `by`'s own picture from `file`, or clear it.
/// `-` is the file as [`request`] sends it: its bytes in base64 on stdin.
fn role_picture(
    store: &Store,
    config: &Config,
    file: Option<&Path>,
    clear: bool,
    by: Option<&str>,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let name = by.ok_or_else(|| CliError::Usage("give --by".to_string()))?;
    if !config.role_names().contains(&name) {
        return Err(CliError::Usage(format!(
            "{name} is not a configured role: a role sets its own picture, the owner theirs on the console"
        )));
    }
    if clear {
        let had = store.clear_picture(name, name)?;
        let text = match had {
            true => format!("{name}: picture cleared"),
            false => format!("{name} has no picture"),
        };
        return Output::new(serde_json::json!({ "name": name, "cleared": had }), text);
    }
    let path = file.ok_or_else(|| CliError::Usage("give a file or --clear".to_string()))?;
    let bytes = match path.as_os_str() == "-" {
        true => {
            use base64::Engine as _;
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .map_err(|_| CliError::Usage("stdin is not the picture in base64".to_string()))?
        }
        false => std::fs::read(path).map_err(CliError::Body)?,
    };
    let set = store.set_picture(name, &bytes, name)?;
    let text = format!(
        "{name}: picture set, {} {} by {} pixels, {} KB",
        set.mime,
        set.width,
        set.height,
        set.size.div_ceil(1024)
    );
    Output::new(set, text)
}

/// The headline of the report a stop sends (console-api.md,
/// Headlines): "<ticket> was stopped by <by>: <reason>", the reason being
/// the first non-empty line of `why`, trimmed. One over 140 bytes has the
/// reason cut at a character boundary and ended with "…", so the whole is at
/// most 140 bytes; the template's words and the id are never cut.
pub fn stop_headline(ticket: TicketId, by: &str, why: &str) -> String {
    let reason = why
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let head = format!("{ticket} was stopped by {by}: ");
    let whole = format!("{head}{reason}");
    if whole.len() <= crate::store::HEADLINE_MAX {
        return whole;
    }
    let room = crate::store::HEADLINE_MAX.saturating_sub(head.len() + "…".len());
    let mut end = room.min(reason.len());
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    format!("{head}{}…", reason[..end].trim_end())
}

/// Tell the role that takes `ticket`'s `stopped` park (flywheel unless a
/// role's `parks` list holds `stopped`; an open `stopped` park keeps its
/// own taker) that `by` stopped `jobs` of it and
/// why; nothing when no job was stopped or that role is the stopper.
/// The post's headline is [`stop_headline`] (the owner's posts carry none);
/// its body holds the whole of `why`.
pub fn report_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    jobs: &[JobId],
) -> Result<(), StoreError> {
    if jobs.is_empty() {
        return Ok(());
    }
    let taker = store.stopped_taker(ticket)?;
    if by == taker {
        return Ok(());
    }
    let jobs: Vec<String> = jobs.iter().map(ToString::to_string).collect();
    let headline = (by != OWNER).then(|| stop_headline(ticket, by, why));
    store.new_post_headed(
        &NewPost {
            sender: by.to_string(),
            addressee: Some(taker),
            kind: PostKind::Report,
            ticket: Some(ticket),
            reply_to: None,
            body: format!(
                "{by} stopped {ticket}'s job {}: {why}. It parks `stopped` for you.",
                jobs.join(", ")
            ),
        },
        &[],
        &[],
        headline.as_deref(),
    )?;
    Ok(())
}

/// [`report_stop`], once the stop is recorded: a failure to post is a
/// warning to print beside the stop's success, never an error, since a retry
/// would record the stop again.
fn report_recorded_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    jobs: &[JobId],
) -> Option<String> {
    report_stop(store, ticket, by, why, jobs)
        .err()
        .map(|error| {
            format!(
                "warning: the stop is recorded, but its report to the role that takes the park was not posted: {error}"
            )
        })
}

/// The reason a stop gives, trimmed; blank is a usage error.
pub fn stop_why(why: &str) -> Result<&str, CliError> {
    match why.trim() {
        "" => Err(CliError::Usage(
            "give --why: why the job is stopped".to_string(),
        )),
        why => Ok(why),
    }
}

/// Record `job.stopped` for every job of `ticket` that has not ended, with
/// `why` and what the worktree held (read before anything stops), and report
/// it to the role that takes the `stopped` park. For a stop that parks the ticket itself (`yard lane stop`
/// and the console's Stop): the jobs are stopped by the caller afterwards.
/// Returns the jobs recorded, and a warning when the report could not be posted: the stop stands, so it is no error.
pub fn record_lane_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    state: Option<&WorktreeState>,
) -> Result<(Vec<JobId>, Option<String>), StoreError> {
    let mut recorded = Vec::new();
    for job in store.unfinished_jobs(ticket)? {
        let began = store.now();
        let wrote = store.append_unless_ended_before(ticket, job.id, began, || {
            let event = Event::JobStopped {
                job: job.id,
                by: by.to_string(),
                why: Some(why.to_string()),
                head: state.map(|state| state.head.clone()),
                uncommitted: state
                    .map(|state| state.uncommitted.clone())
                    .unwrap_or_default(),
            };
            Ok(event.to_row()?)
        })?;
        if wrote {
            recorded.push(job.id);
        }
    }
    let warning = report_recorded_stop(store, ticket, by, why, &recorded);
    Ok((recorded, warning))
}

/// `yard job stop`: for each job of `ticket` that has not ended, `stop` it
/// by key and, once that succeeds, append `job.stopped`. The check that the
/// job has not ended and the append are one transaction. A job whose stop
/// fails records nothing, and the loop goes on to the next; the first
/// failure is returned once all were tried. Each event is written when the
/// loop reaches its job, so a process that dies mid-loop leaves the later
/// jobs unfinished in the record. A job that ended before its stop began
/// gets no event: the output names it and the command fails. One that ended
/// after the stop began is taken as ended by it, and is recorded.
///
/// `why` is required. `state` is what the worktree held, read before any
/// stop: each `job.stopped` records it with `why`. Once a stop is recorded
/// the role the ticket parks `stopped` for (parks.md) gets a `report` from
/// `by` with the reason, unless `by` is that role.
pub fn stop_jobs(
    store: &Store,
    ticket: TicketId,
    by: &Option<String>,
    why: &str,
    state: Option<WorktreeState>,
    stop: &dyn Fn(&str) -> Result<(), ConductorError>,
) -> Result<Output, CliError> {
    let by = named(by)?;
    let why = stop_why(why)?;
    let jobs = store.unfinished_jobs(ticket)?;
    if jobs.is_empty() {
        return Err(CliError::Service(format!("{ticket} has no job running")));
    }
    let mut lines = Vec::new();
    let mut stopped = Vec::new();
    let mut failed = None;
    let mut ended = false;
    for job in &jobs {
        let began = store.now();
        if let Err(error) = stop(&job.key) {
            failed.get_or_insert(error);
            continue;
        }
        let recorded = store.append_unless_ended_before(ticket, job.id, began, || {
            let event = Event::JobStopped {
                job: job.id,
                by: by.to_string(),
                why: Some(why.to_string()),
                head: state.as_ref().map(|state| state.head.clone()),
                uncommitted: state
                    .as_ref()
                    .map(|state| state.uncommitted.clone())
                    .unwrap_or_default(),
            };
            Ok(event.to_row()?)
        })?;
        if recorded {
            lines.push(format!(
                "stopped {} job {} of {ticket}; its pass parks it",
                job.kind, job.id
            ));
            stopped.push(job);
        } else {
            let result = match store
                .jobs(ticket)?
                .iter()
                .find(|row| row.id == job.id)
                .and_then(|row| row.state)
            {
                Some(JobState::Succeeded) => "succeeded",
                Some(JobState::Failed) => "failed",
                None => "unknown",
            };
            lines.push(format!(
                "job {} had already ended ({result}); not stopped",
                job.id
            ));
            ended = true;
        }
    }
    let stopped_ids: Vec<JobId> = stopped.iter().map(|job| job.id).collect();
    let warning = report_recorded_stop(store, ticket, by, why, &stopped_ids);
    if let Some(error) = failed {
        if lines.is_empty() {
            return Err(error.into());
        }
        lines.extend(warning);
        lines.push(error.to_string());
        return Err(CliError::Service(lines.join("\n")));
    }
    if ended {
        lines.extend(warning);
        return Err(CliError::Service(lines.join("\n")));
    }
    let mut output = Output::new(stopped, lines.join("\n"))?;
    output.notes.extend(warning);
    Ok(output)
}

/// `yard set` and `yard settings`, as `by` (`docs/design/settings.md`).
/// yardd's own config is the file's: the value in force is read from the
/// store at each use.
pub fn settings_command(
    command: &Command,
    store: &Store,
    config: &Config,
    by: &str,
) -> Result<Output, CliError> {
    match command {
        Command::Set(SetArgs {
            key,
            value,
            clear,
            why,
        }) => {
            let value = (!clear).then_some(value.as_deref()).flatten();
            let event = crate::settings::set(config, store, key, value, by, why)?;
            let text = match value {
                Some(_) => format!(
                    "{key} = {}: the next use takes it",
                    event.payload["to"].as_str().unwrap_or_default()
                ),
                None => format!("{key}: the file's value is back in force"),
            };
            Output::new(&event.payload, text)
        }
        _ => {
            let rows = crate::settings::view(config, store)?;
            let text = crate::settings::text(&rows, store.now());
            Output::new(&rows, text)
        }
    }
}

/// Set the `by` a command's record carries to `name`: where the caller gave
/// none, or with `overwrite` whatever the caller gave.
pub fn set_by(command: &mut Command, name: &str, overwrite: bool) {
    if let Some(by) = by_of(command)
        && (overwrite || by.is_none())
    {
        *by = Some(name.to_string());
    }
}

/// How often a wait reads the board: two a second at most.
const POLL: Duration = Duration::from_millis(500);

/// Where a wait takes its time from: the clock that sets its deadline, and
/// the sleep between reads. A test passes its own, so it moves both.
pub struct Pace<'a> {
    pub clock: &'a dyn Clock,
    pub sleep: &'a dyn Fn(Duration),
}

impl Pace<'static> {
    /// The host's clock and real sleeps.
    pub fn real() -> Pace<'static> {
        Pace {
            clock: &SystemClock,
            sleep: &std::thread::sleep,
        }
    }
}

/// One ask of `yardd`: the request and how long the answer may take.
type Ask<'a> = dyn FnMut(&Request, Option<Duration>) -> Result<Output, CliError> + 'a;

/// The first pause before `yard wait` asks `yardd` again, and the longest.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);

/// How long the one ask of a `--timeout 0` wait may take: that wait has no
/// time left to bound it, and is asked once so that it returns a post that is
/// there already.
const ASK_ZERO: Duration = Duration::from_secs(1);

/// `yard wait` through `yardd`, asked again while `yardd` gives no answer
/// ([`CliError::Unreachable`]), as across a restart: after 1 s, doubling to
/// 30 s, with one line to `warn` per retry. Each ask keeps `--after`, so no
/// post is skipped or given twice. `--timeout` bounds the whole wait: the
/// first ask carries it as given, each retry what is left of it (rounded down
/// to a whole second), no ask starts once it has run out, and `ask` is given
/// only the time left to take in all, so a `yardd` that accepts and says
/// nothing, or answers a byte at a time, does not hold the wait past it. An
/// ask that is cut off at the deadline ([`CliError::TimedOut`]) reached
/// `yardd`: the wait ends empty, and an answer that comes after the cut is
/// never read. When the time runs out and the last ask did not reach `yardd`,
/// the wait fails with [`CliError::WaitUnreachable`]. Any other error is
/// returned at once.
fn wait_retrying(
    pace: &Pace<'_>,
    request: &Request,
    ask: &mut Ask<'_>,
    warn: &mut dyn FnMut(&str),
) -> Result<Output, CliError> {
    let deadline = match &request.command {
        // A timeout too long to count from now sets no deadline here:
        // `yardd` refuses it, and that answer is returned as it is.
        Command::Wait { timeout, .. } => timeout.and_then(|secs| {
            pace.clock
                .monotonic()
                .checked_add(Duration::from_secs(secs))
        }),
        _ => None,
    };
    let mut request = request.clone();
    let mut pause = RETRY_FIRST;
    // When the first failed ask ended, and what the last one said.
    let mut down: Option<(Duration, String)> = None;
    loop {
        let now = pace.clock.monotonic();
        let left = deadline.map(|deadline| deadline.saturating_sub(now));
        if let (Some(Duration::ZERO), Some((since, error))) = (left, &down) {
            return Err(CliError::WaitUnreachable(format!(
                "yardd was unreachable for {}s when --timeout ran out: {error}",
                now.saturating_sub(*since).as_secs()
            )));
        }
        if let (Some(left), Some(_), Command::Wait { timeout, .. }) =
            (left, &down, &mut request.command)
        {
            *timeout = Some(left.as_secs());
        }
        let within = left.map(|left| match (left.is_zero(), &down) {
            (true, None) => ASK_ZERO,
            _ => left,
        });
        let error = match ask(&request, within) {
            Err(CliError::Unreachable(error)) => error,
            // Cut off at the deadline while `yardd` held the wait: the wait
            // ended with nothing for the waiter, as `yardd` would have ended it.
            Err(CliError::TimedOut(_)) => {
                return Output::new(
                    json!({ "posts": Vec::<Post>::new(), "seen": json!({}) }),
                    String::new(),
                );
            }
            answer => return answer,
        };
        let now = pace.clock.monotonic();
        let since = down.as_ref().map_or(now, |(since, _)| *since);
        down = Some((since, error.clone()));
        let left = deadline.map(|deadline| deadline.saturating_sub(now));
        if left == Some(Duration::ZERO) {
            continue;
        }
        let sleep = left.map_or(pause, |left| left.min(pause));
        warn(&format!("{error}; asking again in {sleep:?}"));
        (pace.sleep)(sleep);
        pause = (pause * 2).min(RETRY_MAX);
    }
}

/// `yard wait`: the posts for `for_name` once there are any, or nothing at
/// the timeout. `gone` reports that the waiter has left, so it stops.
pub fn wait_output(
    store: &Store,
    pace: &Pace<'_>,
    for_name: &str,
    after: i64,
    timeout: Option<u64>,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Output, CliError> {
    let timeout = timeout.map(Duration::from_secs);
    let posts = wait_for_posts(store, pace, for_name, after, timeout, gone)?;
    store.pick_up_for_wait(
        for_name,
        &posts.iter().map(|post| post.id).collect::<Vec<_>>(),
    )?;
    // The newest post printed from each topic: what a reply in it passes
    // as `--seen` (contracts.md, Board).
    let mut seen = std::collections::BTreeMap::new();
    for post in &posts {
        let newest = seen.entry(post.topic.unwrap_or(post.id)).or_insert(post.id);
        *newest = (*newest).max(post.id);
    }
    let text = std::iter::once(post_lines(&posts))
        .filter(|lines| !lines.is_empty())
        .chain(seen.iter().map(|(topic, id)| format!("seen: {topic} {id}")))
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(json!({ "posts": posts, "seen": seen }), text)
}

/// `yard post` refused as stale: exit 3, the newer posts in the `read`
/// format, then the line saying what to pass next.
fn stale_output(store: &Store, seen: i64, newest: i64, newer: &[Post]) -> Result<Output, CliError> {
    let ids: Vec<i64> = newer.iter().map(|post| post.id).collect();
    let mut output = file::with_files(
        store,
        Output::new(
            json!({ "error": "stale", "newer": newer, "seen": newest }),
            post_lines(newer),
        )?,
        &ids,
    )?;
    output.text = format!(
        "{}\nnewer posts since {seen}; read them and post again with --seen {newest}",
        output.text
    );
    output.code = 3;
    Ok(output)
}

/// The posts for `addressee` or `all` with an id above `after` that were
/// written by the deadline, oldest first. The deadline is the clock's time
/// at the start plus the timeout, and a post was written by it when its `at`
/// is no later. So a read that comes after the deadline still returns a post
/// written before it, and leaves out one written after it.
fn wait_for_posts(
    store: &Store,
    pace: &Pace<'_>,
    addressee: &str,
    after: i64,
    timeout: Option<Duration>,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Vec<Post>, CliError> {
    let deadline = timeout
        .map(|timeout| {
            i64::try_from(timeout.as_millis())
                .ok()
                .and_then(|millis| pace.clock.now().0.checked_add(millis))
                .map(Timestamp)
                .ok_or_else(|| {
                    CliError::Usage(format!(
                        "--timeout {} is too long to count from now",
                        timeout.as_secs()
                    ))
                })
        })
        .transpose()?;
    let filter = PostFilter {
        addressee,
        after,
        kind: None,
        open_questions: false,
    };
    loop {
        let posts: Vec<Post> = store
            .read_posts(&filter)?
            .into_iter()
            .filter(|post| deadline.is_none_or(|deadline| post.at.0 <= deadline.0))
            .collect();
        if !posts.is_empty() {
            return Ok(posts);
        }
        if gone() || deadline.is_some_and(|deadline| pace.clock.now().0 >= deadline.0) {
            return Ok(Vec::new());
        }
        (pace.sleep)(POLL);
    }
}

/// The posts as `yard read` prints them: one line each.
fn post_lines(posts: &[Post]) -> String {
    posts.iter().map(post_line).collect::<Vec<_>>().join("\n")
}

/// An owner answer recorded in session, in the columns of [`post_line`]:
/// the decision's name, when the owner said it, `owner`, the role that
/// recorded it, `owner_session`, the ticket or `-`, the topic or `-`, the
/// words escaped; then `in_session`, its state (`pending`, `holds`,
/// `used`, `expired`, `ended`, `replaced`), what was asked, what it covers
/// and its life.
fn session_answer_line(answer: &crate::store::SessionAnswer) -> String {
    let decision = &answer.decision;
    let ticket = decision.ticket.map_or("-".to_string(), |t| t.to_string());
    let topic = decision.topic.map_or("-".to_string(), |id| id.to_string());
    format!(
        "{}\t{}\towner\t{}\towner_session\t{ticket}\t{topic}\t{}\tin_session\t{}\t{}\t{}\t{}",
        decision.name(),
        decision.said_at.map_or(0, |at| at.0),
        decision.recorded_by.as_deref().unwrap_or("-"),
        escape(&decision.text),
        answer.state.word(),
        escape(answer.record.asked_line()),
        escape(answer.record.covers_line()),
        escape(&answer.record.life_line()),
    )
}

/// A post's text as the CLI prints it: the body, then a blank line and the
/// detail when it has one.
fn post_text(post: &Post) -> String {
    match post.detail.as_deref().filter(|detail| !detail.is_empty()) {
        Some(detail) => format!("{}\n\n{detail}", post.body),
        None => post.body.clone(),
    }
}

/// One post: id, at, sender, addressee, kind, ticket or `-`, reply_to or `-`,
/// and the body and detail ([`post_text`]) escaped, tab-separated.
fn post_line(post: &Post) -> String {
    let ticket = post
        .ticket
        .map_or("-".to_string(), |ticket| ticket.to_string());
    let reply_to = post.reply_to.map_or("-".to_string(), |id| id.to_string());
    format!(
        "{}\t{}\t{}\t{}\t{}\t{ticket}\t{reply_to}\t{}",
        post.id,
        post.at.0,
        post.sender,
        post.addressee,
        post.kind.word(),
        escape(&post_text(post))
    )
}

/// A topic as `yard read --topic` prints it: `topic`, the root's id, `open`
/// and who owes the next post, or `closed` and `-`; then each post in the
/// `read` format.
fn topic_lines(topic: &Topic) -> String {
    let state = match (topic.open, &topic.owes) {
        (true, Some(owes)) => format!("open\t{owes}"),
        (true, None) => "open\t-".to_string(),
        (false, _) => "closed\t-".to_string(),
    };
    let mut lines = vec![format!("topic\t{}\t{state}", topic.root.id)];
    lines.extend(
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .map(post_line),
    );
    lines.join("\n")
}

/// One open topic as `yard read --open-topics` prints it for `name`: root
/// id, kind, ticket or `-`, the other members comma-separated (`all` for a
/// topic for `all` no one else has written in), who owes comma-separated or
/// `-`, and the root's first line escaped, tab-separated.
fn open_topic_line(topic: &Topic, name: &str) -> String {
    let root = &topic.root;
    let ticket = root
        .ticket
        .map_or("-".to_string(), |ticket| ticket.to_string());
    // A renamed thread shows its title in place of the root's first line.
    let first = match &topic.stored_title {
        Some(title) => title.as_str(),
        None => root.body.lines().next().unwrap_or_default(),
    };
    format!(
        "{}\t{}\t{ticket}\t{}\t{}\t{}",
        root.id,
        root.kind.word(),
        topic.others(name),
        topic.owes.as_deref().unwrap_or("-"),
        escape(first)
    )
}

/// A body on one line: backslash, newline, tab and carriage return become
/// `\\`, `\n`, `\t` and `\r`, so the line reverses to the body.
pub(crate) fn escape(body: &str) -> String {
    let mut escaped = String::with_capacity(body.len());
    for c in body.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// A file's text, or stdin's when the path is `-`.
/// `yard unpark` reads one of its ruling file and its new body from stdin
/// at most.
/// The flag combinations of `yard unpark` that clap refuses. A socket
/// request skips clap, so the server and the store run this too, before any
/// dispatch: `--override` takes no ruling, doc, body or `--not-a-gap`, and
/// a body changes the ticket only with a ruling to record why
/// (review-rounds.md, section 1g). `--ci-job` and `--waive-proof` each need
/// a ruling, never come together, and a CI job's name is checked
/// (section 2c).
pub fn check_unpark_flags(command: &Command) -> Result<(), CliError> {
    let Command::Unpark(UnparkArgs {
        overrides,
        ruling,
        ruling_file,
        doc,
        body,
        not_a_gap,
        ci_job,
        waive_proof,
        recheck,
        ..
    }) = command
    else {
        return Ok(());
    };
    let ruled = ruling.is_some() || ruling_file.is_some();
    let proof = ci_job.is_some() || *waive_proof;
    if *overrides && (ruled || doc.is_some() || body.is_some() || *not_a_gap || proof || *recheck) {
        return Err(CliError::Usage(
            "--override takes no --ruling, --ruling-file, --doc, --body, --not-a-gap, --ci-job, \
             --waive-proof or --recheck"
                .to_string(),
        ));
    }
    if body.is_some() && !ruled {
        return Err(CliError::Usage("--body needs --ruling".to_string()));
    }
    if ci_job.is_some() && *waive_proof {
        return Err(CliError::Usage(
            "give one of --ci-job and --waive-proof, not both".to_string(),
        ));
    }
    if proof && !ruled {
        return Err(CliError::Usage(
            "--ci-job and --waive-proof need --ruling".to_string(),
        ));
    }
    if let Some(name) = ci_job {
        parse_ci_job(name).map_err(CliError::Usage)?;
    }
    Ok(())
}

fn both_stdin(ruling: Option<&Path>, body: Option<&Path>) -> Result<(), CliError> {
    let stdin = Some(Path::new("-"));
    match ruling == stdin && body == stdin {
        true => Err(CliError::Usage(
            "--ruling-file and --body cannot both read stdin".to_string(),
        )),
        false => Ok(()),
    }
}

/// The warning `yard post` prints when a body looks written as plain text
/// (contracts.md, Board): the first line outside a ``` or ~~~ fence that
/// starts with two or more spaces and is neither a list item nor a list
/// item's continuation, or that holds a run of three or more spaces between
/// two other characters and is not a table row. A tab is not a space.
fn plain_text_layout(body: &str) -> Option<String> {
    let mut fence: Option<char> = None;
    let mut list = false;
    // Markdown ends a line at `\r\n`, `\n` or a lone `\r`.
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in body.lines().enumerate() {
        let rest = line.trim_start_matches(' ');
        let opens = |c: char| rest.chars().take_while(|&x| x == c).count() >= 3;
        if let Some(c) = fence {
            if opens(c) {
                fence = None;
            }
            continue;
        }
        if let Some(c) = ['`', '~'].into_iter().find(|&c| opens(c)) {
            fence = Some(c);
            // A fence with no indent is not part of a list item: it ends the list.
            if rest.len() == line.len() {
                list = false;
            }
            continue;
        }
        if rest.trim().is_empty() {
            continue;
        }
        let indent = line.len() - rest.len();
        let item = list_item(rest);
        if item {
            list = true;
        } else if indent == 0 {
            list = false;
        }
        let indented = indent >= 2 && !list;
        let run = !rest.starts_with('|') && rest.trim_end_matches(' ').contains("   ");
        if indented || run {
            let shown: String = line.chars().take(40).collect();
            return Some(format!(
                "line {} looks laid out as plain text (\"{shown}\"): a post's body is \
                 Markdown, which collapses spaces; put it inside a ``` fence",
                index + 1
            ));
        }
    }
    None
}

/// Whether `line`, its indent removed, starts a Markdown list item: `- `,
/// `* `, `+ `, or digits then `. ` or `) `.
fn list_item(line: &str) -> bool {
    if ["- ", "* ", "+ "]
        .iter()
        .any(|marker| line.starts_with(marker))
    {
        return true;
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") "))
}

fn read_text(path: &Path, stdin: &mut dyn Read) -> Result<String, CliError> {
    if path.as_os_str() == "-" {
        let mut text = String::new();
        stdin.read_to_string(&mut text).map_err(CliError::Body)?;
        return Ok(text);
    }
    std::fs::read_to_string(path).map_err(CliError::Body)
}

fn commitment_command(
    command: &CommitmentCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let commitment = match command {
        CommitmentCommand::Add {
            role,
            when,
            then,
            repeat,
        } => {
            let role_config = config.role(role);
            let cap = role_config.commitments_cap;
            match repeat {
                true => store.add_repeating_commitment(
                    role,
                    when,
                    then,
                    cap,
                    role_config.max_tokens_per_day,
                )?,
                false => store.add_commitment(role, when, then, cap)?,
            }
        }
        CommitmentCommand::List { role, state } => {
            let states: &[CommitmentState] = match state.as_deref() {
                Some("open") => &[CommitmentState::Open],
                Some("fired") => &[CommitmentState::Fired],
                Some("all") => &[
                    CommitmentState::Open,
                    CommitmentState::Fired,
                    CommitmentState::Done,
                    CommitmentState::Dropped,
                ],
                None => &[CommitmentState::Open, CommitmentState::Fired],
                Some(other) => {
                    return Err(CliError::Usage(format!(
                        "--state is open, fired or all, not {other}"
                    )));
                }
            };
            let list = store.commitments(role.as_deref(), states)?;
            let text = list
                .iter()
                .map(commitment_line)
                .collect::<Vec<_>>()
                .join("\n");
            return Output::new(list, text);
        }
        CommitmentCommand::Done { id, text } => {
            store.close_commitment(*id, CommitmentState::Done, text.as_deref())?
        }
        CommitmentCommand::Drop { id, why } => {
            store.close_commitment(*id, CommitmentState::Dropped, Some(why))?
        }
    };
    let text = commitment_line(&commitment);
    Output::new(commitment, text)
}

/// One commitment: `C-<id>`, role, state, trigger and the text escaped,
/// tab-separated. A repeating one's state reads `open, repeats, fired <n>`.
fn commitment_line(commitment: &Commitment) -> String {
    let mut state = word(&commitment.state).unwrap_or_default();
    if commitment.repeat {
        state = format!("{state}, repeats, fired {}", commitment.fires);
    }
    format!(
        "{}\t{}\t{}\t{}\t{}",
        commitment.name(),
        commitment.role,
        state,
        commitment.trigger,
        escape(&commitment.text)
    )
}

/// A title `yard ticket create` or `yard ticket edit --title` takes: at most
/// `[tickets] title_max` characters (descriptions.md, section 7). `yard
/// import` does not ask: an issue's title is GitHub's.
fn title_fits(title: &str, config: &Config) -> Result<(), CliError> {
    let max = config.tickets.title_max;
    let length = title.chars().count();
    match length > max {
        true => Err(CliError::Usage(format!(
            "the title is {length} characters, over the limit of {max} ([tickets] title_max)"
        ))),
        false => Ok(()),
    }
}

fn ticket_command(
    command: &TicketCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let read_body = |file: Option<&std::path::Path>, stdin: &mut dyn Read| match file {
        None => Ok(None),
        Some(path) if path.as_os_str() == "-" => {
            let mut body = String::new();
            stdin.read_to_string(&mut body).map_err(CliError::Body)?;
            Ok(Some(body))
        }
        Some(path) => std::fs::read_to_string(path)
            .map(Some)
            .map_err(CliError::Body),
    };
    match command {
        TicketCommand::New(new) => {
            // A ticket for a repo the config does not name could never run.
            if !config.repos.contains_key(&new.repo) {
                let names: Vec<&str> = config.repos.keys().map(String::as_str).collect();
                return Err(CliError::NewTicketRepo(new.repo.clone(), names.join(", ")));
            }
            no_blank_label(&new.labels)?;
            title_fits(&new.title, config)?;
            let body = read_body(new.body_file.as_deref(), stdin)?.unwrap_or_default();
            let fields = NewTicket {
                github_issue: new.github_issue.map(IssueNumber),
                repo: new.repo.clone(),
                title: new.title.clone(),
                body,
                kind: new.kind,
                internal: new.internal,
                blocked_by: new.blocked_by.clone(),
                tier: new.tier.unwrap_or_default(),
            };
            let moved = Moved {
                diagnose_first: new.diagnose_first,
                ..Moved::default()
            };
            let ticket = store.atomically(|| {
                let ticket = store.new_ticket_moved_by(new.by.as_deref(), &fields, &moved)?;
                let by = new.by.as_deref().unwrap_or(UNKNOWN_FILER);
                if let Some(level) = new.priority {
                    store.set_priority(ticket.id, level, by, new.why.as_deref())?;
                }
                if new.fixes_main {
                    store.set_fixes_main(ticket.id, true, by, new.why.as_deref())?;
                }
                if let Some(slug) = &new.work {
                    store.set_ticket_work(ticket.id, slug)?;
                }
                for label in &new.labels {
                    store.label(ticket.id, label, false)?;
                }
                store.ticket(ticket.id)
            })?;
            let text = ticket_line(&ticket);
            Output::new(ticket, text)
        }
        TicketCommand::Show { ticket } => show(store, *ticket),
        TicketCommand::Template { repo } => {
            if let Some(repo) = repo
                .as_ref()
                .filter(|repo| !config.repos.contains_key(*repo))
            {
                let names: Vec<&str> = config.repos.keys().map(String::as_str).collect();
                return Err(CliError::NewTicketRepo(repo.clone(), names.join(", ")));
            }
            let text = config.templates.ticket(repo.as_deref()).to_string();
            Output::new(
                serde_json::json!({ "template": text }),
                text.trim_end().to_string(),
            )
        }
        TicketCommand::List { label, milestone } => {
            tickets(store.list_tickets_where(label, milestone.as_deref())?)
        }
        TicketCommand::Label {
            ticket,
            label,
            remove,
        } => {
            if label.trim().is_empty() {
                return Err(CliError::Usage("the label is blank".to_string()));
            }
            store.label(*ticket, label, *remove)?;
            show(store, *ticket)
        }
        TicketCommand::Milestone {
            ticket, milestone, ..
        } => {
            store.set_milestone(*ticket, milestone.as_deref())?;
            show(store, *ticket)
        }
        TicketCommand::Hold(HoldArgs {
            ticket,
            clear,
            merge_only: true,
            why,
            by,
            ..
        }) => merge_hold(store, *ticket, *clear, why.as_deref(), named(by)?),
        TicketCommand::Hold(HoldArgs { why: Some(_), .. }) => Err(CliError::Usage(
            "--why goes with --merge-only: a start hold needs no reason".to_string(),
        )),
        TicketCommand::Hold(HoldArgs {
            ticket,
            until,
            sighting,
            issue,
            clear,
            ..
        }) => {
            hold(store, *ticket, until.as_deref(), *sighting, issue, *clear)?;
            show(store, *ticket)
        }
        TicketCommand::Capture {
            ticket,
            title,
            body_file,
            by,
        } => {
            let by = named(by)?;
            if title.trim().is_empty() {
                return Err(CliError::Usage("the title is blank".to_string()));
            }
            let body = read_body(body_file.as_deref(), stdin)?.unwrap_or_default();
            if body.trim().is_empty() {
                return Err(CliError::Usage("the body is blank".to_string()));
            }
            let parent = store.ticket(*ticket)?;
            let events = store
                .events(*ticket)?
                .iter()
                .map(Event::from_row)
                .collect::<Result<Vec<_>, _>>()?;
            let ruled_out = conductor::Facts::fold(&events).ruled_out;
            let fields = NewTicket {
                github_issue: None,
                repo: parent.repo.clone(),
                title: title.trim().to_string(),
                body: capture_body(&body, &parent, &ruled_out),
                kind: TicketKind::Task,
                internal: true,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            };
            let check = |rows: &[EventRow]| {
                guard()?;
                cause_not_found_parked(*ticket, rows)
            };
            let (capture, rows) = store.capture(*ticket, &fields, by, check)?;
            let text = format!(
                "{} filed to capture evidence for {ticket}; {ticket} holds until the next \
                 sighting, then diagnoses again; {}",
                capture.id,
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            Output::new(capture, text)
        }
        TicketCommand::Place {
            ticket,
            node,
            decision,
            by,
        } => {
            let by = named(by)?;
            let read = store.ticket(*ticket)?;
            if read.state == crate::store::TicketState::Closed {
                return Err(CliError::Usage(format!("{ticket} is closed")));
            }
            let pipeline = config.shape(&read).pipeline;
            if pipeline.node(node).is_none() {
                let nodes: Vec<&str> = pipeline.nodes.iter().map(|n| n.name.as_str()).collect();
                return Err(CliError::Usage(format!(
                    "pipeline {} has no node {node}; its nodes: {}",
                    pipeline.name,
                    nodes.join(", ")
                )));
            }
            let named_decision = store.decision_named(decision)?;
            if named_decision.ticket != Some(*ticket) {
                return Err(CliError::Usage(format!(
                    "{decision} is not a decision on {ticket}: record one there first"
                )));
            }
            let name = named_decision.name();
            let rows = store.place_ticket(*ticket, node, by, &name, |_| guard())?;
            let text = format!(
                "{ticket} placed at {node} of pipeline {} under {name}; {}",
                pipeline.name,
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            Output::new(
                json!({"ticket": ticket, "node": node, "decision": name}),
                text,
            )
        }
        TicketCommand::Ready => ready(
            store.ready_ordered()?,
            &store.started()?,
            &store.milestone_order()?,
        ),
        TicketCommand::Return { .. } => Err(CliError::NeedsService("ticket return")),
        TicketCommand::Close { ticket, note, by } => {
            let event = Event::CloseRequested {
                reason: note.clone(),
                by: named(by)?.to_string(),
            };
            let (name, payload) = event.to_row()?;
            let row = store.request_close_checked(*ticket, &name, &payload, guard)?;
            let text = format!("{ticket} close requested; the next `yard run {ticket}` closes it");
            Output::new(row, text)
        }
        TicketCommand::Tier { ticket, tier, by } => {
            let by = named(by)?;
            let row = store.set_tier(*ticket, *tier, by)?;
            let text = format!("{ticket} tier set to {tier} by {by}");
            Output::new(row, text)
        }
        TicketCommand::Edit(EditArgs {
            ticket,
            at,
            title,
            body_file,
            running,
            work,
            labels,
            by,
        }) => {
            no_blank_label(labels)?;
            if let Some(title) = title {
                title_fits(title, config)?;
            }
            let body = read_body(body_file.as_deref(), stdin)?;
            if title.is_none() && body.is_none() {
                // Only the piece of work or labels: no text changes, so no
                // revision.
                return store
                    .atomically(|| {
                        let placed = work
                            .as_deref()
                            .map(|slug| store.set_ticket_work(*ticket, slug))
                            .transpose()?;
                        for label in labels {
                            store.label(*ticket, label, false)?;
                        }
                        Ok::<_, CliError>(placed)
                    })
                    .and_then(|placed| match placed {
                        Some(placed) if labels.is_empty() => {
                            let text = format!("{ticket} is in {} now", placed.slug);
                            Output::new(placed, text)
                        }
                        _ => show(store, *ticket),
                    });
            }
            // An unknown slug is refused before the text is changed.
            if let Some(slug) = work {
                store.work_for_ticket(slug)?;
            }
            let (edited, row) = store.edit_ticket(
                *ticket,
                &TicketEdit {
                    at: *at,
                    title: title.as_deref(),
                    body: body.as_deref(),
                    by: named(by)?,
                    running: *running,
                },
            )?;
            if let Some(slug) = work {
                store.set_ticket_work(*ticket, slug)?;
            }
            for label in labels {
                store.label(*ticket, label, false)?;
            }
            let text = format!(
                "{ticket} edited by {}: now at revision {}",
                named(by)?,
                edited.revision
            );
            Output::new(row, text)
        }
        TicketCommand::Priority {
            ticket,
            level,
            why,
            by,
        } => {
            let by = named(by)?;
            let row = store.set_priority(*ticket, *level, by, why.as_deref())?;
            let text = format!("{ticket} priority set to {level} by {by}");
            Output::new(row, text)
        }
        TicketCommand::FixesMain {
            ticket,
            clear,
            why,
            by,
        } => {
            let by = named(by)?;
            let row = store.set_fixes_main(*ticket, !*clear, by, why.as_deref())?;
            let text = match clear {
                true => format!("{ticket} is no longer marked as fixing main, by {by}"),
                false => format!("{ticket} marked as fixing main by {by}"),
            };
            Output::new(row, text)
        }
        // Whether the host lists the repo and takes outside text is known
        // to yardd only.
        TicketCommand::Mark(MarkArgs { .. }) => Err(CliError::NeedsService("ticket mark")),
        TicketCommand::Block { ticket, by } => {
            store.block(*ticket, *by)?;
            show(store, *ticket)
        }
        TicketCommand::Unblock { ticket, by } => {
            store.unblock(*ticket, *by)?;
            show(store, *ticket)
        }
    }
}

fn run_pass(
    ticket: TicketId,
    host: Option<&str>,
    holder: Option<&str>,
    env: &Env<'_>,
) -> Result<Output, CliError> {
    let row = env.store.ticket(ticket)?;
    let repo = row.repo.clone();
    if !env.config.repos.contains_key(&repo) {
        return Err(CliError::UnknownRepo(repo));
    }
    let hosts = &env.config.hosts;
    let host = match (host, hosts.keys().next()) {
        (Some(host), _) => host,
        (None, Some(only)) if hosts.len() == 1 => only.as_str(),
        (None, _) => {
            let names: Vec<&str> = hosts.keys().map(String::as_str).collect();
            return Err(CliError::NoHost(names.join(", ")));
        }
    };
    if !hosts.contains_key(host) {
        return Err(CliError::UnknownHost(host.to_string()));
    }
    // A ticket roles work by hand runs no pass (parks.md, "Tickets no lane
    // works").
    if let Some(bar) = crate::store::run_bar(&row) {
        return Err(CliError::Service(format!("{ticket} not run: {bar}")));
    }
    // The host marks (identities.md section 3). This path hears no worker,
    // so a host that runs through one is taken to take only marked tickets,
    // as the store takes it for a claim; yardd knows, and `yard run` there
    // asks it.
    let remote = env.config.remote(host);
    if let Some(bar) = crate::store::mark_bar(&row, host, remote, false) {
        let by_worker = match remote && row.host_mark.is_none() {
            true => " (--direct cannot hear the worker's only_marked: ask yardd)",
            false => "",
        };
        return Err(CliError::Service(format!(
            "{ticket} not run: {bar}{by_worker}"
        )));
    }
    // The steps whose result only `yardd` can take: the pass stops before
    // starting one, so it says which at its start (D-474-1).
    let unread: Vec<&str> = [
        (JobKind::Diagnose, "diagnose"),
        (JobKind::Review, "review"),
        (JobKind::Behaviour, "behaviour review"),
        (JobKind::Verify, "verify"),
    ]
    .into_iter()
    .filter(|(kind, _)| !env.jobs.reads_result(*kind))
    .map(|(_, name)| name)
    .collect();
    if !unread.is_empty() {
        eprintln!(
            "yard: this run starts no {} job: their results need yardd, so it stops at the first",
            unread.join(", ")
        );
    }
    let main_checks = env
        .config
        .repos
        .get(&repo)
        .map(|repo| repo.main_checks.clone())
        .unwrap_or_default();
    let (deep_paths, ci_start, required_checks, environment_hints, docs, merge) =
        match env.config.repos.get(&repo) {
            Some(repo) => (
                repo.deep_paths.clone(),
                repo.ci_start(),
                repo.required_checks.clone(),
                repo.environment_hints.clone(),
                repo.docs.clone(),
                repo.merge_measure(),
            ),
            None => (
                Vec::new(),
                crate::config::Repo::default_ci_start(),
                Vec::new(),
                Vec::new(),
                crate::config::Docs::default(),
                crate::config::MergeMeasure::default(),
            ),
        };
    let store = env.store;
    let issued = move |word: &str| {
        !matches!(
            store.token_by_hash(&crate::service::actor::hash(word)),
            Ok(None)
        )
    };
    let redactor = Redactor::from_config(env.config, Box::new(issued));
    let github = Redacting {
        github: env.github,
        redactor: &redactor,
    };
    let conductor = Conductor {
        fresh: None,
        store: env.store,
        github: &github,
        jobs: env.jobs,
        git: env.git,
        config: conductor::Config {
            holder: holder.map_or_else(|| crate::service::holder(host), str::to_string),
            host: host.to_string(),
            lease: env.config.lease(),
            passes: env.config.jobs.state.join("passes"),
            deep_paths,
            ci_start,
            required_checks,
            main_checks,
            waits: env.config.waits,
            quota: env.config.quota.clone(),
            environment_hints,
            docs,
            merge,
            receipt_days: env
                .config
                .repos
                .get(&repo)
                .map_or(0, |repo| repo.receipt_days),
            pipelines: env.config.repo_pipelines(&repo),
            merge_check: env
                .config
                .repos
                .get(&repo)
                .and_then(|repo| repo.merge_check.clone()),
            migrations: env
                .config
                .repos
                .get(&repo)
                .and_then(|repo| repo.migrations.clone()),
            merge_lock_lease: env.config.merge_lock_lease(),
            pull_requests: env
                .config
                .repos
                .get(&repo)
                .map(|repo| repo.pull_requests.clone())
                .unwrap_or_default(),
            check_timeout: env.config.repos.get(&repo).map_or_else(
                || env.config.check_timeout(),
                |repo| env.config.repo_check_timeout(repo),
            ),
            pr_template: env.config.templates.pr(&repo).clone(),
            briefs: env.config.briefs_for(&repo),
            title_max: env.config.tickets.title_max,
            failed_test_pattern: env
                .config
                .repos
                .get(&repo)
                .and_then(|repo| repo.failed_test_pattern.clone()),
            second_review: env
                .config
                .repos
                .get(&repo)
                .and_then(|repo| repo.second_review_gate()),
        },
    };
    outcome(&conductor.run(ticket)?)
}

pub(crate) fn outcome(report: &Report) -> Result<Output, CliError> {
    let (mut value, text, code) = match &report.outcome {
        Outcome::Done => (json!({"outcome": "done"}), "done".to_string(), EXIT_DONE),
        Outcome::Wait { step, on } => {
            let on = waiting_on(on);
            let value = json!({"outcome": "wait", "step": step, "on": on});
            (value, format!("wait at {step}: {on}"), EXIT_WAIT)
        }
        Outcome::Park(park) => {
            let reason = word(&park.reason)?;
            let mut text = format!("park at {}: {reason}\n{}", park.step, park.seen);
            if !park.logs.is_empty() {
                text += &format!("\nlogs: {}", park.logs.join(", "));
            }
            (json!({"outcome": "park", "report": park}), text, EXIT_PARK)
        }
    };
    value["alerts"] = json!(report.alerts);
    let alerts = report
        .alerts
        .iter()
        .map(|round| format!("alert: round {round}\n"));
    Ok(Output {
        value,
        text: alerts.collect::<String>() + &text,
        code,
        raw: false,
        notes: Vec::new(),
    })
}

fn waiting_on(wait: &Wait) -> String {
    match wait {
        Wait::Pr(PrWait::StaleHead { seen, pushed }) => {
            format!("GitHub shows head {seen}, not the pushed {pushed}")
        }
        Wait::Pr(PrWait::NoChecks { .. }) => "the PR has no checks yet".to_string(),
        Wait::PrNotRead => "the PR was not read".to_string(),
        Wait::MergeRefused(message) => format!("GitHub refused the merge: {message}"),
        Wait::MergeHeld(held) => format!("a merge hold, {held}"),
        Wait::SecondReview(why) => format!("a second review, {why}"),
        Wait::ChecksPending => "checks are still running".to_string(),
        Wait::RateLimited(wait) => format!("GitHub's rate limit, for {}s", wait.as_secs()),
        Wait::Held(_, crate::ports::HeldBy::MergeLock { repo, holder }) => {
            format!("{holder} holds {repo}'s merge lock: one merge at a time")
        }
        Wait::Held(wait, _) => format!("yardd held the call, for {}s", wait.as_secs()),
        Wait::HostDown(host) => format!("the worker for {host} is not connected"),
        Wait::NoTools(host) => {
            format!("no tools version is installed on {host} yet: run `yard tools deploy <sha>`")
        }
        Wait::PassRunning => "another pass over the ticket is running on this host".to_string(),
        Wait::Rerun => "CI was asked to rerun the failed jobs".to_string(),
        Wait::FailedRunNotDone => "a failed run still has jobs running".to_string(),
        Wait::NoModel(why) => why.clone(),
        Wait::Quota(kind, out) => format!(
            "no entry of the {kind} list may run on quota: {}",
            out.join(", ")
        ),
        Wait::StaleConflict => {
            "GitHub still reports a conflict with main that is already merged".to_string()
        }
        Wait::MainRed(failed) => format!("main is red, and what fails is main's: {failed}"),
        Wait::Fenced => "review trust was turned on during the pass: the next pass reads \
                         the record again"
            .to_string(),
    }
}

/// `yard ticket hold`: set the named holds, or with `clear` remove them, or
/// every hold when none is named. A hold is set only on a ticket that is
/// not running.
fn hold(
    store: &Store,
    ticket: TicketId,
    until: Option<&str>,
    sighting: bool,
    issues: &[i64],
    clear: bool,
) -> Result<(), CliError> {
    let usage = |text: &str| Err(CliError::Usage(text.to_string()));
    let mut holds = Vec::new();
    match until {
        None => {}
        Some("") if clear => holds.push(Hold::Date {
            until: Timestamp(0),
        }),
        Some(day) => match crate::store::parse_day(day) {
            Some(until) if !clear => holds.push(Hold::Date { until }),
            Some(_) => return usage("--clear --until takes no day"),
            None => return usage(&format!("\"{day}\" is not a day: write YYYY-MM-DD")),
        },
    }
    if sighting {
        holds.push(Hold::Sighting);
    }
    for issue in issues {
        if *issue <= 0 {
            return usage(&format!("#{issue} is not an issue number"));
        }
        holds.push(Hold::Issue {
            issue: IssueNumber(*issue),
        });
    }
    if clear {
        if holds.is_empty() {
            store.clear_hold(ticket, None)?;
        }
        for hold in &holds {
            store.clear_hold(ticket, Some(hold))?;
        }
        return Ok(());
    }
    if holds.is_empty() {
        return usage("name a hold: --until <YYYY-MM-DD>, --sighting or --issue <n>; or --clear");
    }
    for hold in &holds {
        match store.hold(ticket, hold) {
            // Checked by the store in the transaction that inserts the hold.
            Err(StoreError::AlreadyClaimed { holder, .. }) => {
                return usage(&format!(
                    "{ticket} is running (claimed by {holder}): hold it once it stops"
                ));
            }
            other => other?,
        }
    }
    Ok(())
}

/// `yard ticket hold --merge-only`: set the ticket's merge hold, or clear
/// it with `clear` (move.md, section 3). Setting one on a `fixes_main`
/// ticket warns that main stays red until it is cleared.
fn merge_hold(
    store: &Store,
    ticket: TicketId,
    clear: bool,
    why: Option<&str>,
    by: &str,
) -> Result<Output, CliError> {
    store.set_merge_hold(ticket, !clear, by, why)?;
    let mut output = show(store, ticket)?;
    output.text = match clear {
        true => format!("{ticket}'s merge hold cleared by {by}\n{}", output.text),
        false => format!("{ticket}'s merge held by {by}\n{}", output.text),
    };
    if !clear && store.ticket(ticket)?.fixes_main {
        output.notes.push(format!(
            "{ticket} is marked as fixing main: while its merge is held, a red main stays red"
        ));
    }
    Ok(output)
}

/// A hold as `yard ticket show` prints it.
fn hold_line(hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("until {} UTC", &format_at(*until)[..10]),
        Hold::Sighting => "until the next sighting on its issue".to_string(),
        Hold::Issue { issue } => format!("until issue #{issue} closes"),
    }
}

fn show(store: &Store, id: TicketId) -> Result<Output, CliError> {
    let ticket = store.ticket(id)?;
    let blockers = store.open_blockers(id)?;
    let mut text = ticket_line(&ticket);
    let events = store.events(id)?;
    let events = events
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()?;
    let effective = conductor::Facts::fold(&events).tier(ticket.tier);
    // Where a close saved the unmerged work, until yardd deletes the ref.
    let mut saved = None;
    for event in &events {
        match event {
            Event::CloseSaved { reference, commit } => saved = Some((reference, commit)),
            Event::CloseSavedDeleted { .. } => saved = None,
            _ => {}
        }
    }
    text += &format!("\ntier: {effective}");
    if effective != ticket.tier {
        text += &format!(" (set {}, raised by the conductor)", ticket.tier);
    }
    text += &format!("\nfiled by: {}", ticket.filed_by);
    text += &format!("\nrevision: {}", ticket.revision);
    let priority = store.effective_priority(id)?;
    text += &format!("\npriority: {}", priority_text(&ticket, &priority));
    if let Some(issue) = ticket.github_issue {
        text += &format!("\nissue: #{issue}");
    }
    if ticket.internal {
        text += "\ninternal";
    }
    if !blockers.is_empty() {
        text += &format!("\nblocked by: {}", ids(&blockers));
    }
    if !ticket.labels.is_empty() {
        text += &format!("\nlabels: {}", ticket.labels.join(", "));
    }
    if let Some(milestone) = &ticket.milestone {
        text += &format!("\nmilestone: {milestone}");
    }
    if let Some(branch) = &ticket.branch {
        text += &format!("\nbranch: {branch}");
    }
    if ticket.rounds_before > 0 {
        text += &format!("\nrounds before yard: {}", ticket.rounds_before);
    }
    if ticket.diagnose_first {
        text += "\ndiagnose first";
    }
    if ticket.outside {
        text += "\noutside: its text came from a login not on the repo's team_logins";
    }
    if let Some(host) = &ticket.host_mark {
        text += &format!("\nmarked: host:{host}");
    }
    if ticket.run_mark {
        text += "\nrun: closed by hand, no lane";
    }
    for harness in &ticket.not_harness {
        text += &format!("\nmarked: not-harness:{harness}");
    }
    let holds = store.holds(id)?;
    for hold in &holds {
        text += &format!("\nheld {}", hold_line(hold));
    }
    let merge_hold = store.merge_hold(id)?;
    if let Some(hold) = &merge_hold {
        text += &format!(
            "\nmerge held by {} since {}: {}",
            hold.by,
            format_at(hold.since),
            hold.why
        );
    }
    // Why it waits now (worker.md section 6b).
    let waiting = store.open_wait(id)?;
    if let Some(waiting) = &waiting {
        text += &format!("\n{}", waiting.line());
        // A merge wait names its cause: a merge hold, a red release run or
        // a second review, and what it waits for.
        if let (Some(cause), "merge") = (&waiting.cause, waiting.reason.as_str()) {
            text += &format!(", cause {cause}");
            if let Some(detail) = &waiting.detail {
                text += &format!(": {detail}");
            }
        }
    }
    let spent = Spent::of(&store.jobs(id)?);
    if spent.jobs > 0 {
        text += &format!("\nspent: {}", spent.line());
    }
    if let Some((reference, commit)) = saved {
        text += &format!("\nsaved work: {reference} at {commit}");
    }
    if !ticket.body.is_empty() {
        text += &format!("\n\n{}", ticket.body);
    }
    if let Some(park) = store.open_park(id)? {
        text += &format!("\n\n{}", post_text(&park));
    }
    let note = store.ticket_note(id)?;
    if let Some(note) = &note {
        text += &format!(
            "\n\nNote, from the plan comment by {} ({}); not a decision:\n{}",
            note.author, note.url, note.text
        );
    }
    let mut value = serde_json::to_value(ticket)?;
    value["note"] = serde_json::to_value(&note)?;
    value["saved_work"] = match saved {
        Some((reference, commit)) => json!({ "ref": reference, "commit": commit }),
        None => Value::Null,
    };
    value["effective_tier"] = json!(effective);
    value["blocked_by"] = json!(blockers);
    value["holds"] = json!(holds);
    value["merge_hold"] = json!(merge_hold);
    value["spent"] = json!(spent);
    value["priority_effective"] = json!(priority.level);
    value["priority_from"] = json!(priority.from);
    value["waiting"] = waiting.map_or(Value::Null, |waiting| waiting.json());
    Output::new(value, text)
}

/// The days `yard flake list` counts recent sightings over.
const FLAKE_DAYS: i64 = 7;

/// `yard flake list`: each test seen flaky, with its flake ticket (marked
/// `closed` when it is), its sightings in the last [`FLAKE_DAYS`] days by
/// host, and its total.
fn flake_list(store: &Store) -> Result<Output, CliError> {
    let days = FLAKE_DAYS;
    let since = Timestamp(store.now().0 - days * 24 * 60 * 60 * 1000);
    let lines = store.flake_list(since)?;
    let mut text = format!("flaky tests, last {days} days");
    if lines.is_empty() {
        text += "\nno flakes seen";
    }
    for line in &lines {
        let ticket = match (line.ticket, line.closed) {
            (None, _) => "-".to_string(),
            (Some(ticket), false) => ticket.to_string(),
            (Some(ticket), true) => format!("{ticket} closed"),
        };
        let hosts: Vec<String> = line
            .hosts
            .iter()
            .map(|(host, seen)| format!("{host} {seen}"))
            .collect();
        let hosts = match hosts.is_empty() {
            true => "none recent".to_string(),
            false => hosts.join(", "),
        };
        text += &format!("\n{} {ticket}: {hosts}; {} in all", line.test, line.total);
    }
    let value: Vec<Value> = lines
        .iter()
        .map(|line| {
            json!({
                "test": line.test,
                "ticket": line.ticket,
                "closed": line.closed,
                "hosts": line.hosts.iter().map(|(host, seen)| (host.clone(), json!(seen)))
                    .collect::<serde_json::Map<String, Value>>(),
                "recent": line.recent(),
                "total": line.total,
            })
        })
        .collect();
    Output::new(json!({ "days": days, "flakes": value }), text)
}

/// `yard waits`: `held[]` over the last `days` days, as `GET /api/rounds`
/// gives it, with `unseen_secs` and `held_from`, then `blocked[]`, blocked
/// time by the ticket that blocks, with `blocked_from`. A window longer than
/// a record says since when it counts.
fn waits(store: &Store, days: u32) -> Result<Output, CliError> {
    if !(1..=90).contains(&days) {
        return Err(CliError::Usage(format!(
            "--days is {days}: it is from 1 to 90"
        )));
    }
    let since = Timestamp(store.now().0 - i64::from(days) * 24 * 60 * 60 * 1000);
    let report = store.held_report(since)?;
    let hours = |secs: i64| format!("{:.1}h", secs as f64 / 3600.0);
    let mut text = format!("where waiting went, last {days} days");
    if report.held_from > since {
        text += &format!(
            " (since {})",
            &crate::store::format_at(report.held_from)[..10]
        );
    }
    if report.held.is_empty() {
        text += "\nno waits recorded";
    }
    for line in &report.held {
        let on = line
            .host
            .as_ref()
            .map_or(String::new(), |host| format!(" on {host}"));
        text += &format!(
            "\n{}{on}: {} over {} tickets, median {}, p90 {}, at most {} at once, {} holding a lane",
            line.reason,
            hours(line.total_secs),
            line.tickets,
            hours(line.median_secs),
            hours(line.p90_secs),
            line.peak_tickets,
            hours(line.lane_secs),
        );
    }
    text += &format!("\nnot recorded: {}", hours(report.unseen_secs));
    let blocked = store.blocked_report(since)?;
    text += &format!("\n\nblocked on a ticket, last {days} days");
    if blocked.blocked_from > since {
        text += &format!(
            " (since {})",
            &crate::store::format_at(blocked.blocked_from)[..10]
        );
    }
    match blocked.blocked.is_empty() {
        true => text += "\nno ticket was blocked by another",
        false => text += "\nticket\tstate\ttickets\ttotal\tOnly blocker (upper bound)\ttitle",
    }
    for line in &blocked.blocked {
        text += &format!(
            "\n{}\t{}\t{}\t{}\t{}\t{}",
            line.ticket,
            line.state,
            line.tickets,
            hours(line.total_secs),
            hours(line.sole_secs),
            line.title,
        );
    }
    let value = json!({
        "days": days,
        "held": report.held,
        "unseen_secs": report.unseen_secs,
        "held_from": report.held_from.0,
        "blocked": blocked.blocked,
        "blocked_from": blocked.blocked_from.0,
    });
    Output::new(value, text)
}

/// `yard ticket ready`: each ticket's line and its priority, in start order,
/// with `started` on a ticket whose build has finished.
fn ready(
    ready: Vec<(Ticket, Effective)>,
    started: &BTreeSet<TicketId>,
    milestones: &BTreeMap<String, Vec<String>>,
) -> Result<Output, CliError> {
    // A bug with no milestone in a repo that has milestones is one nobody
    // has triaged yet (order.md, Amendment 2026-12-10).
    let untriaged = |ticket: &Ticket| {
        ticket.kind == TicketKind::Bug
            && ticket.milestone.as_deref().is_none_or(str::is_empty)
            && milestones.contains_key(&ticket.repo)
    };
    let text = ready
        .iter()
        .map(|(ticket, effective)| {
            let mut line = format!(
                "{}\t{}",
                ticket_line(ticket),
                priority_text(ticket, effective)
            );
            if started.contains(&ticket.id) {
                line += "\tstarted";
            }
            if untriaged(ticket) {
                line += "\tuntriaged";
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    let value = ready
        .iter()
        .map(|(ticket, effective)| {
            let mut value = serde_json::to_value(ticket)?;
            value["priority_effective"] = json!(effective.level);
            value["priority_from"] = json!(effective.from);
            value["started"] = json!(started.contains(&ticket.id));
            value["untriaged"] = json!(untriaged(ticket));
            Ok(value)
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()?;
    Output::new(value, text)
}

/// A ticket's priority in words: the level in effect, its own when that
/// differs, the ticket it inherits from, and who set its own level and why.
/// `urgent (own normal, inherits from t-5), set by surveyor: tests fail`.
fn priority_text(ticket: &Ticket, effective: &Effective) -> String {
    let mut text = effective.level.to_string();
    let mut notes = Vec::new();
    if effective.level != ticket.priority {
        notes.push(format!("own {}", ticket.priority));
    }
    if let Some(from) = effective.from {
        notes.push(format!("inherits from {from}"));
    }
    if !notes.is_empty() {
        text += &format!(" ({})", notes.join(", "));
    }
    if let Some(by) = &ticket.priority_by {
        text += &format!(", set by {by}");
        if let Some(why) = &ticket.priority_why {
            text += &format!(": {why}");
        }
    }
    text
}

/// `yard ticket list`: a line per ticket, with its labels when it has any,
/// so a ticket a self-improvement run filed shows `improve`.
fn tickets(tickets: Vec<Ticket>) -> Result<Output, CliError> {
    let text = tickets
        .iter()
        .map(|ticket| match ticket.labels.is_empty() {
            true => ticket_line(ticket),
            false => format!(
                "{}\tlabels: {}",
                ticket_line(ticket),
                ticket.labels.join(",")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(tickets, text)
}

fn ticket_line(ticket: &Ticket) -> String {
    let state = word(&ticket.state).unwrap_or_default();
    let kind = word(&ticket.kind).unwrap_or_default();
    let (id, repo, title) = (ticket.id, &ticket.repo, &ticket.title);
    format!("{id}\t{state}\t{kind}\t{repo}\t{title}")
}

fn event_line(event: &EventRow) -> String {
    let EventRow {
        seq,
        name,
        payload,
        at,
        ..
    } = event;
    format!("{seq}\t{}\t{name}\t{payload}", at.0)
}

fn ids(tickets: &[TicketId]) -> String {
    let names: Vec<String> = tickets.iter().map(TicketId::to_string).collect();
    names.join(", ")
}

/// The word a snake_case enum serializes to.
pub(crate) fn word<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    match serde_json::to_value(value)? {
        Value::String(word) => Ok(word),
        other => Ok(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    /// A helper's `YARD_DELEGATED` makes the CLI refuse writes and allow reads.
    #[test]
    fn a_delegated_job_may_read_and_is_refused_every_write() {
        let flag = std::ffi::OsStr::new("1");
        let parse = |args: &[&str]| {
            let mut full = vec!["yard"];
            full.extend(args);
            Cli::try_parse_from(full).unwrap().command
        };
        let write = parse(&["note", "t-1", "--text", "hi"]);
        let start = parse(&["activation", "stop", "3"]);
        let read = parse(&["read", "--for", "surveyor"]);
        let wait = parse(&["job", "wait", "7"]);
        for command in [&write, &start] {
            let error = delegated_refuses_writes(command, Some(flag)).unwrap_err();
            assert!(error.to_string().contains("YARD_DELEGATED"), "{error}");
            assert!(delegated_refuses_writes(command, None).is_ok());
        }
        for command in [&read, &wait] {
            assert!(delegated_refuses_writes(command, Some(flag)).is_ok());
        }
    }

    use std::cell::Cell;
    use std::path::Path;

    use super::*;
    use crate::config::testing;
    use crate::ports::PortError;
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::git::fake::FakeGit;
    use crate::ports::github::fake::FakeGitHub;
    use crate::ports::github::live::stub::{Reply, Stub, reply};
    use crate::ports::github::live::tests::key_file;
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::ports::job_runner::{JobHandle, JobOutput, JobResult, JobSpec, JobState, Pick};
    use crate::store::Cause;
    use crate::testing::TempDir;
    use crate::types::Timestamp;
    mod spec_gap_ruling;

    /// Clap builds the whole command tree on every parse, and a debug build
    /// gives each derived builder a frame as large as all its flags: before
    /// t-470 `Command`'s and `TicketCommand`'s took 1.8 MiB of a test
    /// thread's 2 MiB. `clippy::large_stack_frames` does not see derived
    /// code, so this holds the parse to 1.5 MiB. A variant with many flags
    /// keeps them in an `Args` struct, as `PostArgs` does, whose builder is
    /// a frame of its own. Over budget, the thread overflows and aborts the
    /// test binary, naming this thread.
    #[test]
    fn a_ticket_command_parses_in_a_bounded_stack() {
        const BUDGET: usize = 1536 * 1024;
        let parsed = std::thread::Builder::new()
            .name("cli parse stack budget".to_string())
            .stack_size(BUDGET)
            .spawn(|| {
                // The trait method, not `Cli::try_parse_from`: that one hops to
                // `on_parser_stack`'s own thread and would dodge the budget.
                <Cli as clap::Parser>::try_parse_from(["yard", "ticket", "show", "t-1"])
                    .map(|cli| cli.command)
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(matches!(
            parsed,
            Ok(Command::Ticket {
                command: TicketCommand::Show { .. }
            })
        ));
    }

    /// A quote of a line that still shows each of `open`, as a Verifier
    /// that keeps them open gives (D-203-1).
    fn quoted(open: &[FindingId]) -> Vec<(FindingId, crate::ports::job_runner::Quote)> {
        open.iter()
            .map(|id| {
                let quote = crate::ports::job_runner::Quote {
                    file: "src/lib.rs".to_string(),
                    line: format!("still broken {}", id.0),
                    why: "the fix's test does not reach it".to_string(),
                };
                (*id, quote)
            })
            .collect()
    }

    /// Building the root parser takes about 1.6 MiB of stack in a debug build,
    /// most of the 2 MiB a test thread has by default (t-493). `Cli::try_parse_from` and
    /// `Cli::command` build it on their own thread, so a caller with a
    /// 256 KiB stack, an eighth of a test thread's, parses and gets the
    /// command; a new root `Command` variant grows only the parser's stack.
    #[test]
    fn the_parser_builds_on_its_own_stack_not_the_callers() {
        let small = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(|| {
                let cli = Cli::try_parse_from(["yard", "--config", "c", "ticket", "list"]).unwrap();
                assert!(matches!(cli.command, Command::Ticket { .. }));
                assert!(Cli::try_parse_from(["yard", "no-such-command"]).is_err());
                assert!(Cli::command().find_subcommand("ticket").is_some());
            })
            .unwrap();
        small.join().unwrap();
    }

    /// Console 43: `post --file` stores the files and puts them on the post,
    /// a refused one posts nothing, and the client's chunked upload and
    /// `file get` carry the bytes whole.
    #[test]
    fn post_file_stores_reads_and_gets_its_files() {
        let mut world = World::new("cli-files");
        for host in world.config.hosts.values_mut() {
            host.disks.push(crate::gauges::DiskFloor {
                path: world.dir.to_path_buf(),
                min_free_gb: 0,
            });
        }
        let page = world.dir.join("page.html");
        std::fs::write(&page, "<p>hi</p>").unwrap();
        let bad = world.dir.join("bad.txt");
        std::fs::write(&bad, b"a\0b").unwrap();
        let post = |file: &Path| {
            let file = file.to_str().unwrap();
            let args = [
                "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "x",
                "--file", file,
            ];
            world.yard(&args)
        };
        let error = post(&bad).unwrap_err().to_string();
        assert!(error.contains("bad.txt"), "{error}");
        let none = world.yard(&["read", "--for", "owner"]).unwrap();
        assert_eq!(none.value, json!([]));

        let posted = post(&page).unwrap();
        let read = world.yard(&["read", "--for", "owner"]).unwrap();
        assert_eq!(read.value[0]["files"][0]["name"], json!("page.html"));
        assert_eq!(read.value[0]["files"][0]["kind"], json!("html"));
        let lines: Vec<&str> = read.text.lines().collect();
        assert!(lines[1].starts_with("file\t"), "{}", read.text);
        assert!(lines[1].ends_with("\thtml\t9\tpage.html"), "{}", read.text);

        // The client's path: chunks up, parts down, through `execute`.
        let mut ask = |command: Command, stdin: String| {
            let mut command = command;
            set_by(&mut command, "surveyor", true);
            world.yard_command(&command, &stdin)
        };
        let big = world.dir.join("big.csv");
        let bytes = b"a,b\n".repeat(300_000);
        std::fs::write(&big, &bytes).unwrap();
        let id = file::upload(&big, None, &mut ask).unwrap();
        let out = world.dir.join("out.csv");
        file::get(id, &out, None, &mut ask).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), bytes);
        assert_eq!(posted.value["sender"], json!("surveyor"));

        // Bytes cut after the row was made are an error, and the output
        // keeps what it held.
        let hash = world.store.file(id).unwrap().unwrap().hash;
        let stored = world.store.files_dir().unwrap().join(hash);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&stored)
            .unwrap()
            .set_len(1_000)
            .unwrap();
        let error = file::get(id, &out, None, &mut ask).unwrap_err().to_string();
        assert!(error.contains("1000 bytes of the 1200000"), "{error}");
        assert_eq!(std::fs::read(&out).unwrap(), bytes);
    }

    /// descriptions.md section 7: `yard ticket template` prints the
    /// directory's `ticket.md` with no `--repo`, and with one that names
    /// none of its own.
    #[test]
    fn ticket_template_prints_the_ticket_md() {
        let mut world = World::new("ticket-template");
        let shipped = crate::templates::SHIPPED_TICKET.trim_end();
        let shown = world.yard(&["ticket", "template"]).unwrap();
        assert_eq!(shown.text, shipped);
        let repo = ["ticket", "template", "--repo", "example/widgets"];
        assert_eq!(world.yard(&repo).unwrap().text, shipped);
        assert!(
            world
                .yard(&["ticket", "template", "--repo", "no/such"])
                .is_err()
        );

        // A repo that names its own gets it; the directory's is unchanged.
        std::fs::write(world.dir.join("own.md"), "## Why\n\nSay why.\n").unwrap();
        let path = world.dir.join("yard.toml");
        let text = testing::text("yard.db").replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nticket_template = \"own.md\"\n",
            1,
        );
        std::fs::write(&path, text).unwrap();
        world.config = Config::load(&path).unwrap();
        assert_eq!(world.yard(&repo).unwrap().text, "## Why\n\nSay why.");
        assert_eq!(world.yard(&["ticket", "template"]).unwrap().text, shipped);
    }

    /// worker.md 6b: `yard ticket show` gives the ticket's open wait row,
    /// in its text and as `waiting` in its JSON; null with none open.
    #[test]
    fn ticket_show_gives_why_the_ticket_waits_now() {
        let world = World::new("show-waiting");
        let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
        world.store.start_yardd_run().unwrap();
        world.store.yardd_ticked().unwrap();
        let waiting = crate::store::Waiting::new(crate::store::Reason::LaneCap)
            .on("lane-host")
            .cause("unplaced")
            .detail("lanes are full");
        world.store.wait_set(id, &waiting).unwrap();

        let shown = world.yard(&["ticket", "show", &id.to_string()]).unwrap();
        assert!(
            shown
                .text
                .contains("\nwaiting: lane_cap on lane-host since 1970-01-01T00:00Z"),
            "{}",
            shown.text
        );
        assert_eq!(
            world.value(&["ticket", "show", &id.to_string(), "--json"])["waiting"],
            json!({
                "reason": "lane_cap",
                "host": "lane-host",
                "cause": "unplaced",
                "detail": "lanes are full",
                "since": 1_000,
            })
        );

        world.store.wait_end(id).unwrap();
        let shown = world.yard(&["ticket", "show", &id.to_string()]).unwrap();
        assert!(!shown.text.contains("waiting:"), "{}", shown.text);
        assert_eq!(
            world.value(&["ticket", "show", &id.to_string(), "--json"])["waiting"],
            Value::Null
        );
    }

    /// `yard waits`: each reason and host's time, the time not recorded,
    /// and since when it counts when the window is longer than the record.
    #[test]
    fn yard_waits_says_where_waiting_went() {
        const DAY: Duration = Duration::from_secs(24 * 60 * 60);
        let world = World::new("waits");
        world.clock.advance(DAY * 10);
        let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
        world.store.start_yardd_run().unwrap();
        world.store.yardd_ticked().unwrap();
        let shown = world.yard(&["waits"]).unwrap().text;
        assert!(shown.contains("\nno waits recorded"), "{shown}");

        let job_cap = crate::store::Waiting::new(crate::store::Reason::JobCap)
            .on("lane-host")
            .cause("placed")
            .holding(true);
        world.store.wait_set(id, &job_cap).unwrap();
        world.clock.advance(Duration::from_secs(1800));
        let shown = world.yard(&["waits", "--days", "1"]).unwrap().text;
        assert_eq!(
            shown,
            "where waiting went, last 1 days (since 1970-01-11)\n\
             job_cap on lane-host: 0.5h over 1 tickets, median 0.5h, p90 0.5h, \
             at most 1 at once, 0.5h holding a lane\n\
             not recorded: 0.0h\n\
             \n\
             blocked on a ticket, last 1 days\n\
             no ticket was blocked by another"
        );
        let value = world.value(&["waits", "--days", "1", "--json"]);
        assert_eq!(value["held"][0]["reason"], "job_cap");
        assert_eq!(value["held"][0]["total_secs"], 1800);
        assert_eq!(value["unseen_secs"], 0);
        assert_eq!(value["held_from"], world.store.now().0 - 1_800_000);

        // A week back takes in no run before this one: it counts from it.
        let shown = world.yard(&["waits"]).unwrap().text;
        assert!(
            shown.starts_with("where waiting went, last 7 days (since 1970-01-11)"),
            "{shown}"
        );
        for days in ["0", "91"] {
            assert!(world.yard(&["waits", "--days", days]).is_err(), "{days}");
        }
    }

    /// `yard waits`: the second table, blocked time by the ticket that
    /// blocks, with since when it counts and `blocked[]` in `--json`.
    #[test]
    fn yard_waits_gives_blocked_time_by_the_ticket_that_blocks() {
        let world = World::new("waits-blocked");
        let blocker = crate::store::testing::ticket(&world.store, "blocker", &[]).id;
        crate::store::testing::ticket(&world.store, "waiting", &[blocker]);
        world.clock.advance(Duration::from_secs(3600));
        let shown = world.yard(&["waits"]).unwrap().text;
        let table = shown.split("\n\n").nth(1).unwrap();
        assert_eq!(
            table,
            format!(
                "blocked on a ticket, last 7 days (since 1970-01-01)\n\
                 ticket\tstate\ttickets\ttotal\tOnly blocker (upper bound)\ttitle\n\
                 {blocker}\topen\t1\t1.0h\t1.0h\tblocker"
            )
        );
        let value = world.value(&["waits", "--json"]);
        assert_eq!(value["blocked"][0]["ticket"], blocker.to_string());
        assert_eq!(value["blocked"][0]["sole_secs"], 3600);
        assert_eq!(value["blocked_from"], 1_000);
    }

    /// The root parser's own build fits in a quarter of [`PARSER_STACK`]. This
    /// builds clap's tree with clap's own functions, not `Cli::command`, which
    /// would build it on the 32 MiB thread, and parses on the same small stack.
    /// It replaces the old budget of 1.8 MB, which guarded the caller's stack:
    /// the callers no longer build the parser, so what needs guarding is the
    /// margin of the reserved stack. Measured in a debug build (t-493): the
    /// build and a parse peak at about 1.6 MiB, so a quarter is 5 times
    /// that. When this overflows, the tree has grown past what 32 MiB is
    /// meant to cover: raise [`PARSER_STACK`] with it.
    #[test]
    fn the_command_tree_builds_in_a_quarter_of_the_parser_stack() {
        std::thread::Builder::new()
            .stack_size(PARSER_STACK / 4)
            .spawn(|| {
                <Cli as clap::CommandFactory>::command().debug_assert();
                let cli =
                    <Cli as Parser>::try_parse_from(["yard", "--config", "c", "ticket", "list"])
                        .unwrap();
                assert!(matches!(cli.command, Command::Ticket { .. }));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// The three tests that overflowed a Linux debug test thread (t-493) pass
    /// with the parser thread at half its stack, 16 MiB, so the margin is
    /// shown on every CI host, Linux included. Each runs alone in a child of
    /// this test binary, with [`PARSER_STACK_TEST_VAR`] set. The control runs
    /// one at 256 KiB, below the 1.6 MiB the build needs, and it must fail:
    /// that shows the child honours the variable, so the passes above are at
    /// 16 MiB and not at the default.
    #[test]
    fn the_overflowing_network_api_tests_pass_at_half_the_parser_stack() {
        const TESTS: [&str; 3] = [
            "service::console::tests::command::the_network_api_answers_each_command_as_the_socket_does",
            "worker::tests::park_bundle::a_remote_hosts_bundle_comes_back_over_the_network_api",
            "cli::tests::run_wires_the_live_adapters_from_the_config",
        ];
        let run = |test: &str, stack: usize| {
            crate::testing::command(std::env::current_exe().unwrap())
                .args(["--exact", test, "--test-threads", "1"])
                .env(PARSER_STACK_TEST_VAR, stack.to_string())
                .env(
                    crate::testing::YARD_TEST_BINARY,
                    crate::testing::handed(crate::testing::yard_binary()),
                )
                .output()
                .unwrap()
        };
        let control = run(TESTS[1], 256 << 10);
        assert!(
            !control.status.success(),
            "{} at 256 KiB passed, so the variable is not read",
            TESTS[1]
        );
        for test in TESTS {
            let output = run(test, PARSER_STACK / 2);
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{test} at 16 MiB:\n{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    /// `yard flake list` gives each test seen flaky with its ticket, marked
    /// `closed` when it is, or `-`, its sightings in the window by host, and its total, most first.
    #[test]
    fn yard_flake_list_gives_each_flaky_test_by_host_most_first() {
        const DAY: Duration = Duration::from_secs(24 * 60 * 60);
        let world = World::new("flake-list");
        let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
        let seen = |test: &str, host: &str| {
            let payload = json!({"test": test, "commit": "c1", "host": host, "source": "local"});
            world
                .store
                .append_event(id, "flake.seen", &payload)
                .unwrap();
        };
        assert!(
            world
                .yard(&["flake", "list"])
                .unwrap()
                .text
                .ends_with("\nno flakes seen")
        );
        seen("widgets::old", "box");
        world.clock.advance(DAY * 10);
        seen("widgets::a", "box");
        seen("widgets::b", "box");
        seen("widgets::b", "ci");
        let flake = crate::store::testing::ticket(&world.store, "Flaky test: widgets::b", &[]).id;
        let old = crate::store::testing::ticket(&world.store, "Flaky test: widgets::old", &[]).id;
        world.store.close_ticket(old).unwrap();

        let shown = world.yard(&["flake", "list"]).unwrap().text;

        assert_eq!(
            shown,
            format!(
                "flaky tests, last 7 days\n\
                 widgets::b {flake}: box 1, ci 1; 2 in all\n\
                 widgets::a -: box 1; 1 in all\n\
                 widgets::old {old} closed: none recent; 1 in all"
            )
        );
        let value = world.value(&["flake", "list", "--json"]);
        assert_eq!(value["flakes"][0]["hosts"]["ci"], 1);
        assert_eq!(value["flakes"][0]["total"], 2);
        assert_eq!(value["flakes"][0]["closed"], false);
        assert_eq!(value["flakes"][2]["closed"], true);
    }

    /// A temp directory with a config file and its database, the fakes, and
    /// a clock the test controls.
    struct World {
        dir: TempDir,
        config: Config,
        store: Store,
        github: FakeGitHub,
        jobs: FakeJobRunner,
        git: FakeGit,
        clock: Arc<FakeClock>,
    }

    impl World {
        fn new(name: &str) -> World {
            let dir = temp_dir(name);
            let path = dir.join("yard.toml");
            std::fs::write(&path, testing::text("yard.db")).unwrap();
            let config = Config::load(&path).unwrap();
            let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
            World {
                store: Store::open(&config.database, clock.clone()).unwrap(),
                clock,
                config,
                dir,
                github: FakeGitHub::new(),
                jobs: FakeJobRunner::new(),
                git: FakeGit::new(),
            }
        }

        fn yard(&self, args: &[&str]) -> Result<Output, CliError> {
            self.yard_with_stdin(args, "")
        }

        /// `args` run as `caller`, whom yardd would name from the token.
        fn yard_as(&self, caller: &str, args: &[&str]) -> Result<Output, CliError> {
            let store = Store::open(&self.config.database, self.clock.clone())
                .unwrap()
                .with_caller(caller);
            let env = Env {
                store: &store,
                config: &self.config,
                github: &self.github,
                jobs: &self.jobs,
                git: &self.git,
            };
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            let cli = Cli::try_parse_from(args).unwrap();
            execute(&cli.command, &env, &mut "".as_bytes())
        }

        fn yard_command(&self, command: &Command, stdin: &str) -> Result<Output, CliError> {
            let env = Env {
                store: &self.store,
                config: &self.config,
                github: &self.github,
                jobs: &self.jobs,
                git: &self.git,
            };
            execute(command, &env, &mut stdin.as_bytes())
        }

        /// `args` run from activation `id` of `role`, as yardd serves a
        /// call made with its token.
        fn yard_in(&self, id: i64, role: &str, args: &[&str]) -> Result<Output, CliError> {
            let store = Store::open(&self.config.database, self.clock.clone())
                .unwrap()
                .with_caller(role)
                .with_activation(id, role);
            let env = Env {
                store: &store,
                config: &self.config,
                github: &self.github,
                jobs: &self.jobs,
                git: &self.git,
            };
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            let cli = Cli::try_parse_from(args).unwrap();
            execute(&cli.command, &env, &mut "".as_bytes())
        }

        /// Give `flywheel` activations: a charter, a model and a budget.
        fn activate_flywheel(&mut self) {
            let charter = self.dir.join("charter.md");
            std::fs::write(&charter, "# Flywheel\n\nLand tickets.\n").unwrap();
            let path = self.dir.join("yard.toml");
            let text = std::fs::read_to_string(&path).unwrap()
                + &format!(
                    "\n[roles.flywheel]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
                     model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
                    charter.display().to_string()
                );
            std::fs::write(&path, text).unwrap();
            self.config = Config::load(&path).unwrap();
        }

        /// A running activation of `flywheel` on a note of its own, whose
        /// `seen_at` is now; the clock then moves on a second. Needs
        /// [`World::activate_flywheel`].
        fn activation(&self) -> i64 {
            let id = self.activation_now();
            self.clock.advance(std::time::Duration::from_secs(1));
            id
        }

        /// [`World::activation`] with the clock left where it is, so what
        /// follows shares its millisecond.
        fn activation_now(&self) -> i64 {
            let note = self.value(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
            ]);
            let subject = crate::store::Subject::parse(&format!("post:{}", note["id"])).unwrap();
            let store = Store::open(&self.config.database, self.clock.clone())
                .unwrap()
                .with_routing(self.config.park_routing());
            let id = store
                .start_activation("flywheel", subject, "owner")
                .unwrap()
                .id;
            let started = crate::store::Started {
                key: format!("A-{id}"),
                ..crate::store::Started::default()
            };
            store.mark_running(id, &started).unwrap();
            id
        }

        fn yard_with_stdin(&self, args: &[&str], stdin: &str) -> Result<Output, CliError> {
            let env = Env {
                store: &self.store,
                config: &self.config,
                github: &self.github,
                jobs: &self.jobs,
                git: &self.git,
            };
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            let cli = Cli::try_parse_from(args).unwrap();
            execute(&cli.command, &env, &mut stdin.as_bytes())
        }

        fn value(&self, args: &[&str]) -> Value {
            self.yard(args).unwrap().value
        }

        fn new_ticket(&self, title: &str, more: &[&str]) -> Value {
            let new = [
                "ticket",
                "new",
                "--repo",
                "example/widgets",
                "--title",
                title,
            ];
            self.value(&[&new[..], more].concat())
        }
    }

    /// A dir of the test's own, removed when the guard drops, pass or fail.
    fn temp_dir(name: &str) -> TempDir {
        let dir = TempDir::new("cli", name);
        // A check run under `dir` must not start the machine's sccache.
        crate::ports::job_runner::live::no_rustc_wrapper(&dir);
        dir
    }

    /// Review `bodies` on `ticket` under a claim, as a first review would,
    /// and return the findings' ids.
    fn reviewed(world: &World, ticket: TicketId, bodies: &[String]) -> Vec<FindingId> {
        use crate::store::{Held, ReviewKind};
        use crate::types::CommitSha;

        let store = &world.store;
        let held = Held {
            ticket,
            holder: "lane-a",
            lease: Duration::from_secs(60),
        };
        store.claim(ticket, "lane-a", held.lease).unwrap();
        let run = store.start_run(ticket, "lane-host").unwrap();
        let job = store.new_job(run, ticket, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let bodies: Vec<(String, Cause)> = bodies
            .iter()
            .map(|body| (body.clone(), Cause::Implementation))
            .collect();
        let (_, findings) = store
            .record_review(
                held,
                ReviewKind::Code,
                &commit,
                job,
                &bodies,
                |review, ids| {
                    Event::Reviewed {
                        node: None,
                        job,
                        review,
                        commit: commit.clone(),
                        findings: ids.to_vec(),
                        kind: ReviewKind::Code,
                        causes: vec![Cause::Implementation; ids.len()],
                    }
                    .to_row()
                },
            )
            .unwrap();
        findings
    }

    /// `yard settle` refuses a finding of another ticket and one already
    /// closed, writing nothing; it takes an open finding no verify held.
    /// `yard role mark`: `--list` prints the set; with no flag it prints the
    /// role's mark, the same derived one each time; one flag keeps the other
    /// part and stores the pair; a taken pair names its holder; an unknown
    /// name is refused.
    #[test]
    fn role_mark_lists_prints_sets_and_refuses_a_taken_pair_or_an_unknown_name() {
        let world = World::new("role-mark");
        let roles = world.config.role_names();
        let (one, two) = (roles[0], roles[1]);
        let list = world.yard(&["role", "mark", "--list"]).unwrap();
        assert!(list.text.starts_with("glyphs:\n  circle"), "{}", list.text);
        assert!(list.text.contains("colours:\n  crimson"), "{}", list.text);
        assert_eq!(list.value["glyphs"].as_array().unwrap().len(), 24);
        let shown = world.value(&["role", "mark", "--role", one]);
        assert_eq!(world.value(&["role", "mark", "--role", one]), shown);
        assert_eq!(shown["picked"], false);
        let colour = shown["mark"]["colour"].as_str().unwrap().to_string();
        let glyph = if shown["mark"]["glyph"] == "star" {
            "moon"
        } else {
            "star"
        };
        let set = world
            .yard(&["role", "mark", "--role", one, "--glyph", glyph])
            .unwrap();
        assert_eq!(
            set.value["new"],
            serde_json::json!({"glyph": glyph, "colour": colour})
        );
        let now = world.value(&["role", "mark", "--role", one]);
        assert_eq!(
            (&now["mark"], &now["picked"]),
            (&set.value["new"], &Value::Bool(true))
        );
        let taken = world
            .yard(&[
                "role", "mark", "--role", two, "--glyph", glyph, "--colour", &colour,
            ])
            .unwrap_err()
            .to_string();
        assert!(taken.contains(one), "{taken}");
        for flag in [
            ["--glyph", "blob"],
            ["--colour", "yellow"],
            ["--glyph", "owner"],
        ] {
            let refused = world
                .yard(&["role", "mark", "--role", two, flag[0], flag[1]])
                .unwrap_err()
                .to_string();
            assert!(refused.contains(flag[1]), "{refused}");
        }
    }

    /// `yard role picture`: a file is told by its bytes, not its name; a
    /// wrong type, an SVG, a file over 512 KB and one outside the pixel
    /// bounds are refused and store nothing; `--clear` clears; only a
    /// configured role's own name.
    #[test]
    fn role_picture_sets_by_the_bytes_and_refuses_a_bad_file_storing_nothing() {
        use crate::store::picture_samples::{SVG, gif, jpeg, png};
        let world = World::new("role-picture");
        let role = world.config.role_names()[0].to_string();
        let file = |name: &str, bytes: &[u8]| {
            let path = world.dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_str().unwrap().to_string()
        };
        let picture = |path: &str| world.yard(&["role", "picture", path, "--by", &role]);
        // A PNG named .gif is a PNG.
        let set = picture(&file("face.gif", &png(128, 128))).unwrap();
        assert_eq!(set.value["type"], "image/png", "{}", set.text);
        let stored = world.store.picture(&role).unwrap().unwrap();
        let mut large = png(200, 200);
        large.resize(crate::store::PICTURE_MAX_BYTES + 1, 0);
        for (name, bytes, why) in [
            ("face.png", gif(), "PNG, JPEG or WebP"),
            ("face.png", SVG.to_vec(), "SVG"),
            ("face.svg", SVG.to_vec(), "SVG"),
            ("big.png", large, "512 KB"),
            ("small.jpg", jpeg(40, 40), "40 by 40"),
            ("wide.png", png(1500, 300), "1500 by 300"),
        ] {
            let refused = picture(&file(name, &bytes)).unwrap_err().to_string();
            assert!(refused.contains(why), "{name}: {refused}");
            assert_eq!(world.store.picture(&role).unwrap().as_ref(), Some(&stored));
        }
        // The bytes as the socket carries them: base64 on stdin.
        let path = file("face.jpg", &jpeg(100, 100));
        let cli = Cli::try_parse_from(["yard", "role", "picture", &path, "--by", &role]).unwrap();
        let sent = request(&cli.command).unwrap();
        assert!(matches!(
            &sent.command,
            Command::Role { command: RoleCommand::Picture { file: Some(file), .. } } if file.as_os_str() == "-"
        ));
        world
            .yard_with_stdin(&["role", "picture", "-", "--by", &role], &sent.stdin)
            .unwrap();
        assert_eq!(
            world.store.picture(&role).unwrap().unwrap().bytes,
            jpeg(100, 100)
        );
        // A file over the limit is refused before it is sent.
        let mut large = jpeg(100, 100);
        large.resize(crate::store::PICTURE_MAX_BYTES + 1, 0);
        let path = file("large.jpg", &large);
        let cli = Cli::try_parse_from(["yard", "role", "picture", &path, "--by", &role]).unwrap();
        assert!(
            request(&cli.command)
                .unwrap_err()
                .to_string()
                .contains("512 KB")
        );
        // A name that is no role, the owner's included, sets nothing.
        for name in ["owner", "nobody"] {
            let refused = world
                .yard(&["role", "picture", &path, "--by", name])
                .unwrap_err()
                .to_string();
            assert!(refused.contains("not a configured role"), "{refused}");
            assert_eq!(world.store.picture(name).unwrap(), None);
        }
        let cleared = world
            .yard(&["role", "picture", "--clear", "--by", &role])
            .unwrap();
        assert_eq!(cleared.value["cleared"], true);
        assert_eq!(world.store.picture(&role).unwrap(), None);
        let args = ["yard", "--config", "unused.toml", "role", "picture"];
        assert!(Cli::try_parse_from(args).is_err(), "a file or --clear");
    }

    #[test]
    fn yard_url_decides_without_a_config_and_for_gh_token_only_with_one() {
        let text = testing::text("yard.db").replacen(
            "[client]\n",
            "[client]\nurl = \"https://config.example.ts.net\"\n",
            1,
        );
        let with = Config::parse(&text, Path::new("/nonexistent")).unwrap();
        let without = Config::parse(&testing::text("yard.db"), Path::new("/nonexistent")).unwrap();
        let env = || Some("https://env.example.ts.net".to_string());
        let status = Command::Status {
            role: None,
            doing: None,
            waiting: Vec::new(),
        };
        let gh_token = Command::GhToken {
            repo: "example/widgets".to_string(),
            workflows: false,
            read_only: false,
            job: None,
        };
        let url = |config: Option<&Config>, command: &Command, env: Option<String>| {
            api_url(config, command, env)
        };
        // No config: the environment's address, for every command.
        assert_eq!(url(None, &status, env()).as_deref(), env().as_deref());
        // A config named: an ordinary command goes where the config says, or
        // to the socket, never to YARD_URL.
        assert_eq!(
            url(Some(&with), &status, env()).as_deref(),
            Some("https://config.example.ts.net")
        );
        assert_eq!(url(Some(&without), &status, env()), None);
        // gh-token, which the credential helper asks, takes YARD_URL first.
        assert_eq!(
            url(Some(&with), &gh_token, env()).as_deref(),
            env().as_deref()
        );
        assert_eq!(
            url(Some(&with), &gh_token, None).as_deref(),
            Some("https://config.example.ts.net")
        );
        assert_eq!(url(Some(&without), &gh_token, Some(String::new())), None);
    }

    #[test]
    fn the_cli_asks_the_client_url_when_the_config_sets_one() {
        let (url, api) = crate::worker::tests::fake_api("from the network API");
        let text = testing::text("yard.db").replacen(
            "[client]\n",
            &format!("[client]\nurl = {url:?}\n"),
            1,
        );
        let config = Config::parse(&text, Path::new("/nonexistent")).unwrap();
        let request = Request {
            command: Command::Status {
                role: None,
                doing: None,
                waiting: Vec::new(),
            },
            stdin: String::new(),
            token: Some("yard_lane_x".to_string()),
        };
        // The socket does not exist: only the URL can answer.
        let output = send(Some(&config), &request).unwrap();
        assert_eq!(output.text, "from the network API");
        let sent = api.join().unwrap();
        assert!(sent.starts_with("POST /v1/command "), "{sent}");
        assert!(sent.contains("Bearer yard_lane_x"), "{sent}");
        assert!(
            !sent.contains("\"token\""),
            "the token went in the body: {sent}"
        );
    }

    #[test]
    fn settle_refuses_a_closed_finding_or_another_tickets() {
        let world = World::new("settle-refused");
        world.new_ticket("a", &[]);
        world.new_ticket("b", &[]);
        let (store, id) = (&world.store, TicketId(1));
        let mine = reviewed(&world, id, &["off by one".to_string(), "typo".to_string()]);
        let theirs = reviewed(&world, TicketId(2), &["leak".to_string()]);
        let settle = |ids: &[String]| {
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            let args = [
                &["settle", "t-1", "--by", "flywheel"][..],
                &ids,
                &["--text", "Not a defect."],
            ];
            world.yard(&args.concat())
        };
        let id_text = |id: FindingId| id.0.to_string();

        settle(&[id_text(mine[0])]).unwrap();
        let before = store.events(id).unwrap().len();
        for stray in [mine[0], theirs[0]] {
            let error = settle(&[id_text(mine[1]), id_text(stray)]).unwrap_err();
            assert!(
                error.to_string().contains("is not an open finding"),
                "{error}"
            );
            assert_eq!(store.events(id).unwrap().len(), before);
            assert_eq!(store.open_findings(id).unwrap()[0].id, mine[1]);
            assert_eq!(store.decisions(id).unwrap().len(), 1);
        }
        assert_eq!(store.open_findings(TicketId(2)).unwrap().len(), 1);
    }

    /// Run passes until the ticket stops at something other than GitHub
    /// catching up with a push: each pushed commit's checks go green.
    fn drive(world: &World) -> Output {
        drive_ticket(world, TicketId(1))
    }

    /// [`drive`] for `ticket`.
    fn drive_ticket(world: &World, ticket: TicketId) -> Output {
        use crate::ports::github::CheckState;
        use crate::types::{CommitSha, PrNumber};

        let name = ticket.to_string();
        for _ in 0..20 {
            let args = ["run", &name, "--host", "lane-host", "--holder", "lane-a"];
            let output = world.yard(&args).unwrap();
            if output.code != EXIT_WAIT || output.value["step"] != "wait_ci" {
                return output;
            }
            let events = world.store.events(ticket).unwrap();
            let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
            let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
            let opened = events.iter().rev().find(|e| e.name == "open_pr.done");
            let pr = opened.map_or(1, |e| e.payload["pr"].as_i64().unwrap());
            let green = FakeGitHub::snapshot(&commit, CheckState::Passed);
            world.github.set_pr(PrNumber(pr), green).unwrap();
        }
        panic!("the ticket did not stop in twenty passes");
    }

    /// A ticket whose review found `bodies`, driven to the `round_limit`
    /// park. Each verify closes every open finding and adds `bodies` again,
    /// so no finding is left open twice; the last verify's open ids are
    /// returned.
    fn parked_on_round_limit(name: &str, bodies: &[&str]) -> (World, Vec<i64>) {
        let world = World::new(name);
        world.new_ticket("Work", &[]);
        let findings: Vec<String> = bodies.iter().map(|body| body.to_string()).collect();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: findings
                .iter()
                .map(|body| (body.clone(), Cause::Implementation))
                .collect(),
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        for _ in 0..5 {
            let verify = JobOutput::Verify {
                quotes: Vec::new(),
                reading: None,
                open: Vec::new(),
                new: findings.clone(),
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK);
        assert_eq!(park.value["report"]["reason"], "round_limit");
        let count = bodies.len() as i64;
        (world, (5 * count + 1..=6 * count).collect())
    }

    /// Two verifies that leave the review's finding open park the ticket
    /// `finding_stuck`, and `seen` carries the finding's first stored line
    /// after its id.
    #[test]
    fn a_finding_two_verifies_leave_open_parks_with_its_first_line() {
        let world = World::new("finding-stuck");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one\nin the loop".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        for _ in 0..2 {
            let verify = JobOutput::Verify {
                quotes: quoted(&[FindingId(1)]),
                reading: None,
                open: vec![FindingId(1)],
                new: Vec::new(),
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK);
        let report = &park.value["report"];
        assert_eq!(report["reason"], "finding_stuck");
        assert_eq!(report["step"], "verify");
        assert_eq!(
            report["seen"],
            "findings 2 verifies in a row left open:\n1 off by one"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().payload["seen"], report["seen"]);
    }

    /// A ticket whose verify held its one finding for surveyor, driven to the
    /// `surveyor` park.
    fn parked_on_surveyor(name: &str) -> World {
        let world = World::new(name);
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("doc line a user sees".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: quoted(&[FindingId(1)]),
            reading: None,
            open: vec![FindingId(1)],
            new: Vec::new(),
            surveyor: vec![FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        assert_eq!(park.value["report"]["reason"], "surveyor");
        world
    }

    fn fix_briefs(world: &World) -> Vec<String> {
        let started = world.jobs.started().into_iter();
        started
            .filter(|spec| spec.kind == JobKind::Fix)
            .map(|spec| spec.brief)
            .collect()
    }

    /// A ticket marked `fixes_main` on a red main, in milestone `v1`, whose
    /// review gives `findings`, with those at the places in `blocks_main`
    /// marked as leaving main red.
    fn red_main_fix(name: &str, findings: &[(&str, Cause)], blocks_main: &[usize]) -> World {
        let world = World::new(name);
        world.new_ticket(
            "Fix main",
            &["--by", "surveyor", "--fixes-main", "--why", "x fails"],
        );
        world.store.set_milestone(TicketId(1), Some("v1")).unwrap();
        world.github.set_main_red("main-1", &["ci"]);
        let review = JobOutput::Review {
            findings: findings
                .iter()
                .map(|(text, cause)| (text.to_string(), *cause))
                .collect(),
            blocks_main: blocks_main.to_vec(),
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        world
    }

    /// order.md, Amendment 2026-12-12: a `fixes_main` ticket on a red main
    /// gets one review round. A finding not marked `blocks_main`, a
    /// `spec_gap` one included, is deferred to a follow-up ticket in the
    /// parent's milestone that links it; no fix runs, and the ticket merges.
    /// The review's brief names main's failing check.
    #[test]
    fn a_red_mains_fix_stops_after_one_round_and_files_the_rest() {
        let world = red_main_fix(
            "red-main-defer",
            &[
                ("src/a.rs:3: an unrelated name", Cause::Implementation),
                ("which unit is the timeout in", Cause::SpecGap),
            ],
            &[],
        );
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert!(fix_briefs(&world).is_empty());
        let reviews: Vec<String> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Review)
            .map(|spec| spec.brief)
            .collect();
        assert!(reviews[0].contains("## Main is red"), "{}", reviews[0]);
        assert!(reviews[0].contains("`ci`"), "{}", reviews[0]);
        assert!(reviews[0].contains("blocks_main"), "{}", reviews[0]);

        let findings = world.store.findings(TicketId(1)).unwrap();
        assert_eq!(findings.len(), 2);
        let record = world.store.events(TicketId(1)).unwrap();
        for finding in &findings {
            assert_eq!(finding.state, crate::store::FindingState::Deferred);
            let follow_up = finding.follow_up.unwrap();
            let deferred = record
                .iter()
                .find(|e| e.name == "finding.deferred" && e.payload["finding"] == finding.id.0)
                .unwrap();
            assert_eq!(deferred.payload["ticket"], follow_up.to_string());
            let filed = world.store.ticket(follow_up).unwrap();
            assert_eq!(filed.milestone.as_deref(), Some("v1"));
            assert!(
                filed.body.contains(&format!("finding {}", finding.id)),
                "{}",
                filed.body
            );
            assert!(filed.body.contains("t-1"), "{}", filed.body);
        }
        assert!(record.iter().any(|e| e.name == "merge.done"));
    }

    /// A review whose brief did not ask about red main never assessed
    /// `blocks_main`: if main turns red before its findings are settled,
    /// they still get their fix round, not a deferral.
    #[test]
    fn main_turning_red_after_an_ordinary_review_does_not_defer_its_findings() {
        let world = red_main_fix(
            "red-main-unasked",
            &[(
                "src/a.rs:3: main's test is still wrong",
                Cause::Implementation,
            )],
            &[],
        );
        world.github.set_base(crate::ports::github::BaseCi::Green);
        world
            .jobs
            .script(JobKind::Fix, JobState::Failed, JobOutput::None);
        let first = drive(&world);
        assert_eq!(first.code, EXIT_PARK, "{}", first.text);
        let reviews = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Review)
            .count();
        assert_eq!(reviews, 1);
        let findings = world.store.findings(TicketId(1)).unwrap();
        assert!(findings[0].unasked);

        world.github.set_main_red("main-1", &["ci"]);
        let unpark = ["unpark", "t-1", "--by", "surveyor"];
        world.yard(&unpark).unwrap();
        drive(&world);
        let findings = world.store.findings(TicketId(1)).unwrap();
        assert_ne!(findings[0].state, crate::store::FindingState::Deferred);
        assert_eq!(findings[0].follow_up, None);
    }

    /// A finding marked `blocks_main` still gets a fix round, and is the only
    /// one sent to it; the others are deferred. The verify after the fix
    /// splits its findings the same way: a new finding it adds is deferred.
    #[test]
    fn a_finding_that_leaves_main_red_gets_a_fix_round() {
        let world = red_main_fix(
            "red-main-blocks",
            &[
                ("src/a.rs:3: an unrelated name", Cause::Implementation),
                ("src/b.rs:9: main's test still fails", Cause::Implementation),
            ],
            &[1],
        );
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: vec!["src/b.rs:10: the fix leaks a handle".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let fixes: Vec<JobSpec> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect();
        assert_eq!(fixes.len(), 1);
        let sent: Vec<FindingId> = fixes[0].findings.iter().map(|f| f.id).collect();
        assert_eq!(sent, [FindingId(2)]);
        let findings = world.store.findings(TicketId(1)).unwrap();
        let states: Vec<_> = findings.iter().map(|f| (f.id.0, f.state)).collect();
        use crate::store::FindingState::{Closed, Deferred};
        assert_eq!(states, [(1, Deferred), (2, Closed), (3, Deferred)]);
        assert!(findings[1].blocks_main);
    }

    /// With main green, or the mark cleared, a `fixes_main` ticket's
    /// findings go to the normal fix rounds.
    #[test]
    fn with_main_green_or_the_mark_cleared_the_normal_rounds_apply() {
        for case in ["green", "cleared"] {
            let world = red_main_fix(
                &format!("red-main-{case}"),
                &[("src/a.rs:3: an unrelated name", Cause::Implementation)],
                &[],
            );
            match case {
                "green" => world.github.set_base(crate::ports::github::BaseCi::Green),
                _ => {
                    let clear = ["ticket", "fixes-main", "t-1", "--by", "surveyor", "--clear"];
                    world.yard(&clear).unwrap();
                }
            }
            let verify = JobOutput::Verify {
                quotes: Vec::new(),
                reading: None,
                open: Vec::new(),
                new: Vec::new(),
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
            // Cleared on a red main, the ticket waits at its merge as any.
            let done = drive(&world);
            if case == "green" {
                assert_eq!(done.code, EXIT_DONE, "{case}: {}", done.text);
            }
            assert_eq!(fix_briefs(&world).len(), 1, "{case}: {}", done.text);
            let findings = world.store.findings(TicketId(1)).unwrap();
            assert_eq!(
                findings[0].state,
                crate::store::FindingState::Closed,
                "{case}"
            );
            assert_eq!(findings[0].follow_up, None, "{case}");
        }
    }

    /// A ruling on a `surveyor` park takes the held finding out of the hold
    /// and buys one fix round, whose brief names the park and the ruling
    /// (D-239-4).
    #[test]
    fn a_ruling_on_a_surveyor_park_runs_a_fix_with_the_ruling() {
        let world = parked_on_surveyor("surveyor-ruling");
        assert_eq!(fix_briefs(&world).len(), 1);
        let unpark = ["unpark", "t-1", "--by", "surveyor", "--ruling", NOTE];
        world.yard(&unpark).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let unparked = &record.last().unwrap().payload;
        assert_eq!(unparked["ruling"], "D-1-1");
        assert_eq!(unparked["findings"], json!([1]));

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let briefs = fix_briefs(&world);
        assert_eq!(briefs.len(), 2);
        let brief = &briefs[1];
        assert!(brief.contains("parked `surveyor`"), "{brief}");
        assert!(
            brief.contains(&format!("released with ruling D-1-1: {NOTE}")),
            "{brief}"
        );
        let mut sent = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix);
        let sent: Vec<FindingId> = sent
            .next_back()
            .unwrap()
            .findings
            .iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(sent, [FindingId(1)]);
        assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
    }

    /// `yard settle` on a `surveyor` park still closes the held finding with
    /// no fix: it stays the path for a finding that is wrong.
    #[test]
    fn settling_a_finding_held_for_surveyor_closes_it_with_no_fix() {
        let world = parked_on_surveyor("surveyor-settle");
        let settle = [
            "settle",
            "t-1",
            "--by",
            "surveyor",
            "1",
            "--text",
            "Not a defect.",
        ];
        world.yard(&settle).unwrap();
        assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert_eq!(fix_briefs(&world).len(), 1);
    }

    /// Settling the one open finding of a ticket parked `round_limit` appends
    /// `unparked` by the settler, so the dispatcher runs it again, and the
    /// next pass merges.
    #[test]
    fn settling_the_last_open_finding_lifts_a_round_limit_park() {
        let (world, open) = parked_on_round_limit("settle-lifts", &["off by one"]);
        let settle = [
            "settle",
            "t-1",
            &open[0].to_string(),
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; t-1 may run again"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        let tail: Vec<(&str, &Value)> = record[record.len() - 2..]
            .iter()
            .map(|event| (event.name.as_str(), &event.payload))
            .collect();
        assert_eq!(tail[0].0, "findings.settled");
        assert_eq!(tail[1], ("unparked", &json!({ "by": "flywheel" })));
        assert_eq!(crate::dispatcher::stopped(&record), None);

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let record = world.store.events(TicketId(1)).unwrap();
        assert!(record.iter().any(|event| event.name == "merge.done"));
    }

    /// A settle on a ticket stopped by `spend.stopped` keeps the stop the
    /// last record and says so.
    #[test]
    fn settling_on_a_spend_stop_leaves_the_spend_stop() {
        let (world, open) = parked_on_round_limit("settle-spend", &["off by one"]);
        world
            .store
            .append_event(TicketId(1), "spend.stopped", &json!({}))
            .unwrap();
        let settle = [
            "settle",
            "t-1",
            &open[0].to_string(),
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; t-1 stays stopped by spend.stopped"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names[names.len() - 2..],
            ["findings.settled", "spend.stopped"]
        );
        assert!(!names.contains(&"unparked"));
        assert_eq!(crate::dispatcher::stopped(&record), Some("spend.stopped"));
    }

    /// An unpark of a `round_limit` park acknowledges the round first, by the
    /// unparking actor, owner included: the next pass runs round 6 instead of
    /// parking `round_limit` again.
    #[test]
    fn unparking_a_round_limit_park_acknowledges_the_round() {
        // The note's decision is the `unparked` ruling.
        let cases: [(&[&str], Value); 2] = [
            (
                &["unpark", "t-1", "--by", "owner"],
                json!({ "by": "owner" }),
            ),
            (
                &[
                    "unpark",
                    "t-1",
                    "--by",
                    "flywheel",
                    "--note",
                    "Fix the loop bound.",
                ],
                json!({ "by": "flywheel", "ruling": "D-1-1" }),
            ),
        ];
        for (n, (unpark, unparked)) in cases.into_iter().enumerate() {
            let (world, _) = parked_on_round_limit(&format!("unpark-acks-{n}"), &["off by one"]);
            world.yard(unpark).unwrap();
            let by = unpark[3];
            let record = world.store.events(TicketId(1)).unwrap();
            let tail: Vec<(&str, &Value)> = record[record.len() - 2..]
                .iter()
                .map(|event| (event.name.as_str(), &event.payload))
                .collect();
            assert_eq!(
                tail,
                [
                    ("rounds.acknowledged", &json!({ "by": by })),
                    ("unparked", &unparked),
                ]
            );

            let next = world
                .yard(&["run", "t-1", "--host", "lane-host", "--holder", "lane-a"])
                .unwrap();
            assert_ne!(next.code, EXIT_PARK, "{by}: {}", next.text);
            let record = world.store.events(TicketId(1)).unwrap();
            let parks = record.iter().filter(|e| e.name == "parked").count();
            assert_eq!(parks, 1, "{by}");
        }
    }

    /// A tier change after a `round_limit` park leaves the ticket stopped, so
    /// the unpark still releases that park and acknowledges the round: the
    /// next pass does not park `round_limit` again.
    #[test]
    fn a_tier_change_after_a_round_limit_park_does_not_hide_it_from_the_unpark() {
        let unparks: [&[&str]; 2] = [
            &["unpark", "t-1", "--by", "flywheel"],
            &[
                "unpark",
                "t-1",
                "--by",
                "flywheel",
                "--note",
                "Fix the bound.",
            ],
        ];
        for (n, unpark) in unparks.into_iter().enumerate() {
            let (world, _) =
                parked_on_round_limit(&format!("tier-then-unpark-{n}"), &["off by one"]);
            world
                .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
                .unwrap();
            world.yard(unpark).unwrap();
            let record = world.store.events(TicketId(1)).unwrap();
            let names: Vec<&str> = record[record.len() - 3..]
                .iter()
                .map(|event| event.name.as_str())
                .collect();
            assert_eq!(
                names,
                ["tier.set", "rounds.acknowledged", "unparked"],
                "{n}"
            );

            let next = world
                .yard(&["run", "t-1", "--host", "lane-host", "--holder", "lane-a"])
                .unwrap();
            assert_ne!(next.code, EXIT_PARK, "{n}: {}", next.text);
        }
    }

    /// An unpark of any other park appends `unparked` alone.
    #[test]
    fn unparking_another_park_acknowledges_nothing() {
        let world = parked_on_failed("unpark-no-ack", JobKind::Build);
        world.yard(&["unpark", "t-1", "--by", "flywheel"]).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        assert!(!record.iter().any(|e| e.name == "rounds.acknowledged"));
        assert_eq!(record.last().unwrap().name, "unparked");
    }

    /// Settling one of two open findings leaves the `round_limit` park the
    /// last record: the ticket stays parked.
    #[test]
    fn settling_one_of_two_open_findings_leaves_the_park() {
        let (world, open) = parked_on_round_limit("settle-keeps", &["off by one", "typo"]);
        let settle = [
            "settle",
            "t-1",
            &open[0].to_string(),
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; \
             t-1 stays parked round_limit: an open finding is left"
        );

        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["findings.settled", "parked"]);
        assert_eq!(record.last().unwrap().payload["reason"], "round_limit");
        assert_eq!(crate::dispatcher::stopped(&record), Some("parked"));
        let left = world.store.open_findings(TicketId(1)).unwrap();
        assert_eq!(
            left.iter().map(|f| f.id).collect::<Vec<_>>(),
            [FindingId(open[1])]
        );
    }

    /// Settling one of two stuck findings leaves the `finding_stuck` park
    /// the last record, and the output says a stuck finding holds it.
    #[test]
    fn settling_one_of_two_stuck_findings_leaves_a_finding_stuck_park() {
        let world = World::new("settle-stuck-keeps");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![
                ("off by one".to_string(), Cause::Implementation),
                ("typo".to_string(), Cause::Implementation),
            ],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        for _ in 0..2 {
            let verify = JobOutput::Verify {
                quotes: quoted(&[FindingId(1), FindingId(2)]),
                reading: None,
                open: vec![FindingId(1), FindingId(2)],
                new: Vec::new(),
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "finding_stuck");
        let settle = [
            "settle",
            "t-1",
            "1",
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; \
             t-1 stays parked finding_stuck: a stuck finding is left"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["findings.settled", "parked"]);
        assert_eq!(record.last().unwrap().payload["reason"], "finding_stuck");
        assert!(!names.contains(&"unparked"));
    }

    /// A `tier.set` after the park leaves the ticket parked, so a settle of
    /// its last stuck finding still lifts the park.
    #[test]
    fn settling_after_a_tier_change_lifts_a_finding_stuck_park() {
        let world = World::new("settle-after-tier");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        for _ in 0..2 {
            let verify = JobOutput::Verify {
                quotes: quoted(&[FindingId(1)]),
                reading: None,
                open: vec![FindingId(1)],
                new: Vec::new(),
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "finding_stuck");
        world
            .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
            .unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().name, "tier.set");
        assert_eq!(crate::dispatcher::stopped(&record), Some("parked"));
        let settle = [
            "settle",
            "t-1",
            "1",
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; t-1 may run again"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().name, "unparked");
        assert_eq!(crate::dispatcher::stopped(&record), None);
    }

    /// Settling the one stuck finding lifts a `finding_stuck` park though
    /// another finding is open: the next pass sends that one to a fix.
    #[test]
    fn settling_the_last_stuck_finding_lifts_a_finding_stuck_park() {
        let world = World::new("settle-stuck");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        // Both verifies keep 1 open and the second adds 2, so only 1 is
        // stuck. The third closes what is left.
        let verifies = [
            (vec![FindingId(1)], Vec::new()),
            (vec![FindingId(1)], vec!["typo".to_string()]),
            (Vec::new(), Vec::new()),
        ];
        for (open, new) in verifies {
            let verify = JobOutput::Verify {
                quotes: quoted(&open),
                reading: None,
                open,
                new,
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "finding_stuck");
        let settle = [
            "settle",
            "t-1",
            "1",
            "--by",
            "flywheel",
            "--text",
            "Not a defect.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; t-1 may run again"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["findings.settled", "unparked"]);
        assert_eq!(crate::dispatcher::stopped(&record), None);

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let mut fixes = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix);
        let last = fixes.next_back().unwrap();
        assert_eq!(
            last.findings.iter().map(|f| f.id).collect::<Vec<_>>(),
            [FindingId(2)]
        );
    }

    /// An unpark of a `round_limit` park with a note runs one fix with the
    /// note in its brief, and `unparked` names the note's decision.
    #[test]
    fn a_noted_unpark_of_a_round_limit_park_runs_one_fix_with_the_note() {
        let (world, _) = parked_on_round_limit("noted-round", &["off by one"]);
        let fixes = || {
            let started = world.jobs.started().into_iter();
            started
                .filter(|spec| spec.kind == JobKind::Fix)
                .collect::<Vec<_>>()
        };
        assert_eq!(fixes().len(), 5);

        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        world.yard(&unpark).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().payload["ruling"], "D-1-1");
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let fixes = fixes();
        assert_eq!(fixes.len(), 6);
        let brief = &fixes[5].brief;
        assert!(brief.contains(&format!("- D-1-1: {NOTE}")), "{brief}");
    }

    fn not_found(why: &str) -> JobOutput {
        JobOutput::Diagnosis(crate::ports::job_runner::Diagnosis::NotFound {
            ruled_out: vec![why.to_string()],
        })
    }

    /// review-rounds.md section 2a: a confirmed cause goes to build, and the
    /// build brief quotes its file, line and reproduction and asks that the
    /// reproduction pass.
    #[test]
    fn a_confirmed_cause_builds_with_its_reproduction_in_the_brief() {
        let world = World::new("cause-confirmed");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_fourth_item".to_string()),
            command: None,
            local: true,
            ci_job: None,
            written: false,
            test_patch: None,
        };
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            JobOutput::Diagnosis(confirmed),
        );
        drive(&world);
        let record = world.store.events(TicketId(1)).unwrap();
        let done = record.iter().find(|e| e.name == "diagnose.done").unwrap();
        assert_eq!(done.payload["verdict"], "confirmed");
        assert_eq!(done.payload["line"], 42);
        let builds: Vec<JobSpec> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .collect();
        assert_eq!(builds.len(), 1);
        let brief = &builds[0].brief;
        assert!(brief.contains("Cause: `src/widget.rs:42`"), "{brief}");
        assert!(
            brief.contains("Reproduction, a test: `widget::drops_fourth_item`"),
            "{brief}"
        );
        assert!(
            brief
                .contains("The reproduction above must pass when you are done; keep it as a test."),
            "{brief}"
        );
    }

    /// A world whose bug ticket t-1 parked `no_ci_job` at `diagnose`: its
    /// diagnosis confirmed a cause that fails only where the local check
    /// does not run, and named no CI job that runs there.
    fn parked_on_no_ci_job(name: &str) -> World {
        let world = World::new(name);
        world.new_ticket("Drops an item on macOS", &["--kind", "bug"]);
        let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_on_macos".to_string()),
            command: None,
            local: false,
            ci_job: None,
            written: false,
            test_patch: None,
        };
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            JobOutput::Diagnosis(confirmed),
        );
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        assert_eq!(park.value["report"]["reason"], "no_ci_job");
        assert_eq!(park.value["report"]["step"], "diagnose");
        world
    }

    /// review-rounds.md section 2c: a `no_ci_job` park is surveyor's; a
    /// ruling alone, `--ci-job` without a ruling, or both moves at once is
    /// refused, writing nothing. `--ci-job` with a ruling records the job
    /// on `unparked`, and the build runs.
    #[test]
    fn a_no_ci_job_park_takes_exactly_one_of_a_ci_job_and_a_waiver() {
        let world = parked_on_no_ci_job("no-ci-job");
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().payload["for"], "surveyor");
        // A ruling alone and a CI job with no ruling reach the command and
        // are refused there; both moves at once clap refuses.
        let refused: [&[&str]; 3] = [
            &["--ruling", "fine"],
            &["--ci-job", "check-macos"],
            &[
                "--ruling",
                "fine",
                "--waive-proof",
                "--ci-job",
                "check-macos",
            ],
        ];
        for flags in refused {
            let base = [
                "yard",
                "--config",
                "unused.toml",
                "unpark",
                "t-1",
                "--by",
                "surveyor",
            ];
            let parsed = Cli::try_parse_from(base.iter().chain(flags));
            if let Ok(cli) = parsed {
                let env = Env {
                    store: &world.store,
                    config: &world.config,
                    github: &world.github,
                    jobs: &world.jobs,
                    git: &world.git,
                };
                let error = execute(&cli.command, &env, &mut "".as_bytes()).unwrap_err();
                assert!(error.to_string().contains("--ci-job"), "{error}");
            }
            assert_eq!(
                world.store.events(TicketId(1)).unwrap(),
                record,
                "{flags:?}"
            );
            assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
        }
        world
            .yard(&[
                "unpark",
                "t-1",
                "--by",
                "surveyor",
                "--ruling",
                "add it",
                "--ci-job",
                "check-macos",
            ])
            .unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let unparked = record.last().unwrap();
        assert_eq!(unparked.name, "unparked");
        assert_eq!(unparked.payload["ci_job"], "check-macos");
        assert!(unparked.payload.get("waive_proof").is_none());
        drive(&world);
        let builds = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .count();
        assert_eq!(builds, 1);
    }

    /// `--waive-proof` with a ruling releases a `no_ci_job` park, and
    /// `unparked` says so; on any other park both moves are refused.
    #[test]
    fn a_waiver_answers_only_a_no_ci_job_park() {
        let world = parked_on_no_ci_job("waive-proof");
        world
            .yard(&[
                "unpark",
                "t-1",
                "--by",
                "surveyor",
                "--ruling",
                "linux-only users",
                "--waive-proof",
            ])
            .unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().payload["waive_proof"], true);
        assert!(record.last().unwrap().payload.get("ci_job").is_none());

        let world = World::new("proof-on-another-park");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        drive(&world);
        let record = world.store.events(TicketId(1)).unwrap();
        for flag in [&["--waive-proof"][..], &["--ci-job", "check-macos"]] {
            let args: Vec<&str> = ["unpark", "t-1", "--by", "surveyor", "--ruling", "x"]
                .iter()
                .chain(flag)
                .copied()
                .collect();
            let error = world.yard(&args).unwrap_err();
            assert!(error.to_string().contains("no_ci_job"), "{error}");
            assert_eq!(world.store.events(TicketId(1)).unwrap(), record);
        }
    }

    /// A CI job's name is letters, digits, `.`, `_`, ` ` and `-`, at most
    /// 100 bytes: clap refuses another, and so does the check a socket
    /// request runs, which skips clap.
    #[test]
    fn a_ci_job_name_with_a_semicolon_is_refused() {
        let args = |name: &str| {
            [
                "yard",
                "--config",
                "unused.toml",
                "unpark",
                "t-1",
                "--ruling",
                "x",
                "--ci-job",
            ]
            .into_iter()
            .chain([name])
            .map(str::to_string)
            .collect::<Vec<_>>()
        };
        assert!(Cli::try_parse_from(args("check;rm -rf")).is_err());
        assert!(Cli::try_parse_from(args(&"a".repeat(101))).is_err());
        let cli = Cli::try_parse_from(args("check-macos 14.x_arm")).unwrap();
        check_unpark_flags(&cli.command).unwrap();
        let Command::Unpark(UnparkArgs {
            ticket, by, ruling, ..
        }) = cli.command
        else {
            panic!("an unpark");
        };
        let sent = Command::Unpark(UnparkArgs {
            ticket,
            by,
            ruling,
            ruling_file: None,
            doc: None,
            body: None,
            not_a_gap: false,
            ci_job: Some("check;rm".to_string()),
            waive_proof: false,
            recheck: false,
            overrides: false,
            decision: None,
            ran: false,
            ran_as: None,
        });
        let error = check_unpark_flags(&sent).unwrap_err();
        assert!(error.to_string().contains("CI job name"), "{error}");
    }

    /// review-rounds.md section 2b: a cause not found parks at `diagnose`
    /// for surveyor; a bare unpark is refused, and a ruling sends the ticket
    /// to build.
    #[test]
    fn a_cause_not_found_parks_until_a_ruling_sends_it_to_build() {
        let world = World::new("cause-not-found");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        assert_eq!(park.value["report"]["reason"], "cause_not_found");
        assert_eq!(park.value["report"]["step"], "diagnose");
        assert_eq!(
            park.value["report"]["seen"],
            "no cause found; ruled out: the parser"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().payload["for"], "surveyor");
        let error = world
            .yard(&["unpark", "t-1", "--by", "surveyor"])
            .unwrap_err();
        assert!(error.to_string().contains("--ruling"), "{error}");
        let ruling = "src/widget.rs:42: the loop stops one short; reproduce with widget::drops";
        world
            .yard(&["unpark", "t-1", "--by", "surveyor", "--ruling", ruling])
            .unwrap();
        drive(&world);
        let builds: Vec<JobSpec> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .collect();
        assert_eq!(builds.len(), 1);
        assert!(builds[0].brief.contains(ruling), "{}", builds[0].brief);
    }

    /// `yard diagnose again` runs the diagnosis once more on the `deep`
    /// list: a second cause not found parks again, and a second `diagnose
    /// again` is refused, writing nothing.
    #[test]
    fn a_diagnosis_runs_again_once_on_the_deep_list() {
        let mut world = World::new("diagnose-again");
        let mut large = world.config.models.diagnose.get(Tier::Normal)[0].clone();
        large.model = "model-a-large".to_string();
        let normal = world.config.models.diagnose.get(Tier::Normal).to_vec();
        world.config.models.diagnose = crate::config::Step(crate::config::Tiers {
            small: normal.clone(),
            normal,
            deep: vec![large],
        });
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the cache"),
        );
        assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");

        let again = world
            .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
            .unwrap();
        assert_eq!(again.code, 0, "{}", again.text);
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["diagnose.again", "unparked"]);
        assert_eq!(record[record.len() - 2].payload["by"], "surveyor");

        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "cause_not_found");
        assert_eq!(
            park.value["report"]["seen"],
            "no cause found; ruled out: the cache"
        );
        let tiers: Vec<Tier> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Diagnose)
            .map(|spec| spec.tier)
            .collect();
        assert_eq!(tiers, [Tier::Normal, Tier::Deep]);

        let before = world.store.events(TicketId(1)).unwrap().len();
        let error = world
            .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
            .unwrap_err();
        assert!(error.to_string().contains("already ran again"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    }

    /// `yard ticket capture` on t-1 with `body`, by surveyor.
    fn capture(world: &World, body: &str) -> Result<Output, CliError> {
        let args = [
            "ticket",
            "capture",
            "t-1",
            "--title",
            "Log the widget state",
            "--body-file",
            "-",
            "--by",
            "surveyor",
        ];
        world.yard_with_stdin(&args, body)
    }

    /// move.md section 4a: a capture is refused, writing nothing, unless
    /// the ticket is parked `cause_not_found`, and refused for a blank body.
    #[test]
    fn a_capture_is_refused_unless_parked_cause_not_found_or_with_a_blank_body() {
        let world = World::new("capture-refused");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        let error = capture(&world, "Log it.").unwrap_err().to_string();
        assert!(error.contains("not parked `cause_not_found`"), "{error}");
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
        let before = world.store.events(TicketId(1)).unwrap().len();
        assert!(matches!(capture(&world, " \n "), Err(CliError::Usage(_))));
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        assert!(world.store.ticket(TicketId(2)).is_err());
        assert!(world.store.holds(TicketId(1)).unwrap().is_empty());
        // A capture ends the park: a second is refused.
        capture(&world, "Log it.").unwrap();
        let error = capture(&world, "Log it.").unwrap_err().to_string();
        assert!(error.contains("not parked `cause_not_found`"), "{error}");
        assert!(world.store.ticket(TicketId(3)).is_err());
    }

    /// move.md section 4a, one issue throughout: a diagnosis finds no
    /// cause; a capture ticket is filed, its PR refers to the issue and its
    /// merge closes none; a sighting ends the parent's hold; the second
    /// diagnosis, on the first list with the capture and what was ruled out
    /// in its brief, confirms a cause; the fix merges and closes the issue.
    #[test]
    fn a_flake_is_captured_seen_again_diagnosed_and_fixed() {
        use crate::types::PrNumber;

        let world = World::new("capture-flow");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");

        let filed = capture(&world, "Log the widget's state on a drop.").unwrap();
        assert_eq!(filed.value["id"], "t-2", "{}", filed.text);
        let child = world.store.ticket(TicketId(2)).unwrap();
        assert!(child.internal);
        assert_eq!(child.kind, TicketKind::Task);
        assert_eq!(child.tier, Tier::Normal);
        assert_eq!(child.repo, "example/widgets");
        for part in ["Log the widget's state", "t-1", "Refs #1", "- the parser"] {
            assert!(child.body.contains(part), "{part}: {}", child.body);
        }
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["capture.filed", "unparked"]);
        assert_eq!(
            record[record.len() - 2].payload,
            json!({"capture": "t-2", "by": "surveyor"})
        );
        assert_eq!(world.store.holds(TicketId(1)).unwrap(), [Hold::Sighting]);

        let merged = drive_ticket(&world, TicketId(2));
        assert_eq!(merged.code, EXIT_DONE, "{}", merged.text);
        let body = world.github.body(PrNumber(1)).unwrap();
        assert!(body.starts_with("Refs #1"), "{body}");
        assert!(!body.contains("Closes"), "{body}");
        assert!(world.github.closing_references(PrNumber(1)).is_empty());
        assert!(world.github.closed_issues().is_empty());

        // The sighting ends the hold; the diagnosis runs again.
        world
            .store
            .clear_hold(TicketId(1), Some(&Hold::Sighting))
            .unwrap();
        let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_fourth_item".to_string()),
            command: None,
            local: true,
            ci_job: None,
            written: false,
            test_patch: None,
        };
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            JobOutput::Diagnosis(confirmed),
        );
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let diagnoses: Vec<JobSpec> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Diagnose)
            .collect();
        assert_eq!(diagnoses.len(), 2);
        assert_eq!(diagnoses[1].tier, Tier::Normal);
        let brief = &diagnoses[1].brief;
        assert!(brief.contains("## Earlier diagnoses"), "{brief}");
        assert!(brief.contains("- the parser"), "{brief}");
        assert!(brief.contains("- t-2 (PR #1)"), "{brief}");
        assert!(!diagnoses[0].brief.contains("Earlier diagnoses"));
        let fix = world.github.body(PrNumber(2)).unwrap();
        assert!(fix.starts_with("Closes #1"), "{fix}");
        assert_eq!(
            world.github.closing_references(PrNumber(2)),
            [IssueNumber(1)]
        );
    }

    /// D-155-1: with one `diagnose` list for every tier, `yard diagnose
    /// again` would run the same models: it is refused, writing nothing, and
    /// names the ways on.
    #[test]
    fn diagnose_again_is_refused_when_no_deep_list_is_configured() {
        let world = World::new("diagnose-again-flat");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
        let before = world.store.events(TicketId(1)).unwrap().len();
        let error = world
            .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("no deep diagnose list is configured"),
            "{error}"
        );
        assert!(error.contains("[models.diagnose]"), "{error}");
        assert!(error.contains("--ruling"), "{error}");
        assert!(error.contains("ticket close"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    }

    /// A diagnose step whose `normal` and `deep` lists are `normal` and
    /// `deep`: each entry a model and its effort. Providers are the default
    /// `model:<model>`.
    fn diagnose_step(
        world: &World,
        normal: &[(&str, Option<&str>)],
        deep: &[(&str, Option<&str>)],
    ) -> crate::config::Step {
        let entries = |list: &[(&str, Option<&str>)]| -> Vec<crate::config::Model> {
            list.iter()
                .map(|(model, effort)| {
                    let mut entry = world.config.models.diagnose.get(Tier::Normal)[0].clone();
                    entry.model = model.to_string();
                    entry.provider = None;
                    entry.effort = effort.map(str::to_string);
                    entry
                })
                .collect()
        };
        let normal = entries(normal);
        crate::config::Step(crate::config::Tiers {
            small: normal.clone(),
            normal,
            deep: entries(deep),
        })
    }

    /// A diagnose model list with `normal` and `deep` set apart by `deep`'s one
    /// model.
    fn diagnose_lists(world: &World, normal: &str, deep: &str) -> crate::config::Step {
        diagnose_step(world, &[(normal, None)], &[(deep, None)])
    }

    /// Run the first diagnosis of a new bug on the `normal` list `first`, as
    /// configured now, to a `cause_not_found` park. The runner picks from the
    /// same list, so the job records it.
    fn first_diagnosis_on(world: &mut World, first: &[(&str, Option<&str>)]) {
        let list = diagnose_step(world, first, first)
            .get(Tier::Normal)
            .to_vec();
        let list = list
            .iter()
            .map(|entry| crate::ports::job_runner::live::Model {
                harness: None,
                model: entry.model.clone(),
                effort: entry.effort.clone(),
                family: "family-a".to_string(),
                provider: entry.provider(),
            })
            .collect();
        world.jobs.use_list(JobKind::Diagnose, Tier::Normal, list);
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        assert_eq!(drive(world).value["report"]["reason"], "cause_not_found");
    }

    /// `yard diagnose again` on t-1: refused with the no-deep-list text and
    /// no record written, or its output.
    fn diagnose_again(world: &World) -> Result<Output, String> {
        let before = world.store.events(TicketId(1)).unwrap().len();
        let refused = world.yard(&["diagnose", "again", "t-1", "--by", "surveyor"]);
        if let Err(error) = &refused {
            let error = error.to_string();
            assert!(
                error.contains("no deep diagnose list is configured"),
                "{error}"
            );
            assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        }
        refused.map_err(|error| error.to_string())
    }

    /// A tier change after a `cause_not_found` park leaves it open, so
    /// `yard diagnose again` still runs: the check is on the latest stop no
    /// release followed, not on the last record.
    #[test]
    fn diagnose_again_runs_after_a_tier_change_on_the_park() {
        let mut world = World::new("diagnose-again-tier");
        world.config.models.diagnose = diagnose_lists(&world, "model-a", "model-a-large");
        world
            .jobs
            .use_model(JobKind::Diagnose, "model-a", "family-a");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.jobs.script(
            JobKind::Diagnose,
            JobState::Succeeded,
            not_found("the parser"),
        );
        assert_eq!(drive(&world).value["report"]["reason"], "cause_not_found");
        world
            .yard(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"])
            .unwrap();
        let again = world
            .yard(&["diagnose", "again", "t-1", "--by", "surveyor"])
            .unwrap();
        assert_eq!(again.code, 0, "{}", again.text);
    }

    /// The retry compares with the list the first job walked, not with the
    /// lists as configured when the role asks: `normal` and `deep` both
    /// change to `[B]`, which is not the `[A]` the first job used.
    #[test]
    fn diagnose_again_compares_with_the_list_the_first_job_used() {
        let mut world = World::new("diagnose-again-config");
        first_diagnosis_on(&mut world, &[("model-a", None)]);
        world.config.models.diagnose = diagnose_lists(&world, "model-b", "model-b");
        assert_eq!(diagnose_again(&world).unwrap().code, 0);
    }

    /// The reverse: `normal` changed, `deep` is still the first job's list.
    #[test]
    fn diagnose_again_is_refused_when_deep_is_the_list_the_first_job_used() {
        let mut world = World::new("diagnose-again-config-rev");
        first_diagnosis_on(&mut world, &[("model-a", None)]);
        world.config.models.diagnose = diagnose_lists(&world, "model-b", "model-a");
        assert!(diagnose_again(&world).is_err());
    }

    /// One shared list of two entries is refused, whichever entry the first
    /// job picked.
    #[test]
    fn diagnose_again_is_refused_for_a_shared_list_of_two() {
        let mut world = World::new("diagnose-again-shared-two");
        let both = [("model-small", None), ("model-large", None)];
        world.config.models.diagnose = diagnose_step(&world, &both, &both);
        first_diagnosis_on(&mut world, &both);
        assert!(diagnose_again(&world).is_err());
    }

    /// A deep list that is a part of the first list is a different list: it
    /// is accepted.
    #[test]
    fn diagnose_again_runs_when_deep_is_a_shorter_list() {
        let mut world = World::new("diagnose-again-shorter");
        let both = [("model-small", None), ("model-large", None)];
        world.config.models.diagnose = diagnose_step(&world, &both, &[("model-small", None)]);
        first_diagnosis_on(&mut world, &both);
        assert_eq!(diagnose_again(&world).unwrap().code, 0);
    }

    /// The same model at a higher effort is not a bigger model (D-155-1): it
    /// is refused.
    #[test]
    fn diagnose_again_is_refused_for_the_same_model_at_a_higher_effort() {
        let mut world = World::new("diagnose-again-effort");
        world.config.models.diagnose = diagnose_step(
            &world,
            &[("model-a", Some("low"))],
            &[("model-a", Some("high"))],
        );
        first_diagnosis_on(&mut world, &[("model-a", Some("low"))]);
        assert!(diagnose_again(&world).is_err());
    }

    /// A review's `spec_gap` finding parks the ticket at `fix` before any
    /// fix job, for the filer (surveyor when the filer is no role), with an
    /// alert to it. A bare unpark, both forms of the ruling at once, or a
    /// `--doc` outside the repo is refused, writing nothing. A ruling records
    /// the decision with its document, names the finding on `unparked`, and
    /// the fix brief's Amendments hold it.
    #[test]
    fn a_spec_gap_park_is_released_only_by_a_ruling_that_reaches_the_fix_brief() {
        let world = World::new("spec-gap");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "which unit is the timeout in\nseconds or ms".to_string(),
                Cause::SpecGap,
            )],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK);
        assert_eq!(park.value["report"]["reason"], "spec_gap");
        assert_eq!(park.value["report"]["step"], "fix");
        assert_eq!(
            park.value["report"]["seen"],
            "spec gap for surveyor: [1] which unit is the timeout in"
        );
        let fixes = || {
            let started = world.jobs.started().into_iter();
            started
                .filter(|spec| spec.kind == JobKind::Fix)
                .collect::<Vec<_>>()
        };
        assert!(fixes().is_empty());
        let alerts: Vec<_> = world
            .store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert && post.sender == "yardd")
            .collect();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert_eq!(alerts[0].addressee, "surveyor");
        assert_eq!(alerts[0].ticket, Some(TicketId(1)));
        assert!(
            alerts[0].body.contains("[1] which unit"),
            "{}",
            alerts[0].body
        );

        let before = world.store.events(TicketId(1)).unwrap().len();
        // Both forms at once is refused as the command is read.
        let both = [
            "yard",
            "--config",
            "unused.toml",
            "unpark",
            "t-1",
            "--ruling",
            NOTE,
        ];
        let both = both.iter().chain(&["--note", NOTE]);
        assert!(Cli::try_parse_from(both).is_err());
        let refused: [&[&str]; 3] = [
            &["unpark", "t-1", "--by", "surveyor"],
            &[
                "unpark",
                "t-1",
                "--by",
                "surveyor",
                "--ruling",
                NOTE,
                "--doc",
                "/etc/x.md",
            ],
            &[
                "unpark",
                "t-1",
                "--by",
                "surveyor",
                "--ruling",
                NOTE,
                "--doc",
                "docs/../x.md",
            ],
        ];
        for unpark in refused {
            assert!(world.yard(unpark).is_err(), "{unpark:?}");
        }
        let error = world
            .yard(&["unpark", "t-1", "--by", "surveyor"])
            .unwrap_err();
        assert!(error.to_string().contains("--ruling"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

        let unpark = [
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--note",
            NOTE,
            "--doc",
            "docs/units.md",
        ];
        world.yard(&unpark).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let unparked = &record.last().unwrap().payload;
        assert_eq!(unparked["ruling"], "D-1-1");
        assert_eq!(unparked["findings"], json!([1]));
        let decision = &world.store.decisions(TicketId(1)).unwrap()[0];
        assert_eq!(decision.kind, crate::store::DecisionKind::Role);
        assert_eq!(decision.text, NOTE);
        assert_eq!(decision.doc.as_deref(), Some("docs/units.md"));

        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let fixes = fixes();
        assert_eq!(fixes.len(), 1);
        let brief = &fixes[0].brief;
        assert!(
            brief.contains(&format!("- D-1-1: {NOTE} (docs/units.md)")),
            "{brief}"
        );
    }

    /// A verify that gives a finding the cause `environment` parks the
    /// ticket at `fix` for switchyard before any second fix, with the
    /// finding and what yard knows of the verify. A bare unpark runs the
    /// verify again, and no fix job is sent the finding.
    #[test]
    fn an_environment_finding_parks_for_switchyard_and_its_unpark_runs_the_verify_again() {
        let world = World::new("environment-finding");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "the widget test fails\nmore".to_string(),
                Cause::Implementation,
            )],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let verify = |open: Vec<FindingId>, causes, reading| JobOutput::Verify {
            quotes: quoted(&open),
            reading,
            open,
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes,
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(
                vec![FindingId(1)],
                vec![(FindingId(1), Cause::Environment)],
                Some("memory: 1 GB available".to_string()),
            ),
        );
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        assert_eq!(park.value["report"]["reason"], "environment");
        assert_eq!(park.value["report"]["step"], "fix");
        let seen = park.value["report"]["seen"].as_str().unwrap();
        assert!(
            seen.starts_with("environment for switchyard: [1] the widget test fails\n"),
            "{seen}"
        );
        for part in [
            "\nhost: ",
            "\njob: ",
            "\nmodel: ",
            "\nhead: ",
            "\nworktree: ",
            "\nlog: ",
            "\nhost reading: memory: 1 GB available",
        ] {
            assert!(seen.contains(part), "{part} in {seen}");
        }
        let started = |kind| {
            world
                .jobs
                .started()
                .into_iter()
                .filter(|spec| spec.kind == kind)
                .count()
        };
        assert_eq!((started(JobKind::Fix), started(JobKind::Verify)), (1, 1));

        world
            .yard(&["unpark", "t-1", "--by", "switchyard"])
            .unwrap();
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(Vec::new(), Vec::new(), None),
        );
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert_eq!((started(JobKind::Fix), started(JobKind::Verify)), (1, 2));
    }

    /// A ruling on an `environment` park answers the host's repair, not a
    /// spec gap the same verify left open: the verify that runs after it
    /// decides whether the gap stands, and a gap that does parks for its
    /// taker instead of starting a fix.
    #[test]
    fn a_ruling_on_an_environment_park_does_not_answer_a_spec_gap() {
        let world = World::new("environment-ruling");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![
                ("the widget test fails".to_string(), Cause::Implementation),
                ("the unit is unsettled".to_string(), Cause::Implementation),
            ],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let verify = |open: Vec<FindingId>, causes| JobOutput::Verify {
            quotes: quoted(&open),
            reading: None,
            open,
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes,
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(
                vec![FindingId(1), FindingId(2)],
                vec![
                    (FindingId(1), Cause::Environment),
                    (FindingId(2), Cause::SpecGap),
                ],
            ),
        );
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "environment");

        world
            .yard(&[
                "unpark",
                "t-1",
                "--by",
                "switchyard",
                "--ruling",
                "The host is repaired.",
            ])
            .unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        // An empty list is left out of the payload.
        let named = &record.last().unwrap().payload["findings"];
        assert!(named.as_array().is_none_or(Vec::is_empty), "{named}");

        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify(vec![FindingId(2)], Vec::new()),
        );
        let again = drive(&world);
        assert_eq!(again.code, EXIT_PARK, "{}", again.text);
        assert_eq!(again.value["report"]["reason"], "spec_gap");
    }

    /// `yard unpark --ruling <text> --body <file>` replaces the ticket's
    /// body in the ruling's transaction, keeping the old one in
    /// `ticket.body_changed`, and the next review brief is built from the
    /// new body. `--body` without a ruling is refused, writing nothing.
    #[test]
    fn a_ruling_with_a_body_replaces_the_body_every_later_brief_is_built_from() {
        let world = World::new("ruling-body");
        let old = "## Done when\n- [ ] the widget holds three items\n";
        let new = "## Done when\n- [ ] the widget holds four items\n";
        world
            .yard_with_stdin(
                &[
                    "ticket",
                    "new",
                    "--repo",
                    "example/widgets",
                    "--title",
                    "Work",
                    "--body-file",
                    "-",
                ],
                old,
            )
            .unwrap();
        // The first review fails and parks; the ruling changes the ticket.
        world
            .jobs
            .script(JobKind::Review, JobState::Failed, JobOutput::None);
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        let reviews = || {
            let started = world.jobs.started().into_iter();
            started
                .filter(|spec| spec.kind == JobKind::Review)
                .collect::<Vec<_>>()
        };
        assert!(reviews()[0].brief.contains("three items"));

        let path = world.dir.join("body.md");
        std::fs::write(&path, new).unwrap();
        let path = path.to_str().unwrap();
        let before = world.store.events(TicketId(1)).unwrap().len();
        let error = world
            .yard(&["unpark", "t-1", "--by", "surveyor", "--body", path])
            .unwrap_err();
        assert!(
            error.to_string().contains("--body needs --ruling"),
            "{error}"
        );
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        assert_eq!(world.store.ticket(TicketId(1)).unwrap().body, old);

        let unpark = [
            "unpark", "t-1", "--by", "surveyor", "--ruling", NOTE, "--body", path,
        ];
        world.yard(&unpark).unwrap();
        let ticket = world.store.ticket(TicketId(1)).unwrap();
        assert_eq!(ticket.body, new);
        let record = world.store.events(TicketId(1)).unwrap();
        let changed = &record[record.len() - 2];
        assert_eq!(changed.name, "ticket.body_changed");
        assert_eq!(changed.payload["old"], old);
        assert_eq!(changed.payload["ruling"], "D-1-1");
        assert_eq!(changed.payload["by"], "surveyor");
        assert_eq!(record.last().unwrap().payload["ruling"], "D-1-1");
        // The old text stays readable at its revision.
        let (_, kept) = world
            .store
            .ticket_text_at(TicketId(1), ticket.revision - 1)
            .unwrap()
            .unwrap();
        assert_eq!(kept, old);

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let reviews = reviews();
        let brief = &reviews.last().unwrap().brief;
        assert!(
            brief.contains("- [ ] the widget holds four items"),
            "{brief}"
        );
        assert!(!brief.contains("three items"), "{brief}");
        assert!(brief.contains(&format!("- D-1-1: {NOTE}")), "{brief}");
    }

    /// `--direct unpark` reads the ticket's repo's base branch, as `run` and
    /// `adopt` do, not the default `main`.
    #[test]
    fn a_direct_unpark_selects_the_tickets_repo() {
        let world = World::new("unpark-repo");
        world.new_ticket("Work", &[]);
        let repo = |args: &[&str]| {
            let base = ["yard", "--config", "unused.toml"];
            let cli = Cli::try_parse_from(base.iter().chain(args)).unwrap();
            live_repo(&cli.command, &world.store).unwrap()
        };
        let ruling = ["unpark", "t-1", "--ruling", NOTE, "--doc", "docs/units.md"];
        assert_eq!(repo(&ruling).as_deref(), Some("example/widgets"));
        assert_eq!(repo(&["events", "t-1"]), None);
    }

    /// `--not-a-gap` names a document on the base branch: the finding takes
    /// cause `implementation`, `unparked` says so, the one miss is against
    /// the review, and the next fix is sent the finding as `implementation`.
    /// A document only on the lane's branch, or no `--doc`, is refused,
    /// writing nothing.
    #[test]
    fn a_not_a_gap_ruling_needs_a_document_on_the_base_branch() {
        let world = World::new("not-a-gap");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("which unit?".to_string(), Cause::SpecGap)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "spec_gap");
        let misses = || -> Vec<(i64, String)> {
            let misses = world.store.spec_gap_misses(TicketId(1)).unwrap();
            misses
                .into_iter()
                .map(|miss| (miss.finding.0, miss.against))
                .collect()
        };
        let before = world.store.events(TicketId(1)).unwrap().len();

        let no_doc = [
            "yard",
            "--config",
            "unused.toml",
            "unpark",
            "t-1",
            "--ruling",
            NOTE,
        ];
        let no_doc = no_doc.iter().chain(&["--not-a-gap"]);
        assert!(Cli::try_parse_from(no_doc).is_err());
        world.git.set_not_on_main(&["docs/new.md"]);
        let branch_only = [
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            NOTE,
            "--doc",
            "docs/new.md",
            "--not-a-gap",
        ];
        let error = world.yard(&branch_only).unwrap_err();
        assert!(error.to_string().contains("base branch"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
        assert!(misses().is_empty());

        let unpark = [
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            NOTE,
            "--doc",
            "docs/units.md",
            "--not-a-gap",
        ];
        world.yard(&unpark).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let unparked = &record.last().unwrap().payload;
        assert_eq!(unparked["ruling"], "D-1-1");
        assert_eq!(unparked["findings"], json!([1]));
        assert_eq!(unparked["not_a_gap"], true);
        assert_eq!(unparked["causes"], json!({"1": "implementation"}));
        assert_eq!(misses(), [(1, "review".to_string())]);

        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let fixes: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect();
        assert_eq!(fixes.len(), 1);
        let sent: Vec<_> = fixes[0]
            .findings
            .iter()
            .map(|finding| (finding.id.0, finding.cause))
            .collect();
        assert_eq!(sent, [(1, Cause::Implementation)]);
        assert!(
            fixes[0]
                .brief
                .contains(&format!("- D-1-1: {NOTE} (docs/units.md)")),
            "{}",
            fixes[0].brief
        );
    }

    /// The filer settling the last unanswered `spec_gap` finding as disputed
    /// lifts the park: no gap remains, so a bare unpark is not needed.
    #[test]
    fn settling_the_last_spec_gap_finding_lifts_the_spec_gap_park() {
        let world = World::new("settle-spec-gap");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("which unit?".to_string(), Cause::SpecGap)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "spec_gap");
        let settle = [
            "settle",
            "t-1",
            "1",
            "--by",
            "surveyor",
            "--text",
            "The ticket says seconds.",
        ];
        let output = world.yard(&settle).unwrap();
        assert_eq!(
            output.text,
            "D-1-1 recorded; findings settled on t-1; t-1 may run again"
        );
        let record = world.store.events(TicketId(1)).unwrap();
        assert_eq!(record.last().unwrap().name, "unparked");
        assert_eq!(crate::dispatcher::stopped(&record), None);
    }

    /// t-89's record: a ticket parked `round_limit` at round 6 with a
    /// finding open, then a bare unpark and no `yard ack`. The unpark is the
    /// acknowledgement, so rounds 6 to 9 run and the ticket finishes
    /// without parking `round_limit` again.
    #[test]
    fn a_bare_unpark_of_a_round_limit_park_runs_every_later_round() {
        let (world, _) = parked_on_round_limit("unpark-past-6", &["off by one"]);
        world
            .yard(&["unpark", "t-1", "--by", "coordinator"])
            .unwrap();
        for _ in 0..3 {
            let verify = JobOutput::Verify {
                quotes: Vec::new(),
                reading: None,
                open: Vec::new(),
                new: vec!["off by one".to_string()],
                surveyor: Vec::new(),
                preexisting: Vec::new(),
                causes: Vec::new(),
                elsewhere: Vec::new(),
                titles: Default::default(),
            };
            world
                .jobs
                .script(JobKind::Verify, JobState::Succeeded, verify);
        }
        let clean = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, clean);

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let fixes = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .count();
        assert_eq!(fixes, 9);
        let record = world.store.events(TicketId(1)).unwrap();
        let parks = record.iter().filter(|e| e.name == "parked").count();
        assert_eq!(parks, 1);
        let acks = record
            .iter()
            .filter(|e| e.name == "rounds.acknowledged")
            .count();
        assert_eq!(acks, 1);
    }

    /// A bare unpark names a settled decision recorded after the park as
    /// its ruling, though the clock has not moved since the park; an
    /// unratified team decision, or one recorded before the park, it does not.
    #[test]
    fn a_bare_unpark_names_a_settled_decision_recorded_since_the_park() {
        use crate::store::DecisionKind;

        let world = parked_on_failed("unpark-since", JobKind::Build);
        let (store, id) = (&world.store, TicketId(1));
        let decide = |kind, sentence| {
            let role = Some("flywheel");
            store
                .record_decision(id, kind, sentence, None, role, None)
                .unwrap()
        };
        let unpark = || {
            world.yard(&["unpark", "t-1", "--by", "flywheel"]).unwrap();
            let record = store.events(id).unwrap();
            assert_eq!(record.last().unwrap().name, "unparked");
            record.last().unwrap().payload.get("ruling").cloned()
        };
        decide(DecisionKind::Team, "Maybe build it from the parser down.");
        assert_eq!(unpark(), None);

        world
            .jobs
            .script(JobKind::Build, JobState::Failed, JobOutput::None);
        assert_eq!(drive(&world).value["report"]["reason"], "job_failed");
        decide(DecisionKind::Role, "Build it from the parser down.");
        assert_eq!(unpark(), Some(serde_json::json!("D-1-2")));

        // The build fails again and parks after the decision: a bare
        // unpark of that park names none.
        world
            .jobs
            .script(JobKind::Build, JobState::Failed, JobOutput::None);
        assert_eq!(drive(&world).value["report"]["reason"], "job_failed");
        assert_eq!(unpark(), None);
    }

    /// `yard answer` takes an answer only while the ticket's last record is
    /// the questions park, so an answer never lands before the park and is
    /// parked over.
    #[test]
    fn answer_needs_the_questions_park_last() {
        use crate::conductor::{ParkReport, Step};
        use crate::types::JobId;

        let world = World::new("answer-park");
        world.new_ticket("a", &[]);
        let (store, id) = (&world.store, TicketId(1));
        let (name, payload) = Event::QuestionsAsked {
            job: JobId(1),
            questions: vec!["Fade or cut?".to_string()],
            description: Default::default(),
            warning: None,
        }
        .to_row()
        .unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let answer = || world.yard(&["answer", "t-1", "--by", "surveyor", "--text", "A fade."]);

        let error = answer().unwrap_err();
        assert!(
            error.to_string().contains("no unanswered questions"),
            "{error}"
        );
        assert_eq!(store.events(id).unwrap().len(), 1);
        assert!(store.decisions(id).unwrap().is_empty());

        let park = Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers, for surveyor: Fade or cut?".to_string(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        answer().unwrap();
        assert_eq!(world.value(&["events", "t-1"])[3]["name"], "unparked");
    }

    /// `docs/design/pipeline.md`, P3: a job's `question` park takes an
    /// answer, which records `question.answered` (not `questions.answered`)
    /// and unparks. `--then` names an earlier job node of the ticket's
    /// pipeline; one that comes after the node that asked, or one the
    /// pipeline does not have, is refused and nothing is written.
    #[test]
    fn answer_then_sends_a_question_back_only_to_an_earlier_node() {
        use crate::conductor::{ParkReport, Step};
        use crate::ports::job_runner::JobKind;

        let world = World::new("answer-then");
        world.new_ticket("a", &[]);
        let (store, id) = (&world.store, TicketId(1));
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        let asked = json!({"question": "Refuse or evict?", "kind": "design", "checked": "docs"});
        store
            .insert_handoff(job.id, id, "build", "question", &asked)
            .unwrap();
        let park = Event::Parked(ParkReport {
            step: Step::Build,
            reason: ParkReason::Question,
            seen: "the build job asks (design): Refuse or evict?".to_string(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let before = store.events(id).unwrap().len();
        let answer = |then: &str| {
            world.yard(&[
                "answer", "t-1", "--by", "surveyor", "--text", "Refuse.", "--then", then,
            ])
        };

        for (then, says) in [
            ("fix", "comes after build"),
            ("format", "pipeline default has no node format"),
            ("check", "not a job node"),
        ] {
            let error = answer(then).unwrap_err().to_string();
            assert!(error.contains(says), "{then}: {error}");
            assert_eq!(store.events(id).unwrap().len(), before, "{then}");
            assert!(store.decisions(id).unwrap().is_empty(), "{then}");
        }

        answer("questions").unwrap();
        let events = store.events(id).unwrap();
        let names: Vec<&str> = events.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[before..], ["question.answered", "unparked"]);
        assert_eq!(
            events[before].payload,
            json!({"by": "surveyor", "then": "questions"})
        );
        assert_eq!(store.decisions(id).unwrap().len(), 1);
    }

    /// `--then` is for a job's question: the question pass's park refuses it.
    #[test]
    fn answer_then_is_refused_on_the_question_pass_park() {
        use crate::conductor::{ParkReport, Step};

        let world = World::new("answer-then-pass");
        world.new_ticket("a", &[]);
        let (store, id) = (&world.store, TicketId(1));
        let park = Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers".to_string(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        let error = world
            .yard(&[
                "answer", "t-1", "--by", "surveyor", "--text", "A fade.", "--then", "build",
            ])
            .unwrap_err()
            .to_string();
        assert!(error.contains("only a job's `question` park"), "{error}");
    }

    /// A park moved to another taker is still the ticket's last park: the
    /// new taker answers its questions.
    #[test]
    fn answer_works_after_the_park_moved() {
        use crate::conductor::{ParkReport, Step};

        let world = World::new("answer-moved");
        world.new_ticket("a", &[]);
        let (store, id) = (&world.store, TicketId(1));
        let park = Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers".to_string(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
        world
            .yard(&[
                "park", "move", "t-1", "--to", "flywheel", "--why", "yours", "--by", "surveyor",
            ])
            .unwrap();
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "park.moved");
        world
            .yard(&["answer", "t-1", "--by", "flywheel", "--text", "A fade."])
            .unwrap();
        assert_eq!(store.events(id).unwrap().last().unwrap().name, "unparked");
    }

    /// A ticket whose `kind` job failed, parked `job_failed`.
    fn parked_on_failed(name: &str, kind: JobKind) -> World {
        let world = World::new(name);
        world.new_ticket("Work", &[]);
        world.jobs.script(kind, JobState::Failed, JobOutput::None);
        let park = drive(&world);
        assert_eq!(park.code, EXIT_PARK, "{}", park.text);
        assert_eq!(park.value["report"]["reason"], "job_failed");
        world
    }

    const NOTE: &str = "Keep that commit and go on.";

    /// `world` with a repo's own `pr.md` that puts back `{decisions}`: the
    /// shipped one holds none (descriptions.md, amendment 2), and the
    /// placeholder stays valid for a repo that wants it.
    fn listing_decisions(mut world: World) -> World {
        let own = "{link}\n\n{changed}\n\n## Decisions\n\n{decisions}\n\n{note}\n";
        world.config.templates.pr = crate::templates::PrTemplate::parse(own).unwrap();
        world
    }

    /// Identities 18 end to end: a build refused a push parks `denied`; an
    /// override under a ratified decision sends the next build the command
    /// to run once; refused again, the park says so and only `--ran` is
    /// taken, which a store run alone refuses, since it cannot read the
    /// commits a push would push.
    #[test]
    fn an_override_reaches_the_next_brief_and_a_second_refusal_takes_only_ran() {
        use crate::ports::job_runner::{Blocked, BlockedKind};
        use crate::store::DecisionKind;

        const PUSH: &str = "git push origin HEAD:yard/t-1";
        let world = World::new("override");
        world.new_ticket("Work", &[]);
        let denied = || {
            JobOutput::Blocked(Blocked {
                kind: BlockedKind::Denied,
                text: format!("{PUSH} | cwd: /lane | refused by: no pushes"),
                command: Some(PUSH.to_string()),
                cwd: Some("/lane".to_string()),
                refused: Some("no pushes".to_string()),
                reading: None,
            })
        };
        world
            .jobs
            .script(JobKind::Build, JobState::Failed, denied());
        world
            .jobs
            .script(JobKind::Build, JobState::Failed, denied());
        let park = drive(&world);
        assert_eq!(park.value["report"]["reason"], "denied", "{}", park.text);
        let text = format!("The guard is wrong: `{PUSH}` pushes the ticket's own branch.");
        let decision = world
            .store
            .record_decision(
                TicketId(1),
                DecisionKind::Team,
                &text,
                None,
                Some("surveyor"),
                Some("flywheel"),
            )
            .unwrap()
            .name();
        let base = ["unpark", "t-1", "--by", "flywheel", "--override"];
        let missing = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&base));
        assert!(missing.is_err(), "--override needs --decision");
        let override_ = [&base[..], &["--decision", &decision]].concat();
        let noted = [&override_[..], &["--note", "go"]].concat();
        let both = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&noted));
        assert!(both.is_err(), "--override takes no note");
        world.yard(&override_).unwrap();

        let again = drive(&world);
        assert_eq!(again.value["report"]["reason"], "denied", "{}", again.text);
        let builds: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .collect();
        assert_eq!(builds.len(), 2);
        assert!(!builds[0].brief.contains("A refused command, overridden"));
        let brief = &builds[1].brief;
        assert!(
            brief.contains("## A refused command, overridden"),
            "{brief}"
        );
        assert!(brief.contains(&format!("    {PUSH}\n")), "{brief}");
        assert!(
            brief.contains(&format!(
                "{decision}, made by surveyor and ratified by flywheel, rules that refusal false"
            )),
            "{brief}"
        );
        assert!(
            brief.contains("Run that command once, word for word"),
            "{brief}"
        );

        let record = world.store.events(TicketId(1)).unwrap();
        let last = record
            .iter()
            .rev()
            .find(|row| row.name == "parked")
            .unwrap();
        assert_eq!(last.payload["refused_twice"], json!(true));
        let retry = world.yard(&override_).unwrap_err().to_string();
        assert!(retry.contains("the one retry is spent"), "{retry}");
        let alone = [&override_[..], &["--ran-as", "git push"]].concat();
        let alone = Cli::try_parse_from(["yard", "--config", "x"].iter().chain(&alone));
        assert!(alone.is_err(), "--ran-as needs --ran");
        let ran = [&override_[..], &["--ran"]].concat();
        let ran = world.yard(&ran).unwrap_err().to_string();
        assert!(ran.contains("could not read the commits"), "{ran}");
    }

    /// harness.md section 2 (H6): a note to the lane with no job running is
    /// at the head of the next author-side brief under `## Notes`, and not
    /// in the one after; a lane's token may not write one, nor anything but
    /// a note on a ticket. Every brief says how a message from yard arrives.
    #[test]
    fn a_note_to_the_lane_is_in_the_next_author_brief_once() {
        const LANE_NOTE: &str = "The fixture you need is on main now, merge it.";
        let world = World::new("lane-note");
        world.new_ticket("Work", &[]);
        let to_lane = |caller: &str, kind: &str, ticket: Option<&str>| {
            let mut args = vec![
                "post", "--from", "surveyor", "--to", "lane", "--kind", kind, "--text", LANE_NOTE,
            ];
            if let Some(ticket) = ticket {
                args.extend(["--ticket", ticket]);
            }
            world.yard_as(caller, &args)
        };
        let refused = to_lane("lane:t-1", "note", Some("t-1"))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("never a lane"), "{refused}");
        let refused = to_lane("surveyor", "alert", Some("t-1"))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("--kind note"), "{refused}");
        let refused = to_lane("surveyor", "note", None).unwrap_err().to_string();
        assert!(refused.contains("--ticket"), "{refused}");
        let note = to_lane("surveyor", "note", Some("t-1")).unwrap().value["id"]
            .as_i64()
            .unwrap();

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);

        // The question pass is the first job doing the ticket's work.
        let started = world.jobs.started();
        let authors: Vec<_> = started
            .iter()
            .filter(|spec| crate::store::author_side(spec.kind))
            .collect();
        assert_eq!(
            authors.iter().map(|spec| spec.kind).collect::<Vec<_>>(),
            [JobKind::Questions, JobKind::Build]
        );
        let line = format!("- P-{note} by surveyor: {LANE_NOTE}\n");
        assert!(
            authors[0].brief.starts_with("## Notes\n\n"),
            "{}",
            authors[0].brief
        );
        assert!(authors[0].brief.contains(&line), "{}", authors[0].brief);
        for spec in started.iter().filter(|spec| spec.kind != JobKind::Check) {
            assert!(
                spec.brief.contains(crate::sends::HOW_IT_ARRIVES),
                "{}: {}",
                spec.kind,
                spec.brief
            );
            if spec.kind != JobKind::Questions {
                assert!(!spec.brief.contains(LANE_NOTE), "{}", spec.brief);
            }
        }
    }

    /// `unpark --note` records one `role` decision and one `unparked`; the
    /// next build brief and the PR it opens carry the note.
    #[test]
    fn an_unpark_note_reaches_the_build_brief_and_the_pr_body() {
        use crate::store::DecisionKind;

        let world = listing_decisions(parked_on_failed("unpark-note", JobKind::Build));
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        let output = world.yard(&unpark).unwrap();
        assert_eq!(output.text, "D-1-1 recorded; t-1 may run again");

        let decisions = world.store.decisions(TicketId(1)).unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].kind, DecisionKind::Role);
        assert_eq!(decisions[0].text, NOTE);
        assert_eq!(decisions[0].decided_by.as_deref(), Some("flywheel"));
        let record = world.store.events(TicketId(1)).unwrap();
        let unparks = record.iter().filter(|e| e.name == "unparked").count();
        assert_eq!(unparks, 1);
        assert_eq!(record.last().unwrap().name, "unparked");

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let builds: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .collect();
        assert_eq!(builds.len(), 2);
        assert!(!builds[0].brief.contains(NOTE));
        assert!(
            builds[1].brief.contains(&format!("- D-1-1: {NOTE}")),
            "{}",
            builds[1].brief
        );
        let body = &world.github.opened()[0].body;
        assert!(
            body.contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
            "{body}"
        );
    }

    /// The shipped `pr.md` lists no decisions and no note (descriptions.md,
    /// amendment 2): an owner decision, a role decision and a role's
    /// unpark note reach the build brief but none of the PR's body.
    #[test]
    fn the_shipped_pr_body_carries_no_decision_and_no_note() {
        use crate::store::DecisionKind;

        const OWNER_SAID: &str = "Ship the widget without the gear.";
        const ROLE_SAID: &str = "The gear waits for its own ticket.";
        let world = parked_on_failed("no-decisions-in-pr", JobKind::Build);
        let store = &world.store;
        store
            .record_decision(
                TicketId(1),
                DecisionKind::Owner,
                OWNER_SAID,
                None,
                Some("owner"),
                None,
            )
            .unwrap();
        store
            .record_decision(
                TicketId(1),
                DecisionKind::Role,
                ROLE_SAID,
                None,
                None,
                Some("flywheel"),
            )
            .unwrap();
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        world.yard(&unpark).unwrap();

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let builds: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Build)
            .collect();
        assert!(builds[1].brief.contains(NOTE), "{}", builds[1].brief);
        let opened = world.github.opened();
        let bodies = world.github.bodies();
        let all = opened
            .iter()
            .map(|pr| pr.body.as_str())
            .chain(bodies.iter().map(|(_, body)| body.as_str()));
        let mut seen = 0;
        for body in all {
            seen += 1;
            assert!(!body.contains("## Decisions"), "{body}");
            for text in [OWNER_SAID, ROLE_SAID, NOTE, "D-1-"] {
                assert!(!body.contains(text), "{text} in {body}");
            }
        }
        assert!(seen > 0);
    }

    /// A note given after the PR opened reaches its body at the next push.
    #[test]
    fn an_unpark_note_reaches_an_open_pr_body_at_the_next_push() {
        use crate::types::PrNumber;

        let world = listing_decisions(parked_on_failed("unpark-note-open", JobKind::Review));
        assert_eq!(world.github.opened().len(), 1);
        assert!(!world.github.opened()[0].body.contains(NOTE));
        assert!(world.github.bodies().is_empty());
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        world.yard(&unpark).unwrap();

        // The review finds one thing; its fix is pushed.
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let bodies = world.github.bodies();
        assert!(!bodies.is_empty());
        assert!(bodies.iter().all(|(pr, _)| *pr == PrNumber(1)));
        assert!(
            bodies[0]
                .1
                .contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
            "{}",
            bodies[0].1
        );
    }

    /// An owner's note (the console's unpark) is listed in the PR's
    /// Decisions as `owner`, and refreshes an open PR's body at the push.
    #[test]
    fn an_owner_note_reaches_an_open_pr_body_as_owner() {
        use crate::store::DecisionKind;

        let world = listing_decisions(parked_on_failed("owner-note-open", JobKind::Review));
        let owner = Some("owner");
        let store = &world.store;
        store
            .record_decision(TicketId(1), DecisionKind::Owner, NOTE, None, owner, None)
            .unwrap();
        store.unpark(TicketId(1), "owner", || Ok(())).unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        let bodies = world.github.bodies();
        assert!(!bodies.is_empty(), "an owner note alone refreshes the body");
        assert!(
            bodies[0]
                .1
                .contains(&format!("## Decisions\n\n- D-1-1 (owner): {NOTE}")),
            "{}",
            bodies[0].1
        );
        let builds: Vec<_> = world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Review)
            .collect();
        let brief = &builds.last().unwrap().brief;
        assert!(
            brief.contains(&format!("- D-1-1 (owner): {NOTE}")),
            "{brief}"
        );
    }

    /// A body that fails to set pushes nothing: a push with no `push.done`
    /// would show the PR read a head the record lacks and park the lane.
    #[test]
    fn a_failed_pr_body_update_leaves_nothing_pushed_to_retry() {
        let world = listing_decisions(parked_on_failed("unpark-note-body-fails", JobKind::Review));
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        world.yard(&unpark).unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![("off by one".to_string(), Cause::Implementation)],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let pushes = world.git.pushed().len();
        let pushed_events = |world: &World| {
            let record = world.store.events(TicketId(1)).unwrap();
            record.iter().filter(|e| e.name == "push.done").count()
        };
        let recorded = pushed_events(&world);

        world.github.fail_next_set_pr_body();
        let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
        for _ in 0..20 {
            if world.yard(&args).is_err() {
                break;
            }
        }
        assert_eq!(world.git.pushed().len(), pushes);
        assert_eq!(pushed_events(&world), recorded);
        assert!(world.github.bodies().is_empty());

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert!(world.git.pushed().len() > pushes);
        let bodies = world.github.bodies();
        assert!(bodies[0].1.contains(&format!("- D-1-1 (flywheel): {NOTE}")));
    }

    /// A note recorded after the PR's body was built and before GitHub opened
    /// it is in the body set after the open.
    #[test]
    fn a_note_recorded_as_the_pr_opens_reaches_its_body() {
        use crate::ports::clock::fake::FakeClock;
        use crate::store::DecisionKind;

        let world = listing_decisions(parked_on_failed("unpark-note-race", JobKind::Build));
        let unpark = ["unpark", "t-1", "--by", "flywheel"];
        world.yard(&unpark).unwrap();
        let database = world.config.database.clone();
        world.github.before_next_open(move || {
            let clock = Arc::new(FakeClock::new(Timestamp(2_000)));
            let store = Store::open(&database, clock).unwrap();
            let by = Some("flywheel");
            let kind = DecisionKind::Role;
            store
                .record_decision(TicketId(1), kind, NOTE, None, by, None)
                .unwrap();
        });

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert!(!world.github.opened()[0].body.contains(NOTE));
        let bodies = world.github.bodies();
        assert!(
            bodies
                .iter()
                .any(|(_, body)| body.contains(&format!("- D-1-1 (flywheel): {NOTE}"))),
            "{bodies:?}"
        );
    }

    /// A PR already open for the branch, with no `pr.opened` recorded, gets
    /// the role decisions in its body when the PR step finds it.
    #[test]
    fn an_unpark_note_reaches_a_pr_opened_outside_the_record() {
        use crate::ports::github::{GitHub, OpenPr};
        use crate::types::CommitSha;

        let world = listing_decisions(parked_on_failed("unpark-note-existing", JobKind::Build));
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", NOTE];
        world.yard(&unpark).unwrap();
        let existing = OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: "example/widgets".to_string(),
            branch: "yard/t-1".to_string(),
            head: CommitSha("c0".to_string()),
            title: "Work".to_string(),
            body: "someone's body".to_string(),
        };
        world.github.open_pr(&existing).unwrap();

        let done = drive(&world);
        assert_eq!(done.code, EXIT_DONE, "{}", done.text);
        assert_eq!(world.github.opened().len(), 1);
        let bodies = world.github.bodies();
        assert!(
            bodies[0]
                .1
                .contains(&format!("## Decisions\n\n- D-1-1 (flywheel): {NOTE}")),
            "{bodies:?}"
        );
    }

    /// The client sends a note file as stdin, and an unpark with no note
    /// file as it is: yardd reads no stdin for it.
    #[test]
    fn a_note_file_goes_to_yardd_as_stdin_and_no_file_as_none() {
        let dir = temp_dir("unpark-note-request");
        let path = dir.join("note.md");
        std::fs::write(&path, NOTE).unwrap();
        let parse = |args: &[&str]| {
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            Cli::try_parse_from(args).unwrap().command
        };
        let bare = request(&parse(&["unpark", "t-1"])).unwrap();
        assert!(matches!(
            bare.command,
            Command::Unpark(UnparkArgs {
                ruling_file: None,
                ..
            })
        ));
        assert_eq!(bare.stdin, "");
        let file = path.to_str().unwrap();
        let sent = request(&parse(&["unpark", "t-1", "--note-file", file])).unwrap();
        let Command::Unpark(UnparkArgs { ruling_file, .. }) = &sent.command else {
            panic!("an unpark");
        };
        assert_eq!(ruling_file.as_deref(), Some(Path::new("-")));
        assert_eq!(sent.stdin, NOTE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty note or one over 2,000 characters writes nothing.
    #[test]
    fn an_empty_or_over_long_unpark_note_writes_nothing() {
        let world = parked_on_failed("unpark-note-refused", JobKind::Build);
        let before = world.store.events(TicketId(1)).unwrap().len();
        let long = "x".repeat(2_001);
        let padded = format!("{} ", "x".repeat(2_000));
        let leading = format!("{}x", " ".repeat(2_000));
        for note in ["", "  \n", long.as_str(), padded.as_str(), leading.as_str()] {
            let unpark = ["unpark", "t-1", "--by", "flywheel", "--note", note];
            assert!(world.yard(&unpark).is_err(), "{note:?}");
        }
        let error = world
            .yard_with_stdin(
                &["unpark", "t-1", "--by", "flywheel", "--note-file", "-"],
                "",
            )
            .unwrap_err();
        assert!(error.to_string().contains("blank"), "{error}");
        let error = world
            .yard_with_stdin(
                &["unpark", "t-1", "--by", "flywheel", "--note-file", "-"],
                &padded,
            )
            .unwrap_err();
        assert!(error.to_string().contains("over"), "{error}");
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

        // 2,000 characters is taken, from a file as from the flag.
        let at_limit = "y".repeat(2_000);
        let unpark = ["unpark", "t-1", "--by", "flywheel", "--note-file", "-"];
        world.yard_with_stdin(&unpark, &at_limit).unwrap();
        assert_eq!(
            world.store.decisions(TicketId(1)).unwrap()[0].text,
            at_limit
        );
    }

    /// `yard run` starts every model job kind from the config file, and each
    /// model keeps the family the cross-family check reads.
    #[test]
    fn the_config_names_a_model_for_every_model_job_kind() {
        let config = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
        let models = models(&config.models);
        for kind in [
            JobKind::Diagnose,
            JobKind::Build,
            JobKind::Review,
            JobKind::Behaviour,
            JobKind::Questions,
            JobKind::Fix,
            JobKind::Verify,
            JobKind::Summarise,
        ] {
            for tier in Tier::ALL {
                assert!(models.contains_key(&(kind, tier)), "{kind} {tier}");
            }
        }
        assert_eq!(models.len(), 8 * 3);
        // With no `summarise` step, a summary runs on the `fix` list.
        assert_eq!(
            models[&(JobKind::Summarise, Tier::Small)],
            models[&(JobKind::Fix, Tier::Small)]
        );
        assert_eq!(
            models[&(JobKind::Behaviour, Tier::Small)][0].family,
            "family-b"
        );
        assert_eq!(models[&(JobKind::Build, Tier::Deep)][0].family, "family-a");
        assert_eq!(
            models[&(JobKind::Build, Tier::Small)][0].model,
            "model-a-small"
        );
        assert_eq!(
            models[&(JobKind::Fix, Tier::Deep)][0].model,
            "model-a-large"
        );
        assert_eq!(
            models[&(JobKind::Review, Tier::Deep)][0].effort.as_deref(),
            Some("high")
        );
        assert_eq!(models[&(JobKind::Review, Tier::Small)][0].effort, None);
    }

    #[test]
    fn a_ticket_takes_a_tier_at_creation_and_a_role_changes_it_on_the_record() {
        let world = World::new("tier");
        let small = world.value(&[
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Typo",
            "--tier",
            "small",
        ]);
        assert_eq!(small["tier"], "small");
        let row = world.value(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
        assert_eq!(row["name"], "tier.set");
        assert_eq!(row["payload"], json!({"tier": "deep", "by": "surveyor"}));
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert_eq!(shown.value["tier"], "deep");
        assert_eq!(shown.value["effective_tier"], "deep");
        assert!(shown.text.contains("\ntier: deep"), "{}", shown.text);
        assert!(parse_tier("huge").is_err());
    }

    /// Order O8 (`docs/design/order.md`, Amendment 2026-12-10): a bug with
    /// no milestone, in a repo that has milestones, reads "untriaged".
    #[test]
    fn ready_marks_a_bug_with_no_milestone_untriaged() {
        let world = World::new("untriaged");
        world.new_ticket("Drops an item", &["--kind", "bug"]);
        world.new_ticket("Add a widget", &[]);
        // Each ready ticket's id and whether it reads untriaged, by id.
        let untriaged = || -> BTreeMap<String, bool> {
            world
                .value(&["ticket", "ready"])
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    let id = row["id"].as_str().unwrap().to_string();
                    (id, row["untriaged"].as_bool().unwrap())
                })
                .collect()
        };
        let both = |one, two| BTreeMap::from([("t-1".to_string(), one), ("t-2".to_string(), two)]);
        // A repo with no milestones triages into none.
        assert_eq!(untriaged(), both(false, false));
        world.store.set_milestone(TicketId(2), Some("v1")).unwrap();
        assert_eq!(untriaged(), both(true, false));
        let text = world.yard(&["ticket", "ready"]).unwrap().text;
        let line = |id: &str| {
            text.lines()
                .find(|line| line.starts_with(&format!("{id}\t")))
                .unwrap()
                .to_string()
        };
        assert!(line("t-1").ends_with("\tuntriaged"), "{text}");
        assert!(!line("t-2").contains("untriaged"), "{text}");
        world.store.set_milestone(TicketId(1), Some("v1")).unwrap();
        assert_eq!(untriaged(), both(false, false));
    }

    /// Order O1 (`docs/design/order.md`, section 2).
    #[test]
    fn a_role_sets_a_priority_on_the_record_and_show_and_ready_print_it() {
        let world = World::new("priority");
        let refused = |args: &[&str]| world.yard(args).unwrap_err().to_string();
        let new = |title: &str, more: &[&str]| {
            let mut args = vec![
                "ticket",
                "new",
                "--repo",
                "example/widgets",
                "--title",
                title,
            ];
            args.extend(more);
            world.yard(&args)
        };
        // urgent needs a why; a why is one line of at most 200 bytes.
        let error = new("fix", &["--by", "surveyor", "--priority", "urgent"]).unwrap_err();
        assert!(error.to_string().contains("urgent needs --why"), "{error}");
        assert_eq!(world.store.list_tickets().unwrap(), Vec::new());
        let fix = new(
            "fix",
            &[
                "--by",
                "surveyor",
                "--priority",
                "urgent",
                "--why",
                "ci fails on main",
            ],
        )
        .unwrap()
        .value;
        assert_eq!(fix["priority"], "urgent");
        assert_eq!(fix["priority_by"], "surveyor");
        assert_eq!(fix["priority_why"], "ci fails on main");
        let events = world.store.events(TicketId(1)).unwrap();
        assert_eq!(events[0].name, "ticket.priority");
        assert_eq!(
            events[0].payload,
            json!({"level": "urgent", "by": "surveyor", "why": "ci fails on main"})
        );
        let plain = new("plain", &["--by", "flywheel"]).unwrap().value;
        assert_eq!(plain["priority"], "normal");
        assert_eq!(plain["priority_by"], json!(null));
        assert!(world.store.events(TicketId(2)).unwrap().is_empty());

        let long = "x".repeat(201);
        let urgent = ["ticket", "priority", "t-2", "urgent", "--by", "flywheel"];
        for why in ["two\nlines", long.as_str()] {
            let error = refused(&[&urgent[..], &["--why", why]].concat());
            assert!(error.contains("--why is"), "{error}");
        }
        assert!(refused(&urgent).contains("urgent needs --why"));
        // A lane sets no level.
        let error = refused(&["ticket", "priority", "t-2", "low", "--by", "lane:t-2"]);
        assert!(error.contains("lane:t-2 may not"), "{error}");
        assert!(world.store.events(TicketId(2)).unwrap().is_empty());

        let row = world.value(&["ticket", "priority", "t-2", "low", "--by", "flywheel"]);
        assert_eq!(row["name"], "ticket.priority");
        assert_eq!(
            row["payload"],
            json!({"level": "low", "by": "flywheel", "why": null})
        );
        // t-2 blocks the urgent t-1, so it reads urgent and inherits from it.
        world
            .yard(&["ticket", "block", "t-1", "--by", "t-2"])
            .unwrap();
        let shown = world.yard(&["ticket", "show", "t-2"]).unwrap();
        assert_eq!(shown.value["priority"], "low");
        assert_eq!(shown.value["priority_effective"], "urgent");
        assert_eq!(shown.value["priority_from"], "t-1");
        assert!(
            shown
                .text
                .contains("\npriority: urgent (own low, inherits from t-1), set by flywheel"),
            "{}",
            shown.text
        );
        let ready = world.yard(&["ticket", "ready"]).unwrap();
        assert_eq!(
            ready.text,
            "t-2\topen\ttask\texample/widgets\tplain\turgent (own low, inherits from t-1), set by flywheel"
        );
        assert_eq!(ready.value[0]["priority_effective"], "urgent");
        assert_eq!(ready.value[0]["started"], false);
        // Once its build has finished the row says it is started.
        world
            .store
            .append_event(TicketId(2), "build.done", &json!({}))
            .unwrap();
        let ready = world.yard(&["ticket", "ready"]).unwrap();
        assert!(
            ready.text.ends_with("set by flywheel\tstarted"),
            "{}",
            ready.text
        );
        assert_eq!(ready.value[0]["started"], true);
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(
            shown
                .text
                .contains("\npriority: urgent, set by surveyor: ci fails on main"),
            "{}",
            shown.text
        );

        // A level the owner set is the owner's.
        world
            .yard(&["ticket", "priority", "t-1", "normal", "--by", "owner"])
            .unwrap();
        let error = refused(&[
            "ticket", "priority", "t-1", "urgent", "--by", "surveyor", "--why", "again",
        ]);
        assert!(error.contains("set by owner"), "{error}");
        assert_eq!(
            world
                .store
                .ticket(TicketId(1))
                .unwrap()
                .priority_by
                .as_deref(),
            Some("owner")
        );
        assert!(parse_priority("high").is_err());
    }

    /// Order O3 (`docs/design/order.md`, section 4).
    #[test]
    fn a_role_or_the_owner_marks_a_ticket_as_fixing_main_and_a_lane_may_not() {
        let world = World::new("fixes-main");
        let refused = |args: &[&str]| world.yard(args).unwrap_err().to_string();
        let new = |more: &[&str]| {
            let mut args = vec![
                "ticket",
                "new",
                "--repo",
                "example/widgets",
                "--title",
                "fix",
            ];
            args.extend(more);
            world.yard(&args)
        };
        let error = new(&["--by", "surveyor", "--fixes-main"]).unwrap_err();
        assert!(error.to_string().contains("needs --why"), "{error}");
        assert_eq!(world.store.list_tickets().unwrap(), Vec::new());
        let error = new(&["--by", "lane:t-1", "--fixes-main", "--why", "w"]).unwrap_err();
        assert!(error.to_string().contains("lane:t-1 may not"), "{error}");
        // --why with neither --priority nor --fixes-main says nothing.
        let args = [
            "yard", "ticket", "new", "--repo", "o/r", "--title", "t", "--why", "w",
        ];
        assert!(Cli::try_parse_from(args).is_err());

        let fix = new(&["--by", "surveyor", "--fixes-main", "--why", "test x fails"])
            .unwrap()
            .value;
        assert_eq!(fix["fixes_main"], true);
        assert_eq!(fix["fixes_main_by"], "surveyor");
        assert_eq!(fix["fixes_main_why"], "test x fails");
        assert_eq!(fix["priority"], "normal");
        let events = world.store.events(TicketId(1)).unwrap();
        assert_eq!(events[0].name, "ticket.fixes_main");
        assert_eq!(
            events[0].payload,
            json!({"by": "surveyor", "set": true, "why": "test x fails"})
        );

        new(&["--by", "flywheel"]).unwrap();
        let mark = ["ticket", "fixes-main", "t-2", "--by", "flywheel"];
        assert!(refused(&mark).contains("needs --why"));
        let error = refused(&[
            "ticket",
            "fixes-main",
            "t-2",
            "--by",
            "lane:t-2",
            "--why",
            "w",
        ]);
        assert!(error.contains("lane:t-2 may not"), "{error}");
        let error = refused(&["ticket", "fixes-main", "t-2", "--by", "lane:t-2", "--clear"]);
        assert!(error.contains("lane:t-2 may not"), "{error}");
        assert!(world.store.events(TicketId(2)).unwrap().is_empty());

        let row = world.value(&[&mark[..], &["--why", "the base is broken"]].concat());
        assert_eq!(row["name"], "ticket.fixes_main");
        assert!(world.store.ticket(TicketId(2)).unwrap().fixes_main);
        let row = world.value(&["ticket", "fixes-main", "t-2", "--by", "owner", "--clear"]);
        assert_eq!(
            row["payload"],
            json!({"by": "owner", "set": false, "why": null})
        );
        let cleared = world.store.ticket(TicketId(2)).unwrap();
        assert!(!cleared.fixes_main);
        assert_eq!(cleared.fixes_main_by, None);

        // The mark is gone once the ticket closes.
        world.store.close_ticket(TicketId(1)).unwrap();
        let closed = world.store.ticket(TicketId(1)).unwrap();
        assert!(!closed.fixes_main);
        assert_eq!(closed.fixes_main_at, None);
        let error = refused(&["ticket", "fixes-main", "t-1", "--by", "owner", "--why", "w"]);
        assert!(error.contains("closed"), "{error}");
    }

    #[test]
    fn show_prints_the_ref_a_close_saved_until_it_is_deleted() {
        use crate::types::CommitSha;
        let world = World::new("saved-ref");
        world.new_ticket("Typo", &["--by", "surveyor"]);
        let append = |event: Event| {
            let (name, payload) = event.to_row().unwrap();
            world
                .store
                .append_event(TicketId(1), &name, &payload)
                .unwrap();
        };
        append(Event::CloseSaved {
            reference: "refs/yard/closed/t-1".to_string(),
            commit: CommitSha("abc123".to_string()),
        });
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(
            shown
                .text
                .contains("\nsaved work: refs/yard/closed/t-1 at abc123"),
            "{}",
            shown.text
        );
        assert_eq!(shown.value["saved_work"]["ref"], "refs/yard/closed/t-1");
        append(Event::CloseSavedDeleted {
            reference: "refs/yard/closed/t-1".to_string(),
        });
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(!shown.text.contains("saved work"), "{}", shown.text);
        assert_eq!(shown.value["saved_work"], Value::Null);
    }

    #[test]
    fn show_and_read_print_a_parks_text_then_a_blank_line_then_its_detail() {
        let world = World::new("park-detail");
        world.new_ticket("Typo", &["--by", "surveyor"]);
        let payload =
            json!({"step": "build", "reason": "job_failed", "seen": "error: boom", "logs": []});
        world
            .store
            .append_event(TicketId(1), "parked", &payload)
            .unwrap();
        let park = world.store.open_park(TicketId(1)).unwrap().unwrap();
        let detail = park.detail.clone().expect("a park carries its detail");
        assert!(detail.contains("error: boom"), "{detail}");
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(
            shown
                .text
                .ends_with(&format!("\n\n{}\n\n{detail}", park.body)),
            "{}",
            shown.text
        );
        let line = post_line(&park);
        let text = unescape(line.split('\t').nth(7).unwrap());
        assert_eq!(text, format!("{}\n\n{detail}", park.body));
    }

    #[test]
    fn wait_returns_a_park_with_its_blank_line_and_detail_in_the_text_field() {
        let world = World::new("park-wait-detail");
        world.new_ticket("Typo", &["--by", "surveyor"]);
        let payload =
            json!({"step": "build", "reason": "job_failed", "seen": "error: boom", "logs": []});
        world
            .store
            .append_event(TicketId(1), "parked", &payload)
            .unwrap();
        let park = world.store.open_park(TicketId(1)).unwrap().unwrap();
        let detail = park.detail.clone().unwrap();
        let taker = park.addressee.clone();
        let out = world
            .yard(&["wait", "--for", &taker, "--after", "0", "--timeout", "1"])
            .unwrap();
        let row = out
            .text
            .lines()
            .find(|line| line.starts_with(&format!("{}\t", park.id)))
            .unwrap_or_else(|| panic!("{}", out.text));
        // A row is one line: the field reverses to the body, a blank line, the detail.
        assert_eq!(
            unescape(row.split('\t').nth(7).unwrap()),
            format!("{}\n\n{detail}", park.body)
        );
    }

    #[test]
    fn show_puts_the_filer_after_the_whole_tier_line() {
        let world = World::new("raised-filer");
        world.new_ticket("Typo", &["--by", "surveyor"]);
        let (name, payload) = Event::TierRaised {
            to: Tier::Deep,
            paths: vec!["src/lib.rs".to_string()],
        }
        .to_row()
        .unwrap();
        world
            .store
            .append_event(TicketId(1), &name, &payload)
            .unwrap();
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(
            shown
                .text
                .contains("\ntier: deep (set normal, raised by the conductor)\nfiled by: surveyor"),
            "{}",
            shown.text
        );
    }

    #[test]
    fn labels_go_on_with_new_and_edit() {
        let world = World::new("move");
        let first = world.new_ticket("First", &["--label", "area:tui", "--label", "bug"]);
        assert_eq!(first["labels"], json!(["area:tui", "bug"]));
        // A label alone changes no text, so needs no --at.
        world.value(&["ticket", "edit", "t-1", "--label", "p1"]);
        let shown = world.value(&["ticket", "show", "t-1", "--json"]);
        assert_eq!(shown["labels"], json!(["area:tui", "bug", "p1"]));
        assert_eq!(shown["revision"], first["revision"]);
        let blank = world.yard(&[
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Blank",
            "--label",
            " ",
        ]);
        assert!(blank.is_err());
        assert_eq!(
            world.value(&["ticket", "list"]).as_array().unwrap().len(),
            1
        );
    }

    #[test]
    fn milestones_are_ranked_and_listed() {
        let world = World::new("move");
        for (title, milestone) in [("A", "v2"), ("B", "v1"), ("C", "v1")] {
            let ticket = world.new_ticket(title, &[]);
            let id = ticket["id"].as_str().unwrap().to_string();
            world.value(&["ticket", "milestone", &id, milestone]);
        }
        let rank = |args: &[&str]| world.yard(&[&["milestone", "rank"], args].concat());
        assert!(rank(&["v1", "1", "--by", "surveyor"]).is_err());
        assert!(rank(&["v7", "1", "--why", "W", "--by", "surveyor"]).is_err());
        let ranked = rank(&["v1", "1", "--why", "first", "--by", "surveyor"]).unwrap();
        assert_eq!(
            ranked.value,
            json!({"repo": "example/widgets", "name": "v1", "from": 2, "to": 1,
                   "by": "surveyor", "why": "first"})
        );
        let listed = world.yard(&["milestone", "list"]).unwrap();
        assert_eq!(listed.value[0]["name"], "v1");
        assert_eq!(
            listed.text,
            "example/widgets\n  1. v1  2 open, 0 done\n  2. v2  1 open, 0 done"
        );
        let other = world.yard(&["milestone", "list", "--repo", "example/gadgets"]);
        assert_eq!(other.unwrap().text, "no milestones");
    }

    #[test]
    fn labels_milestones_holds_and_diagnose_first_are_set_shown_and_filtered() {
        let world = World::new("move");
        let first = world.new_ticket("First", &["--diagnose-first"]);
        assert_eq!(first["diagnose_first"], true);
        world.new_ticket("Second", &[]);
        let ids = |args: &[&str]| {
            let listed = world.value(&[&["ticket", "list"], args].concat());
            let listed = listed.as_array().unwrap().iter();
            listed
                .map(|t| t["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };

        world.value(&["ticket", "label", "t-1", "area:tui"]);
        world.value(&["ticket", "label", "t-1", "bug"]);
        world.value(&["ticket", "label", "t-2", "area:tui"]);
        world.value(&["ticket", "milestone", "t-2", "v0.0.1"]);
        assert_eq!(ids(&["--label", "area:tui"]), ["t-1", "t-2"]);
        assert_eq!(ids(&["--label", "area:tui", "--label", "bug"]), ["t-1"]);
        assert_eq!(ids(&["--label", "area:*"]), Vec::<String>::new());
        assert_eq!(
            ids(&["--label", "area:tui", "--milestone", "v0.0.1"]),
            ["t-2"]
        );
        world.value(&["ticket", "label", "t-1", "bug", "--remove"]);
        assert_eq!(ids(&["--label", "bug"]), Vec::<String>::new());
        world.value(&["ticket", "milestone", "t-2", "--clear"]);
        assert_eq!(ids(&["--milestone", "v0.0.1"]), Vec::<String>::new());

        let ready = || ids(&[]).len() - world.value(&["ticket", "ready"]).as_array().unwrap().len();
        world.value(&[
            "ticket",
            "hold",
            "t-1",
            "--until",
            "2026-12-25",
            "--issue",
            "41",
        ]);
        world.value(&["ticket", "hold", "t-1", "--sighting"]);
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
        for line in [
            "\nlabels: area:tui",
            "\ndiagnose first",
            "\nheld until 2026-12-25 UTC",
            "\nheld until the next sighting on its issue",
            "\nheld until issue #41 closes",
        ] {
            assert!(shown.contains(line), "{line}: {shown}");
        }
        assert_eq!(ready(), 1);
        let held = world.value(&["ticket", "show", "t-1", "--json"]);
        assert_eq!(
            held["holds"],
            json!([
                {"kind": "date", "until": crate::store::parse_day("2026-12-25").unwrap().0},
                {"kind": "sighting"},
                {"kind": "issue", "issue": 41},
            ])
        );
        world.value(&["ticket", "hold", "t-1", "--clear", "--until"]);
        world.value(&["ticket", "hold", "t-1", "--clear", "--issue", "41"]);
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
        assert!(!shown.contains("held until 2026"), "{shown}");
        assert!(shown.contains("held until the next sighting"), "{shown}");
        assert_eq!(ready(), 1);
        world.value(&["ticket", "hold", "t-1", "--clear"]);
        assert_eq!(ready(), 0);

        for bad in [
            &["ticket", "hold", "t-1"][..],
            &["ticket", "hold", "t-1", "--until", "2026-02-30"],
            &["ticket", "hold", "t-1", "--until"],
        ] {
            assert!(
                matches!(world.yard(bad), Err(CliError::Usage(_))),
                "{bad:?}"
            );
        }

        // A merge hold leaves the ticket ready and shows who set it and why.
        world.value(&[
            "ticket",
            "hold",
            "t-1",
            "--merge-only",
            "--why",
            "measure first",
            "--by",
            "flywheel",
        ]);
        assert_eq!(ready(), 0);
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap().text;
        assert!(shown.contains("\nmerge held by flywheel since "), "{shown}");
        assert!(shown.contains(": measure first"), "{shown}");
        // A merge hold takes no start-hold kind, and --why needs it.
        for bad in [
            &["ticket", "hold", "t-1", "--merge-only", "--sighting"][..],
            &[
                "ticket",
                "hold",
                "t-1",
                "--merge-only",
                "--until",
                "2026-12-25",
            ],
        ] {
            let args = ["yard", "--config", "c"].iter().chain(bad);
            assert!(Cli::try_parse_from(args).is_err(), "{bad:?}");
        }
        let bad = ["ticket", "hold", "t-1", "--why", "x", "--sighting"];
        assert!(matches!(world.yard(&bad), Err(CliError::Usage(_))));
    }

    #[test]
    fn ticket_new_show_list_and_ready_print_tickets() {
        let world = World::new("new");
        let first = world.new_ticket("First", &[]);
        assert_eq!(
            first,
            json!({
                "id": "t-1",
                "github_issue": 1,
                "repo": "example/widgets",
                "title": "First",
                "body": "",
                "state": "open",
                "kind": "task",
                "internal": false,
                "created_at": 1_000,
                "tier": "normal",
                "filed_by": "unknown",
                "revision": 1,
                "priority": "normal",
                "priority_by": null,
                "priority_why": null,
                "priority_at": null,
                "fixes_main": false,
                "fixes_main_by": null,
                "fixes_main_why": null,
                "fixes_main_at": null,
                "labels": [],
                "milestone": null,
                "branch": null,
                "rounds_before": 0,
                "diagnose_first": false,
                "imported_label": null,
                "outside": false,
                "host_mark": null,
                "not_harness": [],
                "run_mark": false,
            })
        );
        let body = world.dir.join("body.md");
        std::fs::write(&body, "Sweep the lot.").unwrap();
        let options = [
            "--body-file",
            body.to_str().unwrap(),
            "--kind",
            "sweep",
            "--internal",
            "--github-issue",
            "12",
            "--blocked-by",
            "1",
            "--by",
            "surveyor",
        ];
        let second = world.new_ticket("Second", &options);
        assert_eq!(second["kind"], "sweep");
        assert_eq!(second["internal"], true);
        assert_eq!(second["github_issue"], 12);
        // The first got its issue when the command ran; the second is
        // internal and has the one it named.
        assert!(
            world
                .store
                .issues_wanted("example/widgets")
                .unwrap()
                .is_empty()
        );
        let filed = world.github.issue(IssueNumber(1)).unwrap();
        assert_eq!(filed.title, "First");
        assert!(world.github.issue(IssueNumber(2)).is_none());

        let shown = world.yard(&["ticket", "show", "t-2"]).unwrap();
        assert_eq!(shown.value["body"], "Sweep the lot.");
        assert_eq!(shown.value["blocked_by"], json!(["t-1"]));
        assert_eq!(shown.value["spent"]["jobs"], 0);
        assert_eq!(
            shown.text,
            "t-2\topen\tsweep\texample/widgets\tSecond\ntier: normal\nfiled by: surveyor\n\
             revision: 1\npriority: normal\nissue: #12\ninternal\nblocked by: t-1\n\nSweep the lot."
        );
        let list = world.yard(&["ticket", "list"]).unwrap();
        assert_eq!(list.value, json!([first, second]));
        assert_eq!(
            list.text,
            "t-1\topen\ttask\texample/widgets\tFirst\nt-2\topen\tsweep\texample/widgets\tSecond"
        );
        let mut ready = first.clone();
        ready["priority_effective"] = json!("normal");
        ready["priority_from"] = json!(null);
        ready["started"] = json!(false);
        ready["untriaged"] = json!(false);
        assert_eq!(world.value(&["ticket", "ready"]), json!([ready]));
    }

    #[test]
    fn a_body_of_dash_is_read_from_stdin() {
        let world = World::new("stdin");
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "T",
            "--body-file",
            "-",
        ];
        let ticket = world.yard_with_stdin(&new, "From stdin.\n").unwrap();
        assert_eq!(ticket.value["body"], "From stdin.\n");
        let missing = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "T",
            "--body-file",
        ];
        let error = world
            .yard(&[&missing[..], &["no-such-file"]].concat())
            .unwrap_err();
        assert!(error.to_string().starts_with("body: "), "{error}");
    }

    #[test]
    fn a_failed_issue_filing_leaves_the_ticket_made_and_says_so() {
        let world = World::new("new-unfiled");
        let args = [
            "yard",
            "--config",
            "unused.toml",
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Unfiled",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        let Command::Ticket {
            command: TicketCommand::New(new),
        } = &cli.command
        else {
            panic!("not a ticket new");
        };
        let made = execute_store_on(
            &cli.command,
            &world.store,
            &world.config,
            &mut "".as_bytes(),
            &|| Ok(()),
            &|_, _| Ok(true),
        )
        .unwrap();
        let told = with_issue(
            &world.store,
            new,
            made,
            || Err("GitHub is down".to_string()),
        )
        .unwrap();
        assert_eq!(told.value["github_issue"], Value::Null);
        assert!(told.notes[0].contains("GitHub is down"), "{:?}", told.notes);
        assert_eq!(
            world.store.issues_wanted("example/widgets").unwrap(),
            vec![TicketId(1)]
        );
    }

    /// `[tickets] title_max` (80 by default) bounds a title `ticket new`
    /// and `ticket edit --title` take, counted in characters, not bytes.
    #[test]
    fn a_title_over_title_max_is_refused_naming_the_limit_and_the_length() {
        let world = World::new("title-max");
        let fits = "é".repeat(80);
        world.new_ticket(&fits, &[]);
        let long = "a".repeat(81);
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            long.as_str(),
        ];
        let error = world.yard(&new).unwrap_err().to_string();
        assert!(error.contains("81 characters"), "{error}");
        assert!(error.contains("limit of 80"), "{error}");
        let edit = [
            "ticket", "edit", "t-1", "--at", "1", "--title", &long, "--by", "surveyor",
        ];
        let error = world.yard(&edit).unwrap_err().to_string();
        assert!(error.contains("81 characters"), "{error}");
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert_eq!(shown.value["title"], fits.as_str());
        assert_eq!(shown.value["revision"], 1);
    }

    #[test]
    fn ticket_edit_changes_the_text_at_the_revision_shown_and_show_prints_the_new_one() {
        let world = World::new("edit");
        world.new_ticket("Old", &["--by", "owner"]);
        let edit = |args: &[&str], stdin: &str| {
            let command = [&["ticket", "edit", "t-1"][..], args].concat();
            world.yard_with_stdin(&command, stdin)
        };

        // No --at, or a stale one, is refused naming the current revision.
        let stale = ["--at", "2", "--title", "New", "--by", "surveyor"];
        for args in [&["--title", "New", "--by", "surveyor"][..], &stale] {
            let error = edit(args, "").unwrap_err().to_string();
            assert!(error.contains("at revision 1"), "{error}");
        }
        let edited = edit(
            &["--at", "1", "--body-file", "-", "--by", "flywheel"],
            "A new body.",
        )
        .unwrap();
        assert_eq!(edited.value["name"], "ticket.edited");
        assert_eq!(edited.value["payload"]["by"], "flywheel");
        assert_eq!(edited.value["payload"]["body"], "");
        assert_eq!(edited.text, "t-1 edited by flywheel: now at revision 2");

        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert_eq!(shown.value["revision"], 2);
        assert_eq!(shown.value["title"], "Old");
        assert_eq!(shown.value["body"], "A new body.");
        assert!(shown.text.contains("\nrevision: 2\n"), "{}", shown.text);
        // An edit names some text to change.
        let bare = [
            "yard", "--config", "c", "ticket", "edit", "t-1", "--at", "2",
        ];
        assert!(Cli::try_parse_from(bare).is_err());
    }

    #[test]
    fn block_and_unblock_edit_edges_and_refuse_a_cycle() {
        let world = World::new("block");
        world.new_ticket("A", &[]);
        world.new_ticket("B", &["--blocked-by", "t-1"]);

        let error = world
            .yard(&["ticket", "block", "t-1", "--by", "2"])
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "ticket t-1 cannot be blocked by t-2: t-2 already waits on t-1"
        );
        assert!(world.yard(&["ticket", "block", "1", "--by", "1"]).is_err());

        let unblocked = world.value(&["ticket", "unblock", "t-2", "--by", "t-1"]);
        assert_eq!(unblocked["blocked_by"], json!([]));
        let blocked = world
            .yard(&["ticket", "block", "t-1", "--by", "t-2"])
            .unwrap();
        assert_eq!(blocked.value["blocked_by"], json!(["t-2"]));
        assert!(blocked.text.ends_with("blocked by: t-2"));
        let ready: Vec<Value> = serde_json::from_value(world.value(&["ticket", "ready"])).unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0]["id"], "t-2");
    }

    #[test]
    fn close_requests_the_close_and_the_next_pass_closes_the_ticket() {
        let world = World::new("close");
        world.new_ticket("A", &[]);
        world.new_ticket("B", &["--blocked-by", "t-1"]);
        let close = [
            "ticket",
            "close",
            "t-1",
            "--note",
            "Won't do: superseded by t-2.",
        ];

        let requested = world
            .yard(&[&close[..], &["--by", "surveyor"]].concat())
            .unwrap();
        assert_eq!(requested.value["name"], "close.requested");
        assert_eq!(
            requested.value["payload"],
            json!({"reason": "Won't do: superseded by t-2.", "by": "surveyor"})
        );
        assert_eq!(
            requested.text,
            "t-1 close requested; the next `yard run t-1` closes it"
        );
        assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "open");

        let done = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
        assert_eq!(done.code, EXIT_DONE);
        assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "closed");
        assert!(world.jobs.started().is_empty());
        let again = world.yard(&[&close[..], &["--by", "surveyor"]].concat());
        assert_eq!(again.unwrap_err().to_string(), "ticket t-1 is closed");
    }

    #[test]
    fn status_with_a_role_sets_its_status_and_without_one_needs_yardd() {
        let world = World::new("role-status");
        let set = world
            .yard(&[
                "status",
                "--role",
                "flywheel",
                "--doing",
                "holding t-56",
                "--waiting",
                "CI on t-41",
                "--waiting",
                "t-58's plan",
            ])
            .unwrap();
        assert_eq!(set.text, "flywheel: holding t-56");
        assert_eq!(
            set.value,
            json!({"name": "flywheel", "doing": "holding t-56", "since": 1_000,
                   "waiting": ["CI on t-41", "t-58's plan"]})
        );
        assert_eq!(
            world
                .store
                .role_status("flywheel")
                .unwrap()
                .unwrap()
                .waiting,
            ["CI on t-41", "t-58's plan"]
        );
        let unknown = world.yard(&["status", "--role", "owner", "--doing", "x"]);
        assert!(
            unknown
                .unwrap_err()
                .to_string()
                .contains("owner is not a role")
        );
        assert!(matches!(
            world.yard(&["status"]),
            Err(CliError::NeedsService("status"))
        ));
        for args in [
            &["status", "--role", "flywheel"][..],
            &["status", "--doing", "x"],
            &["status", "--waiting", "x"],
        ] {
            let args = ["yard", "--config", "c"].iter().chain(args);
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn status_takes_the_roles_the_config_names() {
        let mut world = World::new("role-status-config");
        let text = testing::text("yard.db") + "\n[roles.coordinator]\n\n[roles.design]\n";
        world.config.roles = Config::parse(&text, Path::new("")).unwrap().roles;
        let set = world.yard(&["status", "--role", "coordinator", "--doing", "x"]);
        assert_eq!(set.unwrap().text, "coordinator: x");
        // A built-in stays a role when the table leaves it out.
        let built_in = world.yard(&["status", "--role", "surveyor", "--doing", "x"]);
        assert_eq!(built_in.unwrap().text, "surveyor: x");
        let refused = world.yard(&["status", "--role", "nobody", "--doing", "x"]);
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("nobody is not a role")
        );
    }

    #[test]
    fn a_blank_resolution_note_is_refused() {
        for note in ["", "   ", "\n\t"] {
            let args = [
                "yard", "--config", "c", "ticket", "close", "t-1", "--by", "s", "--note", note,
            ];
            let error = Cli::try_parse_from(args).unwrap_err();
            assert!(
                error.to_string().contains("the resolution note is blank"),
                "{error}"
            );
        }
    }

    /// A job runner that runs `during` once, as its first job starts: a
    /// stand-in for something happening while a conductor waits on a job.
    struct During<'a> {
        jobs: &'a FakeJobRunner,
        during: std::cell::RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    }

    impl JobRunner for During<'_> {
        fn pick(&self, spec: &JobSpec) -> Option<Pick> {
            self.jobs.pick(spec)
        }
        fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
            let handle = self.jobs.start(key, spec)?;
            if let Some(during) = self.during.borrow_mut().take() {
                during();
            }
            Ok(handle)
        }
        fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
            self.jobs.find(key)
        }
        fn stop(&self, key: &str) -> Result<(), PortError> {
            self.jobs.stop(key)
        }
        fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
            self.jobs.wait(job)
        }
        fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
            self.jobs.result(job)
        }
    }

    #[test]
    fn a_close_while_a_pass_runs_ends_that_pass_with_the_claim_lost() {
        let world = World::new("close-claimed");
        world.new_ticket("Work", &[]);
        let close = TicketCommand::Close {
            ticket: TicketId(1),
            note: "Abandoned.".to_string(),
            by: Some("surveyor".to_string()),
        };
        let jobs = During {
            jobs: &world.jobs,
            during: std::cell::RefCell::new(Some(Box::new(|| {
                ticket_command(
                    &close,
                    &world.store,
                    &world.config,
                    &mut "".as_bytes(),
                    &|| Ok(()),
                )
                .unwrap();
            }))),
        };
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs: &jobs,
            git: &world.git,
        };
        let run = Command::Run {
            ticket: TicketId(1),
            host: Some("lane-host".to_string()),
            holder: Some("lane-a".to_string()),
        };

        let error = execute(&run, &env, &mut "".as_bytes()).unwrap_err();

        assert_eq!(
            error.to_string(),
            "lane-a no longer holds the claim on ticket t-1"
        );
        let events: Vec<String> = world
            .store
            .events(TicketId(1))
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            events,
            ["placed", "claim.done", "job.started", "close.requested"]
        );
        assert!(world.git.pushed().is_empty());
        assert!(world.github.opened().is_empty());
    }

    /// Run `t-1` on `lane-host` with `jobs`.
    fn pass(world: &World, jobs: &dyn JobRunner) -> Result<Output, CliError> {
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs,
            git: &world.git,
        };
        let run = Command::Run {
            ticket: TicketId(1),
            host: Some("lane-host".to_string()),
            holder: None,
        };
        execute(&run, &env, &mut "".as_bytes())
    }

    /// identities.md section 3, D-162-1: `--direct` hears no worker, so it
    /// holds a host that runs through one to the strictest rule, for `run`
    /// and for `claim` alike; a ticket marked for another host, or for none,
    /// is not run or claimed there.
    /// D-378-1: `yard --direct run` and `yard --direct claim` refuse a
    /// ticket marked `run`, writing nothing.
    #[test]
    fn a_direct_run_or_claim_refuses_a_ticket_marked_run() {
        let world = World::new("direct-run-mark");
        world.new_ticket("By hand", &[]);
        world
            .store
            .set_run_mark(TicketId(1), false, "surveyor")
            .unwrap();
        let bar = "t-1 is marked run: roles work it by hand; clear the mark to start a job \
                   (`yard ticket mark t-1 run --clear`)";
        let ran = world.yard(&["run", "t-1"]).unwrap_err().to_string();
        assert!(ran.contains(bar), "{ran}");
        let claimed = world
            .yard(&["claim", "t-1", "--holder", "someone", "--lease-secs", "60"])
            .unwrap_err()
            .to_string();
        assert!(claimed.contains(bar), "{claimed}");
        assert!(!world.store.is_claimed(TicketId(1)).unwrap());
        assert!(world.store.runs(TicketId(1)).unwrap().is_empty());
    }

    #[test]
    fn a_direct_run_or_claim_on_a_worker_host_follows_the_host_marks() {
        let mut world = World::new("direct-marks");
        let path = world.dir.join("yard.toml");
        let text = testing::text("yard.db")
            .replacen(
                "\n[github]\n",
                "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"far.token\"\n\n[github]\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        std::fs::write(&path, text).unwrap();
        world.config = Config::load(&path).unwrap();
        world.store =
            Store::open_configured(&world.config, Arc::new(FakeClock::new(Timestamp(1_000))))
                .unwrap();
        world.new_ticket("Unmarked", &[]);
        world.new_ticket("Marked", &[]);
        world
            .store
            .set_host_mark(TicketId(2), Some("far-host"), "surveyor")
            .unwrap();

        let run = |ticket: &str, host: &str| {
            world
                .yard(&["run", ticket, "--host", host])
                .unwrap_err()
                .to_string()
        };
        // An unmarked ticket is not run on a host that may take only marked
        // ones, and a marked one on no other host.
        assert!(
            run("t-1", "far-host").contains("far-host takes only tickets marked host:far-host")
        );
        assert!(run("t-2", "lane-host").contains("t-2 is marked for host far-host, not lane-host"));
        let claim = |ticket: &str, holder: &str| {
            world
                .yard(&["claim", ticket, "--holder", holder, "--lease-secs", "60"])
                .unwrap_err()
                .to_string()
        };
        assert!(claim("t-1", "run@far-host").contains("t-1 not claimed: far-host takes only"));
        assert!(claim("t-2", "run@lane-host").contains("marked for host far-host, not lane-host"));
        assert!(claim("t-2", "someone").contains("claimed only as run@far-host"));
        // Nothing was written.
        assert!(!world.store.is_claimed(TicketId(1)).unwrap());
        assert!(!world.store.is_claimed(TicketId(2)).unwrap());
        // Its own host's holder claims the marked ticket, and the host that
        // runs in this process takes the unmarked one.
        world
            .yard(&[
                "claim",
                "t-2",
                "--holder",
                "run@far-host",
                "--lease-secs",
                "60",
            ])
            .unwrap();
        world
            .yard(&[
                "claim",
                "t-1",
                "--holder",
                "run@lane-host",
                "--lease-secs",
                "60",
            ])
            .unwrap();
    }

    #[test]
    fn a_second_pass_over_a_ticket_on_one_host_exits_at_once() {
        let world = World::new("two-passes");
        world.new_ticket("Work", &[]);
        let second = std::cell::RefCell::new(None);
        let jobs = During {
            jobs: &world.jobs,
            during: std::cell::RefCell::new(Some(Box::new(|| {
                *second.borrow_mut() = Some(pass(&world, &world.jobs));
            }))),
        };

        let first = pass(&world, &jobs).unwrap();

        let second = second.take().unwrap().unwrap_err();
        assert_eq!(
            second.to_string(),
            "a pass over ticket t-1 is already running on this host"
        );
        assert_eq!(first.code, EXIT_DONE);
        assert_eq!(world.store.runs(TicketId(1)).unwrap().len(), 1);
        // The lock went with the first pass: a later one runs.
        assert!(pass(&world, &world.jobs).is_ok());
    }

    #[test]
    fn a_closing_pass_waits_while_another_pass_holds_the_ticket() {
        let world = World::new("close-waits");
        world.new_ticket("Work", &[]);
        let close = TicketCommand::Close {
            ticket: TicketId(1),
            note: "Abandoned.".to_string(),
            by: Some("surveyor".to_string()),
        };
        let second = std::cell::RefCell::new(None);
        let jobs = During {
            jobs: &world.jobs,
            during: std::cell::RefCell::new(Some(Box::new(|| {
                ticket_command(
                    &close,
                    &world.store,
                    &world.config,
                    &mut "".as_bytes(),
                    &|| Ok(()),
                )
                .unwrap();
                *second.borrow_mut() = Some(pass(&world, &world.jobs));
            }))),
        };

        let first = pass(&world, &jobs).unwrap_err();

        let second = second.take().unwrap().unwrap();
        assert_eq!(second.code, EXIT_WAIT);
        assert_eq!(
            second.text,
            "wait at after_merge: another pass over the ticket is running on this host"
        );
        assert!(
            first.to_string().contains("no longer holds the claim"),
            "{first}"
        );
        assert_eq!(world.store.runs(TicketId(1)).unwrap().len(), 1);
        assert!(world.git.removed().is_empty());
        let done = pass(&world, &world.jobs).unwrap();
        assert_eq!(done.code, EXIT_DONE);
        assert_eq!(world.git.removed().len(), 1);
    }

    /// A valid pipeline that has one review, a code review, and no
    /// behaviour review.
    const ONE_REVIEW: &str = r#"
[pipeline.default.build]
type = "job"
brief = "build"
done = "check"

[pipeline.default.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.default.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.default.publish]
type = "publish"
done = "wait_ci"

[pipeline.default.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.default.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.default.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.default.merge]
type = "merge"
"#;

    /// Append `event` to t-1's record.
    fn append_to_t1(world: &World, event: &Event) {
        let (name, payload) = event.to_record().unwrap();
        world
            .store
            .append_event(TicketId(1), &name, &payload)
            .unwrap();
    }

    /// pipeline.md, P7: `yard pipeline check` prints each refusal of a
    /// file, and with `--against-open` names the open tickets it would park
    /// `pipeline_changed`.
    #[test]
    fn pipeline_check_refuses_a_file_and_lists_the_tickets_it_would_park() {
        let world = World::new("pipeline-check");
        world.new_ticket("Work", &[]);
        // t-1's last node done is the behaviour review, which the file's
        // pipeline does not have.
        append_to_t1(
            &world,
            &Event::Reviewed {
                node: None,
                job: crate::types::JobId(1),
                review: crate::types::ReviewId(1),
                commit: crate::types::CommitSha("c1".to_string()),
                findings: Vec::new(),
                kind: crate::store::ReviewKind::Behaviour,
                causes: Vec::new(),
            },
        );
        let file = world.dir.join("pipeline.toml");
        std::fs::write(&file, ONE_REVIEW).unwrap();
        let path = file.to_str().unwrap();
        let loaded = world.yard(&["pipeline", "check", path]).unwrap();
        assert!(
            loaded.text.ends_with("1 pipeline and 0 forms load"),
            "{}",
            loaded.text
        );
        let open = world
            .yard(&["pipeline", "check", path, "--against-open"])
            .unwrap();
        assert_eq!(open.value["parks"][0]["ticket"], "t-1");
        assert_eq!(open.value["parks"][0]["node"], "behaviour_review");
        assert!(
            open.text.contains(
                "t-1 (example/widgets): its last node behaviour_review is not in pipeline default"
            ),
            "{}",
            open.text
        );
        // A file with no review: refused, each rule on its line.
        let no_review = ONE_REVIEW
            .split("[pipeline.default.review]")
            .next()
            .unwrap()
            .replace("pass = \"review\"", "pass = \"merge\"")
            + "[pipeline.default.merge]\ntype = \"merge\"\n";
        std::fs::write(&file, no_review).unwrap();
        let refused = world
            .yard(&["pipeline", "check", path])
            .unwrap_err()
            .to_string();
        assert!(refused.contains("no review node"), "{refused}");
        assert!(refused.contains("wait_ci `pass` → merge"), "{refused}");
    }

    /// `yard ticket place`: a role puts a ticket at a node of its pipeline
    /// under a decision on it, which releases a `pipeline_changed` park; a
    /// node the pipeline lacks and a decision on another ticket are refused.
    #[test]
    fn ticket_place_puts_a_ticket_at_a_node_and_releases_a_pipeline_changed_park() {
        let world = World::new("ticket-place");
        world.new_ticket("Work", &[]);
        world.new_ticket("Other", &[]);
        let on = |ticket| {
            world
                .store
                .record_decision(
                    TicketId(ticket),
                    crate::store::DecisionKind::Role,
                    "Its review node was renamed: place it at the review.",
                    None,
                    Some("flywheel"),
                    None,
                )
                .unwrap()
                .name()
        };
        let decision = on(1);
        let elsewhere = on(2);
        append_to_t1(
            &world,
            &Event::Parked(crate::conductor::ParkReport {
                step: crate::conductor::Step::Review,
                reason: ParkReason::PipelineChanged,
                seen: "the ticket's last node, security_review, is gone".to_string(),
                logs: Vec::new(),
            }),
        );
        let place = |node: &str, decision: &str| {
            world.yard_as(
                "flywheel",
                &[
                    "ticket",
                    "place",
                    "t-1",
                    node,
                    "--decision",
                    decision,
                    "--by",
                    "flywheel",
                ],
            )
        };
        let error = place("security_review", &decision).unwrap_err().to_string();
        assert!(
            error.contains("pipeline default has no node security_review"),
            "{error}"
        );
        let error = place("merge", &elsewhere).unwrap_err().to_string();
        assert!(error.contains("is not a decision on t-1"), "{error}");
        let placed = place("code_review", &decision).unwrap();
        assert_eq!(placed.value["node"], "code_review");
        let rows = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["ticket.placed", "unparked"]);
        let placed = &rows[rows.len() - 2].payload;
        assert_eq!(placed["node"], "code_review");
        assert_eq!(placed["by"], "flywheel");
        assert_eq!(placed["decision"], decision.as_str());
        // With no park open, a placement releases nothing.
        place("merge", &decision).unwrap();
        let rows = world.store.events(TicketId(1)).unwrap();
        assert_eq!(rows.last().unwrap().name, "ticket.placed");
    }

    #[test]
    fn check_forget_deletes_the_ticket_s_receipts() {
        let world = World::new("check-forget");
        world.new_ticket("Work", &[]);
        let ticket = TicketId(1);
        let run = world.store.start_run(ticket, "a").unwrap();
        let job = world
            .store
            .new_job(run, ticket, crate::ports::job_runner::JobKind::Check)
            .unwrap()
            .id;
        let key = crate::store::ReceiptKey {
            repo: "example/widgets".to_string(),
            tree: "t1".to_string(),
            command_hash: crate::store::command_hash(&["cargo test".to_string()]),
            tools: String::new(),
            host: "a".to_string(),
        };
        world.store.write_receipt(&key, job).unwrap();
        let forgot = world.yard(&["check", "forget", "t-1"]).unwrap();
        assert_eq!(forgot.value, json!({"ticket": "t-1", "forgotten": 1}));
        assert_eq!(forgot.text, "t-1: 1 check receipts deleted");
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        assert_eq!(world.store.receipt(&key, day).unwrap(), None);
    }

    #[test]
    fn claim_prints_the_claim_and_takes_the_ticket_off_the_ready_list() {
        let world = World::new("claim");
        world.new_ticket("Work", &[]);
        let claim = ["claim", "t-1", "--holder", "lane-a", "--lease-secs", "60"];

        let claimed = world.yard(&claim).unwrap();
        assert_eq!(
            claimed.value,
            json!({"ticket": "t-1", "holder": "lane-a", "claimed_at": 1_000, "expires_at": 61_000, "gen": 1})
        );
        assert_eq!(claimed.text, "t-1 claimed by lane-a until 61000");
        assert_eq!(world.value(&["ticket", "ready"]), json!([]));
        let error = world.yard(&claim).unwrap_err();
        assert_eq!(
            error.to_string(),
            "ticket t-1 is claimed by lane-a until 61000"
        );
    }

    #[test]
    fn events_and_ack_print_the_record() {
        let world = World::new("events");
        world.new_ticket("Work", &[]);
        world
            .store
            .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
            .unwrap();
        let ack = world.yard(&["ack", "1", "--by", "flywheel"]).unwrap();
        assert_eq!(ack.value["name"], "rounds.acknowledged");
        assert_eq!(
            ack.text,
            "2\t1000\trounds.acknowledged\t{\"by\":\"flywheel\"}"
        );

        let events = world.yard(&["events", "t-1"]).unwrap();
        assert_eq!(
            events.value,
            json!([
                {"seq": 1, "ticket": "t-1", "name": "push.done", "payload": {"commit": "c1"}, "at": 1_000},
                {"seq": 2, "ticket": "t-1", "name": "rounds.acknowledged", "payload": {"by": "flywheel"}, "at": 1_000},
            ])
        );
        assert_eq!(
            events.text,
            "1\t1000\tpush.done\t{\"commit\":\"c1\"}\n2\t1000\trounds.acknowledged\t{\"by\":\"flywheel\"}"
        );
    }

    /// D-630-1: `yard approve` records `second_review.approved` only from
    /// the repo's `second_review.role` and only for the ticket's pushed head;
    /// `ticket show` names a second review wait's cause.
    #[test]
    fn approve_takes_only_the_role_and_the_pushed_head() {
        let mut world = World::new("approve");
        world.new_ticket("Work", &[]);
        world
            .store
            .append_event(
                TicketId(1),
                "build.done",
                &json!({"job": 1, "commit": "c1"}),
            )
            .unwrap();
        world
            .store
            .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
            .unwrap();
        let refused = world.yard(&["approve", "t-1", "--head", "c1", "--by", "surveyor"]);
        assert!(
            matches!(&refused, Err(CliError::Service(why)) if why.contains("sets no second_review")),
            "{refused:?}"
        );
        world
            .config
            .repos
            .get_mut("example/widgets")
            .unwrap()
            .second_review = Some(crate::config::SecondReview {
            paths: vec!["src".to_string()],
            role: "surveyor".to_string(),
            check_paths: Vec::new(),
        });
        let refused = world.yard(&["approve", "t-1", "--head", "c1", "--by", "flywheel"]);
        assert!(
            matches!(&refused, Err(CliError::Service(why)) if why.contains("only surveyor approves")),
            "{refused:?}"
        );
        let refused = world.yard(&["approve", "t-1", "--head", "c0", "--by", "surveyor"]);
        assert!(
            format!("{refused:?}").contains("its current head is c1"),
            "{refused:?}"
        );
        let approved = world
            .yard(&["approve", "t-1", "--head", "c1", "--by", "surveyor"])
            .unwrap();
        assert_eq!(
            approved.text,
            "3\t1000\tsecond_review.approved\t{\"head\":\"c1\",\"role\":\"surveyor\"}"
        );

        // A new local head, not pushed: the old pushed head is no longer the
        // ticket's head, and the new one is not pushed.
        world
            .store
            .append_event(
                TicketId(1),
                "fix.done",
                &json!({"job": 2, "commit": "c2", "round": 1}),
            )
            .unwrap();
        for head in ["c1", "c2"] {
            let refused = world.yard(&["approve", "t-1", "--head", head, "--by", "surveyor"]);
            assert!(refused.is_err(), "{head}: {refused:?}");
        }

        world.store.start_yardd_run().unwrap();
        world.store.yardd_ticked().unwrap();
        world
            .store
            .wait_set(
                TicketId(1),
                &crate::store::Waiting::new(crate::store::Reason::Merge)
                    .cause("second_review")
                    .detail("surveyor's approval of c1 (`yard approve`)"),
            )
            .unwrap();
        let shown = world.yard(&["ticket", "show", "t-1"]).unwrap();
        assert!(
            shown.text.contains(
                "waiting: merge since 1970-01-01T00:00Z, cause second_review: surveyor's \
                 approval of c1 (`yard approve`)"
            ),
            "{}",
            shown.text
        );
    }

    #[test]
    fn run_prints_done_and_exits_zero() {
        let world = World::new("run-done");
        world.new_ticket("Work", &[]);
        let done = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
        assert_eq!(
            (done.value, done.text.as_str(), done.code),
            (json!({"outcome": "done", "alerts": []}), "done", EXIT_DONE)
        );
        assert_eq!(world.value(&["ticket", "show", "t-1"])["state"], "closed");
        let events = world.value(&["events", "t-1"]);
        assert_eq!(events[0]["name"], "placed");
        assert_eq!(events[0]["payload"]["host"], "lane-host");
        assert_eq!(events[1]["payload"]["holder"], "run@lane-host");
    }

    /// D-474-1: a `--direct` run's jobs cannot run `yard job end`, and
    /// neither can `yard --direct job end` record one, so a review's result
    /// can never reach it. The run stops before the review job, starting
    /// none and writing nothing to the record, and `yardd` goes on from
    /// there.
    #[test]
    fn a_direct_run_stops_before_a_review_and_leaves_the_ticket_for_yardd() {
        let world = World::new("run-needs-yardd");
        world.new_ticket("Work", &[]);
        let refused = world.yard(&[
            "job",
            "end",
            "approved",
            "--form",
            "form.json",
            "--job",
            "t-1-review",
        ]);
        assert_eq!(
            refused.unwrap_err().to_string(),
            "job end needs yardd: run it without --direct"
        );
        let unread = [
            JobKind::Diagnose,
            JobKind::Review,
            JobKind::Behaviour,
            JobKind::Verify,
        ];
        world.jobs.unread(&unread);
        let message = "t-1 is at review, which needs yardd: start yardd and it goes on from here";

        let stopped = world.yard(&["run", "t-1", "--host", "lane-host"]);

        assert_eq!(stopped.unwrap_err().to_string(), message);
        let started: Vec<JobKind> = world.jobs.started().iter().map(|spec| spec.kind).collect();
        assert!(
            started.iter().all(|kind| !unread.contains(kind)),
            "{started:?}"
        );
        // The ticket is at review now, with the whole record it has.
        let record = world.store.events(TicketId(1)).unwrap();
        let names: Vec<&str> = record.iter().map(|event| event.name.as_str()).collect();
        assert!(
            names.iter().all(|name| !name.starts_with("park")
                && !name.starts_with("worktree.")
                && !name.starts_with("tier.")
                && !name.starts_with("review.")),
            "{names:?}"
        );
        // A run of the ticket already at review stops at the same place,
        // starting no job and writing nothing: not one event.
        let again = world.yard(&["run", "t-1", "--host", "lane-host"]);
        assert_eq!(again.unwrap_err().to_string(), message);
        assert_eq!(world.jobs.started().len(), started.len());
        assert_eq!(world.store.events(TicketId(1)).unwrap(), record);
        let runs = world.store.runs(TicketId(1)).unwrap();
        assert_eq!(runs.last().unwrap().outcome.as_deref(), Some("needs_yardd"));
        assert_eq!(world.store.errors_in_a_row(TicketId(1), 0).unwrap(), 0);
        // A runner that reads the review, as yardd's does, goes on from review.
        world.jobs.unread(&[]);
        let done = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
        assert_eq!(done.code, EXIT_DONE);
        let review = &world.jobs.started()[started.len()];
        assert_eq!(review.kind, JobKind::Review);
    }

    #[test]
    fn run_prints_a_wait_and_exits_ten() {
        let world = World::new("run-wait");
        world.new_ticket("Work", &[]);
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "The widget drops its fourth item.".to_string(),
                Cause::Implementation,
            )],
        };
        world
            .jobs
            .script(JobKind::Review, JobState::Succeeded, review);
        let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
        let wait = world.yard(&args).unwrap();
        assert_eq!(wait.code, EXIT_WAIT);
        assert_eq!(wait.value["outcome"], "wait");
        assert_eq!(wait.value["step"], "wait_ci");
        assert!(
            wait.text.starts_with("wait at wait_ci: GitHub shows head "),
            "{}",
            wait.text
        );
    }

    #[test]
    fn run_prints_a_park_report_and_exits_twenty() {
        let world = World::new("run-park");
        world.new_ticket("Work", &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, JobOutput::None);
        let park = world.yard(&["run", "t-1", "--host", "lane-host"]).unwrap();
        assert_eq!(park.code, EXIT_PARK);
        assert_eq!(park.value["outcome"], "park");
        assert_eq!(park.value["report"]["reason"], "job_failed");
        assert_eq!(
            park.text,
            "park at check: job_failed\nthe local check on c1 failed with no exit recorded\nlogs: logs/job-3.log"
        );
    }

    #[test]
    fn ticket_new_refuses_a_repo_the_config_does_not_name_and_names_those_it_does() {
        let world = World::new("new-refused");
        let new = ["ticket", "new", "--repo", "example/other", "--title", "X"];
        let error = world.yard(&new).unwrap_err();
        assert_eq!(
            error.to_string(),
            "repo example/other is not in the config; the config has: example/widgets"
        );
        assert_eq!(world.value(&["ticket", "list"]), json!([]));
    }

    #[test]
    fn run_refuses_a_host_or_repo_the_config_does_not_name() {
        let world = World::new("run-refused");
        world.new_ticket("Work", &[]);
        // Filed before its repo left the config: `ticket new` refuses it now.
        let other = NewTicket {
            github_issue: None,
            repo: "example/other".to_string(),
            title: "X".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        world.store.new_ticket(&other).unwrap();
        let error = world
            .yard(&["run", "t-1", "--host", "elsewhere"])
            .unwrap_err();
        assert_eq!(error.to_string(), "host elsewhere is not in the config");
        let error = world
            .yard(&["run", "t-2", "--host", "lane-host"])
            .unwrap_err();
        assert_eq!(error.to_string(), "repo example/other is not in the config");
        assert_eq!(world.value(&["events", "t-1"]), json!([]));
    }

    #[test]
    fn run_with_no_host_uses_the_only_host_or_lists_them() {
        let world = World::new("run-no-host");
        world.new_ticket("Work", &[]);
        let done = world.yard(&["run", "t-1"]).unwrap();
        assert_eq!(done.code, EXIT_DONE);
        let events = world.value(&["events", "t-1"]);
        assert_eq!(events[0]["name"], "placed");
        assert_eq!(events[0]["payload"]["host"], "lane-host");
        assert_eq!(events[1]["payload"]["holder"], "run@lane-host");

        let mut two = World::new("run-two-hosts");
        two.new_ticket("Work", &[]);
        let host = two.config.hosts["lane-host"].clone();
        two.config.hosts.insert("other-host".to_string(), host);
        let error = two.yard(&["run", "t-1"]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "name the host with --host or YARD_HOST; the config has: lane-host, other-host"
        );
    }

    /// A stand-in `claude` harness: a question pass gets no questions; any
    /// other job writes a file into the worktree it runs in, and is done.
    const FAKE_CLAUDE: &str = r#"#!/bin/sh
prompt=$(head -n 1)
case "$prompt" in
*yard-questions*) text='```yard-questions\n{\"questions\": []}\n```\nSTATUS: DONE' ;;
*) echo built > widget.txt; text='Built.\n\nSTATUS: DONE' ;;
esac
printf '%s\n' "{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s-$$\",\"result\":\"$text\"}"
"#;

    fn git(dir: &Path, args: &[&str]) {
        let status = crate::testing::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// GitHub for one ticket whose PR does not exist yet: it opens PR #1 and
    /// fails every other call.
    fn open_pr_router(line: &str) -> Reply {
        let installation =
            r#"{"id": 42, "app_id": 1, "app_slug": "agents", "account": {"login": "example"}}"#;
        let token = r#"{"token": "tok-1", "expires_at": "2026-12-01T13:00:00Z"}"#;
        let pull = r#"{"number": 1, "state": "open", "merged_at": null,
            "head": {"sha": "c1", "ref": "yard/t-1"}, "base": {"ref": "main"}}"#;
        match line {
            "GET /repos/example/widgets/installation" => reply("", 200, installation),
            "POST /app/installations/42/access_tokens" => reply("", 201, token),
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1" => {
                reply("", 200, "[]")
            }
            "POST /repos/example/widgets/pulls" => reply("", 201, pull),
            // The build brief reads main's CI for its known failing tests.
            "GET /repos/example/widgets/commits/main/check-runs?per_page=100&page=1" => reply(
                "",
                200,
                r#"{"total_count": 1, "check_runs": [{"id": 1, "name": "ci",
                    "status": "completed", "conclusion": "success",
                    "app": {"slug": "other-ci"}}]}"#,
            ),
            "GET /repos/example/widgets/commits/main/status?per_page=100&page=1" => {
                reply("", 200, r#"{"state": "success", "statuses": []}"#)
            }
            other => reply("", 404, &format!("unexpected `{other}`")),
        }
    }

    /// yardd wires the adapters with its own path. Its lanes' credential
    /// helper still runs `yard credential`, since yardd has no such command.
    #[test]
    fn a_lane_wired_by_yardd_asks_the_yard_beside_it_for_credentials() {
        let dir = temp_dir("helper-binary");
        let key = key_file("cli-helper-binary");
        let text = testing::text("yard.db")
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
            .replacen("\"keys/reviewer.pem\"", &format!("{key:?}"), 1);
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        let tokens = TokenCache::default();
        let bin = dir.join("bin");
        let wired = |exe: &str| {
            let live = live_ports(&config, &bin.join(exe), None, &tokens).unwrap();
            live.git.yard
        };
        assert_eq!(wired("yardd"), Some(bin.join("yard")));
        assert_eq!(wired("yard"), Some(bin.join("yard")));
        let _ = std::fs::remove_file(&key);
    }

    /// A repo's own check settings reach the check's order; unset, the
    /// global ones do.
    #[test]
    fn a_repos_check_timeout_reaches_its_check() {
        let dir = temp_dir("repo-check-timeout");
        let text = testing::text(dir.join("yard.db").to_str().unwrap()).replacen(
            "check = \"cargo test\"\n",
            "check = \"cargo test\"\ncheck_timeout_secs = 5400\ncheck_env = [\"CI\"]\n\
             failed_test_pattern = '^FAIL (\\S+)$'\nrunning_test_pattern = '^SLOW (\\S+)$'\n",
            1,
        );
        let config = Config::parse(&text, &dir).unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.check_timeout_secs, Some(5400));
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            token: None,
            ticket: TicketId(1),
            ticket_kind: crate::store::TicketKind::Task,
            kind: crate::ports::job_runner::JobKind::Check,
            worktree: dir.join("worktree"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: crate::types::Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            head: None,
            slot: None,
            builds: None,
            lane: Default::default(),
            token_limit: None,
        };
        let order = |config: &Config| {
            let live = live_ports(
                config,
                &yard_binary(),
                Some("example/widgets"),
                &Default::default(),
            )
            .unwrap();
            live.jobs.prepare(&spec).unwrap().check.unwrap()
        };
        let check = order(&config);
        assert_eq!(check.check_timeout_ms, 5_400_000);
        assert_eq!(check.base_timeout_ms, Some(5_400_000));
        assert_eq!(check.check_env, ["CI"]);
        assert_eq!(
            check.failed_test_pattern,
            Some(crate::ports::github::TestPatterns::One(
                "^FAIL (\\S+)$".to_string()
            ))
        );
        assert_eq!(check.running_test_pattern.as_deref(), Some("^SLOW (\\S+)$"));

        let global =
            Config::parse(&testing::text(dir.join("yard.db").to_str().unwrap()), &dir).unwrap();
        let check = order(&global);
        assert_eq!(check.check_timeout_ms, 1_800_000);
        assert_eq!(check.base_timeout_ms, Some(1_800_000));
        assert_eq!(check.failed_test_pattern, None);
        assert_eq!(check.running_test_pattern, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// repos.md, "A repo's own briefs": `live_ports` hands a ticket's repo
    /// the briefs directory its table names, so its jobs read that repo's
    /// `build.md`; another repo, and a job with no repo, read `[jobs]
    /// briefs`'. An edit to the file reaches the next job's brief.
    #[test]
    fn live_ports_gives_a_repo_its_own_briefs_and_every_other_job_the_shared_ones() {
        let dir = temp_dir("repo-own-briefs");
        let text = testing::text(dir.join("yard.db").to_str().unwrap()).replacen(
            "check = \"cargo test\"\n",
            "check = \"cargo test\"\nbriefs = \"own-briefs\"\n",
            1,
        ) + "\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\ncheck = \"true\"\n";
        let mut config = Config::parse(&text, &dir).unwrap();
        config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let own = dir.join("own-briefs");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("build.md"), "# OWN-1 {{ticket}}\n").unwrap();
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            token: None,
            ticket: TicketId(1),
            ticket_kind: crate::store::TicketKind::Task,
            kind: crate::ports::job_runner::JobKind::Build,
            worktree: dir.join("worktree"),
            brief: "Add the widget".to_string(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: crate::types::Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            head: None,
            slot: None,
            builds: None,
            lane: Default::default(),
            token_limit: None,
        };
        let prompt = |repo: Option<&str>| {
            let live = live_ports(&config, &yard_binary(), repo, &Default::default()).unwrap();
            live.jobs.prepare(&spec).unwrap().prompt.unwrap()
        };
        assert!(prompt(Some("example/widgets")).starts_with("# OWN-1 t-1"));
        assert!(prompt(Some("example/gadgets")).starts_with("# Build t-1"));
        assert!(prompt(None).starts_with("# Build t-1"));
        std::fs::write(own.join("build.md"), "# OWN-2 {{ticket}}\n").unwrap();
        assert!(prompt(Some("example/widgets")).starts_with("# OWN-2 t-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adapters wired twice from one cache make one token between them.
    #[test]
    fn live_ports_built_twice_share_one_token() {
        let dir = temp_dir("shared-token");
        let stub =
            Stub::serve(
                |line| match line.starts_with("GET /repos/example/widgets/pulls?") {
                    true => reply("", 200, "[]"),
                    false => open_pr_router(line),
                },
            );
        let key = key_file("cli-shared-token");
        let text = testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
            .replacen("\"keys/reviewer.pem\"", &format!("{key:?}"), 1);
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        let tokens = TokenCache::default();
        for _ in 0..2 {
            let live =
                live_ports(&config, &yard_binary(), Some("example/widgets"), &tokens).unwrap();
            live.github.find_pr("example/widgets", "yard/t-1").unwrap();
        }
        let posts = |prefix: &str| {
            stub.lines()
                .iter()
                .filter(|line| line.starts_with(prefix))
                .count()
        };
        assert_eq!(posts("POST /app/installations/42/access_tokens"), 1);
        assert_eq!(posts("GET /repos/example/widgets/installation"), 1);
        let _ = std::fs::remove_file(&key);
    }

    #[test]
    fn the_credential_helper_reads_no_token_for_a_request_it_ignores() {
        let text = testing::text("yard.db").replacen(
            "# token_file = \"surveyor.token\"",
            "token_file = \"missing.token\"",
            1,
        );
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        // The host's own `YARD_TOKEN` must not decide the outcome, and the
        // lookup must not run for an ignored request.
        let lookups = std::cell::Cell::new(0);
        let env_token = || {
            lookups.set(lookups.get() + 1);
            None
        };
        for (action, request) in [
            (
                "store",
                "protocol=https\nhost=github.com\npath=example/widgets\n",
            ),
            (
                "erase",
                "protocol=https\nhost=github.com\npath=example/widgets\n",
            ),
            (
                "get",
                "protocol=https\nhost=gitlab.com\npath=example/widgets\n",
            ),
            ("get", "protocol=https\nhost=github.com\n"),
        ] {
            let output = credential_helper(
                action,
                false,
                Some(&config),
                &env_token,
                &|| None,
                &mut request.as_bytes(),
            )
            .unwrap();
            assert_eq!(output.text, "", "{action} {request}");
        }
        assert_eq!(lookups.get(), 0, "an ignored request read the environment");
        let request = "protocol=https\nhost=github.com\npath=example/widgets\n";
        let error = credential_helper(
            "get",
            false,
            Some(&config),
            &env_token,
            &|| None,
            &mut request.as_bytes(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("missing.token"), "{error}");
        assert_eq!(lookups.get(), 1);
    }

    /// A GitHub token held for one git process (a tools fetch the runner
    /// makes) is the helper's answer, and it asks `yardd` for nothing: with
    /// no `YARD_TOKEN` and a config naming a token file that is not there,
    /// the request would otherwise fail.
    #[test]
    fn the_credential_helper_answers_with_a_github_token_it_is_given() {
        let text = testing::text("yard.db").replacen(
            "# token_file = \"surveyor.token\"",
            "token_file = \"missing.token\"",
            1,
        );
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        let request = "protocol=https\nhost=github.com\npath=example/widgets.git\n\n";
        let output = credential_helper(
            "get",
            false,
            Some(&config),
            &|| panic!("the helper asked for a `yard` token"),
            &|| Some("ghs_held".to_string()),
            &mut request.as_bytes(),
        )
        .unwrap();
        assert_eq!(output.text, "username=x-access-token\npassword=ghs_held\n");
    }

    #[test]
    fn the_credential_helper_answers_only_get_for_a_configured_github_repo() {
        let config = Config::parse(&testing::text("yard.db"), Path::new("etc")).unwrap();
        let asked = std::cell::RefCell::new(Vec::new());
        let gh_token = |repo: &str| {
            asked.borrow_mut().push(repo.to_string());
            Ok("ghs_1".to_string())
        };
        let answer = |action: &str, input: &str| {
            credential(action, input, Some(&config.repos), &gh_token)
                .unwrap()
                .text
        };
        let request = "protocol=https\nhost=github.com\npath=example/widgets.git\n\n";
        assert_eq!(
            answer("get", request),
            "username=x-access-token\npassword=ghs_1\n"
        );
        assert_eq!(
            answer(
                "get",
                "protocol=https\nhost=github.com\npath=example/widgets\n"
            ),
            "username=x-access-token\npassword=ghs_1\n"
        );
        for input in [
            // No path: git sends none unless useHttpPath is set.
            "protocol=https\nhost=github.com\n",
            "protocol=https\nhost=gitlab.com\npath=example/widgets.git\n",
            "protocol=http\nhost=github.com\npath=example/widgets.git\n",
            "protocol=https\nhost=github.com\npath=example/other.git\n",
            "protocol=https\nhost=github.com\npath=example/widgets/extra\n",
            // A field after the blank line ending the request is not read.
            "protocol=https\nhost=github.com\n\npath=example/widgets\n",
        ] {
            assert_eq!(answer("get", input), "", "{input}");
        }
        assert_eq!(answer("store", request), "");
        assert_eq!(answer("erase", request), "");
        assert_eq!(*asked.borrow(), ["example/widgets", "example/widgets"]);
    }

    #[test]
    fn run_wires_the_live_adapters_from_the_config() {
        let dir = temp_dir("live");
        // A bare remote with one commit on `main`, and yard's clone of it.
        git(
            &dir,
            &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
        );
        let clone = dir.join("clones/example/widgets");
        std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
        git(
            &dir,
            &["clone", "--quiet", "remote.git", clone.to_str().unwrap()],
        );
        for (key, value) in [
            ("user.name", "yard test"),
            ("user.email", "yard-test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git(&clone, &["config", key, value]);
        }
        std::fs::write(clone.join("README"), "widgets\n").unwrap();
        git(&clone, &["add", "README"]);
        git(&clone, &["commit", "--quiet", "-m", "first"]);
        git(&clone, &["push", "--quiet", "origin", "main"]);

        let claude = dir.join("bin/claude");
        std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
        std::fs::write(&claude, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let stub = Stub::serve(open_pr_router);
        let key = key_file("cli-live");
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = testing::text("yard.db")
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            )
            .replacen("\"keys/agents.pem\"", &format!("{:?}", key), 1)
            .replacen("\"keys/reviewer.pem\"", &format!("{:?}", key), 1)
            .replacen(
                "program = \"claude\"",
                &format!("program = {:?}", claude),
                1,
            )
            .replacen("\"briefs\"", &format!("{:?}", briefs), 1)
            .replacen("\"cargo test\"", "\"test -f widget.txt\"", 1);
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        let cli = |args: &[&str]| {
            let base = ["yard", "--direct", "--config", path.to_str().unwrap()];
            Cli::try_parse_from(base.iter().chain(args)).unwrap()
        };
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Add the widget",
        ];
        run(&cli(&new)).unwrap();

        // The PR opens, then the stub fails the first read of it.
        let error =
            run_live(&cli(&["run", "t-1", "--host", "lane-host"]), &yard_binary()).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("GET /repos/example/widgets/pulls/1"),
            "{error}"
        );
        let events = run(&cli(&["events", "t-1"])).unwrap().value;
        let names: Vec<&str> = events
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "placed",
                "claim.done",
                "job.model_picked",
                "wip.saved",
                "questions.done",
                "job.model_picked",
                "wip.saved",
                "build.done",
                "job.started",
                "wip.saved",
                "check.done",
                "push.done",
                "open_pr.done"
            ]
        );
        assert_eq!(events[2]["payload"]["model"], "model-a");
        assert_eq!(events[2]["payload"]["provider"], "model:model-a");
        assert_eq!(events[5]["payload"]["model"], "model-a");
        assert_eq!(events[12]["payload"]["pr"], 1);
        let pushed = events[11]["payload"]["commit"].as_str().unwrap();
        let remote = crate::testing::command("git")
            .args([
                "-C",
                dir.join("remote.git").to_str().unwrap(),
                "rev-parse",
                "yard/t-1",
            ])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&remote.stdout).trim(), pushed);
        // The check job's save is on the remote at the wip ref.
        let saved = events[9]["payload"]["commit"].as_str().unwrap();
        let wip = crate::testing::command("git")
            .args(["-C", dir.join("remote.git").to_str().unwrap()])
            .args(["rev-parse", "refs/yard/wip/yard/t-1"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&wip.stdout).trim(), saved);
        assert!(
            stub.lines()
                .contains(&"POST /repos/example/widgets/pulls".to_string())
        );
        let _ = std::fs::remove_file(&key);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use crate::testing::yard_binary;

    #[test]
    fn bad_arguments_are_refused_before_the_store_is_touched() {
        for args in [
            &["ticket", "show", "t-x"][..],
            &["ticket", "show", "0"],
            &[
                "ticket", "new", "--repo", "r", "--title", "t", "--kind", "epic",
            ],
            &["ticket", "close", "t-1"],
            &["ticket", "block", "t-1"],
            &["claim", "t-1", "--holder", "lane-a"],
            &["post"],
        ] {
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn by_is_optional_and_still_parses() {
        for args in [
            &["ack", "t-1"][..],
            &["unpark", "t-1"],
            &["answer", "t-1", "--text", "A"],
            &["settle", "t-1", "3", "--text", "R"],
            &["ticket", "close", "t-1", "--note", "x"],
            &["ticket", "tier", "t-1", "deep"],
        ] {
            let base = ["yard", "--config", "unused.toml"];
            let mut bare = Cli::try_parse_from(base.iter().chain(args)).unwrap();
            assert_eq!(by_of(&mut bare.command), Some(&mut None), "{args:?}");
            let given = base.iter().chain(args).chain(&["--by", "surveyor"]);
            let mut given = Cli::try_parse_from(given).unwrap();
            let by = Some("surveyor".to_string());
            assert_eq!(by_of(&mut given.command), Some(&mut by.clone()));
            // yardd fills an absent name and keeps a given one; --direct
            // overwrites either.
            set_by(&mut bare.command, "flywheel", false);
            set_by(&mut given.command, "flywheel", false);
            assert_eq!(
                by_of(&mut bare.command).unwrap().as_deref(),
                Some("flywheel")
            );
            assert_eq!(by_of(&mut given.command), Some(&mut by.clone()));
            set_by(&mut given.command, "direct:7", true);
            assert_eq!(
                by_of(&mut given.command).unwrap().as_deref(),
                Some("direct:7")
            );
        }
        // A command with no `by` is left alone.
        let mut list = Cli::try_parse_from(["yard", "--config", "c", "ticket", "list"]).unwrap();
        assert!(by_of(&mut list.command).is_none());
    }

    #[test]
    fn the_help_of_every_by_says_it_is_checked_against_the_token() {
        let mut root = Cli::command();
        let ticket = |root: &mut clap::Command, name: &str| {
            let ticket = root.find_subcommand_mut("ticket").unwrap();
            ticket
                .find_subcommand_mut(name)
                .unwrap()
                .render_long_help()
                .to_string()
        };
        let mut helps = vec![ticket(&mut root, "close"), ticket(&mut root, "tier")];
        for name in ["ack", "unpark", "answer", "settle", "close"] {
            let command = root.find_subcommand_mut(name).unwrap();
            helps.push(command.render_long_help().to_string());
        }
        for help in helps {
            assert!(
                help.contains("Checked against the caller's token"),
                "{help}"
            );
        }
    }

    #[test]
    fn ticket_ids_parse_with_or_without_the_prefix() {
        assert_eq!(parse_ticket("t-7"), Ok(TicketId(7)));
        assert_eq!(parse_ticket("7"), Ok(TicketId(7)));
        assert_eq!(parse_ticket("x7"), Err(BadTicketId("x7".to_string())));
    }

    /// The inverse of [`escape`], for the test: what a reader of the line does.
    fn unescape(line: &str) -> String {
        let mut body = String::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                body.push(c);
                continue;
            }
            body.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(other) => other,
                None => '\\',
            });
        }
        body
    }

    #[test]
    fn compact_note_prints_the_summary_instruction_and_restore_puts_the_brief_back() {
        let mut world = World::new("activation-restore");
        world.activate_flywheel();
        world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let note = world.yard(&["activation", "compact-note"]).unwrap();
        assert!(note.text.contains("<yard-fixed>"), "{}", note.text);
        assert!(
            note.text
                .contains("Keep every item the session said it is holding")
        );
        let id = world.activation();
        let restored = world
            .yard_in(id, "flywheel", &["activation", "restore"])
            .unwrap();
        assert!(
            restored.text.starts_with("<yard-fixed>\n"),
            "{}",
            restored.text
        );
        assert!(
            restored
                .text
                .contains("### The newest posts on the subject\n")
        );
        // The text alone records nothing: the caller records the compaction
        // once the text is out, with what the answer carried.
        assert_eq!(world.store.compactions_recorded(id).unwrap(), 0);
        let cli = Cli::parse_from(["yard", "activation", "restore"]);
        let next = restored_after(&cli, &restored).unwrap();
        let Command::Activation {
            command: ActivationCommand::Restored { shown_seq, .. },
        } = &next.command
        else {
            panic!("{:?}", next.command)
        };
        assert_eq!(restored.value["shown_seq"], *shown_seq);
        world
            .yard_in(
                id,
                "flywheel",
                &[
                    "activation",
                    "restored",
                    "--shown-seq",
                    &shown_seq.to_string(),
                    "--mark",
                    "m1",
                ],
            )
            .unwrap();
        assert_eq!(world.store.compactions_recorded(id).unwrap(), 1);
        let refused = world.yard(&["activation", "restore"]).unwrap_err();
        assert!(
            refused.to_string().contains("activation's token"),
            "{refused}"
        );
    }

    #[test]
    fn activation_brief_prints_the_brief_and_records_nothing() {
        let mut world = World::new("activation-brief");
        let charter = world.dir.join("charter.md");
        std::fs::write(&charter, "## Standing rules\n\n- Rule one.\n").unwrap();
        world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let role = crate::config::Role {
            charter: Some(charter),
            ..crate::config::Role::default()
        };
        world.config.roles = Some(
            [
                ("coordinator".to_string(), role),
                ("other".to_string(), crate::config::Role::default()),
            ]
            .into(),
        );
        let note = world.value(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "coordinator",
            "--kind",
            "alert",
            "--text",
            "A host is down.",
        ]);
        let evidence = format!("P-{}", note["id"]);
        world
            .yard(&[
                "lesson",
                "add",
                "--role",
                "coordinator",
                "--kind",
                "fact",
                "--scope",
                "kind:post",
                "--evidence",
                &evidence,
                "--text",
                "hosts come back on their own",
            ])
            .unwrap();
        let before = world.store.posts_since(Timestamp(0)).unwrap();
        let subject = format!("post:{}", note["id"]);
        let printed = world
            .yard(&[
                "activation",
                "brief",
                "--role",
                "coordinator",
                "--subject",
                &subject,
            ])
            .unwrap();
        assert!(
            printed
                .text
                .starts_with("## How an activation works\n\nYou are one activation")
        );
        assert!(printed.text.contains("- Rule one."));
        assert!(printed.text.contains("hosts come back on their own"));
        assert!(printed.text.contains("A host is down."));
        assert_eq!(printed.value["brief_bytes"], printed.text.len());
        let lessons = world.store.live_lessons("coordinator").unwrap();
        assert_eq!(lessons[0].last_applied_at, None);
        assert_eq!(world.store.posts_since(Timestamp(0)).unwrap(), before);
        for (role, error) in [("nobody", "not a role"), ("other", "names no charter")] {
            let refused = world
                .yard(&["activation", "brief", "--role", role, "--subject", &subject])
                .unwrap_err();
            assert!(refused.to_string().contains(error), "{refused}");
        }
    }

    #[test]
    fn activation_and_topic_attach_commands_act_on_the_store() {
        let mut world = World::new("activation-commands");
        let charter = world.dir.join("charter.md");
        std::fs::write(&charter, "Land tickets.\n").unwrap();
        let role: crate::config::Role = toml::from_str(&format!(
            "charter = {:?}\nmodel = {{ model = \"m\", family = \"f\" }}\n\
             max_tokens_per_day = 1000000\n",
            charter.display().to_string()
        ))
        .unwrap();
        world.config.roles = Some([("flywheel".to_string(), role)].into());
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        world.store = Store::open(&world.config.database, clock)
            .unwrap()
            .with_routing(world.config.park_routing());
        let note = world.value(&[
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "n",
        ]);
        let subject = format!("topic:{}", note["id"]);
        let listed = world.value(&["activation", "list", "--role", "flywheel"]);
        assert_eq!(listed[0]["subject"], subject.as_str());
        assert_eq!(listed[0]["state"], "queued");
        let start = |role: &str| {
            world.yard(&[
                "activation",
                "start",
                "--role",
                role,
                "--subject",
                &subject,
                "--by",
                "owner",
            ])
        };
        let twice = start("flywheel").unwrap_err().to_string();
        assert!(twice.contains("already has an activation"), "{twice}");
        let off = start("surveyor").unwrap_err().to_string();
        assert!(off.contains("has no activations"), "{off}");
        let stopped = world.value(&["activation", "stop", "A-1"]);
        assert_eq!(stopped["end_reason"], "stopped");
        let shown = world.yard(&["activation", "show", "1"]).unwrap();
        assert!(shown.text.contains("ended stopped") && shown.text.ends_with("log: -"));
        let started = start("flywheel").unwrap().value;
        assert_eq!(started["started_by"], "owner");
        // A topic is not an owner's note: the day's cap holds it.
        assert_eq!(started["uncapped"], false);
        let topic = note["id"].to_string();
        let attach = |by: &str| world.yard(&["topic", "attach", &topic, "--by", by]);
        attach("flywheel").unwrap();
        let held = attach("switchyard").unwrap_err().to_string();
        assert!(held.contains("flywheel"), "{held}");
        world
            .yard(&["topic", "detach", &topic, "--by", "flywheel"])
            .unwrap();
        attach("switchyard").unwrap();
        let opened = world.value(&[
            "topic",
            "attach",
            "--new",
            "--to",
            "owner",
            "--text",
            "Live chat.",
            "--by",
            "flywheel",
        ]);
        assert_eq!(opened["role"], "flywheel");
        assert!(opened["topic"].as_i64().unwrap() > note["id"].as_i64().unwrap());
    }

    #[test]
    fn post_takes_a_decisions_reach_and_a_refused_one_files_nothing() {
        let world = World::new("post-reach");
        let repo = world.config.repos.keys().next().unwrap().clone();
        let tickets = |world: &World| world.store.list_tickets().unwrap().len();
        let before = tickets(&world);
        let decision = |more: &[&str]| {
            let mut args = vec![
                "post",
                "--from",
                "surveyor",
                "--to",
                "flywheel",
                "--kind",
                "decision",
                "--text",
                "No cycles.",
            ];
            args.extend(more);
            world.yard(&args)
        };
        assert!(decision(&["--reach", "repo", "--repo", &repo]).is_err());
        assert!(decision(&["--reach", "repo", "--repo", "no/such", "--doc", "d.md"]).is_err());
        assert!(decision(&["--doc", "d.md"]).is_err());
        assert_eq!(tickets(&world), before);
        let posted = decision(&["--reach", "repo", "--repo", &repo, "--doc", "docs/a.md"]).unwrap();
        assert_eq!(posted.value["reach"], "repo");
        assert_eq!(posted.value["doc"], "docs/a.md");
        assert_eq!(tickets(&world), before + 1);
        let id = posted.value["id"].to_string();
        let replacing = decision(&[
            "--reach",
            "repo",
            "--repo",
            &repo,
            "--doc",
            "docs/a.md",
            "--replaces",
            &id,
        ])
        .unwrap();
        assert_eq!(replacing.value["replaces"], posted.value["id"]);
        let note = world.yard(&[
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "n",
            "--reach", "ticket",
        ]);
        assert!(note.is_err());
    }

    #[test]
    fn a_post_line_has_eight_fields_and_its_body_reverses() {
        let body = "a\\b\nc\td\re\\n  ";
        let post = Post {
            id: 7,
            at: Timestamp(9),
            sender: "owner".to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(3),
            body: body.to_string(),
            topic: Some(3),
            decision: None,
            tags: Vec::new(),
            cc: Vec::new(),
            headline: None,
            quiet: false,
            detail: None,
        };
        let line = post_line(&post);
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            fields,
            ["7", "9", "owner", "all", "answer", "-", "3", &escape(body)]
        );
        assert!(!fields[7].contains(['\n', '\t', '\r']));
        assert_eq!(unescape(fields[7]), body);
    }

    #[test]
    fn works_open_place_and_list_their_open_topics_through_the_cli() {
        let world = World::new("works");
        let yard = |args: &[&str]| world.yard(args).map(|out| out.text);
        let open = [
            "work", "open", "--name", "Console", "--slug", "console", "--scope", "S",
        ];
        assert_eq!(
            yard(&[&open[..], &["--by", "flywheel"]].concat()).unwrap(),
            "console"
        );
        let stream = [
            "work",
            "open",
            "--name",
            "Flaky tests",
            "--slug",
            "flakes",
            "--scope",
            "S",
            "--stream",
            "--keeper",
            "flywheel",
            "--by",
        ];
        assert!(yard(&[&stream[..], &["switchyard"]].concat()).is_err());
        yard(&[&stream[..], &["surveyor"]].concat()).unwrap();
        // A stream needs its keeper, and a keeper its stream.
        let args = [
            "yard", "--config", "c", "work", "open", "--name", "N", "--slug", "n",
        ];
        assert!(Cli::try_parse_from([&args[..], &["--scope", "S", "--stream"]].concat()).is_err());
        assert!(
            Cli::try_parse_from([&args[..], &["--scope", "S", "--keeper", "x"]].concat()).is_err()
        );

        let post = |from: &str, more: &[&str]| {
            let base = [
                "post", "--from", from, "--to", "owner", "--kind", "note", "--text", "hi",
            ];
            yard(&[&base[..], more].concat())
        };
        // A key without a stream is refused with the reason, not a bare
        // missing-`--work` error from the parser.
        for more in [
            &["--key", "t::a"][..],
            &["--work", "console", "--key", "t::a"],
        ] {
            let error = post("flywheel", more).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("a key belongs to a stream's thread"),
                "{error}"
            );
        }
        let keyed = post("flywheel", &["--work", "flakes", "--key", "t::a"]).unwrap();
        let again = post("switchyard", &["--work", "flakes", "--key", "t::a"]).unwrap_err();
        assert!(
            again.to_string().contains(&format!("open thread {keyed}")),
            "{again}"
        );
        let general = post("switchyard", &[]).unwrap();
        assert_eq!(
            yard(&[
                "topic", "place", &general, "--work", "console", "--by", "surveyor"
            ])
            .unwrap(),
            "Placed in Console by surveyor"
        );
        // Switchyard is not the keeper, and may move a thread out of a stream.
        assert_eq!(
            yard(&[
                "topic",
                "place",
                &keyed,
                "--work",
                "console",
                "--by",
                "switchyard"
            ])
            .unwrap(),
            "Moved from Flaky tests to Console by switchyard"
        );
        // Every open topic in it, whoever its members: the reader names
        // nobody.
        let open = yard(&["read", "--open-topics", "--work", "console"]).unwrap();
        assert_eq!(
            open,
            format!(
                "{keyed}\tnote\t-\tflywheel,owner\t-\thi\n{general}\tnote\t-\towner,switchyard\t-\thi"
            )
        );
        assert!(yard(&["read", "--open-topics", "--work", "nope"]).is_err());
        // `--work` reads only with `--open-topics`.
        let read = ["yard", "--config", "c", "read", "--work", "console"];
        assert!(Cli::try_parse_from(read).is_err());
        assert_eq!(
            yard(&["work", "list"]).unwrap(),
            "console\twork\tcurrent\t2\t-\tConsole\nflakes\tstream\tcurrent\t0\tflywheel\tFlaky tests"
        );
    }

    #[test]
    fn alert_hand_gives_the_owner_the_card_with_the_roles_words() {
        use crate::store::alerts::{AlertKind, Raise};
        let world = World::new("alert-hand");
        world.store.waiter_opened("switchyard", None).unwrap();
        let alert = world
            .store
            .raise_alert(Raise {
                kind: AlertKind::Host,
                key: "host box".to_string(),
                card: crate::store::cards::host_card(
                    "box",
                    false,
                    crate::types::Timestamp(1),
                    crate::types::Timestamp(2),
                    1,
                    "switchyard",
                ),
                ticket: None,
                subject: None,
                away: None,
            })
            .unwrap()
            .unwrap();
        assert_eq!(alert.addressee, "switchyard");
        let id = alert.id.to_string();
        let card = world
            .yard(&[
                "alert",
                "hand",
                &id,
                "--why",
                "it needs hands",
                "--by",
                "switchyard",
            ])
            .unwrap();
        let card = world.store.post(card.text.parse().unwrap()).unwrap();
        assert_eq!(card.addressee, "owner");
        assert!(
            card.body.contains("Switchyard: it needs hands"),
            "{}",
            card.body
        );
        let again = world
            .yard(&["alert", "hand", &id, "--why", "again", "--by", "switchyard"])
            .unwrap_err();
        assert!(again.to_string().contains("already has"), "{again}");
        // `--why` is required by the parser.
        let args = ["yard", "--config", "c", "alert", "hand", "1"];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn topic_reopen_opens_a_closed_thread_for_a_member_that_says_why() {
        let world = World::new("topic-reopen");
        let yard = |args: &[&str]| world.yard(args).map(|out| out.text);
        let root = yard(&[
            "post", "--from", "flywheel", "--to", "surveyor", "--kind", "note", "--text", "hi",
        ])
        .unwrap();
        let reopen =
            |by: &str, why: &str| yard(&["topic", "reopen", &root, "--why", why, "--by", by]);
        let open = reopen("surveyor", "again").unwrap_err();
        assert!(open.to_string().contains("is open"), "{open}");
        yard(&["close", &root, "--by", "flywheel"]).unwrap();
        assert!(reopen("switchyard", "again").is_err());
        let blank = reopen("surveyor", " ").unwrap_err();
        assert!(blank.to_string().contains("--why"), "{blank}");
        assert_eq!(
            reopen("surveyor", "the fix did not hold").unwrap(),
            "Surveyor reopened this thread: the fix did not hold"
        );
        let id: i64 = root.parse().unwrap();
        let topic = world.store.topic(id).unwrap();
        assert!(topic.open);
        assert_eq!(topic.owes, None);
        // `--why` is required by the parser.
        let args = ["yard", "--config", "c", "topic", "reopen", "1"];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn work_open_over_the_socket_refuses_a_stream_that_disagrees_with_its_keeper() {
        let world = World::new("works-socket");
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs: &world.jobs,
            git: &world.git,
        };
        for (slug, stream, keeper) in [
            ("a", true, None),
            ("b", false, Some("flywheel".to_string())),
        ] {
            let command = Command::Work {
                command: WorkCommand::Open {
                    name: "N".into(),
                    slug: slug.into(),
                    scope: "S".into(),
                    stream,
                    keeper,
                    by: Some("surveyor".into()),
                },
            };
            let error = execute(&command, &env, &mut "".as_bytes()).unwrap_err();
            let error = error.to_string();
            assert!(
                error.contains("stream") && error.contains("keeper"),
                "{error}"
            );
        }
        assert!(world.store.works().unwrap().is_empty());
    }

    #[test]
    fn topic_place_over_the_socket_refuses_a_destination_that_is_not_exactly_one() {
        let world = World::new("place-socket");
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs: &world.jobs,
            git: &world.git,
        };
        let root = world
            .store
            .new_post(&board_post("surveyor", "flywheel", "hi"))
            .unwrap()
            .id;
        world
            .store
            .open_work(&NewWork {
                slug: "console".into(),
                name: "Console".into(),
                scope: "The console".into(),
                keeper: None,
                by: "surveyor".into(),
            })
            .unwrap();
        for (work, general) in [(None, false), (Some("console".to_string()), true)] {
            let command = Command::Topic {
                command: TopicCommand::Place {
                    topic: root,
                    work,
                    general,
                    by: Some("surveyor".into()),
                },
            };
            let error = execute(&command, &env, &mut "".as_bytes())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("work") && error.contains("general"),
                "{error}"
            );
        }
        assert_eq!(world.store.works().unwrap()[0].open, 0);
    }

    #[test]
    fn work_hide_and_show_store_the_flag_for_the_owner_and_refuse_general_a_role_and_others() {
        let world = World::new("work-hide");
        world
            .yard(&[
                "work",
                "open",
                "--name",
                "Design",
                "--slug",
                "design",
                "--scope",
                "All of it",
                "--by",
                "surveyor",
            ])
            .unwrap();
        let hide = |verb: &str, slug: &str, by: &str| {
            world
                .yard(&["work", verb, slug, "--by", by])
                .map(|o| o.text)
        };
        assert_eq!(hide("hide", "design", "owner").unwrap(), "design hidden");
        assert!(world.store.work("design").unwrap().hidden);
        assert_eq!(hide("show", "design", "owner").unwrap(), "design shown");
        assert!(!world.store.work("design").unwrap().hidden);
        assert_eq!(hide("hide", "design", "admin").unwrap(), "design hidden");
        assert!(hide("show", "design", "flywheel").is_err());
        assert!(
            world.store.work("design").unwrap().hidden,
            "a refusal writes nothing"
        );
        let general = hide("hide", "general", "owner").unwrap_err().to_string();
        assert!(general.contains("General"), "{general}");
        assert!(
            hide("hide", "flywheel", "owner").is_err(),
            "a role's page is no channel"
        );
    }

    fn board_post(sender: &str, addressee: &str, body: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: Some(addressee.to_string()),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn board_wait(
        store: &Store,
        clock: &FakeClock,
        sleep: &dyn Fn(Duration),
        timeout: Option<Duration>,
    ) -> Result<Vec<Post>, CliError> {
        let pace = Pace { clock, sleep };
        wait_for_posts(store, &pace, "owner", 0, timeout, &mut || false)
    }

    #[test]
    fn yard_topic_rename_titles_a_thread_its_role_is_a_member_of() {
        let world = World::new("rename");
        let root = world
            .yard(&[
                "post",
                "--from",
                "surveyor",
                "--to",
                "flywheel",
                "--kind",
                "note",
                "--text",
                "hi\nthere",
                "--headline",
                "hi",
            ])
            .unwrap()
            .text;
        let rename = |by: &str, title: &str| {
            world
                .yard(&["topic", "rename", &root, "--title", title, "--by", by])
                .map(|out| out.text)
        };
        assert_eq!(
            rename("flywheel", "Greeting").unwrap(),
            "Flywheel renamed this thread from hi"
        );
        let open = world
            .yard(&["read", "--for", "flywheel", "--open-topics"])
            .unwrap()
            .text;
        assert!(open.ends_with("\tGreeting"), "{open}");
        // Not a member, and a title over the bound: refused, nothing written.
        assert!(rename("switchyard", "Mine").is_err());
        assert!(rename("flywheel", &"x".repeat(121)).is_err());
        let topic = world.store.topic(root.parse().unwrap()).unwrap();
        assert_eq!(topic.title(), "Greeting");
        assert_eq!(topic.replies.len(), 1);
        // A closed topic is refused too, and keeps its title.
        let id = root.parse().unwrap();
        world.store.close_topic(id, "owner", None).unwrap();
        let error = rename("flywheel", "Again").unwrap_err().to_string();
        assert!(error.contains("closed"), "{error}");
        assert_eq!(world.store.topic(id).unwrap().title(), "Greeting");
    }

    #[test]
    fn a_tag_adds_a_member_and_reads_print_members_and_owes_comma_separated() {
        let world = World::new("tags");
        let post = |args: &[&str]| world.yard(&[&["post"], args].concat()).map(|out| out.text);
        let root = post(&[
            "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "hi",
        ])
        .unwrap();
        post(&[
            "--from",
            "surveyor",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--tag",
            "switchyard",
            "--text",
            "@owner look",
        ])
        .unwrap();
        let open = world
            .yard(&["read", "--for", "flywheel", "--open-topics"])
            .unwrap()
            .text;
        assert_eq!(
            open,
            format!("{root}\tnote\t-\tsurveyor,switchyard\tflywheel,switchyard\thi")
        );
        let topic = world.yard(&["read", "--topic", &root]).unwrap().text;
        assert_eq!(
            topic.lines().next().unwrap(),
            format!("topic\t{root}\topen\tflywheel,switchyard")
        );
        // An unknown name is refused, and so is a lane's tag.
        for (from, tag) in [("surveyor", "nobody"), ("lane-t-1", "flywheel")] {
            let refused = post(&[
                "--from",
                from,
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--tag",
                tag,
                "--text",
                "x",
            ]);
            assert!(refused.is_err(), "{from} {tag}");
        }
        // `@owner` in a body tagged no one.
        assert!(
            !world
                .store
                .members(root.parse().unwrap())
                .unwrap()
                .contains(&"owner".to_string())
        );
    }

    #[test]
    fn a_commitment_is_added_listed_fired_to_a_waiter_and_closed() {
        let mut world = World::new("commitments");
        world.config.roles.get_or_insert_default().insert(
            "flywheel".to_string(),
            crate::config::Role {
                commitments_cap: 1,
                ..crate::config::Role::default()
            },
        );
        world.new_ticket("one", &[]);
        let add = |world: &World, role: &str, when: &str| {
            world.yard(&[
                "commitment",
                "add",
                "--role",
                role,
                "--when",
                when,
                "--then",
                "rebase t-2",
            ])
        };
        let added = add(&world, "surveyor", "ticket:1:merged").unwrap();
        assert_eq!(
            added.text,
            "C-1\tsurveyor\topen\tticket:1:merged\trebase t-2"
        );
        // The cap is the role's own: flywheel's is 1, surveyor's the default.
        add(&world, "flywheel", "ticket:t-1:parked").unwrap();
        let capped = add(&world, "flywheel", "ticket:t-1:closed").unwrap_err();
        assert!(capped.to_string().contains("cap"), "{capped}");
        add(&world, "surveyor", "ticket:t-1:closed").unwrap();
        let bad = add(&world, "surveyor", "ticket:t-1:opened").unwrap_err();
        assert!(bad.to_string().contains(crate::store::TRIGGER_FORMS));

        world
            .store
            .append_event(TicketId(1), "merge.done", &json!({"pr": 1, "commit": "c"}))
            .unwrap();
        let waited = world.yard(&[
            "wait",
            "--for",
            "surveyor",
            "--after",
            "0",
            "--timeout",
            "0",
        ]);
        let waited = waited.unwrap();
        let posts = waited.value["posts"].as_array().unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0]["kind"], "due");
        assert_eq!(posts[0]["sender"], "yardd");
        assert_eq!(posts[0]["addressee"], "surveyor");
        assert!(
            posts[0]["body"]
                .as_str()
                .unwrap()
                .starts_with("C-1: rebase t-2\ntrigger: ticket:1:merged\n")
        );

        let listed = world
            .yard(&["commitment", "list", "--role", "surveyor"])
            .unwrap();
        assert_eq!(
            listed.text,
            "C-1\tsurveyor\tfired\tticket:1:merged\trebase t-2\n\
             C-3\tsurveyor\topen\tticket:t-1:closed\trebase t-2"
        );
        let fired = world
            .yard(&["commitment", "list", "--state", "fired"])
            .unwrap();
        assert_eq!(fired.value.as_array().unwrap().len(), 1);

        world.yard(&["commitment", "done", "C-1"]).unwrap();
        world
            .yard(&["commitment", "drop", "3", "--why", "moot"])
            .unwrap();
        let again = world.yard(&["commitment", "done", "C-3"]).unwrap_err();
        assert!(again.to_string().contains("dropped"), "{again}");
        let all = world
            .yard(&["commitment", "list", "--state", "all"])
            .unwrap();
        assert_eq!(all.value.as_array().unwrap().len(), 3);
        let live = world.yard(&["commitment", "list"]).unwrap();
        assert_eq!(live.value.as_array().unwrap().len(), 1);
    }

    #[test]
    fn add_repeat_reads_the_roles_budget_and_list_shows_its_fires() {
        let mut world = World::new("repeat");
        world.config.roles.get_or_insert_default().insert(
            "flywheel".to_string(),
            crate::config::Role {
                max_tokens_per_day: Some(1_000_000),
                ..crate::config::Role::default()
            },
        );
        let add = |role: &str| {
            world.yard(&[
                "commitment",
                "add",
                "--role",
                role,
                "--when",
                "ticket:*:new",
                "--then",
                "triage it",
                "--repeat",
            ])
        };
        let refused = add("surveyor").unwrap_err();
        assert!(
            refused.to_string().contains("no max_tokens_per_day"),
            "{refused}"
        );
        add("flywheel").unwrap();
        world.new_ticket("one", &[]);
        let listed = world.yard(&["commitment", "list"]).unwrap();
        assert_eq!(
            listed.text,
            "C-1\tflywheel\topen, repeats, fired 1\tticket:*:new\ttriage it"
        );
        let done = world.yard(&["commitment", "done", "C-1"]).unwrap_err();
        assert!(done.to_string().contains("commitment drop"), "{done}");
    }

    #[test]
    fn lessons_are_added_listed_by_subject_rescoped_and_retired() {
        let mut world = World::new("lessons");
        world.config.roles.get_or_insert_default().insert(
            "flywheel".to_string(),
            crate::config::Role {
                lessons_always_max_bytes: 40,
                lessons_matched_max_bytes: 150,
                ..crate::config::Role::default()
            },
        );
        world.new_ticket("one", &[]);
        let note = world
            .yard(&[
                "post",
                "--from",
                "owner",
                "--to",
                "flywheel",
                "--kind",
                "note",
                "--ticket",
                "t-1",
                "--text",
                "use gh here",
            ])
            .unwrap();
        let post = format!("P-{}", note.value["id"]);
        let add = |kind: &str, scopes: &[&str], text: &str| {
            let mut args = vec!["lesson", "add", "--role", "flywheel", "--kind", kind];
            for scope in scopes {
                args.extend(["--scope", scope]);
            }
            args.extend(["--evidence", &post, "--text", text]);
            world.yard(&args)
        };
        let added = add("quirk", &["tool:gh"], "gh pages at 30").unwrap();
        assert_eq!(
            added.text,
            "L-1\tflywheel\tquirk\ttool:gh\tP-1\t-\tlive\tgh pages at 30"
        );
        let slow = format!("t-1 is slow to build, wait it out {}", "w".repeat(100));
        add("fact", &["ticket:1"], &slow).unwrap();
        add("fact", &["kind:park"], "parks are not this subject").unwrap();
        for (kind, scopes, text, refusal) in [
            ("fact", &["file:x"][..], "x", "not a scope"),
            (
                "fact",
                &["always", "tool:gh"][..],
                "x",
                "always cannot be combined",
            ),
            ("command", &["tool:gh"][..], "no span", "code span"),
            (
                "fact",
                &["always"][..],
                "far too long for forty bytes of budget",
                "lessons_always_max_bytes is 40",
            ),
        ] {
            let error = add(kind, scopes, text).unwrap_err().to_string();
            assert!(error.contains(refusal), "{error}");
        }
        let missing = world
            .yard(&[
                "lesson",
                "add",
                "--role",
                "flywheel",
                "--kind",
                "fact",
                "--scope",
                "always",
                "--evidence",
                "E-99",
                "--text",
                "x",
            ])
            .unwrap_err();
        assert!(missing.to_string().contains("E-99 does not exist"));
        // --kind, --scope and --evidence are required.
        for drop in ["--kind", "--scope", "--evidence"] {
            let mut args = vec![
                "yard",
                "--config",
                "x",
                "lesson",
                "add",
                "--role",
                "flywheel",
                "--kind",
                "fact",
                "--scope",
                "always",
                "--evidence",
                "P-1",
                "--text",
                "x",
            ];
            let at = args.iter().position(|arg| *arg == drop).unwrap();
            args.drain(at..at + 2);
            assert!(Cli::try_parse_from(args).is_err(), "{drop}");
        }

        // The subject is the note: tool and ticket match, kind:park does not.
        // Both were added at one time, so they go by id, and the budget of
        // 150 bytes for the part, as the brief cuts it, keeps the first.
        let subject = format!("post:{}", note.value["id"]);
        let matched = world
            .yard(&[
                "lesson",
                "list",
                "--role",
                "flywheel",
                "--subject",
                &subject,
            ])
            .unwrap();
        let lines: Vec<&str> = matched.text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", matched.text);
        assert!(lines[0].starts_with("L-1\t"), "{}", matched.text);
        assert!(
            lines[1].starts_with("cut at ")
                && lines[1].contains(" of 150 bytes: 1 matched lessons left out"),
            "{}",
            matched.text
        );
        assert!(lines[2].starts_with("L-2\t"), "{}", matched.text);
        assert_eq!(matched.value["left_out"].as_array().unwrap().len(), 1);

        let rescoped = world
            .yard(&[
                "lesson",
                "rescope",
                "L-1",
                "--scope",
                "repo:example/widgets",
                "--evidence",
                &post,
            ])
            .unwrap();
        assert!(
            rescoped
                .text
                .starts_with("L-4\tflywheel\tquirk\trepo:example/widgets")
        );
        assert_eq!(rescoped.value["replaces"], 1);
        world
            .yard(&[
                "lesson",
                "retire",
                "L-3",
                "--why",
                "wrong",
                "--evidence",
                &post,
            ])
            .unwrap();
        let live = world
            .yard(&["lesson", "list", "--role", "flywheel"])
            .unwrap();
        let ids: Vec<&str> = live
            .text
            .lines()
            .map(|line| line.split('\t').next().unwrap())
            .collect();
        assert_eq!(ids, ["L-2", "L-4"]);
        let history = world.yard(&["lesson", "list", "--history"]).unwrap();
        assert_eq!(history.value.as_array().unwrap().len(), 4);
        assert!(
            history
                .text
                .contains("L-1\tflywheel\tquirk\ttool:gh\tP-1\t-\tretired")
        );
    }

    /// Every post in the store, by id.
    fn post_ids(world: &World) -> Vec<i64> {
        let mut ids = world
            .store
            .read_posts(&PostFilter {
                addressee: "all",
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
            .iter()
            .map(|post| post.id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    /// `yard post --seen` (t-364): a reply written against a stale read of
    /// its thread is refused with exit 3, the newer posts and nothing
    /// stored; one written against the newest post is stored, and newer
    /// events and the writer's own posts do not refuse it.
    #[test]
    fn a_reply_with_a_stale_seen_is_refused_with_the_newer_posts() {
        let world = World::new("seen-stale");
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
        let root = post(&[
            "--from", "owner", "--to", "all", "--kind", "note", "--text", "which?",
        ])
        .unwrap()
        .text;
        let surveyor = post(&[
            "--from",
            "surveyor",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--text",
            "A",
            "--headline",
            "Pick A",
        ])
        .unwrap()
        .text;
        let reply = |seen: &str| {
            post(&[
                "--from",
                "flywheel",
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--text",
                "B",
                "--headline",
                "Pick B",
                "--seen",
                seen,
            ])
        };
        let count = |world: &World| {
            world
                .store
                .topic(root.parse().unwrap())
                .unwrap()
                .replies
                .len()
        };
        let before = count(&world);
        let stale = reply(&root).unwrap();
        assert_eq!(stale.code, 3);
        let lines: Vec<&str> = stale.text.lines().collect();
        assert_eq!(lines.len(), 2, "{}", stale.text);
        assert!(
            lines[0].starts_with(&format!("{surveyor}\t")),
            "{}",
            stale.text
        );
        assert_eq!(
            lines[1],
            format!("newer posts since {root}; read them and post again with --seen {surveyor}")
        );
        assert_eq!(stale.value["error"], "stale");
        assert_eq!(stale.value["seen"], json!(surveyor.parse::<i64>().unwrap()));
        assert_eq!(stale.value["newer"][0]["body"], "A");
        assert_eq!(count(&world), before, "a stale reply stores nothing");

        let stored = reply(&surveyor).unwrap();
        assert_eq!(stored.code, 0);
        // The writer's own newer post does not refuse it.
        let own = reply(&surveyor).unwrap();
        assert_eq!(own.code, 0, "{}", own.text);
        // Nor does a newer event.
        let event = world
            .store
            .rename_topic(root.parse().unwrap(), OWNER, "Which one")
            .unwrap();
        assert_eq!(event.kind, PostKind::Event);
        let past_event = reply(&own.text).unwrap();
        assert_eq!(past_event.code, 0, "{}", past_event.text);
        // Without --seen it is stored as today.
        let unchecked = post(&[
            "--from",
            "surveyor",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--text",
            "C",
            "--headline",
            "Pick C",
        ])
        .unwrap();
        assert_eq!(unchecked.code, 0);
    }

    /// A `--seen` that names no post, a post of another topic, or that is
    /// given on a root post is a usage error, never exit 3, and stores
    /// nothing.
    #[test]
    fn a_bad_seen_is_refused_and_stores_nothing() {
        let world = World::new("seen-bad");
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
        let note = ["--to", "all", "--kind", "note", "--text", "n"];
        let root = post(&[&["--from", "owner"][..], &note].concat())
            .unwrap()
            .text;
        let other = post(&[&["--from", "owner"][..], &note].concat())
            .unwrap()
            .text;
        let before = post_ids(&world);
        let reply = |seen: &str| {
            post(&[
                "--from",
                "flywheel",
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--text",
                "B",
                "--headline",
                "Pick B",
                "--seen",
                seen,
            ])
        };
        for seen in ["999", other.as_str()] {
            let refused = reply(seen).unwrap_err();
            assert!(
                matches!(refused, CliError::Store(StoreError::BadSeen(_))),
                "{seen}: {refused}"
            );
            assert!(
                refused.to_string().contains(&format!("--seen {seen}")),
                "{refused}"
            );
        }
        let on_root =
            post(&[&["--from", "flywheel", "--seen", &root][..], &note].concat()).unwrap_err();
        assert!(
            matches!(on_root, CliError::Store(StoreError::BadSeen(_))),
            "{on_root}"
        );
        assert_eq!(post_ids(&world), before);
    }

    /// t-606: a refused `--seen` stores no file row and no bytes.
    #[test]
    fn a_stale_seen_with_a_file_stores_no_file() {
        let mut world = World::new("seen-file-none");
        for host in world.config.hosts.values_mut() {
            host.disks.push(crate::gauges::DiskFloor {
                path: world.dir.to_path_buf(),
                min_free_gb: 0,
            });
        }
        let page = world.dir.join("page.html");
        std::fs::write(&page, "<p>hi</p>").unwrap();
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
        let note = ["--to", "all", "--kind", "note", "--text", "n"];
        let root = post(&[&["--from", "owner"][..], &note].concat())
            .unwrap()
            .text;
        let refused = post(&[
            "--from",
            "flywheel",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--text",
            "B",
            "--headline",
            "Pick B",
            "--seen",
            "999",
            "--file",
            page.to_str().unwrap(),
        ])
        .unwrap_err();
        assert!(
            matches!(refused, CliError::Store(StoreError::BadSeen(_))),
            "{refused}"
        );
        assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes stored");
        assert!(world.store.file(1).unwrap().is_none(), "file row stored");
    }

    /// t-606: a valid but stale `--seen` is refused with its newer post and
    /// stores no file row and no bytes, with `--file` and with an upload
    /// yardd was sent (`--file-id`).
    #[test]
    fn a_stale_seen_with_a_file_or_an_upload_stores_no_file() {
        let mut world = World::new("seen-stale-file");
        for host in world.config.hosts.values_mut() {
            host.disks.push(crate::gauges::DiskFloor {
                path: world.dir.to_path_buf(),
                min_free_gb: 0,
            });
        }
        let page = world.dir.join("page.html");
        std::fs::write(&page, "<p>hi</p>").unwrap();
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
        let note = ["--to", "all", "--kind", "note", "--text", "n"];
        let root = post(&[&["--from", "owner"][..], &note].concat())
            .unwrap()
            .text;
        let reply = |who: &str, extra: &[&str]| {
            post(
                &[
                    &["--from", who, "--kind", "reply", "--reply-to", &root][..],
                    &["--text", "B", "--headline", "Pick B"],
                    extra,
                ]
                .concat(),
            )
        };
        // The surveyor answers after the root: a later --seen root is stale.
        assert_eq!(reply("surveyor", &[]).unwrap().code, 0);
        let direct = reply(
            "flywheel",
            &["--seen", &root, "--file", page.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(direct.code, 3, "{}", direct.text);
        assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes stored");
        assert!(world.store.file(1).unwrap().is_none(), "file row stored");
        // Through yardd the upload is stored before the post is sent.
        let upload = world
            .store
            .add_file(
                "page.html",
                b"<p>hi</p>",
                "flywheel",
                &crate::settings::file_limits(&world.config, &world.store),
            )
            .unwrap();
        let id = upload.id.to_string();
        let sent = reply("flywheel", &["--seen", &root, "--file-id", &id]).unwrap();
        assert_eq!(sent.code, 3, "{}", sent.text);
        assert!(world.store.file(upload.id).unwrap().is_none(), "row kept");
        assert_eq!(world.store.files_used_bytes().unwrap(), 0, "bytes kept");
    }

    /// A bad `--seen` on a closed topic is the usage error, not `closed`
    /// (D-364-1, 4); a good one still gets `closed`.
    #[test]
    fn a_bad_seen_on_a_closed_topic_is_a_usage_error_not_closed() {
        let world = World::new("seen-bad-closed");
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat());
        let root = post(&[
            "--from", "owner", "--to", "all", "--kind", "note", "--text", "n",
        ])
        .unwrap()
        .text;
        world
            .store
            .close_topic(root.parse().unwrap(), "owner", None)
            .unwrap();
        let reply = |seen: &str| {
            post(&[
                "--from",
                "flywheel",
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--text",
                "B",
                "--headline",
                "Pick B",
                "--seen",
                seen,
            ])
        };
        let bad = reply("999").unwrap_err();
        assert!(
            matches!(bad, CliError::Store(StoreError::BadSeen(_))),
            "{bad}"
        );
        let closed = reply(&root).unwrap_err();
        assert!(
            matches!(closed, CliError::Store(StoreError::TopicClosed(_))),
            "{closed}"
        );
    }

    /// A stale verdict reply in a closed decision thread names the newest
    /// real post, not the reopening event the refusal rolls back.
    #[test]
    fn a_stale_verdict_in_a_closed_thread_offers_no_rolled_back_event() {
        let world = World::new("seen-verdict");
        world.new_ticket("a", &[]);
        let decision = world
            .yard(&[
                "post",
                "--from",
                "surveyor",
                "--to",
                "flywheel",
                "--kind",
                "decision",
                "--major",
                "--ticket",
                "t-1",
                "--text",
                "Raise the round cap.",
            ])
            .unwrap()
            .text;
        let id: i64 = decision.parse().unwrap();
        let closed = world.store.close_topic(id, OWNER, None).unwrap();
        let before = post_ids(&world);
        let ratify = format!("RATIFIED P-{decision}\nFor this repo only.");
        let stale = world
            .yard(&[
                "post",
                "--from",
                "flywheel",
                "--kind",
                "reply",
                "--reply-to",
                &decision,
                "--headline",
                "Ratified",
                "--text",
                &ratify,
                "--seen",
                &decision,
            ])
            .unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        assert_eq!(stale.value["seen"], json!(closed.id));
        assert!(
            stale
                .text
                .ends_with(&format!("again with --seen {}", closed.id)),
            "{}",
            stale.text
        );
        assert_eq!(post_ids(&world), before, "nothing stored, no event kept");
        assert!(!world.store.topic(id).unwrap().open);
    }

    /// A thread whose root the session was never shown and that has no
    /// reply yet: the root is unread, so the activation's reply is refused
    /// and shows it.
    #[test]
    fn an_activations_reply_to_an_unshown_root_is_refused() {
        let mut world = World::new("seen-unshown-root");
        world.activate_flywheel();
        let id = world.activation();
        let activation = world.store.activation(id).unwrap();
        let shown = world.store.write_seq().unwrap();
        world
            .store
            .record_prompt(activation.session_id.unwrap(), shown, "h", "j")
            .unwrap();
        let root = world
            .yard(&[
                "post",
                "--from",
                "owner",
                "--to",
                "flywheel",
                "--kind",
                "note",
                "--text",
                "a new thread",
            ])
            .unwrap()
            .text;
        let reply = |more: &[&str]| {
            world.yard_in(
                id,
                "flywheel",
                &[
                    &[
                        "post",
                        "--from",
                        "flywheel",
                        "--kind",
                        "reply",
                        "--reply-to",
                        &root,
                        "--text",
                        "done",
                        "--headline",
                        "Done",
                    ][..],
                    more,
                ]
                .concat(),
            )
        };
        let before = post_ids(&world);
        let stale = reply(&[]).unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        assert!(stale.text.contains("a new thread"), "{}", stale.text);
        assert!(
            stale.text.ends_with(&format!("again with --seen {root}")),
            "{}",
            stale.text
        );
        assert_eq!(post_ids(&world), before);
        assert_eq!(reply(&["--seen", &root]).unwrap().code, 0);
    }

    /// An activation's reply with no `--seen` is checked against what its
    /// session was shown, `shown_seq`; its root posts never are.
    #[test]
    fn an_activations_reply_is_checked_against_its_sessions_shown_seq() {
        let mut world = World::new("seen-activation");
        world.activate_flywheel();
        let id = world.activation();
        let activation = world.store.activation(id).unwrap();
        let root = activation
            .subject
            .strip_prefix("post:")
            .unwrap()
            .to_string();
        let shown = world.store.write_seq().unwrap();
        world
            .store
            .record_prompt(activation.session_id.unwrap(), shown, "h", "j")
            .unwrap();
        // The owner writes after the prompt was built.
        let later = world
            .yard(&[
                "post",
                "--from",
                "owner",
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--text",
                "also this",
            ])
            .unwrap()
            .text;
        let reply = |more: &[&str]| {
            world.yard_in(
                id,
                "flywheel",
                &[
                    &[
                        "post",
                        "--from",
                        "flywheel",
                        "--kind",
                        "reply",
                        "--reply-to",
                        &root,
                        "--text",
                        "done",
                        "--headline",
                        "Done",
                    ][..],
                    more,
                ]
                .concat(),
            )
        };
        let stale = reply(&[]).unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        assert!(
            stale.text.ends_with(&format!("again with --seen {later}")),
            "{}",
            stale.text
        );
        assert_eq!(reply(&["--seen", &later]).unwrap().code, 0);
        // A root post is never refused, whatever was shown.
        let report = world
            .yard_in(
                id,
                "flywheel",
                &[
                    "post", "--from", "flywheel", "--to", "owner", "--kind", "note", "--text",
                    "all done",
                ],
            )
            .unwrap();
        assert_eq!(report.code, 0);
    }

    /// An activation whose session was prompted, a thread it was never
    /// shown (written after the prompt, to `flywheel`), and the owner's
    /// reply in it. Returns the activation, the root and the reply.
    fn unshown_thread(world: &mut World, file: Option<&Path>) -> (i64, String, String) {
        world.activate_flywheel();
        let id = world.activation();
        let activation = world.store.activation(id).unwrap();
        let shown = world.store.write_seq().unwrap();
        world
            .store
            .record_prompt(activation.session_id.unwrap(), shown, "h", "j")
            .unwrap();
        let root = world
            .yard(&[
                "post",
                "--from",
                "owner",
                "--to",
                "flywheel",
                "--kind",
                "note",
                "--text",
                "a new thread",
            ])
            .unwrap()
            .text;
        let mut args = vec![
            "post",
            "--from",
            "owner",
            "--kind",
            "reply",
            "--reply-to",
            &root,
            "--text",
            "also",
        ];
        let file = file.map(|file| file.to_str().unwrap().to_string());
        if let Some(file) = &file {
            args.extend(["--file", file]);
        }
        let later = world.yard(&args).unwrap().text;
        (id, root, later)
    }

    /// A topic written after the session's prompt has no post the session
    /// was shown, and an activation's reply in it is still checked: the
    /// root is the floor, so another role's reply there is unread.
    #[test]
    fn an_activations_reply_in_a_thread_it_was_never_shown_is_checked() {
        let mut world = World::new("seen-unshown");
        let (id, root, later) = unshown_thread(&mut world, None);
        let before = post_ids(&world);
        let reply = |more: &[&str]| {
            world.yard_in(
                id,
                "flywheel",
                &[
                    &[
                        "post",
                        "--from",
                        "flywheel",
                        "--kind",
                        "reply",
                        "--reply-to",
                        &root,
                        "--text",
                        "done",
                        "--headline",
                        "Done",
                    ][..],
                    more,
                ]
                .concat(),
            )
        };
        let stale = reply(&[]).unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        assert!(stale.text.contains("also"), "{}", stale.text);
        assert_eq!(post_ids(&world), before);
        assert_eq!(reply(&["--seen", &later]).unwrap().code, 0);
    }

    /// A post that was delivered to the activation's session counts as
    /// read, whatever `shown_seq` says; one delivered to another job does
    /// not (D-364-1, 2).
    #[test]
    fn a_post_delivered_to_the_session_counts_as_seen() {
        let mut world = World::new("seen-delivered");
        let (id, root, later) = unshown_thread(&mut world, None);
        let ticket: crate::types::TicketId =
            serde_json::from_value(world.new_ticket("anything", &[])["id"].clone()).unwrap();
        let deliver = |job: String| {
            world
                .store
                .append_event(
                    ticket,
                    "message.delivered",
                    &json!({ "job": job, "post": later.parse::<i64>().unwrap(), "how": "mid_run" }),
                )
                .unwrap();
        };
        let reply = || {
            world.yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "reply",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                    "--headline",
                    "Done",
                ],
            )
        };
        deliver("t-0-activation-1-999".into());
        assert_eq!(reply().unwrap().code, 3);
        deliver(world.store.activation(id).unwrap().job_key());
        assert_eq!(reply().unwrap().code, 0);
    }

    /// A ticketless activation send answered `ended` was never delivered: the
    /// post stays unread (D-364-1, 2).
    #[test]
    fn a_ticketless_send_answered_ended_is_not_seen() {
        use harness::Sent;
        let mut world = World::new("seen-sent");
        let (id, root, later) = unshown_thread(&mut world, None);
        assert!(world.store.activation(id).unwrap().ticket.is_none());
        let job = world.store.activation(id).unwrap().job_key();
        let item = format!("P-{later}");
        let send = world
            .store
            .queue_send(&job, None, Some(id), &item, "post", "also")
            .unwrap()
            .unwrap();
        let reply = || {
            world.yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "reply",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                    "--headline",
                    "Done",
                ],
            )
        };
        // Queued, not yet answered: unread.
        assert_eq!(reply().unwrap().code, 3);
        world.store.answer_send(send, Sent::Ended).unwrap();
        assert_eq!(reply().unwrap().code, 3);
    }

    #[test]
    fn a_ticketless_sent_or_held_delivery_counts_as_seen() {
        use harness::Sent;
        for answer in [Sent::Sent, Sent::Held] {
            let mut world = World::new("seen-sent-ok");
            let (id, root, later) = unshown_thread(&mut world, None);
            let job = world.store.activation(id).unwrap().job_key();
            let send = world
                .store
                .queue_send(&job, None, Some(id), &format!("P-{later}"), "post", "also")
                .unwrap()
                .unwrap();
            world.store.answer_send(send, answer).unwrap();
            let reply = world.yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "reply",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                    "--headline",
                    "Done",
                ],
            );
            assert_eq!(reply.unwrap().code, 0);
        }
    }

    /// An activation's `yard close` is checked like its reply, and takes
    /// `--seen` to clear it.
    #[test]
    fn an_activations_close_is_refused_while_a_newer_post_is_unread() {
        let mut world = World::new("seen-close");
        world.activate_flywheel();
        let id = world.activation();
        let activation = world.store.activation(id).unwrap();
        let shown = world.store.write_seq().unwrap();
        world
            .store
            .record_prompt(activation.session_id.unwrap(), shown, "h", "j")
            .unwrap();
        // A thread the activation starts, and another role's reply in it.
        let root = world
            .yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--to",
                    "surveyor",
                    "--kind",
                    "note",
                    "--text",
                    "may I close this?",
                    "--headline",
                    "Close?",
                ],
            )
            .unwrap()
            .text;
        let later = world
            .yard(&[
                "post",
                "--from",
                "surveyor",
                "--kind",
                "reply",
                "--reply-to",
                &root,
                "--text",
                "wait, one more thing",
                "--quiet",
            ])
            .unwrap()
            .text;
        let close = |more: &[&str]| {
            world.yard_in(
                id,
                "flywheel",
                &[
                    &["close", &root, "--by", "flywheel", "--text", "done"][..],
                    more,
                ]
                .concat(),
            )
        };
        let stale = close(&[]).unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        assert!(
            stale.text.ends_with(&format!("again with --seen {later}")),
            "{}",
            stale.text
        );
        assert!(world.store.topic(root.parse().unwrap()).unwrap().open);
        assert_eq!(close(&["--seen", &later]).unwrap().code, 0);
        assert!(!world.store.topic(root.parse().unwrap()).unwrap().open);
    }

    /// The stale refusal carries the newer posts' files, as `read --topic`
    /// does: in `newer[].files` and as `file` lines under the post.
    #[test]
    fn a_stale_refusal_carries_the_files_of_the_newer_posts() {
        let mut world = World::new("seen-files");
        for host in world.config.hosts.values_mut() {
            host.disks.push(crate::gauges::DiskFloor {
                path: world.dir.to_path_buf(),
                min_free_gb: 0,
            });
        }
        let page = world.dir.join("page.html");
        std::fs::write(&page, "<p>hi</p>").unwrap();
        let (id, root, _) = unshown_thread(&mut world, Some(&page));
        let stale = world
            .yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--kind",
                    "reply",
                    "--reply-to",
                    &root,
                    "--text",
                    "done",
                    "--headline",
                    "Done",
                ],
            )
            .unwrap();
        assert_eq!(stale.code, 3, "{}", stale.text);
        // The unshown root comes first; the file is on the reply after it.
        assert_eq!(
            stale.value["newer"][0]["id"],
            json!(root.parse::<i64>().unwrap())
        );
        assert_eq!(
            stale.value["newer"][1]["files"][0]["name"],
            json!("page.html")
        );
        assert!(
            stale
                .text
                .lines()
                .any(|line| line.starts_with("file\t") && line.ends_with("\thtml\t9\tpage.html")),
            "{}",
            stale.text
        );
    }

    /// `yard read --topic` ends with `seen: <id>`, and `yard wait` with one
    /// `seen: <topic> <id>` line per topic it printed posts from; `--json`
    /// carries the same as `seen`.
    #[test]
    fn read_topic_and_wait_end_with_the_seen_ids() {
        let world = World::new("seen-lines");
        let post = |args: &[&str]| world.yard(&[&["post"][..], args].concat()).unwrap().text;
        let first = post(&[
            "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "a",
        ]);
        let second = post(&[
            "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "b",
        ]);
        let reply = post(&[
            "--from",
            "owner",
            "--kind",
            "reply",
            "--reply-to",
            &first,
            "--text",
            "more",
        ]);
        let read = world.yard(&["read", "--topic", &first]).unwrap();
        assert_eq!(read.text.lines().last().unwrap(), format!("seen: {reply}"));
        assert_eq!(read.value["seen"], json!(reply.parse::<i64>().unwrap()));
        let waited = world
            .yard(&[
                "wait",
                "--for",
                "flywheel",
                "--after",
                "0",
                "--timeout",
                "0",
            ])
            .unwrap();
        let tail: Vec<&str> = waited.text.lines().rev().take(2).collect();
        assert_eq!(
            tail,
            [
                format!("seen: {second} {second}"),
                format!("seen: {first} {reply}")
            ]
        );
        assert_eq!(
            waited.value["seen"][&first],
            json!(reply.parse::<i64>().unwrap())
        );
        assert_eq!(waited.value["posts"].as_array().unwrap().len(), 3);
        // At the timeout with nothing new it prints nothing.
        let none = world
            .yard(&[
                "wait",
                "--for",
                "flywheel",
                "--after",
                &reply,
                "--timeout",
                "0",
            ])
            .unwrap();
        assert_eq!(none.text, "");
    }

    #[test]
    fn a_post_laid_out_as_plain_text_is_stored_with_one_warning() {
        let world = World::new("layout");
        for (n, body, warns) in [
            (1, "Plan:\n  build   ->   merge", true),
            (2, "name   state", true),
            (3, "Plan:\n```\n  build   ->   merge\n```", false),
            (4, "- one\n  - two", false),
            (5, "Plain.", false),
        ] {
            let posted = world
                .yard(&[
                    "post",
                    "--from",
                    "owner",
                    "--to",
                    "surveyor",
                    "--kind",
                    "note",
                    &format!("--text={body}"),
                ])
                .unwrap();
            assert_eq!(posted.text, n.to_string());
            assert_eq!(world.store.post(n).unwrap().body, body);
            let layout: Vec<_> = posted
                .notes
                .iter()
                .filter(|note| note.contains("plain text"))
                .collect();
            assert_eq!(
                layout.len(),
                usize::from(warns),
                "{body}: {:?}",
                posted.notes
            );
        }
    }

    #[test]
    fn a_question_post_is_scanned_for_plain_text_layout_too() {
        let world = World::new("layout_question");
        let body = serde_json::to_string_pretty(&json!({
            "topic": "yard", "keep_list": true, "title": "Pay for disk?",
            "context": ["Builds fail"],
            "options": [
                {"key": "A", "label": "Yes", "recommended": true, "body": ["name   state"]},
                {"key": "B", "label": "No", "recommended": false, "body": ["No spend."]}
            ],
            "recommendation": "A: failures cost more"
        }))
        .unwrap();
        let posted = world
            .yard(&[
                "post",
                "--from",
                "surveyor",
                "--to",
                "owner",
                "--kind",
                "question",
                &format!("--text={body}"),
            ])
            .unwrap();
        assert_eq!(world.store.post(1).unwrap().body, body);
        assert!(
            posted.notes.iter().any(|note| note.contains("plain text")),
            "{:?}",
            posted.notes
        );
    }

    #[test]
    fn a_post_to_a_role_with_no_budget_says_so_on_stderr_and_succeeds_and_quiet_asks_no_one() {
        let mut world = World::new("unbudgeted");
        world
            .config
            .roles
            .get_or_insert_default()
            .insert("flywheel".to_string(), crate::config::Role::default());
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        world.store = Store::open(&world.config.database, clock)
            .unwrap()
            .with_routing(world.config.park_routing());
        let note = ["--kind", "note", "--text", "look"];
        let roles = world
            .yard(
                &[
                    &["post", "--from", "surveyor", "--to", "flywheel"][..],
                    &note,
                ]
                .concat(),
            )
            .unwrap();
        assert_eq!(roles.code, 0);
        assert_eq!(roles.text, "1");
        assert_eq!(roles.notes.len(), 1, "{:?}", roles.notes);
        assert!(roles.notes[0].starts_with("flywheel was not started"));
        assert!(roles.notes[0].contains("max_tokens_per_day"));
        let owners = world
            .yard(&[&["post", "--from", "owner", "--to", "flywheel"][..], &note].concat())
            .unwrap();
        assert!(owners.notes.is_empty());
        let reply = ["post", "--kind", "reply", "--reply-to", "1", "--text", "ok"];
        let quiet = world
            .yard(&[&reply[..], &["--from", "flywheel", "--quiet"]].concat())
            .unwrap();
        assert_eq!(quiet.value["addressee"], "all");
        assert_eq!(quiet.value["quiet"], true);
        assert!(quiet.notes.is_empty());
        let refused = world
            .yard(
                &[
                    &["post", "--from", "surveyor", "--to", "flywheel", "--quiet"][..],
                    &note,
                ]
                .concat(),
            )
            .unwrap_err();
        assert!(refused.to_string().contains("--quiet"), "{refused}");
    }

    #[test]
    fn react_stores_and_removes_a_reaction_and_refuses_a_non_member_and_a_non_emoji() {
        let world = World::new("react");
        world
            .yard(&[
                "post", "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "x",
            ])
            .unwrap();
        let reacted = world
            .yard(&["react", "1", "+1", "--from", "flywheel"])
            .unwrap();
        assert_eq!(reacted.code, 0);
        assert_eq!(reacted.text, "reacted +1 on 1");
        world
            .yard(&["react", "1", "+1", "--from", "flywheel"])
            .unwrap();
        let on = |world: &World| world.store.reactions_on(&[1]).unwrap().remove(&1);
        assert_eq!(on(&world).unwrap().len(), 1);
        let stranger = world
            .yard(&["react", "1", "+1", "--from", "switchyard"])
            .unwrap_err();
        assert!(
            matches!(stranger, CliError::Store(StoreError::NotAParty { .. })),
            "{stranger}"
        );
        for emoji in ["ab", ":+1:", "é", "中", "👍👍", "1\u{fe0f}\u{20e3}"] {
            let refused = world
                .yard(&["react", "1", emoji, "--from", "flywheel"])
                .unwrap_err();
            assert_eq!(
                refused.to_string(),
                "a reaction is one emoji, or +1",
                "{emoji}"
            );
        }
        let removed = world
            .yard(&["react", "1", "+1", "--from", "flywheel", "--remove"])
            .unwrap();
        assert_eq!(removed.text, "removed +1 on 1");
        world
            .yard(&["react", "1", "+1", "--from", "flywheel", "--remove"])
            .unwrap();
        assert_eq!(on(&world), None);
    }

    #[test]
    fn post_quote_stores_an_earlier_post_of_the_thread_and_refuses_one_elsewhere() {
        let world = World::new("quote");
        // `args` is split on spaces, after the sender, body and headline.
        let post = |args: &str| -> Result<i64, CliError> {
            let base = [
                "post",
                "--from",
                "surveyor",
                "--text",
                "x",
                "--headline",
                "Look",
            ];
            let args: Vec<&str> = base.into_iter().chain(args.split(' ')).collect();
            Ok(world.yard(&args)?.text.parse().unwrap())
        };
        let note = "--to flywheel --kind note";
        let (here, there) = (post(note).unwrap(), post(note).unwrap());
        let reply = |root: i64| format!("--kind reply --reply-to {root}");
        let first = post(&reply(here)).unwrap();
        let elsewhere = post(&reply(there)).unwrap();
        let quoted = post(&format!("{} --quote {first}", reply(here))).unwrap();
        let unquoted = post(&reply(here)).unwrap();
        let quotes = world.store.quotes_in(here).unwrap();
        assert_eq!(quotes, [(quoted, first)].into());
        assert!(!quotes.contains_key(&unquoted));

        let count = || world.store.topic(here).unwrap().replies.len();
        let before = count();
        for bad in [elsewhere, 9999] {
            let refused = post(&format!("{} --quote {bad}", reply(here))).unwrap_err();
            assert!(refused.to_string().contains("--quote"), "{refused}");
        }
        assert_eq!(count(), before, "a refused quote leaves no post behind");
        // A post that opens a thread quotes nothing.
        let refused = post(&format!("{note} --quote {here}")).unwrap_err();
        assert!(refused.to_string().contains("--quote"), "{refused}");
    }

    #[test]
    fn a_miss_marks_a_post_and_a_session_day_is_recorded_once() {
        let world = World::new("misses");
        world
            .yard(&[
                "post", "--from", "flywheel", "--to", "owner", "--kind", "note", "--text", "x",
            ])
            .unwrap();
        let miss = world
            .yard(&[
                "miss",
                "P-1",
                "--kind",
                "context",
                "--why",
                "no context",
                "--by",
                "owner",
            ])
            .unwrap();
        assert_eq!(miss.text, "M-1\tP-1\tcontext\towner\tno context");
        assert!(
            world
                .yard(&[
                    "miss", "2", "--kind", "context", "--why", "x", "--by", "owner"
                ])
                .is_err()
        );
        let record = |turns: &str| {
            world.yard(&[
                "session",
                "record",
                "--role",
                "coordinator",
                "--day",
                "2026-12-01",
                "--in",
                "1",
                "--cache-read",
                "2",
                "--cache-write",
                "3",
                "--out",
                "4",
                "--wall-ms",
                "5",
                "--turns",
                turns,
                "--by",
                "admin",
            ])
        };
        // The command of section 6 parses with no --by: yardd fills it with
        // the caller. Run directly, it needs one.
        let args = [
            "yard",
            "--config",
            "c",
            "session",
            "record",
            "--role",
            "coordinator",
            "--day",
            "2026-12-01",
            "--in",
            "1",
            "--cache-read",
            "2",
            "--cache-write",
            "3",
            "--out",
            "4",
            "--wall-ms",
            "5",
            "--turns",
            "10",
        ];
        let mut command = Cli::try_parse_from(args).unwrap().command;
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs: &world.jobs,
            git: &world.git,
        };
        let no_by = execute(&command, &env, &mut "".as_bytes()).unwrap_err();
        assert!(no_by.to_string().contains("--by"), "{no_by}");
        set_by(&mut command, "admin", false);
        let first = execute(&command, &env, &mut "".as_bytes()).unwrap();
        assert_eq!(first.value["recorded_by"], "admin");
        let again = record("11").unwrap();
        assert_eq!(again.value["turns"], 11);
        assert_eq!(
            world
                .store
                .session_day("coordinator", "2026-12-01")
                .unwrap()
                .unwrap()
                .turns,
            11
        );
    }

    /// The command roles.md section 6 documents records a day's cost with
    /// `--cost`.
    #[test]
    fn a_session_day_records_its_cost_with_the_documented_cost_flag() {
        let world = World::new("session-cost");
        let rec = world
            .yard(&[
                "session",
                "record",
                "--role",
                "coordinator",
                "--day",
                "2026-12-01",
                "--in",
                "1",
                "--cache-read",
                "2",
                "--cache-write",
                "3",
                "--out",
                "4",
                "--wall-ms",
                "5",
                "--turns",
                "6",
                "--cost",
                "1.25",
                "--by",
                "admin",
            ])
            .unwrap();
        assert_eq!(rec.value["cost_usd"], 1.25);
    }

    #[test]
    fn a_wait_returns_a_reply_and_a_close_addressed_to_the_waiter() {
        let (store, clock) = crate::store::testing::store();
        let pace = Pace {
            clock: clock.as_ref(),
            sleep: &|_| {},
        };
        let wait = |after| {
            wait_for_posts(
                &store,
                &pace,
                "owner",
                after,
                Some(Duration::ZERO),
                &mut || false,
            )
            .unwrap()
        };
        // A role's note: the owner did not start it, so the role may close it.
        let root = store
            .new_post(&board_post("surveyor", "owner", "look"))
            .unwrap();
        assert!(wait(root.id).is_empty());
        let reply = store
            .new_post(&NewPost {
                addressee: None,
                kind: PostKind::Reply,
                reply_to: Some(root.id),
                ..board_post("surveyor", "all", "looked")
            })
            .unwrap();
        assert_eq!(wait(root.id), vec![reply.clone()]);
        let closed = store.close_topic(root.id, "surveyor", None).unwrap();
        // The close is followed by the event that the role marked it done.
        let waited = wait(reply.id);
        assert_eq!(waited.len(), 2, "{waited:?}");
        assert_eq!(waited[0], closed);
        assert_eq!(waited[1].body, "Surveyor marked this thread done");
    }

    #[test]
    fn a_read_of_questions_with_another_kind_is_a_usage_error_before_the_config_is_read() {
        let cli = Cli::try_parse_from([
            "yard",
            "--config",
            "/nonexistent/yard.toml",
            "--direct",
            "read",
            "--for",
            "owner",
            "--open-questions",
            "--kind",
            "note",
        ])
        .unwrap();
        assert!(matches!(run(&cli), Err(CliError::Usage(_))));
    }

    #[test]
    fn read_for_and_wait_for_give_a_reply_to_all_only_to_its_topics_members() {
        let world = World::new("board-members");
        let root = world
            .store
            .new_post(&board_post("owner", "surveyor", "look"))
            .unwrap();
        let reply = world
            .store
            .new_post_tagged(
                &NewPost {
                    addressee: None,
                    kind: PostKind::Reply,
                    reply_to: Some(root.id),
                    ..board_post("surveyor", "all", "flywheel, see this")
                },
                &["flywheel".to_string()],
                &[],
            )
            .unwrap();
        assert_eq!(reply.addressee, "all");
        let ids = |args: &[&str]| -> Vec<String> {
            world
                .yard(args)
                .unwrap()
                .text
                .lines()
                .map(|line| line.split('\t').next().unwrap().to_string())
                .collect()
        };
        let reply_id = reply.id.to_string();
        for name in ["switchyard", "flywheel"] {
            let read = ids(&["read", "--for", name]);
            let wait = ids(&["wait", "--for", name, "--after", "0", "--timeout", "0"]);
            let member = name == "flywheel";
            assert_eq!(read.contains(&reply_id), member, "read {name}: {read:?}");
            assert_eq!(wait.contains(&reply_id), member, "wait {name}: {wait:?}");
        }
        assert!(world.store.pickups_by("switchyard").unwrap().is_empty());
        assert_eq!(world.store.pickups_by("flywheel").unwrap().len(), 2);
    }

    #[test]
    fn a_timeout_too_long_to_count_from_now_is_a_usage_error_not_a_panic() {
        let world = World::new("board-timeout");
        for secs in ["18446744073709551615", "9223372036854775"] {
            let refused =
                world.yard(&["wait", "--for", "owner", "--after", "0", "--timeout", secs]);
            assert!(matches!(refused, Err(CliError::Usage(_))), "{secs}");
        }
    }

    #[test]
    fn a_wait_with_a_timeout_returns_a_post_written_before_the_deadline_during_the_last_sleep() {
        let (store, clock) = crate::store::testing::store();
        let written = Cell::new(false);
        let sleep = |by: Duration| {
            if clock.now() == Timestamp(1_500) && !written.replace(true) {
                // The post is written at 1990, inside the last sleep before
                // the deadline at 2000, and the read after that sleep sees it.
                clock.advance(Duration::from_millis(490));
                store
                    .new_post(&board_post("surveyor", "owner", "early"))
                    .unwrap();
                clock.advance(Duration::from_millis(10));
            } else {
                clock.advance(by);
            }
        };
        let got = board_wait(&store, &clock, &sleep, Some(Duration::from_millis(1_000))).unwrap();
        assert_eq!(
            got.iter().map(|p| p.body.as_str()).collect::<Vec<_>>(),
            ["early"]
        );
    }

    #[test]
    fn a_post_written_after_the_deadline_is_not_returned_even_when_a_read_comes_after_it() {
        let (store, clock) = crate::store::testing::store();
        let written = Cell::new(false);
        let sleep = |by: Duration| {
            clock.advance(by);
            if clock.now() >= Timestamp(2_000) && !written.replace(true) {
                clock.advance(Duration::from_millis(1));
                store
                    .new_post(&board_post("surveyor", "owner", "late"))
                    .unwrap();
            }
        };
        let got = board_wait(&store, &clock, &sleep, Some(Duration::from_millis(1_000))).unwrap();
        assert!(
            got.is_empty(),
            "a post written after the deadline was returned"
        );
        assert_eq!(
            store
                .read_posts(&PostFilter {
                    addressee: "owner",
                    after: 0,
                    kind: None,
                    open_questions: false
                })
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn a_wait_returns_at_once_with_posts_already_there_and_at_a_timeout_with_none() {
        let (store, clock) = crate::store::testing::store();
        let idle = |_: Duration| {};
        assert!(
            board_wait(&store, &clock, &idle, Some(Duration::ZERO))
                .unwrap()
                .is_empty()
        );
        let made = store.new_post(&board_post("owner", "all", "hi")).unwrap();
        assert_eq!(
            board_wait(&store, &clock, &idle, None).unwrap(),
            vec![made.clone()]
        );
        assert_eq!(
            board_wait(&store, &clock, &idle, Some(Duration::ZERO)).unwrap(),
            vec![made]
        );
    }

    /// What `wait_retrying` did against a `yardd` that answers as `answers`
    /// says, one per ask (the last one repeats): the `--timeout` and the
    /// transport limit of each ask, the pauses, the stderr lines, the clock
    /// at each ask, and the result. An ask takes `took` of the clock.
    struct Retried {
        asked: Vec<(Option<u64>, Option<Duration>, Duration)>,
        slept: Vec<Duration>,
        lines: Vec<String>,
        result: Result<Output, CliError>,
    }

    fn retried(
        timeout: Option<u64>,
        took: Duration,
        answers: &[fn() -> Result<Output, CliError>],
    ) -> Retried {
        use std::cell::RefCell;
        let clock = FakeClock::new(Timestamp(0));
        let slept = RefCell::new(Vec::new());
        let sleep = |pause: Duration| {
            slept.borrow_mut().push(pause);
            clock.advance(pause);
        };
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let request = Request {
            command: Command::Wait {
                for_name: "surveyor".to_string(),
                after: 7,
                timeout,
            },
            stdin: String::new(),
            token: None,
        };
        let mut asked = Vec::new();
        let mut lines = Vec::new();
        let result = wait_retrying(
            &pace,
            &request,
            &mut |request, within| {
                let Command::Wait { after, timeout, .. } = &request.command else {
                    panic!("not a wait");
                };
                assert_eq!(*after, 7, "a retry keeps --after");
                let at = clock.monotonic();
                asked.push((*timeout, within, at));
                clock.advance(took);
                answers[(asked.len() - 1).min(answers.len() - 1)]()
            },
            &mut |line| lines.push(line.to_string()),
        );
        Retried {
            asked,
            slept: slept.into_inner(),
            lines,
            result,
        }
    }

    fn down() -> Result<Output, CliError> {
        Err(CliError::Unreachable("no answer".to_string()))
    }

    fn up() -> Result<Output, CliError> {
        Output::new(Vec::<Post>::new(), String::new())
    }

    #[test]
    fn a_wait_asks_again_after_1_s_doubling_to_30_s_and_says_so_once_per_retry() {
        let secs = Duration::from_secs;
        let mut answers: Vec<fn() -> Result<Output, CliError>> = vec![down; 8];
        answers.push(up);
        let got = retried(None, Duration::ZERO, &answers);
        assert!(got.result.is_ok());
        assert_eq!(
            got.slept,
            [1, 2, 4, 8, 16, 30, 30, 30].map(secs),
            "1 s doubling to a 30 s cap"
        );
        assert_eq!(got.lines.len(), 8, "one line per retry: {:?}", got.lines);
        assert!(got.lines[0].contains("no answer; asking again in 1s"));
        assert_eq!(got.asked.len(), 9);
        assert!(
            got.asked
                .iter()
                .all(|(timeout, within, _)| timeout.is_none() && within.is_none())
        );
    }

    #[test]
    fn a_wait_that_answers_the_first_time_writes_no_line() {
        let got = retried(Some(5), Duration::ZERO, &[up]);
        assert!(got.result.is_ok());
        assert!(got.lines.is_empty());
        assert!(got.slept.is_empty());
    }

    #[test]
    fn the_first_ask_carries_the_timeout_as_given_and_a_retry_what_is_left_rounded_down() {
        let secs = Duration::from_secs;
        // The first ask takes 0.4 s before it fails.
        let got = retried(Some(10), Duration::from_millis(400), &[down, up]);
        assert!(got.result.is_ok());
        assert_eq!(
            got.asked[0].0,
            Some(10),
            "no second is lost on the first ask"
        );
        assert_eq!(got.asked[0].1, Some(secs(10)), "no time past the deadline");
        // 0.4 s for the first ask and 1 s of pause have gone.
        assert_eq!(got.asked[1].0, Some(8), "8.6 s left rounds down to 8");
        assert_eq!(got.asked[1].1, Some(Duration::from_millis(8_600)));
    }

    #[test]
    fn a_wait_asks_no_more_once_its_timeout_has_run_out_and_ends_unreachable() {
        let secs = Duration::from_secs;
        // Asks at 0, 1 and 3 s fail; the last pause, 1 s, ends at the deadline.
        let got = retried(Some(4), Duration::ZERO, &[down]);
        assert_eq!(got.slept, [1, 2, 1].map(secs));
        assert_eq!(
            got.asked.len(),
            3,
            "no ask is made at the deadline, though one would answer: {:?}",
            got.asked
        );
        let error = got.result.unwrap_err();
        assert_eq!(error.code(), EXIT_UNREACHABLE);
        assert!(
            error.to_string().contains("yardd was unreachable for 4s"),
            "{error}"
        );
        assert_eq!(got.lines.len(), 3);
    }

    #[test]
    fn a_wait_with_no_time_asks_once_and_ends_unreachable_without_a_pause() {
        let got = retried(Some(0), Duration::ZERO, &[down, up]);
        assert_eq!(got.asked.len(), 1);
        assert!(got.slept.is_empty());
        assert!(got.lines.is_empty());
        assert_eq!(got.result.unwrap_err().code(), EXIT_UNREACHABLE);
    }

    fn cut_off() -> Result<Output, CliError> {
        Err(CliError::TimedOut("no answer in time".to_string()))
    }

    #[test]
    fn an_ask_cut_off_at_the_deadline_ends_the_wait_empty_with_no_more_asks() {
        let secs = Duration::from_secs;
        // The first ask fails to connect; the retry, at 1 s, is given the 4 s
        // left and is cut off at the deadline by the transport.
        let got = retried(Some(5), Duration::ZERO, &[down, cut_off, up]);
        assert_eq!(got.asked.len(), 2, "{:?}", got.asked);
        assert_eq!(got.asked[1].1, Some(secs(4)));
        let output = got.result.unwrap();
        assert_eq!(output.code, 0);
        assert!(output.text.is_empty());
        assert_eq!(output.value, serde_json::json!({"posts": [], "seen": {}}));
    }

    #[test]
    fn a_wait_with_no_time_is_given_a_second_for_its_one_ask() {
        let got = retried(Some(0), Duration::ZERO, &[up]);
        assert_eq!(got.asked[0].1, Some(Duration::from_secs(1)));
    }

    #[test]
    fn a_connect_that_fails_at_the_deadline_ends_unreachable_and_never_asks_again() {
        let secs = Duration::from_secs;
        // The ask itself takes up the whole time and fails to connect; the
        // listener that would answer a next ask is never asked.
        let got = retried(Some(5), secs(5), &[down, up]);
        assert_eq!(got.asked.len(), 1, "{:?}", got.asked);
        assert_eq!(got.result.unwrap_err().code(), EXIT_UNREACHABLE);
    }

    #[test]
    fn a_real_error_ends_the_wait_at_once() {
        fn refused() -> Result<Output, CliError> {
            Err(CliError::Service("unknown role".to_string()))
        }
        let got = retried(Some(30), Duration::ZERO, &[refused, up]);
        assert_eq!(got.asked.len(), 1);
        assert!(got.lines.is_empty());
        let error = got.result.unwrap_err();
        assert_eq!(error.code(), 1);
    }

    #[test]
    fn a_waiter_that_has_gone_returns_without_waiting_for_a_post() {
        let (store, clock) = crate::store::testing::store();
        let idle = |_: Duration| {};
        let pace = Pace {
            clock: &*clock,
            sleep: &idle,
        };
        let mut gone = || true;
        assert!(
            wait_for_posts(&store, &pace, "owner", 0, None, &mut gone)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_wait_records_the_waiters_first_pick_up_and_a_second_changes_nothing() {
        let (store, clock) = crate::store::testing::store();
        let pace = Pace {
            clock: clock.as_ref(),
            sleep: &|_| {},
        };
        let note = store
            .new_post(&board_post("owner", "flywheel", "look"))
            .unwrap();
        let wait = || wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
        wait();
        clock.advance(Duration::from_secs(60));
        wait();
        let pickups = store.pickups_in(note.id).unwrap();
        assert_eq!(
            pickups[&note.id],
            [crate::store::Pickup {
                role: "flywheel".to_string(),
                at: Timestamp(1_000)
            }]
        );
    }

    #[test]
    fn a_wait_for_a_role_records_its_pick_up_by_the_role_or_admin_and_not_by_another() {
        let (store, clock) = crate::store::testing::store();
        let pace = Pace {
            clock: clock.as_ref(),
            sleep: &|_| {},
        };
        let note = store
            .new_post(&board_post("owner", "flywheel", "look"))
            .unwrap();
        let mut store = store;
        // Another role's wait, or a lane's, records nothing.
        for caller in ["switchyard", "lane:t-1", "owner"] {
            store.set_caller(Some(caller));
            wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
            assert!(store.pickups_in(note.id).unwrap().is_empty(), "{caller}");
        }
        // The role's own wait records it.
        store.set_caller(Some("flywheel"));
        wait_output(&store, &pace, "flywheel", 0, Some(0), &mut || false).unwrap();
        assert_eq!(
            store.pickups_in(note.id).unwrap()[&note.id][0].role,
            "flywheel"
        );
        // So does admin's, as a role's session calls as admin.
        let second = store
            .new_post(&board_post("owner", "flywheel", "again"))
            .unwrap();
        store.set_caller(Some("admin"));
        wait_output(&store, &pace, "flywheel", note.id, Some(0), &mut || false).unwrap();
        let picked = store.pickups_in(second.id).unwrap();
        assert_eq!(picked[&second.id].len(), 1);
        assert_eq!(picked[&second.id][0].role, "flywheel");
    }

    /// The owner's reply to a keep-list question from `yardd` is posted as
    /// the console's reply is, and the store gives it the role that reads
    /// it (console-api.md Amendment 14, "A reply to yardd").
    fn owner_replies_to_yardds_question(store: &Store, ticket: TicketId) -> (Post, Post) {
        let body = r#"{"topic": "yard", "keep_list": true, "title": "Build the app (t-1): a workflow's permissions change", "context": [], "options": [{"key": "A", "label": "Approve the push", "recommended": false, "for": [], "against": []}], "recommendation": "R"}"#;
        let question = store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("owner".to_string()),
                kind: PostKind::Question,
                ticket: Some(ticket),
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap();
        let reply = store
            .new_post_tagged(
                &NewPost {
                    sender: "owner".to_string(),
                    addressee: None,
                    kind: PostKind::Reply,
                    ticket: None,
                    reply_to: Some(question.id),
                    body: "This doesn't tell me what the change is!".to_string(),
                },
                &[],
                &[],
            )
            .unwrap();
        (question, reply)
    }

    #[test]
    fn an_owner_reply_to_a_keep_list_question_wakes_yard_wait_for_the_configured_role() {
        let (store, clock) = crate::store::testing::store();
        let mut roles: Vec<String> = crate::config::DEFAULT_ROLES.map(String::from).to_vec();
        roles.push("coordinator".to_string());
        let store = store.with_routing(crate::store::ParkRouting {
            roles,
            yardd_replies_to: Some("coordinator".to_string()),
            ..Default::default()
        });
        let pace = Pace {
            clock: clock.as_ref(),
            sleep: &|_| {},
        };
        let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
        let (question, reply) = owner_replies_to_yardds_question(&store, ticket);
        assert_eq!(reply.addressee, "coordinator");
        assert_eq!(reply.tags, ["coordinator"]);
        let woke = wait_output(
            &store,
            &pace,
            "coordinator",
            question.id,
            Some(0),
            &mut || false,
        )
        .unwrap();
        assert_eq!(woke.value["posts"][0]["id"], reply.id, "{}", woke.value);
        let topic = store.topic(question.id).unwrap();
        assert!(topic.owed_by("coordinator"));
        // A reply in words does not answer the question.
        assert!(topic.open);
        assert!(
            !topic
                .replies
                .iter()
                .any(|post| post.kind == PostKind::Answer)
        );
    }

    #[test]
    fn a_stop_report_goes_to_the_taker_an_open_stopped_park_keeps_not_the_routed_one() {
        let (store, _) = crate::store::testing::store();
        let mut roles: Vec<String> = crate::config::DEFAULT_ROLES.map(String::from).to_vec();
        roles.push("coordinator".to_string());
        let store = store.with_routing(crate::store::ParkRouting {
            roles: roles.clone(),
            ..Default::default()
        });
        let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
        // An open `stopped` park, filed while it routed to flywheel.
        let payload =
            serde_json::json!({"step": "build", "reason": "stopped", "seen": "s", "logs": []});
        store.append_event(ticket, "parked", &payload).unwrap();
        assert_eq!(store.stopped_taker(ticket).unwrap(), "flywheel");
        // `stopped` is routed to another role since; the open park keeps flywheel.
        let store = store.with_routing(crate::store::ParkRouting {
            roles,
            parks: [("stopped".to_string(), "coordinator".to_string())].into(),
            ..Default::default()
        });
        assert_eq!(store.stopped_taker(ticket).unwrap(), "flywheel");
    }

    #[test]
    fn an_owner_reply_to_yardd_goes_to_the_parks_taker_else_the_unknown_filer() {
        let (store, _) = crate::store::testing::store();
        // No park and no setting: the role `unknown_filer` names.
        let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
        let (_, reply) = owner_replies_to_yardds_question(&store, ticket);
        assert_eq!(reply.addressee, "surveyor");
        // A `workflow_edit` park goes to switchyard, which reads the reply.
        let parked = crate::store::testing::ticket(&store, "Edit a workflow", &[]).id;
        let payload =
            serde_json::json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
        store.append_event(parked, "parked", &payload).unwrap();
        let (_, reply) = owner_replies_to_yardds_question(&store, parked);
        assert_eq!(reply.addressee, "switchyard");
        assert_eq!(reply.tags, ["switchyard"]);
    }

    #[test]
    fn a_read_records_the_readers_first_pick_up_and_a_second_changes_nothing() {
        let world = World::new("board-pick-up");
        world
            .yard(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
            ])
            .unwrap();
        world.yard(&["read", "--for", "flywheel"]).unwrap();
        let first = world.store.pickups_in(1).unwrap();
        world.clock.advance(Duration::from_secs(60));
        world.yard(&["read", "--for", "flywheel"]).unwrap();
        assert_eq!(first[&1].len(), 1);
        assert_eq!(first[&1][0].role, "flywheel");
        assert_eq!(first[&1][0].at, Timestamp(1_000));
        assert_eq!(world.store.pickups_in(1).unwrap(), first);
    }

    #[test]
    fn a_read_for_a_role_by_another_caller_records_no_pick_up_by_that_role() {
        let world = World::new("board-pick-up-other");
        world
            .yard(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
            ])
            .unwrap();
        world
            .yard_as("admin", &["read", "--for", "flywheel"])
            .unwrap();
        assert!(world.store.pickups_in(1).unwrap().is_empty());
        world
            .yard_as("flywheel", &["read", "--for", "flywheel"])
            .unwrap();
        assert_eq!(world.store.pickups_in(1).unwrap()[&1].len(), 1);
    }

    #[test]
    fn a_read_by_id_or_topic_records_a_pick_up_by_the_calling_role_only() {
        let world = World::new("board-pick-up-id");
        world
            .yard(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
            ])
            .unwrap();
        world.yard(&["read", "--id", "1"]).unwrap();
        assert!(world.store.pickups_in(1).unwrap().is_empty());
        world.yard_as("owner", &["read", "--id", "1"]).unwrap();
        assert!(world.store.pickups_in(1).unwrap().is_empty());
        world
            .yard_as("flywheel", &["read", "--topic", "1"])
            .unwrap();
        let picked = world.store.pickups_in(1).unwrap();
        assert_eq!(picked[&1].len(), 1);
        assert_eq!(picked[&1][0].role, "flywheel");
    }

    #[test]
    fn a_reply_with_a_question_mark_that_does_not_tag_the_owner_says_so_and_still_posts() {
        let mut world = World::new("untagged-question");
        world
            .config
            .roles
            .get_or_insert_default()
            .insert("flywheel".to_string(), crate::config::Role::default());
        world
            .yard(&[
                "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
            ])
            .unwrap();
        let reply = [
            "post",
            "--from",
            "flywheel",
            "--kind",
            "reply",
            "--reply-to",
            "1",
        ];
        let untagged = world
            .yard(&[&reply[..], &["--text", "Merge it?"]].concat())
            .unwrap();
        assert_eq!(untagged.code, 0);
        assert_eq!(untagged.text, "2");
        assert!(
            untagged
                .notes
                .iter()
                .any(|note| note.contains("--tag owner")),
            "{:?}",
            untagged.notes
        );
        let tagged = world
            .yard(&[&reply[..], &["--text", "Merge it?", "--tag", "owner"]].concat())
            .unwrap();
        assert!(!tagged.notes.iter().any(|note| note.contains("--tag owner")));
        let plain = world
            .yard(&[&reply[..], &["--text", "Merged."]].concat())
            .unwrap();
        assert!(!plain.notes.iter().any(|note| note.contains("--tag owner")));
    }

    #[test]
    fn a_read_by_id_prints_the_body_as_stored_with_no_newline_added() {
        let world = World::new("board-raw");
        world
            .yard(&[
                "post", "--from", "owner", "--to", "all", "--kind", "note", "--text", "hello\n",
            ])
            .unwrap();
        let body = world.yard(&["read", "--id", "1"]).unwrap();
        assert!(body.raw);
        assert_eq!(body.text, "hello\n");
    }

    /// A ticket parked on questions, which `yard answer` answers.
    fn parked_on_questions(name: &str) -> World {
        use crate::conductor::{ParkReport, Step};
        use crate::types::JobId;

        let world = World::new(name);
        world.new_ticket("a", &[]);
        let asked = Event::QuestionsAsked {
            job: JobId(1),
            questions: vec!["Fade or cut?".to_string()],
            description: Default::default(),
            warning: None,
        };
        let park = Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers".to_string(),
            logs: Vec::new(),
        });
        for event in [asked, park] {
            let (name, payload) = event.to_row().unwrap();
            world
                .store
                .append_event(TicketId(1), &name, &payload)
                .unwrap();
        }
        world
    }

    /// `role`'s decision post on t-1 from activation `id`.
    fn decide_on_ticket(world: &World, id: i64, role: &str, text: &str) {
        // A decision from an activation opens with its `Read at` line (R19).
        let text = &format!("Read at: none.\n{text}");
        world
            .yard_in(
                id,
                role,
                &[
                    "post",
                    "--from",
                    role,
                    "--to",
                    "owner",
                    "--kind",
                    "decision",
                    "--ticket",
                    "t-1",
                    "--headline",
                    "Rule on the ticket",
                    "--text",
                    text,
                ],
            )
            .unwrap();
        world.clock.advance(std::time::Duration::from_secs(1));
    }

    #[test]
    fn an_answer_after_the_activations_own_decision_on_the_ticket_is_not_refused() {
        let mut world = parked_on_questions("guard-answer-own");
        world.activate_flywheel();
        let id = world.activation();
        decide_on_ticket(&world, id, "flywheel", "Cut it.");
        world
            .yard_in(
                id,
                "flywheel",
                &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
            )
            .unwrap();
    }

    #[test]
    fn an_answer_after_another_activations_decision_is_refused_until_the_read() {
        let mut world = parked_on_questions("guard-answer-other");
        world.activate_flywheel();
        let answering = world.activation();
        let other = world.activation();
        decide_on_ticket(&world, other, "flywheel", "Cut it.");
        let answer = || {
            world.yard_in(
                answering,
                "flywheel",
                &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
            )
        };
        let error = answer().unwrap_err().to_string();
        assert!(
            error.contains("by flywheel") && error.contains("Cut it."),
            "{error}"
        );
        assert!(
            error.contains("`yard read --decisions --ticket t-1`"),
            "{error}"
        );
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
        world
            .yard_in(
                answering,
                "flywheel",
                &["read", "--decisions", "--ticket", "t-1"],
            )
            .unwrap();
        answer().unwrap();
        assert_eq!(world.store.decisions(TicketId(1)).unwrap().len(), 1);
    }

    #[test]
    fn an_unratified_team_decision_does_not_refuse_an_answer_the_read_would_not_show() {
        let mut world = parked_on_questions("guard-unratified");
        world.activate_flywheel();
        let answering = world.activation();
        world.clock.advance(std::time::Duration::from_secs(1));
        // A proposal no second role has ratified: `read --decisions` hides it.
        world
            .store
            .record_decision(
                TicketId(1),
                crate::store::DecisionKind::Team,
                "Cut it.",
                None,
                Some("flywheel"),
                None,
            )
            .unwrap();
        world
            .yard_in(
                answering,
                "flywheel",
                &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
            )
            .unwrap();
    }

    #[test]
    fn a_settle_is_guarded_by_another_activations_decision_and_not_by_its_own() {
        let (mut world, open) = parked_on_round_limit("guard-settle", &["off by one"]);
        world.activate_flywheel();
        let settling = world.activation();
        let other = world.activation();
        decide_on_ticket(&world, settling, "flywheel", "Keep the bound.");
        // The other activation is guarded too, until it reads.
        world
            .yard_in(
                other,
                "flywheel",
                &["read", "--decisions", "--ticket", "t-1"],
            )
            .unwrap();
        decide_on_ticket(&world, other, "flywheel", "Drop the bound.");
        let finding = open[0].to_string();
        let settle = || {
            world.yard_in(
                settling,
                "flywheel",
                &[
                    "settle",
                    "t-1",
                    &finding,
                    "--by",
                    "flywheel",
                    "--text",
                    "Not a defect.",
                ],
            )
        };
        let error = settle().unwrap_err().to_string();
        assert!(error.contains("Drop the bound."), "{error}");
        assert!(!error.contains("Keep the bound."), "{error}");
        world
            .yard_in(
                settling,
                "flywheel",
                &["read", "--decisions", "--ticket", "t-1"],
            )
            .unwrap();
        settle().unwrap();
        assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
    }

    /// `role`'s `repo` decision in `repo`, from activation `id` when given.
    fn decide_in_repo(
        world: &World,
        id: Option<i64>,
        role: &str,
        repo: &str,
        text: &str,
    ) -> Result<Output, CliError> {
        // A repo decision is major: with no --to it goes to the role's
        // default ratifier, and from an activation it opens with its `Read
        // at` line (R19).
        let text = &format!("Read at: none.\n{text}");
        let args = [
            "post",
            "--from",
            role,
            "--kind",
            "decision",
            "--reach",
            "repo",
            "--repo",
            repo,
            "--doc",
            "d.md",
            "--headline",
            "Rule for the repo",
            "--text",
            text,
        ];
        let output = match id {
            Some(id) => world.yard_in(id, role, &args),
            None => world.yard(&args),
        };
        world.clock.advance(std::time::Duration::from_secs(1));
        output
    }

    #[test]
    fn a_repo_decision_is_refused_after_another_roles_in_that_repo_only() {
        let mut world = World::new("guard-repo");
        world.activate_flywheel();
        let widgets = world.config.repos["example/widgets"].clone();
        world
            .config
            .repos
            .insert("example/other".to_string(), widgets);
        let id = world.activation();
        decide_in_repo(&world, None, "surveyor", "example/other", "Other rule.").unwrap();
        decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "First.").unwrap();
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        let error = decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Second.")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("by surveyor") && error.contains("Their rule."),
            "{error}"
        );
        assert!(
            !error.contains("Other rule.") && !error.contains("First."),
            "{error}"
        );
        assert!(
            error.contains("`yard read --decisions --repo example/widgets`"),
            "{error}"
        );
    }

    #[test]
    fn read_decisions_for_a_ticket_shows_new_repo_decisions_and_the_retry_succeeds() {
        let mut world = World::new("guard-read");
        world.activate_flywheel();
        world.new_ticket("a", &[]);
        let id = world.activation();
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        assert!(decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").is_err());
        let read = world
            .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
            .unwrap();
        // One decision, whose body's second line is the rule (its first is
        // the `Read at` line).
        let line = &read.text;
        assert_eq!(line.matches("new: ").count(), 1, "{line}");
        assert!(
            line.starts_with("new: in example/widgets: ") && line.contains("Their rule."),
            "{line}"
        );
        decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").unwrap();
        // The guard skips the activation's own decision; the read prints it
        // as new all the same, once.
        let again = world
            .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
            .unwrap();
        let line = &again.text;
        assert_eq!(line.matches("new: ").count(), 1, "{line}");
        assert!(
            line.starts_with("new: ") && line.contains("Mine."),
            "{line}"
        );
        let last = world
            .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
            .unwrap();
        assert!(!last.text.contains("new: "), "{}", last.text);
    }

    #[test]
    fn a_decision_in_the_millisecond_of_the_activations_seen_at_is_guarded() {
        let mut world = parked_on_questions("guard-same-ms");
        world.activate_flywheel();
        let answering = world.activation_now();
        let other = world.activation_now();
        // No `decide_on_ticket`: it moves the clock on, and this is the same
        // millisecond for every write below.
        let decide = |id: i64, text: &str| {
            let text = &format!("Read at: none.\n{text}");
            world
                .yard_in(
                    id,
                    "flywheel",
                    &[
                        "post",
                        "--from",
                        "flywheel",
                        "--to",
                        "owner",
                        "--kind",
                        "decision",
                        "--ticket",
                        "t-1",
                        "--headline",
                        "Rule on the ticket",
                        "--text",
                        text,
                    ],
                )
                .unwrap();
        };
        let answer = || {
            world.yard_in(
                answering,
                "flywheel",
                &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
            )
        };
        let read = || {
            world
                .yard_in(
                    answering,
                    "flywheel",
                    &["read", "--decisions", "--ticket", "t-1"],
                )
                .unwrap()
        };
        decide(other, "Cut it.");
        assert!(answer().unwrap_err().to_string().contains("Cut it."));
        read();
        // Written after the read, in the same millisecond: not covered by it.
        decide(other, "Cut it twice.");
        let error = answer().unwrap_err().to_string();
        assert!(error.contains("Cut it twice."), "{error}");
        assert!(!error.contains("Cut it."), "{error}");
        read();
        answer().unwrap();
    }

    #[test]
    fn a_repo_decision_in_the_millisecond_of_the_activations_seen_at_is_guarded() {
        let mut world = World::new("guard-repo-same-ms");
        world.activate_flywheel();
        let id = world.activation_now();
        let decide = |by: Option<i64>, role: &str, text: &str| {
            let text = &format!("Read at: none.\n{text}");
            let args = [
                "post",
                "--from",
                role,
                "--headline",
                "Rule for the repo",
                "--kind",
                "decision",
                "--reach",
                "repo",
                "--repo",
                "example/widgets",
                "--doc",
                "d.md",
                "--text",
                text,
            ];
            match by {
                Some(id) => world.yard_in(id, role, &args),
                None => world.yard(&args),
            }
        };
        decide(None, "surveyor", "Their rule.").unwrap();
        assert!(decide(Some(id), "flywheel", "Mine.").is_err());
        world
            .yard_in(
                id,
                "flywheel",
                &["read", "--decisions", "--repo", "example/widgets"],
            )
            .unwrap();
        decide(None, "surveyor", "Their next rule.").unwrap();
        let error = decide(Some(id), "flywheel", "Mine.")
            .unwrap_err()
            .to_string();
        assert!(error.contains("Their next rule."), "{error}");
    }

    #[test]
    fn a_decision_recorded_while_the_brief_is_built_is_guarded_once_the_activation_runs() {
        let mut world = parked_on_questions("guard-brief-time");
        world.activate_flywheel();
        let note = world.value(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "note", "--text", "look",
        ]);
        let subject = crate::store::Subject::parse(&format!("post:{}", note["id"])).unwrap();
        let store = Store::open(&world.config.database, world.clock.clone())
            .unwrap()
            .with_routing(world.config.park_routing());
        let id = store
            .start_activation("flywheel", subject, "owner")
            .unwrap()
            .id;
        // The engine marks `seen_at` first, builds the brief, then marks the
        // row running; a decision lands between, in the same millisecond.
        store.mark_seen(id).unwrap();
        world
            .yard(&[
                "post", "--from", "flywheel", "--to", "owner", "--kind", "decision", "--ticket",
                "t-1", "--text", "Cut it.",
            ])
            .unwrap();
        let started = crate::store::Started {
            key: format!("A-{id}"),
            ..crate::store::Started::default()
        };
        store.mark_running(id, &started).unwrap();
        let error = world
            .yard_in(
                id,
                "flywheel",
                &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Cut it."), "{error}");
    }

    #[test]
    fn a_read_that_fails_moves_seen_at_nowhere_and_the_refusal_stands() {
        let mut world = World::new("guard-read-fails");
        world.activate_flywheel();
        world.new_ticket("a", &[]);
        let id = world.activation();
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        assert!(decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").is_err());
        for args in [
            &["read", "--decisions", "--topic", "999"][..],
            &["read", "--decisions", "--ticket", "t-1", "--topic", "999"][..],
        ] {
            assert!(world.yard_in(id, "flywheel", args).is_err(), "{args:?}");
        }
        let error = decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.")
            .unwrap_err()
            .to_string();
        assert!(error.contains("Their rule."), "{error}");
    }

    #[test]
    fn read_decisions_by_and_for_give_the_new_repo_decisions_in_json_too() {
        let mut world = World::new("guard-read-json");
        world.activate_flywheel();
        let id = world.activation();
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        let by = world
            .yard_in(id, "flywheel", &["read", "--decisions", "--by", "surveyor"])
            .unwrap();
        let new = |value: &Value| {
            value
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item.as_str())
                .filter(|line| line.starts_with("new: ") && line.contains("Their rule."))
                .count()
        };
        assert_eq!((new(&by.value), by.text.matches("new: ").count()), (1, 1));
        // `seen_at` moved: the other form sees none new, until another lands.
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        let which = world
            .yard_in(
                id,
                "flywheel",
                &["read", "--decisions", "--for", "flywheel"],
            )
            .unwrap();
        assert_eq!(
            (new(&which.value), which.text.matches("new: ").count()),
            (1, 1)
        );
    }

    /// roles.md section 2b (R19): a decision of the roles, ratified or
    /// not, is never an owner's answer.
    #[test]
    fn a_ratified_decision_is_never_listed_as_an_owners_answer() {
        let world = World::new("ratified-not-owner");
        world.new_ticket("a", &[]);
        let decision = world
            .yard(&[
                "post",
                "--from",
                "surveyor",
                "--to",
                "flywheel",
                "--kind",
                "decision",
                "--major",
                "--ticket",
                "t-1",
                "--text",
                "Raise the round cap.",
            ])
            .unwrap()
            .text;
        let ratify = format!("RATIFIED P-{decision}\nFor this repo only.");
        world
            .yard(&[
                "post",
                "--from",
                "flywheel",
                "--kind",
                "reply",
                "--reply-to",
                &decision,
                "--headline",
                "Ratified for this repo",
                "--text",
                &ratify,
            ])
            .unwrap();
        for name in ["surveyor", "flywheel"] {
            let read = world.yard(&["read", "--decisions", "--for", name]).unwrap();
            assert_eq!(read.value, json!([]), "{name}");
            assert!(read.text.is_empty(), "{name}: {}", read.text);
        }
        // It is the role's decision, standing.
        let by = world
            .yard(&["read", "--decisions", "--by", "surveyor"])
            .unwrap();
        assert!(by.text.contains("Raise the round cap."), "{}", by.text);
    }

    /// roles.md section 1, "Areas": `yard activation cost` prints the
    /// GitHub API budget left for each App as of yardd's last call.
    #[test]
    fn activation_cost_prints_the_github_budget_left_for_each_app() {
        let world = World::new("cost-budget");
        let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
        assert!(
            out.text
                .contains("GitHub API budget: no call has reported one"),
            "{}",
            out.text
        );
        for (app, remaining) in [("agents", 4_321), ("switchyard", 77), ("agents", 4_320)] {
            world
                .store
                .record_github_call(&crate::store::GithubCall {
                    app: app.to_string(),
                    method: "GET".to_string(),
                    route: "/repos/{owner}/{repo}".to_string(),
                    status: Some(200),
                    remaining: Some(remaining),
                    ticket: None,
                    actor: None,
                    outcome: None,
                })
                .unwrap();
        }
        let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
        let budget: Vec<&str> = out
            .text
            .lines()
            .filter(|line| line.starts_with("GitHub API budget"))
            .collect();
        assert_eq!(budget.len(), 2, "{}", out.text);
        assert!(
            budget[0].starts_with("GitHub API budget of App agents: 4320 requests left as of ")
        );
        assert!(budget[1].starts_with("GitHub API budget of App switchyard: 77 requests left"));
    }

    /// roles.md section 3, "An activation delegates": `yard activation
    /// cost` reports a day's helper tokens beside the activation's own,
    /// and `-` when a helper gave no usage.
    #[test]
    fn activation_cost_reports_the_days_helper_tokens() {
        let mut world = World::new("cost-helpers");
        world.activate_flywheel();
        // An activation whose helper reported its usage ends, then one
        // whose helper gave none.
        let end_with_helper = |world: &World, usage: Option<u64>| {
            let id = world.activation();
            let store = Store::open(&world.config.database, world.clock.clone())
                .unwrap()
                .with_activation(id, "flywheel");
            world.jobs.use_tokens(usage);
            let helper = crate::activations::run_helper(
                &store,
                &world.config,
                &world.jobs,
                "model-a",
                "Read the diff.",
                None,
            )
            .unwrap();
            let helper = crate::activations::wait_helper(
                &store,
                &world.jobs,
                helper.id,
                "flywheel",
                &mut || false,
            )
            .unwrap();
            assert_eq!(helper.tokens, usage.map(|tokens| tokens as i64));
            store
                .end_activation(
                    id,
                    crate::store::Exit::Job { succeeded: true },
                    &crate::store::Ended {
                        tokens_in: Some(8),
                        tokens_out: Some(12),
                        ..Default::default()
                    },
                )
                .unwrap();
        };
        end_with_helper(&world, Some(100));
        let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
        assert!(
            out.text
                .contains("helpers 100 tokens in 1 jobs (0 with no usage)"),
            "{}",
            out.text
        );
        end_with_helper(&world, None);
        let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
        assert!(
            out.text
                .contains("helpers - tokens in 2 jobs (1 with no usage)"),
            "{}",
            out.text
        );
    }

    #[test]
    fn read_decisions_outside_an_activation_prints_nothing_new() {
        let world = World::new("guard-read-plain");
        world.new_ticket("a", &[]);
        decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
        let read = world
            .yard(&["read", "--decisions", "--ticket", "t-1"])
            .unwrap();
        assert!(!read.text.contains("new: "), "{}", read.text);
    }

    #[test]
    fn read_decisions_takes_the_ticket_and_repo_a_brief_names_when_it_leaves_decisions_out() {
        let mut world = World::new("read-decisions-scope");
        let charter = world.dir.join("charter.md");
        std::fs::write(&charter, "## Standing rules\n\n- Rule one.\n").unwrap();
        world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let role = crate::config::Role {
            charter: Some(charter),
            decisions_max_bytes: 1_000,
            ..crate::config::Role::default()
        };
        world.config.roles = Some([("flywheel".to_string(), role)].into());
        let repo = "example/widgets";
        let ticket = world.new_ticket("T", &[])["id"]
            .as_str()
            .unwrap()
            .to_string();
        let post = |text: &str, more: &[&str]| {
            let mut args = vec![
                "post", "--from", "surveyor", "--to", "flywheel", "--kind", "decision", "--text",
                text,
            ];
            args.extend(more);
            world.yard(&args).unwrap()
        };
        // Twelve on the ticket pass the cap of ten; eight repo rules pass
        // the budget.
        let rulings: Vec<String> = (1..=12).map(|n| format!("Ruling {n}.")).collect();
        for text in &rulings {
            post(text, &["--ticket", &ticket]);
        }
        let rules: Vec<String> = (1..=8).map(|n| format!("Repo rule {n}.")).collect();
        for text in &rules {
            post(text, &["--reach", "repo", "--repo", repo, "--doc", "d.md"]);
        }
        let alert = world.value(&[
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "alert", "--ticket",
            &ticket, "--text", "Look.",
        ]);
        let subject = format!("post:{}", alert["id"]);
        let brief = world
            .yard(&[
                "activation",
                "brief",
                "--role",
                "flywheel",
                "--subject",
                &subject,
            ])
            .unwrap()
            .text;
        let pointers: Vec<&str> = brief
            .lines()
            .filter(|line| line.contains("left out; `yard read"))
            .filter_map(|line| line.split('`').nth(1))
            .collect();
        assert_eq!(pointers.len(), 2, "{brief}");
        let mut read = String::new();
        for pointer in pointers {
            let args: Vec<&str> = pointer.split_whitespace().skip(1).collect();
            read += &world.yard(&args).unwrap().text;
        }
        let omitted: Vec<&String> = rulings
            .iter()
            .chain(&rules)
            .filter(|text| !brief.contains(text.as_str()))
            .collect();
        assert!(
            omitted.iter().any(|text| text.starts_with("Ruling")),
            "{brief}"
        );
        assert!(
            omitted.iter().any(|text| text.starts_with("Repo")),
            "{brief}"
        );
        for text in omitted {
            assert!(read.contains(text.as_str()), "{text} missing from {read}");
        }
        let other = world
            .yard(&["read", "--decisions", "--repo", "no/such"])
            .unwrap();
        assert_eq!(other.text, "");
    }

    /// `read --decisions --by` lists the role's own decision posts and
    /// rulings newest first, each marked, and not an owner answer it
    /// recorded in session, nor another role's decision.
    #[test]
    fn read_decisions_by_lists_the_roles_own_decisions_newest_first() {
        let world = World::new("read-decisions-by");
        let ticket = world.new_ticket("T", &[])["id"]
            .as_str()
            .unwrap()
            .to_string();
        let id = TicketId(ticket.trim_start_matches("t-").parse().unwrap());
        let post = |from: &str, text: &str, more: &[&str]| {
            world.clock.advance(Duration::from_secs(3_600));
            let mut args = vec![
                "post", "--from", from, "--to", "flywheel", "--kind", "decision", "--ticket",
                &ticket, "--text", text,
            ];
            args.extend(more);
            world.value(&args)["id"].as_i64().unwrap()
        };
        let first = post("surveyor", "First ruling.", &[]);
        let second = post(
            "surveyor",
            "Second ruling.",
            &["--replaces", &format!("P-{first}")],
        );
        post("switchyard", "Not surveyor's.", &[]);
        world.clock.advance(Duration::from_secs(3_600));
        let team = world
            .store
            .record_decision(
                id,
                crate::store::DecisionKind::Team,
                "A team rule.",
                None,
                Some("surveyor"),
                None,
            )
            .unwrap();
        world
            .store
            .record_owner_said(&crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Owner said so.",
                recorded_by: "surveyor",
                said_at: world.store.now(),
            })
            .unwrap();
        let out = world
            .yard(&["read", "--decisions", "--by", "surveyor"])
            .unwrap();
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", out.text);
        assert!(
            lines[0].starts_with(&format!("- {} on {ticket} by surveyor", team.name())),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("(awaiting its ratifier): A team rule."));
        assert!(lines[1].starts_with(&format!("- P-{second} on {ticket}")));
        assert!(
            lines[1].ends_with("(holds): Second ruling."),
            "{}",
            lines[1]
        );
        assert!(lines[2].starts_with(&format!("- P-{first} on {ticket}")));
        assert!(
            lines[2].ends_with("(replaced): First ruling."),
            "{}",
            lines[2]
        );
        assert!(!out.text.contains("Owner said so."));
        assert!(!out.text.contains("Not surveyor's."));

        // --since keeps what was recorded in the window: the team decision
        // an hour ago and the second ruling three hours ago.
        world.clock.advance(Duration::from_secs(3_600));
        let recent = world
            .yard(&["read", "--decisions", "--by", "surveyor", "--since", "3h"])
            .unwrap();
        assert_eq!(recent.text.lines().count(), 2, "{}", recent.text);
        assert!(!recent.text.contains("First ruling."));
        let day = world
            .yard(&["read", "--decisions", "--by", "surveyor", "--since", "1d"])
            .unwrap();
        assert_eq!(day.text, out.text);

        // `--for` keeps its meaning: the owner's answers, here the one
        // recorded in session.
        let answers = world
            .yard(&["read", "--for", "surveyor", "--decisions"])
            .unwrap();
        assert!(answers.text.contains("Owner said so."), "{}", answers.text);
        assert!(!answers.text.contains("ruling"));

        for bad in [
            &["read", "--decisions", "--by", "surveyor", "--since", "3m"][..],
            &["read", "--decisions", "--by", "surveyor", "--since", "0h"],
            &[
                "read",
                "--decisions",
                "--by",
                "surveyor",
                "--for",
                "surveyor",
            ],
            &[
                "read",
                "--decisions",
                "--by",
                "surveyor",
                "--ticket",
                &ticket,
            ],
        ] {
            let args = ["yard", "--config", "unused.toml"].iter().chain(bad);
            assert!(Cli::try_parse_from(args).is_err(), "{bad:?}");
        }
    }

    /// A decision with newlines in it stays on one line of the listing, and
    /// two decisions on different tickets recorded in one millisecond list
    /// in the order they were written, not by their per-ticket numbers.
    #[test]
    fn read_decisions_by_keeps_one_line_each_and_orders_ties_by_write() {
        let world = World::new("read-decisions-by-ties");
        let first = world.new_ticket("A", &[])["id"]
            .as_str()
            .unwrap()
            .to_string();
        let second = world.new_ticket("B", &[])["id"]
            .as_str()
            .unwrap()
            .to_string();
        let id = |name: &str| TicketId(name.trim_start_matches("t-").parse().unwrap());
        let record = |ticket: &str, text: &str| {
            world
                .store
                .record_decision(
                    id(ticket),
                    crate::store::DecisionKind::Role,
                    text,
                    None,
                    Some("surveyor"),
                    None,
                )
                .unwrap()
        };
        world.clock.advance(Duration::from_secs(3_600));
        // The first ticket gets n = 1 and 2; the second, written after, n = 1.
        record(&first, "Read at: none.\nThe ruling.");
        let older = record(&first, "Second on first.");
        let newer = record(&second, "First on second.");
        let out = world
            .yard(&["read", "--decisions", "--by", "surveyor"])
            .unwrap();
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", out.text);
        assert!(
            lines[0].starts_with(&format!("- {} ", newer.name())),
            "{}",
            out.text
        );
        assert!(
            lines[1].starts_with(&format!("- {} ", older.name())),
            "{}",
            out.text
        );
        assert!(
            lines[2].ends_with("Read at: none.\\nThe ruling."),
            "{}",
            out.text
        );
    }

    /// The socket skips clap's conflicts: `--by` with `--topic` is refused
    /// in dispatch too, not answered with the topic's owner answers.
    #[test]
    fn read_decisions_by_with_topic_is_refused() {
        let world = World::new("read-decisions-by-topic");
        let bad = ["read", "--decisions", "--by", "surveyor", "--topic", "1"];
        let args = ["yard", "--config", "unused.toml"].iter().chain(&bad);
        assert!(Cli::try_parse_from(args).is_err());
        let args = [
            "yard",
            "--config",
            "unused.toml",
            "read",
            "--decisions",
            "--topic",
            "1",
        ];
        let mut cli = Cli::try_parse_from(args).unwrap();
        let Command::Read(ReadArgs { by, since, .. }) = &mut cli.command else {
            panic!("not a read");
        };
        *by = Some("surveyor".into());
        *since = Some(Since::Span(3_600_000));
        let env = Env {
            store: &world.store,
            config: &world.config,
            github: &world.github,
            jobs: &world.jobs,
            git: &world.git,
        };
        let refused = execute(&cli.command, &env, &mut "".as_bytes());
        assert!(matches!(refused, Err(CliError::Usage(_))), "{refused:?}");
    }

    /// R15: a role's sessions, a reset, and the role's writes by time.
    #[test]
    fn sessions_reset_and_read_by_since() {
        let mut world = World::new("sessions");
        world.activate_flywheel();
        let id = world.activation();
        world
            .yard_in(
                id,
                "flywheel",
                &["journal", "add", "--text", "held: waits on surveyor"],
            )
            .unwrap();
        let session = world.store.activation(id).unwrap().session_id.unwrap();
        // A session and its activations are read through `yard query`
        // (D-222-1, 3).
        let list = world
            .yard(&[
                "query",
                "SELECT s.id, s.role, s.kind, count(a.id) FROM sessions s \
                 JOIN activations a ON a.session_id = s.id GROUP BY s.id",
            ])
            .unwrap();
        assert!(
            list.text
                .contains(&format!("\n{session}\tflywheel\tpost\t1")),
            "{}",
            list.text
        );
        // What a headline's left-out line names: by span or by time.
        for since in ["1h", "1970-01-01T00:00Z"] {
            let writes = world
                .yard(&["read", "--by", "flywheel", "--since", since])
                .unwrap();
            assert!(
                writes.text.contains("journal line J-1"),
                "{since}: {}",
                writes.text
            );
            assert!(
                writes.text.contains("held: waits on surveyor"),
                "{}",
                writes.text
            );
        }
        // Another role does not read flywheel's journal.
        let other = world
            .yard_as("surveyor", &["read", "--by", "flywheel", "--since", "1h"])
            .unwrap();
        assert!(!other.text.contains("J-1"), "{}", other.text);
        let late = world
            .yard(&["read", "--by", "flywheel", "--since", "2999-01-01T00:00Z"])
            .unwrap();
        assert_eq!(late.text, "");
        // Only the session's role or the owner resets it.
        let refused = world.yard(&[
            "session",
            "reset",
            &format!("S-{session}"),
            "--by",
            "surveyor",
            "--why",
            "x",
        ]);
        assert!(refused.is_err());
        world
            .yard(&[
                "session",
                "reset",
                &format!("S-{session}"),
                "--by",
                "owner",
                "--why",
                "stale",
            ])
            .unwrap();
        let show = world
            .yard(&[
                "query",
                &format!("SELECT reset_by, reset_why, job FROM sessions WHERE id = {session}"),
            ])
            .unwrap();
        assert!(show.text.contains("owner\tstale\tNULL"), "{}", show.text);
    }

    /// H8: `yard session list`, `show` and `search` print the session log
    /// as the caller may read it: a build job of the ticket sees a tool's
    /// input and not its result, and a review job is refused.
    #[test]
    fn session_list_show_and_search_print_the_log_by_reader() {
        let world = World::new("session-log");
        let t = world
            .store
            .new_ticket(&crate::store::testing::new_ticket("t", &[]))
            .unwrap();
        let key = format!("t-{}-build-100-1", t.id.0);
        let batch = [
            serde_json::json!({"kind": "said", "at": 1_000, "text": "chose the narrow fix"}),
            serde_json::json!({"kind": "tool", "at": 1_001, "name": "Bash",
                "text": "ls", "result": "zebrafile", "failed": false, "left_out": 3}),
        ];
        world.store.log_append(&key, 0, &batch).unwrap();
        let run = world.store.session_run(&key).unwrap().unwrap().id;
        let as_job = |job: &str, args: &[&str]| {
            let store = Store::open(&world.config.database, world.clock.clone())
                .unwrap()
                .with_caller(&format!("lane:{}", t.id))
                .with_caller_job(job);
            let env = Env {
                store: &store,
                config: &world.config,
                github: &world.github,
                jobs: &world.jobs,
                git: &world.git,
            };
            let args = ["yard", "--config", "unused.toml"].iter().chain(args);
            let cli = Cli::try_parse_from(args).unwrap();
            execute(&cli.command, &env, &mut "".as_bytes())
        };

        let list = world
            .yard(&["session", "list", "--ticket", &t.id.to_string()])
            .unwrap();
        assert!(
            list.text
                .starts_with(&format!("{run}\t-\t{}\t-\tbuild\tauthor\t", t.id)),
            "{}",
            list.text
        );
        let show = world.yard(&["session", "show", &run.to_string()]).unwrap();
        assert!(
            show.text
                .contains("\ttool\tBash\tls\tresult: zebrafile\t3 bytes left out"),
            "{}",
            show.text
        );
        let found = world.yard(&["session", "search", "zebrafile"]).unwrap();
        assert!(
            found.text.starts_with(&format!("run {run} #1 tool")),
            "{}",
            found.text
        );

        let me = format!("t-{}-fix-200-2", t.id.0);
        let show = as_job(&me, &["session", "show", &run.to_string()]).unwrap();
        assert!(show.text.contains("\ttool\tBash\tls"), "{}", show.text);
        assert!(!show.text.contains("zebrafile"), "{}", show.text);
        assert!(!show.text.contains("left out"), "{}", show.text);
        let found = as_job(&me, &["session", "search", "zebrafile"]).unwrap();
        assert_eq!(found.text, "nothing found");

        let review = format!("t-{}-review-200-3", t.id.0);
        for args in [
            vec!["session", "list"],
            vec!["session", "show", "1"],
            vec!["session", "search", "fix"],
        ] {
            assert!(as_job(&review, &args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn read_decisions_prints_whether_each_owner_answer_was_signed() {
        let world = World::new("board-decisions");
        let store = &world.store;
        let post = |sender: &str, kind, reply_to, body: &str| {
            let addressee = (kind == PostKind::Question).then(|| "owner".to_string());
            store
                .new_post(&NewPost {
                    sender: sender.to_string(),
                    addressee,
                    kind,
                    ticket: None,
                    reply_to,
                    body: body.to_string(),
                })
                .unwrap()
                .id
        };
        let mut answers = Vec::new();
        for (label, signed) in [(Some("phone"), true), (Some("mac"), false), (None, false)] {
            let question = post("switchyard", PostKind::Question, None, "May I?");
            let answer = post("owner", PostKind::Answer, Some(question), "A. Yes");
            if let Some(label) = label {
                store.record_owner_write(answer, label, signed).unwrap();
            }
            answers.push(answer);
        }
        // A keep-list question answered on the console's session alone, as
        // with `[console] signed_writes` off: it approves, and prints `session`.
        let keep_list = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A"}"#;
        let question = post("switchyard", PostKind::Question, None, keep_list);
        let answer = post("owner", PostKind::Answer, Some(question), "A. Yes");
        store.record_owner_write(answer, "mac", false).unwrap();
        answers.push(answer);
        let out = world
            .yard(&["read", "--for", "switchyard", "--decisions"])
            .unwrap();
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(lines.len(), 4, "{}", out.text);
        for ((line, id), end) in lines.iter().zip(&answers).zip([
            "\tA. Yes\tsigned\tphone\tholds",
            "\tA. Yes\tunsigned\tmac\tholds",
            "\tA. Yes\tunsigned\t-\tholds",
            "\tA. Yes\tsession\tmac\tholds",
        ]) {
            assert!(line.starts_with(&format!("{id}\t")), "{line}");
            assert!(line.ends_with(end), "{line}");
        }
        let none = world.yard(&["read", "--for", "flywheel", "--decisions"]);
        assert_eq!(none.unwrap().text, "");
    }

    /// A role records an owner answer given in its session; `read
    /// --decisions` lists it until the owner retracts it. A time more than a
    /// minute ahead, a time with no offset, and a recorder that is not a
    /// role are refused.
    #[test]
    fn an_owner_answer_in_session_is_read_until_it_is_retracted() {
        let world = World::new("owner-said");
        crate::store::testing::ticket(&world.store, "One", &[]);
        let record = |extra: &[&str]| {
            let mut args = vec![
                "decision",
                "record",
                "--asked",
                "May I?",
                "--covers",
                "the ship",
                "--life",
                "once",
                "--owner-said",
                "Yes.",
                "--ticket",
                "t-1",
            ];
            args.extend_from_slice(extra);
            world.yard(&args)
        };
        let ahead = (world.store.now().0 + 61_000).to_string();
        for refused in [
            vec!["--by", "surveyor", "--said-at", ahead.as_str()],
            vec!["--by", "surveyor", "--said-at", "2026-12-03T14:05:00"],
            vec!["--by", "admin"],
            vec!["--by", "lane:t-1"],
        ] {
            assert!(record(&refused).is_err(), "{refused:?} was taken");
        }
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

        let out = record(&["--by", "surveyor", "--said-at", "1970-01-01T00:00:01Z"]).unwrap();
        assert_eq!(
            out.text,
            "D-1-1 recorded as the owner's answer: once, holds"
        );
        let read = world
            .yard(&["read", "--for", "surveyor", "--decisions"])
            .unwrap();
        assert_eq!(
            read.text,
            "D-1-1\t1000\towner\tsurveyor\towner_session\tt-1\t-\tYes.\tin_session\tholds\tMay I?\tthe ship\tonce"
        );
        world.store.retract_decision("D-1-1", "owner").unwrap();
        let read = world
            .yard(&["read", "--for", "surveyor", "--decisions"])
            .unwrap();
        assert_eq!(read.text, "");
    }

    /// `decision record --owner-said` needs `--asked`, `--covers` and
    /// `--life`; it refuses an unknown keep-list item or `--for` role,
    /// `--ends-when` without `standing`, and `--title` with a subject. `use`
    /// and `end` act on what it recorded.
    #[test]
    fn a_record_needs_its_terms_and_is_used_and_ended() {
        let world = World::new("owner-said-life");
        crate::store::testing::ticket(&world.store, "One", &[]);
        let until = format!("until:{}", world.store.now().0 + 3_600_000);
        let base = [
            ("--owner-said", "Yes."),
            ("--asked", "May I?"),
            ("--covers", "the ship"),
            ("--life", "once"),
            ("--ticket", "t-1"),
            ("--by", "surveyor"),
        ];
        let args = |drop: &str, extra: &[&'static str]| {
            let mut args = vec!["decision", "record"];
            for (flag, value) in &base {
                if *flag != drop {
                    args.extend([*flag, *value]);
                }
            }
            args.extend_from_slice(extra);
            args
        };
        for missing in ["--asked", "--covers", "--life"] {
            let line = ["yard"].into_iter().chain(args(missing, &[]));
            assert!(
                Cli::try_parse_from(line).is_err(),
                "taken without {missing}"
            );
        }
        let title = ["yard"]
            .into_iter()
            .chain(args("", &["--title", "Installs"]));
        assert!(
            Cli::try_parse_from(title).is_err(),
            "--title taken with --ticket"
        );
        let record = |drop: &str, extra: &[&str]| {
            let mut line = args(drop, &[]);
            line.extend_from_slice(extra);
            world.yard(&line)
        };
        for refused in [
            vec!["--keep-list", "sudo"],
            vec!["--for", "admin"],
            vec!["--ends-when", "the beta ends"],
        ] {
            assert!(record("", &refused).is_err(), "{refused:?} was taken");
        }
        assert!(record("--life", &["--life", "sometimes"]).is_err());
        assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

        let out = record("--life", &["--life", &until]).unwrap();
        assert!(
            out.text
                .starts_with("D-1-1 recorded as the owner's answer: until "),
            "{}",
            out.text
        );
        let out = record("", &["--for", "flywheel", "--for", "switchyard"]).unwrap();
        assert_eq!(
            out.text,
            "D-1-2 recorded as the owner's answer: once, for flywheel, switchyard, holds"
        );
        let used = world
            .yard(&[
                "decision", "use", "D-1-2", "--did", "merged", "--by", "flywheel",
            ])
            .unwrap();
        assert_eq!(used.text, "D-1-2 used by flywheel: holds");
        let ended = world
            .yard(&[
                "decision", "end", "D-1-2", "--why", "moot", "--by", "surveyor",
            ])
            .unwrap();
        assert_eq!(ended.text, "D-1-2 ended");
        let read = world
            .yard(&["read", "--for", "surveyor", "--decisions"])
            .unwrap();
        assert!(
            read.text
                .contains("\tin_session\tended\tMay I?\tthe ship\tonce"),
            "{}",
            read.text
        );
    }

    /// A console answer a later answer in session replaces is marked
    /// `replaced` in `read --decisions`, and the session answer `holds`.
    #[test]
    fn read_decisions_marks_a_console_answer_a_later_session_answer_replaces() {
        let world = World::new("console-replaced");
        crate::store::testing::ticket(&world.store, "One", &[]);
        let body = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
        let question = world
            .store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(TicketId(1)),
                reply_to: None,
                body: body.into(),
            })
            .unwrap();
        world
            .store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question.id),
                body: "A. Yes".into(),
            })
            .unwrap();
        let later = (world.store.now().0 + 30_000).to_string();
        world
            .yard(&[
                "decision",
                "record",
                "--asked",
                "May I?",
                "--covers",
                "the ship",
                "--life",
                "once",
                "--owner-said",
                "No, do not.",
                "--ticket",
                "t-1",
                "--by",
                "surveyor",
                "--said-at",
                &later,
            ])
            .unwrap();
        let read = world
            .yard(&["read", "--for", "surveyor", "--decisions"])
            .unwrap();
        let lines: Vec<&str> = read.text.lines().collect();
        assert_eq!(lines.len(), 2, "{}", read.text);
        assert!(lines[0].ends_with("\treplaced"), "{}", lines[0]);
        assert!(lines[1].contains("\tin_session\tholds\t"), "{}", lines[1]);
    }

    /// A role reads, by ticket and by topic, a reversal another role
    /// recorded: flywheel records the owner's later "No" first, surveyor
    /// then records the owner's earlier "Yes". The later-said answer holds
    /// though it was recorded first, each line carries the time the owner
    /// said it, and the lines are newest recorded first.
    #[test]
    fn read_decisions_marks_the_later_said_answer_another_role_recorded() {
        let world = World::new("decisions-reversal");
        crate::store::testing::ticket(&world.store, "One", &[]);
        let body = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
        let question = world
            .store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(TicketId(1)),
                reply_to: None,
                body: body.into(),
            })
            .unwrap();
        let topic = question.id.to_string();
        // The clock stands at 1s; "later" is inside the 60s allowed ahead.
        let (earlier, later) = (1, 60_000);
        let record = |text: &str, by: &str, said_at: i64| {
            world
                .yard(&[
                    "decision",
                    "record",
                    "--asked",
                    "May I?",
                    "--covers",
                    "the ship",
                    "--life",
                    "once",
                    "--owner-said",
                    text,
                    "--topic",
                    &topic,
                    "--by",
                    by,
                    "--said-at",
                    &said_at.to_string(),
                ])
                .unwrap();
        };
        record("No, stop.", "flywheel", later);
        record("Yes, go on.", "surveyor", earlier);
        let expected = |text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 2, "{text}");
            assert!(lines[0].contains("recorded by surveyor"), "{text}");
            assert!(
                lines[0].contains(&crate::store::format_at(Timestamp(earlier))),
                "{text}"
            );
            assert!(lines[0].contains("(replaced): Yes, go on."), "{text}");
            assert!(lines[1].contains("recorded by flywheel"), "{text}");
            assert!(
                lines[1].contains(&crate::store::format_at(Timestamp(later))),
                "{text}"
            );
            assert!(lines[1].contains("(holds): No, stop."), "{text}");
        };
        let by_ticket = world
            .yard(&["read", "--decisions", "--ticket", "t-1"])
            .unwrap();
        expected(&by_ticket.text);
        let by_topic = world
            .yard(&["read", "--decisions", "--topic", &topic])
            .unwrap();
        expected(&by_topic.text);
        // `--topic` without `--decisions` still prints the thread.
        let thread = world.yard(&["read", "--topic", &topic]).unwrap();
        assert!(thread.text.contains("May I?"), "{}", thread.text);
        // A console answer given now, after "Yes" was said but before "No",
        // is replaced too: by when the owner said it, not when recorded.
        world
            .store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question.id),
                body: "A. Yes".into(),
            })
            .unwrap();
        let by_topic = world
            .yard(&["read", "--decisions", "--topic", &topic])
            .unwrap();
        let lines: Vec<&str> = by_topic.text.lines().collect();
        assert_eq!(lines.len(), 3, "{}", by_topic.text);
        assert!(lines[1].contains("(holds): No, stop."), "{}", by_topic.text);
        assert!(
            lines[2].contains("on the console") && lines[2].contains("(replaced; unsigned, -)"),
            "{}",
            by_topic.text
        );
    }
}

/// Every `yard post` command in a charter or brief under `briefs/` parses,
/// and passes the headline rules (console-api.md, Headlines, ticket 13).
#[cfg(test)]
mod brief_posts {
    use super::*;

    /// Split a command line into words as a shell would for plain quoting:
    /// single and double quotes group, a backslash escapes the next
    /// character outside single quotes.
    fn words(line: &str) -> Vec<String> {
        let (mut words, mut word, mut quote, mut started) =
            (Vec::new(), String::new(), None, false);
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, ' ' | '\t') => {
                    if started {
                        words.push(std::mem::take(&mut word));
                        started = false;
                    }
                }
                (None, '\'' | '"') => (quote, started) = (Some(c), true),
                (Some(q), c) if c == q => quote = None,
                (Some('\''), c) => word.push(c),
                (_, '\\') => word.extend(chars.next()),
                (_, c) => {
                    word.push(c);
                    started = true;
                }
            }
        }
        assert!(quote.is_none(), "unclosed quote in: {line}");
        if started {
            words.push(word);
        }
        words
    }

    /// The `yard post` commands in `text`: from `yard post ` to the end of
    /// each line that holds it, whatever precedes it (a list marker, `$ `,
    /// a backtick, `then`), less a closing backtick.
    fn post_lines(text: &str) -> Vec<&str> {
        text.lines()
            .filter_map(|line| line.find("yard post ").map(|at| &line[at..]))
            .map(|command| command.trim().trim_end_matches('`'))
            .collect()
    }

    #[test]
    fn the_post_help_says_the_body_is_markdown_and_to_fence_a_diagram() {
        let mut root = Cli::command();
        let help = root
            .find_subcommand_mut("post")
            .unwrap()
            .render_long_help()
            .to_string();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        // Each option carries its own sentence: the one before the next
        // option's name starts, so a sentence on the wrong option fails.
        let under = |option: &str, next: &str| {
            let start = help
                .find(option)
                .unwrap_or_else(|| panic!("{option}: {help}"));
            let tail = &help[start + option.len()..];
            let end = tail.find(next).unwrap_or(tail.len());
            tail[..end].to_string()
        };
        let text = under("--text <TEXT>", "--text-file <TEXT_FILE>");
        assert!(
            text.contains(
                "The body, in Markdown: a diagram, a table aligned by spaces or a command \
                 goes inside a ``` fence"
            ),
            "{text}"
        );
        let file = under("--text-file <TEXT_FILE>", "--reach");
        assert!(
            file.contains(
                "The body is Markdown: a diagram, a table aligned by spaces or a command \
                 goes inside a ``` fence"
            ),
            "{file}"
        );
    }

    #[test]
    fn plain_text_layout_is_warned_outside_a_fence_a_list_and_a_table() {
        let warned = |body: &str| plain_text_layout(body);
        // An indented aligned line, named by its number and first 40 characters.
        let note = warned("Here is the plan:\n  build   ->   merge\n").unwrap();
        assert!(note.starts_with("line 2 "), "{note}");
        assert!(note.contains("\"  build   ->   merge\""), "{note}");
        assert!(note.contains("put it inside a ``` fence"), "{note}");
        // A run of three spaces inside a line.
        let note = warned("one\nname   state   age\n").unwrap();
        assert!(note.starts_with("line 2 "), "{note}");
        // Only the first 40 characters are named.
        let long = format!("  {}", "─".repeat(65));
        let note = warned(&long).unwrap();
        assert!(
            note.contains(&format!("\"  {}\"", "─".repeat(38))),
            "{note}"
        );
        // A lone CR ends a line in Markdown.
        assert!(warned("intro\r  continuation").is_some());
        // A tab-only line is blank: it does not end a list.
        assert_eq!(warned("- item\n\t\n  continuation\n"), None);
        // A four-space block with no list above it.
        assert!(warned("Run this:\n\n    cargo test\n").is_some());
        // The same lines inside a fence, of backticks or tildes, are not judged.
        assert_eq!(
            warned("Here:\n```\n  build   ->   merge\nname   state\n```\n"),
            None
        );
        assert_eq!(warned("Here:\n~~~\n  build   ->   merge\n~~~\n"), None);
        // An unclosed fence runs to the end.
        assert_eq!(warned("```\n  a   b\n"), None);
        // A backtick fence is not closed by tildes.
        assert!(warned("```\n~~~\n```\n  a   b\n").is_some());
        // A nested list, and a continuation paragraph after a blank line.
        assert_eq!(
            warned(
                "- one\n  - nested\n    more of nested\n\n  a paragraph of one\n1) two\n   3. three\nEnd.\n"
            ),
            None
        );
        // An unindented fence ends the list: the line after it is not a continuation.
        assert!(warned("- item\n```\ncode\n```\n  continuation\n").is_some());
        // An indented fence stays in the list.
        assert_eq!(
            warned("- item\n  ```\n  code\n  ```\n  continuation\n"),
            None
        );
        // The excerpt keeps trailing spaces within the first 40 characters.
        assert!(
            warned("x\n  diagram  \n")
                .unwrap()
                .contains("\"  diagram  \"")
        );
        // A non-indented line ends the list.
        assert!(warned("- one\nEnd.\n  indented\n").is_some());
        // The run rule applies inside a list.
        assert!(warned("- name   state\n").is_some());
        // A table row with padded cells.
        assert_eq!(
            warned("| name   | state   |\n|--------|---------|\n| a      | b       |\n"),
            None
        );
        // Leading and trailing spaces are not a run; a tab is not a space.
        assert_eq!(warned("Done.   \n\ta\tb\t\tc\n"), None);
        // A plain body.
        assert_eq!(
            warned("The merge is safe.\n\nThe check failed on a flake."),
            None
        );
    }

    /// Why `line` is refused: by the parser, or by the headline rules. A
    /// body given by file is taken to be longer than one line.
    fn check(line: &str) -> Result<(), String> {
        let words = words(line);
        let args = ["yard", "--config", "unused.toml"]
            .into_iter()
            .map(String::from)
            .chain(words.into_iter().skip(1));
        let cli = Cli::try_parse_from(args).map_err(|error| error.to_string())?;
        let Command::Post(PostArgs {
            from,
            kind,
            text,
            headline,
            ..
        }) = cli.command
        else {
            return Err("not a post".into());
        };
        let body = text.unwrap_or_else(|| "a body\nread from a file".into());
        crate::store::post_headline(&from, kind, &body, headline.as_deref()).map(|_| ())
    }

    #[test]
    fn every_post_command_in_the_briefs_passes_the_parser_and_the_headline_rules() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for line in post_lines(&text) {
                if let Err(why) = check(line) {
                    panic!("{}: {line}\n{why}", path.display());
                }
                checked += 1;
            }
        }
        // The activation preamble's examples are among them.
        assert!(checked >= 3);
        let activation = std::fs::read_to_string(dir.join("activation.md")).unwrap();
        let lines = post_lines(&activation);
        assert_eq!(lines.len(), 4, "{lines:#?}");
        // The headline example, a team decision, a ratification, and a
        // question to the owner.
        assert!(lines[0].contains("--kind reply --reply-to 41 --headline"));
        assert!(lines[1].contains("--to flywheel --kind decision --headline"));
        assert!(lines[2].contains("--kind reply --reply-to 88 --text \"RATIFIED P-88\""));
        assert!(lines[3].contains("--to owner --kind question"));
        // Every kind an example uses has a row in "What you post".
        for line in lines {
            let kind = words(line)
                .windows(2)
                .find(|pair| pair[0] == "--kind")
                .map(|pair| pair[1].clone())
                .unwrap();
            assert!(activation.contains(&format!("| `{kind}` |")), "{kind}");
        }
    }

    /// The rehearsal's two post commands (INSTALL.md, "Rehearsing the
    /// switch") pass the parser and the headline rules, with a body that
    /// runs past one line, and the first opens a topic the second replies
    /// to: a `report` opens none, and a reply to it is refused.
    #[test]
    fn the_install_documents_rehearsal_posts_pass_the_parser_and_open_a_topic() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md");
        let text = std::fs::read_to_string(path).unwrap();
        let lines: Vec<String> = post_lines(&text)
            .into_iter()
            .map(|line| {
                line.replace("<role>", "surveyor")
                    .replace("<owner>/<name>", "example/widgets")
                    .replace("<ticket>", "t-167")
                    .replace("<post id>", "7")
                    .replace("$scratch", "/tmp/scratch")
            })
            .collect();
        assert_eq!(lines.len(), 2, "{lines:#?}");
        for line in &lines {
            if let Err(why) = check(line) {
                panic!("{line}\n{why}");
            }
        }
        assert!(lines[0].contains("--kind note"), "{}", lines[0]);
        assert!(
            lines[1].contains("--kind reply --reply-to 7"),
            "{}",
            lines[1]
        );
    }

    #[test]
    fn the_activation_preamble_says_how_to_ratify_cite_a_commit_and_ask_the_owner() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/activation.md");
        let activation = std::fs::read_to_string(path).unwrap();
        let reply_row = activation
            .lines()
            .find(|line| line.starts_with("| `reply` |"))
            .unwrap();
        assert!(reply_row.contains("`--quiet`") && reply_row.contains("\"no objection\""));
        assert!(reply_row.contains("Never on a ratification"), "{reply_row}");
        assert!(activation.contains("You keep no state of your own."));
        for said in [
            "the authority file above",
            "`RATIFIED <decision id>`",
            "`OBJECTION <decision id>`",
            "a role never ratifies its own decision, and a lane never ratifies",
            "`Read at <sha>.`, the first 12 hex characters",
            "`path@<sha>`",
            "`Read at: none.`",
            "## Questions to the owner",
            "One question per post",
        ] {
            assert!(activation.contains(said), "{said}");
        }
        let json = activation.split("```json\n").nth(1).unwrap();
        let json = &json[..json.find("```").unwrap()];
        let question = crate::store::QuestionBody::parse(json).unwrap();
        assert!(question.options.len() >= 2 && !question.recommendation.is_empty());
        // Each option is argued in its body's prose; the example asks for no for or against (ticket 58).
        question.check_options().unwrap();
        assert!(
            question
                .options
                .iter()
                .all(|o| !o.body.is_empty() && o.for_.is_none() && o.against.is_none())
        );
        assert!(!activation.contains("`for` and `against`"));
    }

    #[test]
    fn the_activation_preamble_says_when_to_post_quiet_and_what_a_reply_must_ask() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/activation.md");
        let activation = std::fs::read_to_string(path).unwrap();
        let replies = activation.split("## Replies\n\n").nth(1).unwrap();
        let lines: Vec<&str> = replies
            .lines()
            .take_while(|line| !line.is_empty())
            .collect();
        assert_eq!(lines.len(), 3, "{lines:#?}");
        assert!(lines[0].starts_with("Do not acknowledge.") && lines[0].contains("`--quiet`"));
        assert!(
            lines[1].contains("starts the role it goes to") && lines[1].contains("one question")
        );
        assert!(lines[2].starts_with("A reply that gives what someone asked for is never quiet"));
    }

    #[test]
    fn a_post_command_after_a_list_marker_or_shell_prefix_is_found_and_checked() {
        let bare = "yard post --from surveyor --kind note --text-file reply.md";
        for line in [
            format!("- {bare}"),
            format!("* `{bare}`"),
            format!("1. {bare}"),
            format!("$ {bare}"),
            format!("  > {bare}"),
            format!("then {bare}"),
        ] {
            let found = post_lines(&line);
            assert_eq!(found, [bare], "{line}");
            assert!(check(found[0]).unwrap_err().contains("--headline"));
        }
        assert!(post_lines("Pass `--headline` to `yard post`.").is_empty());
    }

    #[test]
    fn the_check_refuses_a_post_with_no_headline_or_a_bad_one() {
        let no_headline = "yard post --from surveyor --to owner --kind note --text-file n.md";
        assert!(check(no_headline).unwrap_err().contains("--headline"));
        let two_lines = format!("{no_headline} --headline 'one\ntwo'");
        assert!(check(&two_lines).unwrap_err().contains("newline"));
        let short = r#"yard post --from surveyor --to owner --kind note --text "Merged it""#;
        assert_eq!(check(short), Ok(()));
        assert!(check("yard post --from surveyor --kind nonsense --text x").is_err());
        assert_eq!(words(r#"a "b c" 'd\e' f\ g"#), ["a", "b c", "d\\e", "f g"]);
    }
}
