//! The flags of `Command`'s and `TicketCommand`'s variants, each in a struct
//! of its own. Clap's derived builder for an enum holds every inline flag of
//! every variant in one stack frame, which in a debug build grew past the
//! parse's 1.5 MiB budget (t-771); a struct's builder is a frame of its own,
//! taken only while that one subcommand is built (see
//! `a_ticket_command_parses_in_a_bounded_stack`). Each struct serializes as
//! the struct variant it replaced did.

use super::*;

/// The flags of `yard claim`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ClaimArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Who is taking the ticket. Admin only: a worker gives none, and its
    /// claim is held as `run@<host>` for its own host.
    #[arg(long)]
    pub(crate) holder: Option<String>,
    /// How long the claim lasts unless renewed, in seconds.
    #[arg(long)]
    pub(crate) lease_secs: u64,
}

/// The flags of `yard run`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct RunArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The configured host this pass runs on. Defaults to the config's
    /// only host when it names one.
    #[arg(long, env = "YARD_HOST")]
    pub(crate) host: Option<String>,
    /// The name the claim is held under. Defaults to `run@<host>`.
    #[arg(long)]
    pub(crate) holder: Option<String>,
}

/// The flags of `yard events`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct EventsArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
}

/// The flags of `yard ack`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct AckArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role acknowledging. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard approve`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ApproveArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The head approved: the ticket's current pushed head, in full.
    #[arg(long)]
    pub(crate) head: String,
    /// The role approving. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard note`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct NoteArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The guidance.
    #[arg(long, value_parser = parse_text)]
    pub(crate) text: String,
    /// An earlier note this one withdraws, `P-<n>`: later briefs leave it out.
    #[arg(long, value_parser = lessons::parse_post)]
    pub(crate) replaces: Option<i64>,
    /// The role leaving it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard adopt`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct AdoptArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role adopting the head. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// Why the head was pushed by hand.
    #[arg(long)]
    pub(crate) note: String,
    /// Permit a head that does not descend from the last pushed commit:
    /// a branch whose history was rewritten (rebased, squashed) after
    /// review. The head is taken as new and unreviewed, and both reviews
    /// run on it again. A head that descends adopts as without it.
    #[arg(long)]
    pub(crate) rewritten: bool,
}

/// The flags of `yard resolve`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ResolveArgs {
    /// The thread's root, or any post in it, `P-<n>` or `<n>`.
    #[arg(value_parser = lessons::parse_post)]
    pub(crate) id: i64,
    /// Who resolves it: the role an alert was sent to, or a stand-up's
    /// chair. Checked against the caller's token: it must be the caller's
    /// own name.
    #[arg(long)]
    pub(crate) by: String,
    /// The line saying what ended.
    #[arg(long)]
    pub(crate) text: Option<String>,
    /// The newest post in the thread you have read (`seen:` of `yard
    /// read --topic`): the resolve is refused, exit 3, while a newer post
    /// by someone else is there.
    #[arg(long, value_parser = lessons::parse_post)]
    pub(crate) seen: Option<i64>,
}

/// The flags of `yard wait`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct WaitArgs {
    /// The name waiting.
    #[arg(long = "for")]
    pub for_name: String,
    /// Only posts with an id above this, `P-<n>` or `<n>`; 0 is the start.
    #[arg(long, value_parser = lessons::parse_post_cursor)]
    pub after: i64,
    /// Seconds to wait. Default: none, so it blocks.
    #[arg(long)]
    pub timeout: Option<u64>,
}

/// The flags of `yard pause`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PauseArgs {
    /// Why, in one line of at most 200 bytes. yardd stores it with the
    /// pause, and a restart keeps both, until a resume; a resume from the
    /// console asks the owner to confirm while one is held.
    #[arg(long)]
    pub(crate) reason: Option<String>,
    /// Who paused. Under `enforce = "on"` it must be the caller's own
    /// name; until then what is given here is what
    /// `launching.paused_by` reports; with none, the caller (`admin`
    /// for the box's own user).
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// Pause only this configured repo (`<owner>/<name>`): its tickets
    /// start no job and its issues are not imported; other repos go on.
    /// Pausing a paused repo again replaces its reason and who paused.
    /// Default: the global pause.
    #[arg(long)]
    #[serde(default)]
    pub(crate) repo: Option<String>,
}

/// The flags of `yard resume`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ResumeArgs {
    /// Why, when the pause is another name's: required then, and sent
    /// to that name when it is a role.
    #[arg(long)]
    pub(crate) why: Option<String>,
    /// Lift only this repo's own pause; the global pause, if any, still
    /// holds. Default: lift only the global pause.
    #[arg(long)]
    #[serde(default)]
    pub(crate) repo: Option<String>,
}

/// The flags of `yard caps`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct CapsArgs {
    /// The configured host.
    #[arg(long)]
    pub(crate) host: String,
    /// Lanes at once. Default: the host's cap now.
    #[arg(long)]
    pub(crate) lanes: Option<u32>,
    /// Builds at once. Default: the host's cap now.
    #[arg(long)]
    pub(crate) builds: Option<u32>,
    /// Model jobs at once (a check is not one). Default: the cap set
    /// before, else `[hosts.<name>] jobs`, else the lane cap.
    #[arg(long)]
    pub(crate) jobs: Option<u32>,
    /// `<owner/repo>=<n>`: hold n of the host's lanes for that repo, in
    /// place of `[hosts.<name>] reserve`'s; 0 holds none. A held lane its
    /// repo has no ticket waiting for goes to another repo's ticket.
    #[arg(long)]
    #[serde(default)]
    pub(crate) reserve: Option<String>,
}

/// The flags of `yard status`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct StatusArgs {
    /// The role whose status this sets.
    #[arg(long, requires = "doing")]
    pub(crate) role: Option<String>,
    /// What the role is doing, in one line.
    #[arg(long, requires = "role")]
    pub(crate) doing: Option<String>,
    /// Something the role waits on; repeat for each.
    #[arg(long, requires = "role")]
    pub(crate) waiting: Vec<String>,
    /// `<owner/name>`: start the repo's status note now (roles.md section
    /// 3): one `status` activation of the repo's role, or first its
    /// preparation run, whose end starts the note. Prints the activation's
    /// id; it does not wait for the post. Refused, naming the reason, when
    /// the repo has no role, the role has activations off, or a note or
    /// preparation run of the repo is queued or running.
    #[arg(long, conflicts_with_all = ["role", "doing", "waiting"])]
    #[serde(default)]
    pub(crate) note: Option<String>,
    /// Who starts the note. Checked against the caller's token: it must be
    /// the caller's own name. Default: the caller.
    #[arg(long, requires = "note")]
    #[serde(default)]
    pub(crate) by: Option<String>,
    /// Print the last 24 hours of yardd's memory and CPU samples.
    #[arg(long, conflicts_with_all = ["role", "doing", "waiting", "note"])]
    #[serde(default)]
    pub(crate) history: bool,
}

/// The flags of `yard miss`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct MissArgs {
    /// `P-<n>` or `<n>`.
    #[arg(value_parser = lessons::parse_post)]
    pub(crate) post: i64,
    /// context or commitment.
    #[arg(long, value_parser = ["context", "commitment"])]
    pub(crate) kind: String,
    #[arg(long)]
    pub(crate) why: String,
    /// Who marks it. Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard query`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct QueryArgs {
    /// The SELECT.
    #[arg(required_unless_present = "schema", conflicts_with = "schema")]
    pub(crate) select: Option<String>,
    /// Print the tables a query may read and their columns.
    #[arg(long)]
    pub(crate) schema: bool,
    /// Print complete text cells and all returned rows.
    #[arg(long)]
    #[serde(default)]
    pub(crate) full: bool,
}

/// The flags of `yard export`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ExportArgs {
    #[command(subcommand)]
    pub(crate) command: Option<ExportCommand>,
    /// Print this thread as Markdown: its root, or any post in it. A
    /// read, open to whoever may `yard read --topic` it.
    #[arg(long, value_parser = lessons::parse_post)]
    #[serde(default)]
    pub(crate) topic: Option<i64>,
    /// With `--topic`: write the Markdown to this file, not stdout.
    /// Refused when the file exists, unless `--force`.
    #[arg(long, requires = "topic")]
    #[serde(default)]
    pub(crate) out: Option<PathBuf>,
    /// With `--out`: overwrite a file that exists.
    #[arg(long, requires = "out")]
    #[serde(default)]
    pub(crate) force: bool,
}

/// The flags of `yard gh`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct GhArgs {
    /// The repo, `owner/name`, as the config names it.
    #[arg(long)]
    pub(crate) repo: String,
    /// As for `gh-token`.
    #[arg(long)]
    #[serde(default)]
    pub(crate) workflows: bool,
    /// What `gh` is run with, after `--`. Never sent to yardd.
    #[arg(last = true)]
    #[serde(default)]
    pub(crate) args: Vec<String>,
}

/// The flags of `yard gh-token`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct GhTokenArgs {
    /// The repo, `owner/name`, as the config names it.
    #[arg(long)]
    pub(crate) repo: String,
    /// Add `workflows` to the conductor's set, to push a change under
    /// `.github/workflows/`: only a role holding the `workflows` grant
    /// gets it; anyone else is refused.
    #[arg(long)]
    #[serde(default)]
    pub(crate) workflows: bool,
    /// Limit the token to reading the repo's contents, whoever asks: a
    /// caller whose own set is wider (a lane host's worker) takes this
    /// for a fetch that needs no more.
    #[arg(long, conflicts_with = "workflows")]
    #[serde(default)]
    pub(crate) read_only: bool,
    /// The review worker's job the token is for, by its key: the review
    /// worker gets a token only for a job with a receipt that has not
    /// ended, and only for the receipt's repo (identities.md, the
    /// amendment of 2026-12-06). Read by no other caller's check.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) job: Option<String>,
}

/// The flags of `yard credential`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct CredentialArgs {
    /// What git asks: `get`, `store` or `erase`.
    pub(crate) action: String,
    /// Ask `yardd` on the config's socket, whatever `[client] url` or
    /// `YARD_URL` say: `yardd`'s own git, which holds no token for the
    /// network API.
    #[arg(long)]
    #[serde(default)]
    pub(crate) socket: bool,
}

/// The flags of `yard waits`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct WaitsArgs {
    /// Days of the window, from 1 to 90.
    #[arg(long, default_value_t = 7)]
    pub(crate) days: u32,
}

/// The flags of `yard ticket show`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketShowArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Show the state and recent activity without the ticket body.
    #[arg(long)]
    #[serde(default)]
    pub(crate) short: bool,
}

/// The flags of `yard ticket template`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketTemplateArgs {
    /// `<owner>/<name>`, a configured repo.
    #[arg(long)]
    pub(crate) repo: Option<String>,
}

/// The flags of `yard ticket list`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketListArgs {
    /// A label the ticket carries. Repeat for several: all must match.
    #[arg(long)]
    pub(crate) label: Vec<String>,
    #[arg(long)]
    pub(crate) milestone: Option<String>,
}

/// The flags of `yard ticket label`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketLabelArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    pub(crate) label: String,
    #[arg(long)]
    pub(crate) remove: bool,
}

/// The flags of `yard ticket milestone`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketMilestoneArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    #[arg(required_unless_present = "clear", conflicts_with = "clear")]
    pub(crate) milestone: Option<String>,
    #[arg(long)]
    pub(crate) clear: bool,
}

/// The flags of `yard ticket capture`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketCaptureArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The capture ticket's title.
    #[arg(long)]
    pub(crate) title: String,
    /// What the capture change does for the owner or the team, in one
    /// plain line of at most 140 bytes with no code names. Required.
    #[arg(long)]
    pub(crate) summary: String,
    /// The owner will notice the change. `yes` or `no`; the flag alone
    /// is `yes`. Default no.
    #[arg(long, num_args = 0..=1, default_value = "no", default_missing_value = "yes", value_parser = parse_yes_no)]
    #[serde(default)]
    pub(crate) visible: bool,
    /// A file holding the capture ticket's body, or `-` for stdin: what
    /// to capture and why. yardd adds the ticket's id, `Refs #<issue>`
    /// and what the diagnoses ruled out.
    #[arg(long, required = true)]
    pub(crate) body_file: Option<PathBuf>,
    /// The role ruling. Checked against the caller's token: it must be
    /// the caller's own name. Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket place`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketPlaceArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// A node of the ticket's pipeline (`yard pipeline show`).
    pub(crate) node: String,
    /// The decision on this ticket that says why, `D-<ticket>-<n>`.
    #[arg(long)]
    pub(crate) decision: String,
    /// The role placing it. Checked against the caller's token: it must
    /// be the caller's own name. Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket return`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketReturnArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Why it goes back. Written into the comment.
    #[arg(long, value_parser = parse_why)]
    pub(crate) why: String,
    /// The role sending it back. Checked against the caller's token: it
    /// must be the caller's own name. Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket close`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketCloseArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Why it closes: won't-do, duplicate, split, abandoned.
    #[arg(long, value_parser = parse_note)]
    pub(crate) note: String,
    /// Close it as covered by this other open ticket of the same repo. A flake
    /// ticket's test is then tracked on that ticket.
    #[arg(long, value_parser = parse_ticket)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) into: Option<TicketId>,
    /// Split a ticket parked `too_big` or `plan_review` by hand: a JSON list of 2 or 3 slices,
    /// each {"title", "body", "leaves"}. yardd files them in order, each
    /// blocked by the one before, makes whatever waited on this ticket wait on
    /// the last, and closes this one, all in one write. Only the park's
    /// taker, and only at that park (pipeline.md, "Splitting a big ticket").
    #[arg(long, conflicts_with = "into")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) split: Option<String>,
    /// The role deciding the close. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket tier`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketTierArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// small, normal or deep.
    #[arg(value_parser = parse_tier)]
    pub(crate) tier: Tier,
    /// The role setting the tier. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket reopen`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketReopenArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role reopening it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket priority`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketPriorityArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// urgent, normal or low.
    #[arg(value_parser = parse_priority)]
    pub(crate) level: Priority,
    /// Why, one line of at most 200 bytes. Required for urgent.
    #[arg(long)]
    pub(crate) why: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket fixes-main`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketFixesMainArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Clear the mark instead of setting it.
    #[arg(long)]
    pub(crate) clear: bool,
    /// Why, one line of at most 200 bytes. Required when setting.
    #[arg(long)]
    pub(crate) why: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// The flags of `yard ticket block`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketBlockArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The ticket that must close first.
    #[arg(long, value_parser = parse_ticket)]
    pub(crate) by: TicketId,
}

/// The flags of `yard ticket unblock`.
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct TicketUnblockArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    #[arg(long, value_parser = parse_ticket)]
    pub(crate) by: TicketId,
}
