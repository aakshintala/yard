//! What each identity may do: the table in section 1 of
//! `docs/design/identities.md`, as one function.

use super::actor::{Actor, role_of};
use crate::cli::{
    ActivationCommand, BuildCommand, Command, CommitmentCommand, FileCommand, JobCommand,
    JournalCommand, LessonCommand, MilestoneCommand, PostArgs, RoleCommand, TicketCommand,
    TokenCommand, UnparkArgs, WorkCommand, variant_args::*,
};
use crate::conductor::{Event, ParkReason};
use crate::config::Config;
use crate::store::{PostKind, Store, StoreError};
use crate::types::TicketId;

/// Why a request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub String);

/// What the table needs from the store, read only for the rows that ask.
pub trait Facts {
    /// The holder of the ticket's live claim.
    fn holder(&self, ticket: TicketId) -> Result<Option<String>, StoreError>;
    /// The reason of the park that is the ticket's last record.
    fn last_park(&self, ticket: TicketId) -> Result<Option<ParkReason>, StoreError>;
    /// Whether the ticket's record shows its PR merged.
    fn merged(&self, ticket: TicketId) -> Result<bool, StoreError>;
    /// The ticket's repo, `owner/name`.
    fn repo(&self, ticket: TicketId) -> Result<String, StoreError>;
    /// Whether the review worker may have a token for `repo` for the job
    /// under `job`: with review trust on, the job has a receipt, has not
    /// ended, and the receipt's repo is `repo` ([`Store::review_grant`]).
    /// `Err(why)` when not.
    fn review_grant(&self, repo: &str, job: Option<&str>)
    -> Result<Result<(), String>, StoreError>;
    /// The role that owns a commitment.
    fn commitment_role(&self, id: i64) -> Result<String, StoreError>;
    /// The role that owns a lesson, live or retired.
    fn lesson_role(&self, id: i64) -> Result<String, StoreError>;
}

impl Facts for Store {
    fn holder(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        self.live_holder(ticket)
    }

    fn last_park(&self, ticket: TicketId) -> Result<Option<ParkReason>, StoreError> {
        Ok(
            match crate::store::last_record(&self.events(ticket)?).map(Event::from_row) {
                Some(Ok(Event::Parked(report))) => Some(report.reason),
                _ => None,
            },
        )
    }

    fn merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let merged = |row| matches!(Event::from_row(row), Ok(Event::Merged { .. }));
        Ok(self.events(ticket)?.iter().any(merged))
    }

    fn repo(&self, ticket: TicketId) -> Result<String, StoreError> {
        Ok(self.ticket(ticket)?.repo)
    }

    fn review_grant(
        &self,
        repo: &str,
        job: Option<&str>,
    ) -> Result<Result<(), String>, StoreError> {
        Store::review_grant(self, repo, job)
    }

    fn commitment_role(&self, id: i64) -> Result<String, StoreError> {
        Ok(self.commitment(id)?.role)
    }

    fn lesson_role(&self, id: i64) -> Result<String, StoreError> {
        Ok(self.lesson(id)?.role)
    }
}

/// The park reasons a lane may lift on its own ticket. The rest are brakes
/// or role decisions.
const LANE_UNPARKS: [ParkReason; 6] = [
    ParkReason::JobFailed,
    ParkReason::MergeConflict,
    ParkReason::CiFailed,
    ParkReason::HeadMoved,
    ParkReason::PassFailed,
    ParkReason::MergeRefused,
];

/// A column of the table. The three role columns are one, `Role`: every
/// configured role holds every role command (identities.md ticket 17).
enum Who<'a> {
    Owner,
    Admin,
    /// A role, by its bare name.
    Role(&'a str),
    /// A lane, and the ticket its token was issued for.
    Lane(TicketId),
    /// A lane-host worker, and its host.
    Worker(&'a str),
    ReviewWorker,
    /// A reviewer job's token: `job end` on its own job and nothing else
    /// (`docs/design/pipeline.md`, section 2).
    Reviewer,
}

fn who(actor: &Actor) -> Option<Who<'_>> {
    let name = match actor {
        Actor::Owner => return Some(Who::Owner),
        Actor::Admin => return Some(Who::Admin),
        Actor::Uid(_) => return None,
        Actor::Identity(name) => name.as_str(),
    };
    if let Some(role) = role_of(name) {
        return Some(Who::Role(role));
    }
    match name {
        "worker:review" => Some(Who::ReviewWorker),
        _ => match (name.strip_prefix("lane:"), name.strip_prefix("worker:")) {
            (Some(ticket), _) => ticket.parse().ok().map(Who::Lane),
            (_, Some(host)) => Some(Who::Worker(host)),
            _ => name
                .strip_prefix("reviewer:")
                .and_then(|ticket| ticket.parse::<TicketId>().ok())
                .map(|_| Who::Reviewer),
        },
    }
}

/// Whether `actor` may run `command`, by the table. `facts` is read only
/// for the rows that depend on a claim or on the ticket's record; `config`
/// gives each role its grants.
pub fn authorize(
    actor: &Actor,
    command: &Command,
    facts: &dyn Facts,
    config: &Config,
) -> Result<(), Refusal> {
    use Who::{Admin, Lane, Owner, ReviewWorker, Worker};
    let name = actor.name();
    let refuse = |why: &str| Err(Refusal(format!("{name} may not {why}")));
    let Some(who) = who(actor) else {
        return refuse("ask yardd for anything: it has no valid token");
    };
    if let Who::Role(role) = who
        && config.grants(role).is_none()
    {
        return refuse("ask yardd for anything: no role of that name is configured");
    }
    if matches!(who, Who::Reviewer) && !ends_a_job(command) {
        return refuse(
            "run anything but `yard job end`: a reviewer job's token ends its own job only",
        );
    }
    let check = |fact: Result<bool, StoreError>, why: &str| match fact {
        Ok(true) => Ok(()),
        Ok(false) => refuse(why),
        Err(error) => Err(Refusal(format!("{name} could not be checked: {error}"))),
    };
    // A worker's `held`: the live claim is its own host's.
    let held = |host: &str, ticket: TicketId| {
        let own = super::holder(host);
        facts.holder(ticket).map(|holder| holder == Some(own))
    };
    let role = matches!(who, Who::Role(_));
    match command {
        Command::Ticket { command } => match command {
            TicketCommand::Show(_)
            | TicketCommand::Template(_)
            | TicketCommand::List(_)
            | TicketCommand::Ready => Ok(()),
            // The table gives a worker flake and host tickets. Those are
            // filed by the conductor's pass inside yardd
            // (`Store::file_once`), once per test, under the claim; this
            // command cannot say what a ticket is for, so a worker gets none.
            TicketCommand::New(new) => match who {
                Owner | ReviewWorker => refuse("create a ticket"),
                Lane(_) if new.priority.is_some() => refuse("set a ticket's priority"),
                Lane(_) if new.fixes_main => refuse("mark a ticket as fixing main"),
                Worker(_) => refuse(
                    "create a ticket: yardd files flake and host tickets itself, in the \
                     conductor's pass",
                ),
                _ => Ok(()),
            },
            // move.md section 6: a return gives a ticket back to its issue.
            TicketCommand::Return(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("return a ticket: only a role or admin may"),
            },
            TicketCommand::Close(TicketCloseArgs { ticket, .. }) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                Worker(host) => {
                    let after_merge =
                        held(host, *ticket).and_then(|held| Ok(held && facts.merged(*ticket)?));
                    check(
                        after_merge,
                        "close a ticket unless it holds its claim and the PR merged",
                    )
                }
                _ => refuse("close a ticket"),
            },
            TicketCommand::Tier(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("set a ticket's tier"),
            },
            // Any role edits any open ticket, whoever filed it: the event
            // keeps the text it replaced (descriptions.md D3, D-88-1).
            TicketCommand::Edit(crate::cli::EditArgs { .. }) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("edit a ticket: only a role or admin may"),
            },
            // Any role sets any level; a level the owner set is the owner's
            // (`Store::set_priority`).
            TicketCommand::Priority(_) => match who {
                Owner | Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("set a ticket's priority"),
            },
            // Any role or the owner sets or clears the mark (order.md,
            // section 4).
            TicketCommand::FixesMain(_) => match who {
                Owner | Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("mark a ticket as fixing main"),
            },
            // A role or admin marks a ticket for a host (identities.md
            // section 3).
            TicketCommand::Mark(crate::cli::MarkArgs { .. }) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("mark a ticket for a host"),
            },
            TicketCommand::Block(_) | TicketCommand::Unblock(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("block or unblock a ticket"),
            },
            // Labels and milestone are ticket attributes, set as a tier is.
            TicketCommand::Label(_) | TicketCommand::Milestone(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("set a ticket's labels or milestone"),
            },
            // move.md section 4a: a capture is a role's ruling on a
            // `cause_not_found` park; identities.md section 1 gives it to
            // every role.
            TicketCommand::Capture(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("file a capture ticket"),
            },
            // pipeline.md, "Contract changes": `ticket place` is a role's.
            TicketCommand::Place(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("place a ticket at a node: only a role may"),
            },
            // move.md section 3: a role can set a hold on any ticket that is
            // not running; switchyard is a role.
            TicketCommand::Hold(crate::cli::HoldArgs { .. }) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("set a ticket's holds"),
            },
        },
        // pipeline.md, "Contract changes": `pipeline check` reads every
        // open ticket's record against a file: a role's.
        Command::Pipeline {
            command: crate::cli::PipelineCommand::Check { .. },
        } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("check a pipeline against the open tickets: only a role may"),
        },
        // pipeline.md, "Contract changes": every identity may read it; so
        // too where waiting went (worker.md section 6b).
        Command::Events(_)
        | Command::Status(_)
        | Command::Pipeline { .. }
        | Command::Card(_)
        | Command::Waits(_)
        | Command::Flake { .. } => Ok(()),
        Command::Claim(ClaimArgs { holder, .. }) => match who {
            Admin => Ok(()),
            Worker(_) if holder.is_some() => refuse("name a holder: --holder is admin only"),
            // yardd fills the holder: see [`claim_holder`].
            Worker(_) => Ok(()),
            _ => refuse("claim a ticket"),
        },
        Command::Run(RunArgs { ticket, holder, .. }) => match who {
            Admin => Ok(()),
            _ if holder.is_some() => refuse("name a holder: --holder is admin only"),
            _ if role => Ok(()),
            Lane(own) if own == *ticket => Ok(()),
            Lane(_) => refuse("run a ticket other than its own"),
            Worker(host) => check(held(host, *ticket), "run a ticket its host does not hold"),
            _ => refuse("run a ticket"),
        },
        Command::Ack(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("acknowledge a round alert"),
        },
        // Which role may approve is the repo's `second_review.role`, which
        // the command checks against `--by`, itself the caller's own name.
        Command::Approve(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("approve a head for merge"),
        },
        // pipeline.md section 5: a role that distrusts a receipt.
        Command::Check { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("forget a ticket's check receipts: only a role or admin may"),
        },
        // An override acts under a team decision two roles made: only a
        // role records one, never a lane, a worker or the owner's console.
        Command::Unpark(UnparkArgs {
            overrides: true, ..
        }) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("override a refusal: only a role may"),
        },
        // A ruling is a role decision, which every later brief carries: only
        // what may `answer` may record one, so a lane's unpark takes none.
        // So is the CI job that proves a fix, or a waiver of that proof.
        Command::Unpark(UnparkArgs {
            ruling,
            ruling_file,
            ci_job,
            waive_proof,
            ..
        }) if ruling.is_some() || ruling_file.is_some() || ci_job.is_some() || *waive_proof => {
            match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("record a note with an unpark: only a role or admin may"),
            }
        }
        // models.md section 3: a role moves a ticket to another model; a
        // lane never picks its own.
        Command::Unpark(UnparkArgs { model: Some(_), .. }) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("move a ticket to another model: a lane or worker may not"),
        },
        // A recheck says the host, not the change, failed the check: a
        // role's claim, never a lane's about its own work.
        Command::Unpark(UnparkArgs { recheck: true, .. }) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("rerun a failed check with --recheck: only a role may"),
        },
        Command::Unpark(UnparkArgs { ticket, .. }) | Command::Adopt(AdoptArgs { ticket, .. }) => {
            match who {
                Owner | Admin => Ok(()),
                _ if role => Ok(()),
                Lane(own) if own == *ticket => check(
                    facts
                        .last_park(*ticket)
                        .map(|reason| reason.is_some_and(|reason| LANE_UNPARKS.contains(&reason))),
                    "unpark its ticket: the last record is not a park a lane may lift",
                ),
                Lane(_) => refuse("unpark a ticket other than its own"),
                _ => refuse("unpark a ticket"),
            }
        }
        // move.md section 3: the import files tickets as its role.
        Command::Import { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("import issues: only a role or admin may"),
        },
        // A thread as Markdown is a read: whoever may read the thread
        // (contracts.md, Board).
        Command::Export(ExportArgs { topic: Some(_), .. }) => match who {
            Owner | Admin | Lane(_) => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the board"),
        },
        // move.md section 8: the export writes issues as its role.
        Command::Export(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("export tickets: only a role or admin may"),
        },
        // Running the diagnosis again is a role's move on its park, once.
        Command::Diagnose { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("run a diagnosis again: only a role may"),
        },
        // Only the park's taker gets its commit: the handler holds the
        // caller to the park's record (parks.md section 3b).
        Command::Park {
            command: crate::cli::ParkCommand::Bundle { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("get a park's commit: only the park's taker may"),
        },
        Command::Park { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("move a park to another taker"),
        },
        // A note is a ticket decision every later brief carries.
        Command::Note(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("leave a note on a ticket: only a role or admin may"),
        },
        // An owner answer given in a role's session is recorded by that
        // role, with its own token (section 4a). Admin is the owner over
        // SSH, but an owner answer needs the owner's own words heard in a
        // session, so it records none.
        Command::Answer(crate::cli::AnswerArgs {
            owner_said: Some(_),
            ..
        })
        | Command::Decision { .. } => match who {
            _ if role => Ok(()),
            _ => refuse(
                "record an owner answer: only a role records what the owner said in its own \
                 session",
            ),
        },
        Command::Answer(crate::cli::AnswerArgs { .. }) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("answer a ticket's questions"),
        },
        // `docs/contracts.md`: any role or admin orders the milestones; a
        // lane never does. Anyone may read the order.
        Command::Milestone {
            command: MilestoneCommand::Rank { .. },
        } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("rank a milestone: only a role or admin orders milestones"),
        },
        Command::Milestone {
            command: MilestoneCommand::List { .. },
        } => Ok(()),
        Command::Settle(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("settle findings: only a role or admin rules"),
        },
        // Only a lane or a reviewer job ends a job, and yardd refuses it any
        // job but the one its token names (`docs/design/pipeline.md`,
        // section 2).
        Command::Job {
            command: JobCommand::End { .. },
        } => match who {
            Lane(_) | Who::Reviewer => Ok(()),
            _ => refuse("end a job: only the lane running it does"),
        },
        // A helper job is an activation's (harness.md, section 1): only a
        // role starts or reads one, and the store holds the start to the
        // activation behind the token and the read to the role's own.
        Command::Job {
            command: JobCommand::Run { .. },
        } => match who {
            _ if role => Ok(()),
            _ => refuse("start a helper job: only a role's activation does"),
        },
        Command::Job {
            command: JobCommand::Wait { .. },
        } => match who {
            _ if role => Ok(()),
            _ => refuse("wait for a helper job: only the role whose activation started it does"),
        },
        Command::Job { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("stop, move or show a ticket's jobs"),
        },
        // A lane takes and frees a build slot for its own ticket's job;
        // yardd checks the job is the lane's.
        Command::Build(BuildCommand::Slot { .. }) => match who {
            Lane(_) => Ok(()),
            _ => refuse("take a build slot: only a lane does, for its own job"),
        },
        Command::Build(BuildCommand::Cache { .. }) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("clear a repo's build cache"),
        },
        // Any role may deploy the tools it uses; no grant.
        Command::Tools { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("deploy tools"),
        },
        // Read-only: names the commit of main to deploy yardd from
        // (worker.md, section 9a).
        Command::Deploy { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("pick a deploy commit"),
        },
        // A host failed, not a change: switchyard takes the park, and any
        // role may give the host up once its lease has ended, or resume a
        // step stopped on it (models.md, amendment 2026-12-11).
        Command::Host { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("forget a host or resume a step on it"),
        },
        // Any role may hand yardd's alert to the owner (console-api.md
        // Amendment 15).
        Command::Alert { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("hand an alert on"),
        },
        // Turning review trust on is admin's alone (identities.md ticket 6).
        Command::Review { .. } => match who {
            Admin => Ok(()),
            _ => refuse("turn review trust on: only admin does"),
        },
        // The file is the owner's; admin puts it in force (settings.md).
        Command::Config { .. } => match who {
            Admin => Ok(()),
            _ => refuse("reload yardd's config: only admin does"),
        },
        // The CLI forms of the console's restart and stop-lane buttons.
        Command::Restart { .. } | Command::Lane { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("restart a role or the workers, or stop a lane"),
        },
        // A role's resume of a pause the owner set is refused by the
        // resume itself, which knows who paused.
        Command::Pause(_) | Command::Resume(_) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("pause or resume launching"),
        },
        Command::Caps(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("set a host's caps"),
        },
        // Every role and admin; no lane and no worker (settings.md). That a
        // value admin set is admin's is the store's rule.
        Command::Set(_) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("set an operating setting"),
        },
        Command::Settings => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the operating settings"),
        },
        Command::Work {
            command: WorkCommand::List,
        } => Ok(()),
        // A role's rights are kept settings: no role adds or removes one
        // (roles.md, Amendment 2026-12-09).
        Command::Role {
            command: RoleCommand::Add { .. } | RoleCommand::Remove { .. },
        } => match who {
            Admin => Ok(()),
            _ => refuse("add or remove a role: only admin does"),
        },
        // A role's mark (console-api.md, Role marks): anyone reads one or
        // the set; a role sets its own, admin any role's.
        Command::Role {
            command:
                RoleCommand::Mark {
                    role: named,
                    glyph,
                    colour,
                    ..
                },
        } => match (glyph.is_some() || colour.is_some(), who) {
            (false, _) | (true, Admin) => Ok(()),
            (true, Who::Role(own)) => check(
                Ok(named.as_deref().is_none_or(|named| named == own)),
                "set another role's mark",
            ),
            _ => refuse("set a role's mark: only the role itself or admin may"),
        },
        Command::Role {
            command: RoleCommand::Charter { .. },
        } => check(Ok(role), "apply a charter edit: only a role may"),
        // A picture (console-api.md, Amendment 2026-12-05 (6)): a role sets
        // only its own, by the name its token gives; the owner sets theirs on
        // the console. `--by` is held to the caller's name before this.
        Command::Role {
            command: RoleCommand::Picture { by, .. },
        } => match who {
            Who::Role(own) => check(
                Ok(by.as_deref().is_none_or(|by| by == own)),
                "set another name's picture",
            ),
            _ => refuse(
                "set a picture with `yard role picture`: a role sets its own, the owner theirs on the console",
            ),
        },
        // Not in the table (console-api.md, "Pieces of work and streams"):
        // a role or the owner opens a piece of work and places a thread; the
        // store holds a stream and most placements to the triage role and
        // the owner. A lane does neither.
        Command::Work { .. } | Command::Topic { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("open a piece of work or place a thread: only a role or the owner may"),
        },
        // A decision post reaches every later brief, a lane's Amendments
        // included, and may replace another: only what may `answer` may
        // post one, as for a note on an unpark.
        Command::Post(PostArgs {
            kind: PostKind::Decision,
            ..
        }) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("post a decision: only a role, the owner or admin may"),
        },
        // Files (console-api.md, Amendment 2026-12-06 (12)): whoever reads
        // the board reads a file of a post; a role uploads and removes as
        // itself, the store holding it to its own; purge is the owner's.
        // `--by` is held to the caller's name before this.
        Command::File { command } => match (command, who) {
            (FileCommand::Get { .. } | FileCommand::Read { .. }, Owner | Admin | Lane(_)) => Ok(()),
            (FileCommand::Purge { .. }, Owner | Admin) => Ok(()),
            (FileCommand::Purge { .. }, _) => {
                refuse("purge stored files: only the owner or admin may")
            }
            (_, Owner | Admin) => Ok(()),
            _ if role => Ok(()),
            (FileCommand::Get { .. } | FileCommand::Read { .. }, _) => refuse("read a file"),
            _ => refuse("upload or remove a file: only a role, the owner or admin may"),
        },
        // A lane reads and waits but posts nothing, and closes no thread:
        // it asks through its job's result, which parks (parks.md section 3).
        Command::Read(_) | Command::Wait(_) => match who {
            Owner | Admin | Lane(_) => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the board"),
        },
        Command::Post(_) | Command::Close(_) | Command::React(_) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            Lane(_) => {
                refuse("post to the board or close a thread: a lane asks through its job's result")
            }
            _ => refuse("use the board"),
        },
        // A role's commitments and lessons are its own memory (roles.md):
        // anyone lists them; a role writes only its own, admin any.
        Command::Commitment { command } => match (command, who) {
            (CommitmentCommand::List { .. }, _) | (_, Admin) => Ok(()),
            (CommitmentCommand::Add { role: owner, .. }, Who::Role(own)) => {
                check(Ok(owner == own), "add a commitment for another role")
            }
            (
                CommitmentCommand::Done { id, .. } | CommitmentCommand::Drop { id, .. },
                Who::Role(own),
            ) => check(
                facts.commitment_role(*id).map(|owner| owner == own),
                "finish or drop another role's commitment",
            ),
            _ => refuse("add, finish or drop a commitment"),
        },
        Command::Lesson { command } => match (command, who) {
            (LessonCommand::List { .. }, _) | (_, Admin) => Ok(()),
            (LessonCommand::Add { role: owner, .. }, Who::Role(own)) => {
                check(Ok(owner == own), "add a lesson for another role")
            }
            (
                LessonCommand::Rescope { id, .. } | LessonCommand::Retire { id, .. },
                Who::Role(own),
            ) => check(
                facts.lesson_role(*id).map(|owner| owner == own),
                "rescope or retire another role's lesson",
            ),
            _ => refuse("add, rescope or retire a lesson"),
        },
        Command::Miss(_) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("mark a miss"),
        },
        // move.md section 3: a role searches the archive as a tool; its
        // text holds outsiders' words, so no lane or stranger reads it.
        Command::Archive { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the archive: only a role, the owner or admin may"),
        },
        // The stand-up's ledger: a role, the owner or admin; the store
        // holds `measure` and `outcome` to the chair (roles.md section 4).
        Command::Ledger { command } => match (command, who) {
            (_, Owner | Admin) => Ok(()),
            _ if role => Ok(()),
            (crate::cli::LedgerCommand::List { .. }, _) => {
                refuse("read the ledger: only a role, the owner or admin may")
            }
            _ => refuse("set a ledger measure or outcome: only the stand-up's chair does"),
        },
        // A tool call put to the owner (harness.md, H12): only a role's
        // activation asks, which the store checks; no token answers here,
        // the owner answers on the console.
        Command::Activation {
            command: ActivationCommand::Permission { .. },
        } if role => Ok(()),
        Command::Activation {
            command: ActivationCommand::Permission { .. },
        } => refuse("ask the owner for a permission: only a role's activation does"),
        // A read of what a role's activation would be told.
        Command::Activation { .. } | Command::Improve { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("print, list, start or stop activations"),
        },
        // A role's journal is its own (roles.md, section 10): only a role
        // writes a line, from its activation, which the store checks; a
        // role reads its own lines, which the store holds it to by the
        // caller's name, and the owner and admin read any.
        Command::Journal { command } => match (command, who) {
            (JournalCommand::Add { .. }, _) if role => Ok(()),
            (JournalCommand::Add { .. }, _) => {
                refuse("write a journal line: only a role's activation does")
            }
            (_, Owner | Admin) => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the journal: only a role, the owner or admin may"),
        },
        // Looking things up (roles.md, section 10): a role's or the owner's
        // token, never a lane's. The store holds a role to its own journal.
        Command::Search(crate::cli::SearchArgs { .. }) | Command::Query(_) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("search or query the store: only a role, the owner or admin may"),
        },
        // The session log (harness.md section 3): the owner, admin and the
        // roles, and a lane, whose reads the store holds to the job its
        // token names: an author-side job its own ticket's runs, any other
        // job nothing.
        Command::Session {
            command:
                crate::cli::SessionCommand::List { .. }
                | crate::cli::SessionCommand::Show { .. }
                | crate::cli::SessionCommand::Search { .. },
        } => match who {
            Owner | Admin | Lane(_) => Ok(()),
            _ if role => Ok(()),
            _ => refuse(
                "read the session log: only the owner, a role or a job on a ticket's author \
                 side may",
            ),
        },
        // A reset is the session's role's or the owner's, which the store
        // checks by `--by` (roles.md, section 10).
        Command::Session {
            command: crate::cli::SessionCommand::Reset { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("reset a role's session: only a role, the owner or admin may"),
        },
        Command::Session { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("record a session's usage: only a role or admin does"),
        },
        Command::Token { command } => match (command, who) {
            // Rotate acts on the token the request carries, whoever holds it.
            (TokenCommand::Rotate, _) | (_, Admin) => Ok(()),
            _ => Err(Refusal("only admin manages tokens".to_string())),
        },
        // Which repos is decided here; that the repo is one the config
        // names, when the token is made.
        // `workflows` only to a role holding the grant (section 5).
        Command::GhToken(GhTokenArgs {
            workflows: true, ..
        }) => match who {
            Who::Role(role) if holds_workflows(config, role) => Ok(()),
            _ => refuse("get a GitHub token with `workflows`: it needs the `workflows` grant"),
        },
        Command::GhToken(GhTokenArgs { repo, job, .. }) => match who {
            Admin | Worker(_) => Ok(()),
            Lane(own) => check(
                facts.repo(own).map(|own| own == *repo),
                "get a GitHub token for a repo other than its ticket's",
            ),
            // Only from the job's receipt, never from what yardd wrote at
            // its send (identities.md, the amendment of 2026-12-06).
            ReviewWorker => match facts.review_grant(repo, job.as_deref()) {
                Ok(Ok(())) => Ok(()),
                Ok(Err(why)) => refuse(&format!(
                    "get a GitHub token for {repo}: {why}; the review worker gets one only \
                     for a job of that repo with a receipt that has not ended"
                )),
                Err(error) => Err(Refusal(format!("{name} could not be checked: {error}"))),
            },
            _ => refuse("get a GitHub token"),
        },
        Command::Credential(_) => Err(Refusal(
            "credential is git's helper and runs in the client; ask for gh-token".to_string(),
        )),
        // Enrolling and revoking the owner's passkeys (section 4).
        Command::Owner { .. } => match who {
            Admin => Ok(()),
            _ => Err(Refusal(
                "only admin manages the owner's passkeys".to_string(),
            )),
        },
        // A new key pair for notifications (console-api.md, Amendment
        // 2026-12-05 (9)).
        Command::Push { .. } => match who {
            Admin => Ok(()),
            _ => Err(Refusal("only admin rotates the push key".to_string())),
        },
    }
}

/// The permissions of the GitHub token `yard gh-token` makes for `actor`
/// (section 5): a lane's reads its repo's contents; admin and a lane-host
/// worker get the conductor's set. Asked for `workflows`, a role holding the
/// grant gets the conductor's set plus `workflows` write, and anyone else
/// none. Never `administration` or `statuses` write. `None` for an actor that
/// gets none. Asked `read_only`, any actor that gets a token gets a lane's
/// set, `contents` read, and `workflows` is refused.
pub fn gh_token_permissions(
    actor: &Actor,
    workflows: bool,
    read_only: bool,
    config: &Config,
) -> Option<serde_json::Value> {
    if read_only {
        let set = gh_token_permissions(actor, workflows, false, config)?;
        return (set.get("workflows").is_none()).then(|| serde_json::json!({ "contents": "read" }));
    }
    let conductor = serde_json::json!({
        "contents": "write",
        "pull_requests": "write",
        "issues": "write",
        "actions": "write",
        "checks": "read",
        "statuses": "read",
    });
    match (who(actor)?, workflows) {
        (Who::Role(role), true) if holds_workflows(config, role) => {
            let mut set = conductor;
            set["workflows"] = serde_json::json!("write");
            Some(set)
        }
        (_, true) => None,
        (Who::Lane(_) | Who::ReviewWorker, false) => {
            Some(serde_json::json!({ "contents": "read" }))
        }
        (Who::Admin | Who::Worker(_), false) => Some(conductor),
        _ => None,
    }
}

/// Whether role `role` holds the `workflows` grant.
fn holds_workflows(config: &Config, role: &str) -> bool {
    config
        .grants(role)
        .is_some_and(|grants| grants.contains(&crate::config::Grant::Workflows))
}

/// The holder of a claim `actor` takes with no `--holder`: a lane-host
/// worker's is always `run@<host>` for its own host. Anyone else names one.
pub fn claim_holder(actor: &Actor) -> Option<String> {
    match who(actor)? {
        Who::Worker(host) => Some(super::holder(host)),
        _ => None,
    }
}

/// Whether `command` is `yard job end`: the one command a reviewer job's
/// token permits, under every `enforce` value.
pub fn ends_a_job(command: &Command) -> bool {
    matches!(
        command,
        Command::Job {
            command: JobCommand::End { .. }
        }
    )
}

/// Whether `command` sets a ticket's priority: `ticket priority`, or
/// `ticket new --priority`. A lane is refused it under every `enforce`
/// value (`docs/design/order.md`, section 2).
pub fn sets_priority(command: &Command) -> bool {
    match command {
        Command::Ticket {
            command: TicketCommand::Priority(_),
        } => true,
        Command::Ticket {
            command: TicketCommand::New(new),
        } => new.priority.is_some(),
        _ => false,
    }
}

/// Whether `command` sets or clears a ticket's `fixes_main` mark: `ticket
/// fixes-main`, or `ticket new --fixes-main`. A lane is refused it under
/// every `enforce` value (`docs/design/order.md`, section 4).
pub fn marks_fixes_main(command: &Command) -> bool {
    match command {
        Command::Ticket {
            command: TicketCommand::FixesMain(_),
        } => true,
        Command::Ticket {
            command: TicketCommand::New(new),
        } => new.fixes_main,
        _ => false,
    }
}

/// Whether the design added `command`: its row holds under every `enforce`
/// value. Every other command had a `warn` period.
pub fn always_applied(command: &Command) -> bool {
    // A note to the lane reaches a running job as a message from yard
    // (`docs/design/harness.md` section 2): never a lane's, whatever
    // `enforce`.
    if let Command::Post(PostArgs { to: Some(to), .. }) = command
        && to == crate::store::LANE
    {
        return true;
    }
    matches!(
        command,
        Command::Token { .. }
            | Command::Owner { .. }
            | Command::Push { .. }
            | Command::Job { .. }
            | Command::Tools { .. }
            | Command::Deploy { .. }
            | Command::Host { .. }
            | Command::Alert { .. }
            | Command::Review { .. }
            | Command::Config { .. }
            | Command::Check { .. }
            | Command::Restart { .. }
            | Command::Lane { .. }
            | Command::Caps(_)
            | Command::Set(_)
            | Command::Settings
            | Command::Decision { .. }
            | Command::Milestone {
                command: MilestoneCommand::Rank { .. }
            }
            | Command::Answer(crate::cli::AnswerArgs {
                owner_said: Some(_),
                ..
            })
            | Command::GhToken(_)
            | Command::Credential(_)
            | Command::Ticket {
                command: TicketCommand::Edit(crate::cli::EditArgs { .. }) | TicketCommand::Mark(crate::cli::MarkArgs { .. })
            }
            | Command::Topic { .. }
            // move.md section 3: the import files tickets and holds as its
            // role; a lane or a stranger never runs it, whatever `enforce`.
            | Command::Import { .. }
            // move.md section 8: the export and a return write issues as
            // a role, the same way. `--topic` is a read, held as `read` is.
            | Command::Export(ExportArgs { command: Some(_), .. })
            | Command::Ticket {
                command: TicketCommand::Return(_)
            }
            // The archive holds outsiders' words (move.md section 3) and is
            // new: no warn period lets a lane or a stranger read it.
            | Command::Archive { .. }
            | Command::Work {
                command: WorkCommand::Open { .. }
                    | WorkCommand::Hide { .. }
                    | WorkCommand::Show { .. }
            }
            // New with marks: its row holds under every `enforce` value.
            | Command::Role { .. }
            | Command::File { .. }
            // New with the journal (roles.md, section 10): a lane or a
            // stranger never reads a role's lines, whatever `enforce`.
            | Command::Journal { .. }
            // New with the stand-up (roles.md, section 4).
            | Command::Ledger { .. }
            // New with search and query (roles.md, section 10): the same.
            | Command::Search(crate::cli::SearchArgs { .. })
            | Command::Query(_)
            // New with sessions (roles.md, section 10, R15) and the session
            // log (harness.md section 3).
            | Command::Session {
                command: crate::cli::SessionCommand::List { .. }
                    | crate::cli::SessionCommand::Show { .. }
                    | crate::cli::SessionCommand::Search { .. }
                    | crate::cli::SessionCommand::Reset { .. }
            }
            | Command::Activation {
                command: ActivationCommand::Start { .. }
                    | ActivationCommand::Stop { .. }
                    | ActivationCommand::CompactNote
                    | ActivationCommand::Restore
                    | ActivationCommand::Restored { .. }
                    // New with permission prompts (harness.md, H12).
                    | ActivationCommand::Permission { .. }
            }
    )
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::cli::Cli;

    /// The store's answers, fixed: the claim's holder, the last park and
    /// whether the PR merged, the same for every ticket.
    #[derive(Default)]
    struct Fixed {
        holder: Option<&'static str>,
        park: Option<ParkReason>,
        merged: bool,
        broken: bool,
        /// Whether yardd sent the review worker a job on `o/r`.
        review: bool,
    }

    impl Fixed {
        fn get<T>(&self, value: T) -> Result<T, StoreError> {
            match self.broken {
                true => Err(StoreError::NoTicket(TicketId(1))),
                false => Ok(value),
            }
        }
    }

    impl Facts for Fixed {
        fn holder(&self, _: TicketId) -> Result<Option<String>, StoreError> {
            self.get(self.holder.map(str::to_string))
        }
        fn last_park(&self, _: TicketId) -> Result<Option<ParkReason>, StoreError> {
            self.get(self.park)
        }
        fn merged(&self, _: TicketId) -> Result<bool, StoreError> {
            self.get(self.merged)
        }
        fn repo(&self, _: TicketId) -> Result<String, StoreError> {
            self.get("o/r".to_string())
        }
        fn review_grant(
            &self,
            repo: &str,
            job: Option<&str>,
        ) -> Result<Result<(), String>, StoreError> {
            let granted = self.review && repo == "o/r" && job == Some("t-1-review-1-1");
            self.get(
                granted
                    .then_some(())
                    .ok_or_else(|| "no receipt".to_string()),
            )
        }

        // Every commitment and lesson is surveyor's.
        fn commitment_role(&self, _: i64) -> Result<String, StoreError> {
            self.get("surveyor".to_string())
        }
        fn lesson_role(&self, _: i64) -> Result<String, StoreError> {
            self.get("surveyor".to_string())
        }
    }

    /// The example config: no `[roles]` table, so the three built-ins.
    fn config() -> Config {
        let text = crate::config::testing::text("yard.db");
        Config::parse(&text, std::path::Path::new("")).unwrap()
    }

    fn command(args: &[&str]) -> Command {
        let args = ["yard", "--config", "c"].iter().chain(args);
        Cli::try_parse_from(args).unwrap().command
    }

    /// The table's columns, in its order, and one actor no column covers.
    fn actors() -> Vec<Actor> {
        let identity = |name: &str| Actor::Identity(name.to_string());
        vec![
            Actor::Owner,
            Actor::Admin,
            identity("role:surveyor"),
            identity("role:flywheel"),
            identity("role:switchyard"),
            identity("lane:t-1"),
            identity("worker:mac"),
            identity("worker:review"),
            Actor::Uid(501),
        ]
    }

    /// Assert one row: `allowed` holds a `y` for each column that may run
    /// `args`, in the order of [`actors`].
    fn row(args: &[&str], facts: &Fixed, allowed: &str) {
        let command = command(args);
        let seen: String = actors()
            .iter()
            .map(|actor| match authorize(actor, &command, facts, &config()) {
                Ok(()) => 'y',
                Err(_) => '-',
            })
            .collect();
        assert_eq!(
            seen, allowed,
            "{args:?}: owner admin surveyor flywheel switchyard lane worker review uid"
        );
    }

    /// Facts under which a lane's and a worker's conditions hold for t-1.
    fn holding() -> Fixed {
        Fixed {
            holder: Some("run@mac"),
            park: Some(ParkReason::CiFailed),
            merged: true,
            broken: false,
            review: false,
        }
    }

    /// Only a role records an owner answer given in its session: the
    /// console owner, admin, a lane, a worker and the review worker are
    /// refused, under every `enforce` value.
    #[test]
    fn only_a_role_records_an_owner_answer_given_in_session() {
        let facts = holding();
        let answer = ["answer", "t-1", "--owner-said", "Yes, ship it."];
        let record = [
            "decision",
            "record",
            "--asked",
            "May I?",
            "--covers",
            "the ship",
            "--life",
            "once",
            "--owner-said",
            "No.",
            "--ticket",
            "t-1",
        ];
        //                         oasfslwru
        row(&answer, &facts, "--yyy----");
        row(&record, &facts, "--yyy----");
        assert!(always_applied(&command(&answer)));
        assert!(always_applied(&command(&record)));
        assert!(!always_applied(&command(&["answer", "t-1", "--text", "x"])));
        assert!(always_applied(&command(&[
            "ticket", "edit", "t-1", "--at", "1", "--title", "x"
        ])));
    }

    /// A lane or worker may not queue or stop a role's activation, and the
    /// row holds under every `enforce` value: it has no warn period.
    #[test]
    fn activation_start_and_stop_are_refused_to_a_lane_and_hold_under_every_enforce() {
        let facts = holding();
        let start = [
            "activation",
            "start",
            "--role",
            "flywheel",
            "--subject",
            "post:1",
        ];
        let stop = ["activation", "stop", "A-1"];
        row(&start, &facts, "yyyyy----");
        row(&stop, &facts, "yyyyy----");
        assert!(always_applied(&command(&start)));
        assert!(always_applied(&command(&stop)));
        assert!(!always_applied(&command(&["activation", "list"])));
    }

    /// A helper job is a role's (harness.md section 1, H9): a lane, a
    /// worker, the owner and admin may neither start one nor wait for one,
    /// under every `enforce` value. The store holds a start to the
    /// activation behind the token.
    #[test]
    fn helper_jobs_are_a_roles_and_refused_to_a_lane_under_every_enforce() {
        let facts = holding();
        let run = ["job", "run", "--model", "model-a", "--prompt-file", "p.md"];
        let wait = ["job", "wait", "7"];
        //                      oasfslwru
        row(&run, &facts, "--yyy----");
        row(&wait, &facts, "--yyy----");
        assert!(always_applied(&command(&run)));
        assert!(always_applied(&command(&wait)));
    }

    /// harness.md section 2 (H6): a note to the lane is a role's or the
    /// owner's, never a lane's, under every `enforce` value; any other post
    /// keeps its warn period.
    #[test]
    fn a_note_to_the_lane_is_refused_to_a_lane_under_every_enforce() {
        let facts = holding();
        let note = [
            "post",
            "--from",
            "surveyor",
            "--to",
            "lane",
            "--kind",
            "note",
            "--ticket",
            "t-1",
            "--text",
            "merge main",
        ];
        //                       oasfslwru
        row(&note, &facts, "yyyyy----");
        assert!(always_applied(&command(&note)));
        let other = [
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "x",
        ];
        assert!(!always_applied(&command(&other)));
    }

    /// The import is admin or a role, under every `enforce` value.
    #[test]
    fn the_import_is_for_a_role_or_admin_and_always_applied() {
        let facts = holding();
        let import = ["import", "github", "example/widgets", "--dry-run"];
        //                          oasfslwru
        row(&import, &facts, "-yyyy----");
        assert!(always_applied(&command(&import)));
    }

    /// The export and a return are admin or a role, under every `enforce`
    /// value (move.md sections 6 and 8).
    #[test]
    fn the_export_and_a_return_are_for_a_role_or_admin_and_always_applied() {
        let facts = holding();
        let export = ["export", "github", "example/widgets"];
        let back = ["ticket", "return", "t-1", "--why", "out of scope"];
        //                          oasfslwru
        row(&export, &facts, "-yyyy----");
        row(&back, &facts, "-yyyy----");
        assert!(always_applied(&command(&export)));
        assert!(always_applied(&command(&back)));
    }

    /// The archive is for a role, the owner or admin, under every `enforce`
    /// value: it has no warn period.
    #[test]
    fn the_archive_is_for_a_role_the_owner_or_admin_and_always_applied() {
        let facts = holding();
        let search = ["archive", "search", "D-1-2"];
        let show = ["archive", "show", "example/widgets#1"];
        //                         oasfslwru
        row(&search, &facts, "yyyyy----");
        row(&show, &facts, "yyyyy----");
        assert!(always_applied(&command(&search)));
        assert!(always_applied(&command(&show)));
    }

    /// Search and query are for a role, the owner or admin, under every
    /// `enforce` value: a lane's token is refused both (roles.md, section 10).
    #[test]
    fn search_and_query_are_for_a_role_the_owner_or_admin_and_always_applied() {
        let facts = holding();
        let search = ["search", "flake", "--kind", "journal"];
        let query = ["query", "SELECT 1"];
        let schema = ["query", "--schema"];
        //                         oasfslwru
        row(&search, &facts, "yyyyy----");
        row(&query, &facts, "yyyyy----");
        row(&schema, &facts, "yyyyy----");
        for words in [&search[..], &query[..], &schema[..]] {
            assert!(always_applied(&command(words)));
        }
    }

    /// The session log's reads are the owner's, admin's, a role's and a
    /// lane's, whose reads the store holds to the job its token names;
    /// a worker, the review worker and a caller with no token, as a helper
    /// job is, are refused, under every `enforce` value (harness.md
    /// section 3).
    #[test]
    fn the_session_log_is_read_by_the_owner_a_role_and_a_lane_and_always_applied() {
        let facts = holding();
        let list = ["session", "list", "--ticket", "t-1"];
        let show = ["session", "show", "3", "--kind", "tool"];
        let search = ["session", "search", "flake", "--since", "2d"];
        //                         oasfslwru
        row(&list, &facts, "yyyyyy---");
        row(&show, &facts, "yyyyyy---");
        row(&search, &facts, "yyyyyy---");
        for words in [&list[..], &show[..], &search[..]] {
            assert!(always_applied(&command(words)));
        }
    }

    #[test]
    fn every_row_of_the_table_for_every_column() {
        let facts = holding();
        //                                              oasfslwru
        row(&["ticket", "show", "t-1"], &facts, "yyyyyyyy-");
        row(&["ticket", "list"], &facts, "yyyyyyyy-");
        row(&["ticket", "ready"], &facts, "yyyyyyyy-");
        row(&["events", "t-1"], &facts, "yyyyyyyy-");
        row(&["status"], &facts, "yyyyyyyy-");
        row(&["settings"], &facts, "-yyyy----");
        let apply = ["role", "charter", "apply", "r", "--decision", "P-1"];
        row(&apply, &facts, "--yyy----");
        // Setting a role's status line: the caller's name is checked against
        // `--role` outside the table, like `--by`.
        row(
            &["status", "--role", "surveyor", "--doing", "D"],
            &facts,
            "yyyyyyyy-",
        );
        row(
            &["ticket", "new", "--repo", "o/r", "--title", "T"],
            &facts,
            "-yyyyy---",
        );
        // A worker files none, whatever its shape.
        row(
            &[
                "ticket", "new", "--repo", "o/r", "--title", "T", "--kind", "bug",
            ],
            &facts,
            "-yyyyy---",
        );
        row(
            &["ticket", "close", "t-1", "--note", "split"],
            &facts,
            "-yyyy-y--",
        );
        row(&["ticket", "tier", "t-1", "deep"], &facts, "-yyyy----");
        // Order O1: any role sets any level; a lane sets none, at creation
        // or after.
        for level in ["urgent", "normal", "low"] {
            let args = ["ticket", "priority", "t-1", level, "--why", "w"];
            row(&args, &facts, "yyyyy----");
        }
        row(
            &[
                "ticket",
                "new",
                "--repo",
                "o/r",
                "--title",
                "T",
                "--priority",
                "low",
            ],
            &facts,
            "-yyyy----",
        );
        // Order O3: the same for the fixes-main mark.
        row(
            &["ticket", "fixes-main", "t-1", "--why", "w"],
            &facts,
            "yyyyy----",
        );
        row(
            &["ticket", "fixes-main", "t-1", "--clear"],
            &facts,
            "yyyyy----",
        );
        row(
            &[
                "ticket",
                "new",
                "--repo",
                "o/r",
                "--title",
                "T",
                "--fixes-main",
                "--why",
                "w",
            ],
            &facts,
            "-yyyy----",
        );
        row(
            &["ticket", "block", "t-1", "--by", "t-2"],
            &facts,
            "-yyyy----",
        );
        row(
            &["ticket", "unblock", "t-1", "--by", "t-2"],
            &facts,
            "-yyyy----",
        );
        // A role may set a hold, labels and a milestone, switchyard included.
        row(
            &["ticket", "hold", "t-1", "--until", "2026-12-25"],
            &facts,
            "-yyyy----",
        );
        row(&["ticket", "hold", "t-1", "--clear"], &facts, "-yyyy----");
        // move.md section 4a: every role files a capture; no lane or worker.
        row(
            &[
                "ticket",
                "capture",
                "t-1",
                "--title",
                "T",
                "--body-file",
                "-",
            ],
            &facts,
            "-yyyy----",
        );
        row(
            &["ticket", "milestone", "t-1", "--clear"],
            &facts,
            "-yyyy----",
        );
        row(&["claim", "t-1", "--lease-secs", "60"], &facts, "-y----y--");
        row(&["run", "t-1"], &facts, "-yyyyyy--");
        row(&["ack", "t-1"], &facts, "-yyyy----");
        row(&["check", "forget", "t-1"], &facts, "-yyyy----");
        row(
            &["pipeline", "check", "p.toml", "--against-open"],
            &facts,
            "-yyyy----",
        );
        row(
            &["ticket", "place", "t-1", "merge", "--decision", "D-1-1"],
            &facts,
            "-yyyy----",
        );
        row(&["unpark", "t-1"], &facts, "yyyyyy---");
        row(&["answer", "t-1", "--text", "A"], &facts, "-yyyy----");
        row(&["settle", "t-1", "3", "--text", "R"], &facts, "-yyyy----");
        // Any role or admin orders milestones; a lane never.
        row(
            &["milestone", "rank", "v1", "1", "--why", "W"],
            &facts,
            "-yyyy----",
        );
        assert!(always_applied(&command(&[
            "milestone",
            "rank",
            "v1",
            "1",
            "--why",
            "W"
        ])));
        row(&["milestone", "list"], &facts, "yyyyyyyy-");
        row(&["pause"], &facts, "yyyyy----");
        row(&["resume"], &facts, "yyyyy----");
        row(&["resume", "--why", "W"], &facts, "yyyyy----");
        row(
            &["caps", "--host", "lane-host", "--lanes", "3"],
            &facts,
            "-yyyy----",
        );
        // settings.md: every role and admin; a lane and a worker never,
        // whatever `enforce`.
        row(
            &["set", "waits.ci_minutes", "90", "--why", "W"],
            &facts,
            "-yyyy----",
        );
        row(
            &["set", "waits.ci_minutes", "--clear", "--why", "W"],
            &facts,
            "-yyyy----",
        );
        row(&["settings"], &facts, "-yyyy----");
        assert!(always_applied(&command(&[
            "set",
            "models.fix",
            "[\"a\"]",
            "--why",
            "W"
        ])));
        assert!(always_applied(&command(&["settings"])));
        row(&["job", "stop", "t-1", "--why", "W"], &facts, "-yyyy----");
        row(&["job", "cancel", "t-1", "--why", "W"], &facts, "-yyyy----");
        // A lane may not move its own job to other tools.
        row(&["job", "retool", "4", "--why", "W"], &facts, "-yyyy----");
        row(&["job", "show", "4"], &facts, "-yyyy----");
        row(&["tools", "deploy", "abc123"], &facts, "-yyyy----");
        assert!(always_applied(&command(&["tools", "deploy", "abc123"])));
        row(&["deploy", "pick"], &facts, "-yyyy----");
        assert!(always_applied(&command(&["deploy", "pick"])));
        assert!(always_applied(&command(&[
            "job", "stop", "t-1", "--why", "W"
        ])));
        assert!(always_applied(&command(&[
            "caps",
            "--host",
            "lane-host",
            "--lanes",
            "1"
        ])));
        row(
            &[
                "post", "--from", "x", "--to", "all", "--kind", "note", "--text", "T",
            ],
            &facts,
            "yyyyy----",
        );
        row(
            &[
                "post", "--from", "x", "--to", "all", "--kind", "decision", "--text", "T",
            ],
            &facts,
            "yyyyy----",
        );
        row(&["read", "--for", "x"], &facts, "yyyyyy---");
        // `export --topic` is a read: allowed to exactly whom `read` is.
        row(&["export", "--topic", "1"], &facts, "yyyyyy---");
        assert!(!always_applied(&command(&["export", "--topic", "1"])));
        row(&["wait", "--for", "x", "--after", "0"], &facts, "yyyyyy---");
        row(&["close", "1", "--by", "x"], &facts, "yyyyy----");
        // Pieces of work and streams: a role or the owner, never a lane.
        row(&["work", "list"], &facts, "yyyyyyyy-");
        let open = ["work", "open", "--name", "N", "--slug", "n", "--scope", "S"];
        row(&open, &facts, "yyyyy----");
        let stream = [&open[..], &["--stream", "--keeper", "flywheel"]].concat();
        row(&stream, &facts, "yyyyy----");
        row(&["topic", "place", "1", "--work", "n"], &facts, "yyyyy----");
        row(&["topic", "place", "1", "--general"], &facts, "yyyyy----");
        row(
            &["token", "issue", "--identity", "surveyor"],
            &facts,
            "-y-------",
        );
        row(&["commitment", "list"], &facts, "yyyyyyyy-");
        row(
            &[
                "commitment",
                "add",
                "--role",
                "surveyor",
                "--when",
                "ticket:1:closed",
                "--then",
                "T",
            ],
            &facts,
            "-yy------",
        );
        // C-1 is surveyor's.
        row(&["commitment", "done", "C-1"], &facts, "-yy------");
        row(
            &["commitment", "drop", "C-1", "--why", "W"],
            &facts,
            "-yy------",
        );
        row(&["token", "list"], &facts, "-y-------");
        row(&["token", "revoke", "--all"], &facts, "-y-------");
    }

    #[test]
    fn lessons_misses_and_session_days_by_their_rows() {
        let facts = holding();
        //                                              oasfslwru
        row(&["lesson", "list"], &facts, "yyyyyyyy-");
        row(
            &[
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
            ],
            &facts,
            "-y-y-----",
        );
        // L-1 is surveyor's.
        row(
            &["lesson", "retire", "L-1", "--why", "x"],
            &facts,
            "-yy------",
        );
        row(
            &[
                "lesson",
                "rescope",
                "L-1",
                "--scope",
                "always",
                "--evidence",
                "P-1",
            ],
            &facts,
            "-yy------",
        );
        row(
            &[
                "miss", "P-1", "--kind", "context", "--why", "x", "--by", "owner",
            ],
            &facts,
            "yyyyy----",
        );
        row(
            &[
                "session",
                "record",
                "--role",
                "coordinator",
                "--day",
                "2026-12-01",
                "--in",
                "1",
                "--cache-read",
                "1",
                "--cache-write",
                "1",
                "--out",
                "1",
                "--wall-ms",
                "1",
                "--turns",
                "1",
            ],
            &facts,
            "-yyyy----",
        );
    }

    /// Identities ticket 13: the rows the later designs added. A note, a
    /// park move and a miss are any role's; a lane reads the board and
    /// posts nothing; a role acts only on its own commitments and lessons.
    #[test]
    fn the_rows_the_later_designs_added() {
        let facts = holding();
        //                                                      oasfslwru
        row(&["note", "t-1", "--text", "T"], &facts, "-yyyy----");
        row(
            &["park", "move", "t-1", "--to", "surveyor", "--why", "W"],
            &facts,
            "yyyyy----",
        );
        row(
            &["miss", "P-1", "--kind", "context", "--why", "x"],
            &facts,
            "yyyyy----",
        );
        // A lane: `read` and `wait`, never `post` or `close`, whatever the
        // post's kind.
        for kind in ["note", "question", "report", "decision"] {
            let post = [
                "post", "--from", "x", "--to", "all", "--kind", kind, "--text", "T",
            ];
            row(&post, &facts, "yyyyy----");
        }
        row(&["read", "--for", "x"], &facts, "yyyyyy---");
        row(&["close", "1", "--by", "x"], &facts, "yyyyy----");
        // Lists are open to everyone.
        row(
            &["commitment", "list", "--role", "flywheel"],
            &facts,
            "yyyyyyyy-",
        );
        row(
            &["lesson", "list", "--role", "flywheel"],
            &facts,
            "yyyyyyyy-",
        );
    }

    /// A role sets its own mark, admin any role's, and nobody else; anyone
    /// reads one.
    #[test]
    fn a_role_sets_only_its_own_mark_and_admin_any() {
        let facts = holding();
        let flywheel = Actor::Identity("role:flywheel".to_string());
        let set = |role: &str| command(&["role", "mark", "--role", role, "--glyph", "star"]);
        assert_eq!(
            authorize(&flywheel, &set("flywheel"), &facts, &config()),
            Ok(())
        );
        assert_eq!(
            authorize(
                &flywheel,
                &command(&["role", "mark", "--colour", "teal"]),
                &facts,
                &config()
            ),
            Ok(())
        );
        let refused = authorize(&flywheel, &set("surveyor"), &facts, &config()).unwrap_err();
        assert!(refused.0.contains("another role"), "{refused}");
        assert_eq!(
            authorize(&Actor::Admin, &set("surveyor"), &facts, &config()),
            Ok(())
        );
        assert!(authorize(&Actor::Owner, &set("surveyor"), &facts, &config()).is_err());
        let read = command(&["role", "mark", "--role", "surveyor"]);
        assert_eq!(authorize(&flywheel, &read, &facts, &config()), Ok(()));
        assert!(always_applied(&set("flywheel")));
    }

    /// A role sets its own picture and no one else's; the owner and admin
    /// set none with `yard role picture`.
    #[test]
    fn a_role_sets_only_its_own_picture() {
        let facts = holding();
        let flywheel = Actor::Identity("role:flywheel".to_string());
        let set = |by: &str| command(&["role", "picture", "face.png", "--by", by]);
        assert_eq!(
            authorize(&flywheel, &set("flywheel"), &facts, &config()),
            Ok(())
        );
        let refused = authorize(&flywheel, &set("surveyor"), &facts, &config()).unwrap_err();
        assert!(refused.0.contains("another name's picture"), "{refused}");
        for actor in [Actor::Owner, Actor::Admin] {
            assert!(authorize(&actor, &set("surveyor"), &facts, &config()).is_err());
        }
        assert!(always_applied(&set("flywheel")));
    }

    /// `own role`: a role is refused another role's `lesson add` and
    /// `commitment drop`, and admin is not.
    #[test]
    fn a_role_is_refused_another_roles_commitments_and_lessons() {
        let facts = holding();
        let flywheel = Actor::Identity("role:flywheel".to_string());
        let surveyor = Actor::Identity("role:surveyor".to_string());
        let lesson = |role: &str| {
            command(&[
                "lesson",
                "add",
                "--role",
                role,
                "--kind",
                "fact",
                "--scope",
                "always",
                "--evidence",
                "P-1",
                "--text",
                "x",
            ])
        };
        let refused = authorize(&flywheel, &lesson("surveyor"), &facts, &config()).unwrap_err();
        assert!(refused.0.contains("another role"), "{refused}");
        assert_eq!(
            authorize(&flywheel, &lesson("flywheel"), &facts, &config()),
            Ok(())
        );
        assert_eq!(
            authorize(&Actor::Admin, &lesson("surveyor"), &facts, &config()),
            Ok(())
        );
        let drop = command(&["commitment", "drop", "C-1", "--why", "W"]);
        let refused = authorize(&flywheel, &drop, &facts, &config()).unwrap_err();
        assert!(refused.0.contains("another role"), "{refused}");
        assert_eq!(authorize(&surveyor, &drop, &facts, &config()), Ok(()));
        // A commitment that cannot be read refuses.
        let broken = Fixed {
            broken: true,
            ..holding()
        };
        assert!(authorize(&surveyor, &drop, &broken, &config()).is_err());
    }

    #[test]
    fn a_github_token_is_for_admin_workers_and_a_lane_on_its_own_repo() {
        let facts = holding();
        //                                                      oasfslwru
        row(&["gh-token", "--repo", "o/r"], &facts, "-y---yy--");
        row(&["gh-token", "--repo", "o/other"], &facts, "-y----y--");
        row(&["credential", "get"], &facts, "---------");
        assert!(always_applied(&command(&["gh-token", "--repo", "o/r"])));
        // Identities 6: turning review trust on is admin's alone.
        row(&["review", "trust-on"], &facts, "-y-------");
        assert!(always_applied(&command(&["review", "trust-on"])));
        let lane = Actor::Identity("lane:t-1".to_string());
        let worker = Actor::Identity("worker:mac".to_string());
        let review = Actor::Identity("worker:review".to_string());
        let config = config();
        let perms = |actor: &Actor| gh_token_permissions(actor, false, false, &config);
        assert_eq!(
            perms(&lane),
            Some(serde_json::json!({ "contents": "read" }))
        );
        let conductor = perms(&worker).unwrap();
        assert_eq!(perms(&Actor::Admin).unwrap(), conductor);
        assert_eq!(conductor["contents"], "write");
        assert_eq!(conductor["statuses"], "read");
        assert!(conductor.get("workflows").is_none());
        assert!(conductor.get("administration").is_none());
        assert_eq!(
            perms(&review),
            Some(serde_json::json!({ "contents": "read" }))
        );
        assert_eq!(perms(&Actor::Identity("surveyor".to_string())), None);
    }

    /// `gh-token --read-only` narrows any actor's set to `contents` read and
    /// never widens one: an actor with no token gets none (the review worker's
    /// set is already `contents` read).
    #[test]
    fn a_read_only_token_is_contents_read_for_every_actor_that_gets_a_token() {
        let config = config();
        let read = Some(serde_json::json!({ "contents": "read" }));
        for actor in [
            Actor::Admin,
            Actor::Identity("lane:t-1".to_string()),
            Actor::Identity("worker:mac".to_string()),
            Actor::Identity("worker:review".to_string()),
        ] {
            assert_eq!(
                gh_token_permissions(&actor, false, true, &config),
                read,
                "{actor:?}"
            );
            // `workflows` and `read_only` together are refused.
            assert_eq!(gh_token_permissions(&actor, true, true, &config), None);
        }
        assert_eq!(
            gh_token_permissions(
                &Actor::Identity("surveyor".to_string()),
                false,
                true,
                &config
            ),
            None
        );
    }

    /// The amendment of 2026-12-06: the review worker gets a token only
    /// for a job it names that has a receipt for that repo.
    #[test]
    fn a_review_worker_gets_a_github_token_only_from_a_receipt() {
        let facts = Fixed {
            review: true,
            ..holding()
        };
        let job = "t-1-review-1-1";
        //                                                                 oasfslwru
        row(
            &["gh-token", "--repo", "o/r", "--job", job],
            &facts,
            "-y---yyy-",
        );
        row(
            &["gh-token", "--repo", "o/other", "--job", job],
            &facts,
            "-y----y--",
        );
        row(&["gh-token", "--repo", "o/r"], &facts, "-y---yy--");
        let other = "t-1-review-1-2";
        row(
            &["gh-token", "--repo", "o/r", "--job", other],
            &facts,
            "-y---yy--",
        );
    }

    /// D-161-1: `gh-token --workflows` gives the conductor's set plus
    /// `workflows` to a holder of the grant and refuses everyone else;
    /// without the flag nobody gets `workflows`.
    #[test]
    fn a_workflows_token_is_for_the_grant_holder_only() {
        let facts = holding();
        //                                                                     oasfslwru
        row(
            &["gh-token", "--repo", "o/r", "--workflows"],
            &facts,
            "----y----",
        );
        let config = config();
        let switchyard = Actor::Identity("role:switchyard".to_string());
        let held = gh_token_permissions(&switchyard, true, false, &config).unwrap();
        assert_eq!(held["workflows"], "write");
        assert_eq!(held["contents"], "write");
        assert!(held.get("administration").is_none());
        assert_eq!(
            gh_token_permissions(&switchyard, false, false, &config),
            None
        );
        for actor in [
            Actor::Admin,
            Actor::Identity("role:surveyor".to_string()),
            Actor::Identity("lane:t-1".to_string()),
            Actor::Identity("worker:mac".to_string()),
        ] {
            assert_eq!(
                gh_token_permissions(&actor, true, false, &config),
                None,
                "{actor:?}"
            );
            assert!(
                gh_token_permissions(&actor, false, false, &config)
                    .is_none_or(|set| set.get("workflows").is_none())
            );
        }
    }

    #[test]
    fn rotate_is_for_whoever_carries_a_token_but_not_for_no_one() {
        let rotate = command(&["token", "rotate"]);
        let lane = Actor::Identity("lane:t-1".to_string());
        assert_eq!(authorize(&lane, &rotate, &holding(), &config()), Ok(()));
        assert!(authorize(&Actor::Uid(501), &rotate, &holding(), &config()).is_err());
    }

    /// Descriptions D3, D-88-1: every role and admin edits any open ticket,
    /// whoever filed it; a lane, a worker and the console owner do not.
    #[test]
    fn a_role_or_admin_edits_a_ticket_and_a_lane_does_not() {
        let facts = holding();
        row(
            &["ticket", "edit", "t-1", "--at", "1", "--title", "T"],
            &facts,
            "-yyyy----",
        );
        row(
            &["ticket", "edit", "t-1", "--at", "1", "--body-file", "-"],
            &facts,
            "-yyyy----",
        );
    }

    #[test]
    fn a_lane_acts_only_on_its_own_ticket() {
        let facts = holding();
        row(&["run", "t-2"], &facts, "-yyyy-y--");
        row(&["unpark", "t-2"], &facts, "yyyyy----");
    }

    #[test]
    fn only_a_role_or_admin_unparks_with_a_note() {
        let facts = Fixed {
            park: Some(ParkReason::JobFailed),
            holder: Some("run@mac"),
            ..Fixed::default()
        };
        row(&["unpark", "t-1"], &facts, "yyyyyy---");
        row(&["unpark", "t-1", "--note", "go on"], &facts, "-yyyy----");
        row(&["unpark", "t-1", "--note-file", "-"], &facts, "-yyyy----");
        // The CI job that proves a fix, or its waiver, is a role's call too,
        // with a ruling or without one.
        let ci_job = [
            "unpark",
            "t-1",
            "--ruling",
            "add it",
            "--ci-job",
            "check-macos",
        ];
        row(&ci_job, &facts, "-yyyy----");
        row(
            &["unpark", "t-1", "--ci-job", "check-macos"],
            &facts,
            "-yyyy----",
        );
        row(&["unpark", "t-1", "--waive-proof"], &facts, "-yyyy----");
        // models.md section 3: a lane never moves its ticket to a model.
        row(&["unpark", "t-1", "--model", "m"], &facts, "yyyyy----");
        // A recheck says the host failed the check: the owner or a role
        // may, the lane whose check it is may not.
        row(&["unpark", "t-1", "--recheck"], &facts, "yyyyy----");
        row(
            &["unpark", "t-1", "--recheck", "--note", "go on"],
            &facts,
            "-yyyy----",
        );
    }

    /// Identities 18: an override is a role's, never a lane's, a worker's
    /// or the console owner's, whatever the park.
    #[test]
    fn only_a_role_or_admin_overrides_a_refusal() {
        let facts = Fixed {
            park: Some(ParkReason::Denied),
            holder: Some("run@mac"),
            ..Fixed::default()
        };
        let retry = ["unpark", "t-1", "--override", "--decision", "D-1-1"];
        row(&retry, &facts, "-yyyy----");
        let ran = [
            "unpark",
            "t-1",
            "--override",
            "--decision",
            "D-1-1",
            "--ran",
        ];
        row(&ran, &facts, "-yyyy----");
    }

    #[test]
    fn a_lane_unparks_only_the_parks_that_are_not_brakes() {
        let lane = Actor::Identity("lane:t-1".to_string());
        let unpark = command(&["unpark", "t-1"]);
        let with = |park| Fixed {
            park,
            ..Fixed::default()
        };
        for reason in LANE_UNPARKS {
            assert_eq!(
                authorize(&lane, &unpark, &with(Some(reason)), &config()),
                Ok(())
            );
        }
        for reason in [
            ParkReason::RoundLimit,
            ParkReason::FindingStuck,
            ParkReason::Questions,
            ParkReason::Question,
            ParkReason::Surveyor,
            ParkReason::CiMissing,
            ParkReason::PrClosed,
            ParkReason::NoProgress,
            ParkReason::SpecGap,
        ] {
            let refused = authorize(&lane, &unpark, &with(Some(reason)), &config());
            assert!(refused.is_err(), "{reason:?}");
        }
        // No park at the end of the record: a spend stop, or nothing to lift.
        assert!(authorize(&lane, &unpark, &with(None), &config()).is_err());
    }

    #[test]
    fn a_worker_acts_only_on_tickets_its_host_holds() {
        let worker = Actor::Identity("worker:mac".to_string());
        let run = command(&["run", "t-1"]);
        let close = command(&["ticket", "close", "t-1", "--note", "split"]);
        let facts = |holder, merged| Fixed {
            holder,
            merged,
            ..Fixed::default()
        };
        assert_eq!(
            authorize(&worker, &run, &facts(Some("run@mac"), false), &config()),
            Ok(())
        );
        assert!(authorize(&worker, &run, &facts(Some("run@box"), false), &config()).is_err());
        assert!(authorize(&worker, &run, &facts(None, false), &config()).is_err());
        // Close: held, and after the merge only.
        assert_eq!(
            authorize(&worker, &close, &facts(Some("run@mac"), true), &config()),
            Ok(())
        );
        assert!(authorize(&worker, &close, &facts(Some("run@mac"), false), &config()).is_err());
        assert!(authorize(&worker, &close, &facts(Some("run@box"), true), &config()).is_err());
    }

    #[test]
    fn a_worker_files_no_ticket_through_the_command() {
        let worker = Actor::Identity("worker:mac".to_string());
        let new = ["ticket", "new", "--repo", "o/r", "--title", "T"];
        for extra in [
            &[][..],
            &["--kind", "bug"],
            &["--kind", "task"],
            &["--kind", "sweep"],
            &["--kind", "bug", "--tier", "small"],
            &["--kind", "bug", "--internal"],
            &["--kind", "bug", "--github-issue", "7"],
            &["--kind", "bug", "--blocked-by", "t-2"],
        ] {
            let args: Vec<&str> = new.iter().chain(extra).copied().collect();
            let refused = authorize(&worker, &command(&args), &holding(), &config());
            assert!(refused.is_err(), "{extra:?}");
            // A lane files any of them.
            let lane = Actor::Identity("lane:t-1".to_string());
            assert_eq!(
                authorize(&lane, &command(&args), &holding(), &config()),
                Ok(())
            );
        }
    }

    #[test]
    fn a_holder_is_named_only_by_admin() {
        let facts = holding();
        for holder in ["lane-a", "run@mac"] {
            row(
                &["claim", "t-1", "--holder", holder, "--lease-secs", "60"],
                &facts,
                "-y-------",
            );
        }
        // A worker's holder is its own host's; nobody else gets one.
        let name = |name: &str| claim_holder(&Actor::Identity(name.to_string()));
        assert_eq!(name("worker:mac").as_deref(), Some("run@mac"));
        for other in ["worker:review", "lane:t-1", "role:flywheel"] {
            assert_eq!(name(other), None);
        }
        assert_eq!(claim_holder(&Actor::Admin), None);
        row(&["run", "t-1", "--holder", "run@mac"], &facts, "-y-------");
    }

    #[test]
    fn a_fact_that_cannot_be_read_refuses() {
        let broken = Fixed {
            broken: true,
            ..holding()
        };
        let lane = Actor::Identity("lane:t-1".to_string());
        let worker = Actor::Identity("worker:mac".to_string());
        assert!(authorize(&lane, &command(&["unpark", "t-1"]), &broken, &config()).is_err());
        assert!(authorize(&worker, &command(&["run", "t-1"]), &broken, &config()).is_err());
        // A row that needs no fact reads none.
        assert_eq!(
            authorize(&Actor::Admin, &command(&["run", "t-1"]), &broken, &config()),
            Ok(())
        );
    }

    #[test]
    fn an_identity_no_column_covers_is_refused() {
        // A bare role name is no column, and nor is a role the config lacks.
        for name in ["lane:nonsense", "nobody", "surveyor", "role:coordinator"] {
            let actor = Actor::Identity(name.to_string());
            assert!(authorize(&actor, &command(&["status"]), &holding(), &config()).is_err());
        }
    }

    /// The example config with `table` added.
    fn config_with(table: &str) -> Config {
        let text = crate::config::testing::text("yard.db") + table;
        Config::parse(&text, std::path::Path::new("")).unwrap()
    }

    /// What `actor` may do of each row a grant used to name, as `y` and `-`,
    /// in the order close, tier, block, unblock, run, pause, resume, settle,
    /// caps, job stop.
    fn role_rows(actor: &str, config: &Config) -> String {
        let actor = Actor::Identity(actor.to_string());
        [
            &["ticket", "close", "t-1", "--note", "split"][..],
            &["ticket", "tier", "t-1", "deep"],
            &["ticket", "block", "t-1", "--by", "t-2"],
            &["ticket", "unblock", "t-1", "--by", "t-2"],
            &["run", "t-1"],
            &["pause"],
            &["resume", "--why", "W"],
            &["settle", "t-1", "3", "--text", "R"],
            &["caps", "--host", "lane-host", "--builds", "9"],
            &["job", "stop", "t-1", "--why", "W"],
        ]
        .iter()
        .map(
            |args| match authorize(&actor, &command(args), &holding(), config) {
                Ok(()) => 'y',
                Err(_) => '-',
            },
        )
        .collect()
    }

    #[test]
    fn a_role_named_only_in_the_config_holds_every_role_command() {
        let config = config_with("\n[roles.coordinator]\n");
        let coordinator = Actor::Identity("role:coordinator".to_string());
        for args in [
            &["status"][..],
            &["ack", "t-1"],
            &["answer", "t-1", "--text", "A"],
            &[
                "post", "--from", "x", "--to", "all", "--kind", "note", "--text", "T",
            ],
        ] {
            assert_eq!(
                authorize(&coordinator, &command(args), &holding(), &config),
                Ok(()),
                "{args:?}"
            );
        }
        //                                                     ctbbrprscj
        assert_eq!(role_rows("role:coordinator", &config), "yyyyyyyyyy");
        // A name with no table is no role, and holds none of it.
        assert_eq!(role_rows("role:stranger", &config), "----------");
    }

    #[test]
    fn every_built_in_role_holds_every_role_command_whatever_the_grants() {
        for config in [
            config(),
            config_with("\n[roles.coordinator]\n"),
            config_with(
                "\n[roles.flywheel]\nmay = [\"workflows\"]\n\n[roles.switchyard]\nmay_not = [\"workflows\"]\n",
            ),
        ] {
            for role in ["role:surveyor", "role:flywheel", "role:switchyard"] {
                assert_eq!(role_rows(role, &config), "yyyyyyyyyy", "{role}");
            }
        }
    }

    #[test]
    fn a_role_is_still_refused_the_owners_and_admins_commands() {
        let facts = holding();
        row(&["token", "list"], &facts, "-y-------");
        row(&["token", "revoke", "--all"], &facts, "-y-------");
        row(
            &["token", "issue", "--identity", "surveyor"],
            &facts,
            "-y-------",
        );
        row(
            &["owner", "enroll", "--label", "phone"],
            &facts,
            "-y-------",
        );
        row(&["owner", "revoke", "1"], &facts, "-y-------");
    }

    #[test]
    fn the_store_answers_from_the_claim_and_the_record() {
        use crate::conductor::{ParkReport, Step};
        use crate::ports::clock::fake::FakeClock;
        use crate::store::NewTicket;
        use crate::types::{Tier, Timestamp};
        use std::sync::Arc;
        use std::time::Duration;

        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::in_memory(clock.clone()).unwrap();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "o/r".to_string(),
                title: "T".to_string(),
                body: String::new(),
                kind: crate::store::TicketKind::Task,
                internal: true,
                blocked_by: Vec::new(),
                tier: Tier::default(),
            })
            .unwrap()
            .id;
        assert_eq!(Facts::holder(&store, ticket).unwrap(), None);
        assert_eq!(store.last_park(ticket).unwrap(), None);
        assert!(!store.merged(ticket).unwrap());

        store
            .claim(ticket, "run@mac", Duration::from_secs(60))
            .unwrap();
        assert_eq!(
            Facts::holder(&store, ticket).unwrap().as_deref(),
            Some("run@mac")
        );
        let park = Event::Parked(ParkReport {
            step: Step::WaitCi,
            reason: ParkReason::CiFailed,
            seen: String::new(),
            logs: Vec::new(),
        });
        let (name, payload) = park.to_row().unwrap();
        store.append_event(ticket, &name, &payload).unwrap();
        assert_eq!(store.last_park(ticket).unwrap(), Some(ParkReason::CiFailed));
        // An unpark after the park: the park is no longer the last record.
        store
            .append_event(ticket, crate::dispatcher::UNPARKED, &serde_json::json!({}))
            .unwrap();
        assert_eq!(store.last_park(ticket).unwrap(), None);
        // The lease runs out: nobody holds the ticket.
        clock.advance(Duration::from_secs(61));
        assert_eq!(Facts::holder(&store, ticket).unwrap(), None);
    }
}
