//! The top-level command declarations parsed by the CLI.
//!
//! Edit it for: Adding or changing a top-level command.

use super::*;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// Ask the owner about an outside GitHub draft; never posts automatically.
    Outside {
        #[command(subcommand)]
        command: OutsideCommand,
    },
    /// Check or fill a page, or keep it under a name.
    Page {
        #[command(subcommand)]
        command: PageCommand,
    },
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
    Post(Box<PostArgs>),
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
    /// Search the owner's skills and load one.
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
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
    /// Check the kept ticket state against the events, or rebuild it.
    State {
        #[command(subcommand)]
        command: StateCommand,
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

    /// Run `gh` with a token as `gh-token` makes, and record each request
    /// it sends in the call log: `yard gh --repo <owner/name> -- pr list`.
    Gh(GhArgs),

    /// Look at a repo on GitHub. yardd only.
    Repo {
        #[command(subcommand)]
        command: RepoCommand,
    },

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
