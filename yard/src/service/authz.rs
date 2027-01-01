//! What each identity may do: the table in section 1 of
//! `docs/design/identities.md`, as one function.
//!
//! Holds: `authorize`: what each identity may do, by the design's table.
//!
//! Edit it for: A new command's row, or a change to who may run one.

use super::actor::{Actor, OWNER_IDENTITY, role_of};
use crate::cli::{
    ActivationCommand, BuildCommand, Command, CommitmentCommand, DeployCommand, FileCommand,
    HostCommand, JobCommand, JournalCommand, LessonCommand, MilestoneCommand, PageCommand,
    RepoCommand, RepoLookArgs, RoleCommand, ShelfCommand, StateCommand, TicketCommand,
    TokenCommand, UnparkArgs, WorkCommand, variant_args::*,
};
use crate::conductor::{Event, ParkReason};
use crate::config::Config;
use crate::store::{PostKind, Store, StoreError};
use crate::types::TicketId;

/// Why a request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Refusal(pub String);

/// What the table needs from the store, read only for the rows that ask.
pub(crate) trait Facts {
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
            match self.lenient(ticket)?.record.as_ref().map(Event::from_row) {
                Some(Ok(Event::Parked(report))) => Some(report.reason),
                _ => None,
            },
        )
    }

    fn merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self
            .events_named(ticket, &["merge.done"])?
            .iter()
            .any(|row| matches!(Event::from_row(row), Ok(Event::Merged { .. }))))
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
    /// A reviewer job's token: `job end` on its own job and `slot run` for
    /// it, and nothing else (`docs/design/pipeline.md`, section 2).
    Reviewer,
    /// The token of a `--slot` helper job, or of a helper of a role on
    /// another machine: `slot run` for its own job, and
    /// nothing else (harness.md, section 1).
    Helper,
    /// The owner-held token, not the console's passkey: helper jobs of its
    /// own and a role's reads, and no role authority (t-1211).
    OwnerToken,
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
        OWNER_IDENTITY => Some(Who::OwnerToken),
        _ => match (name.strip_prefix("lane:"), name.strip_prefix("worker:")) {
            (Some(ticket), _) => ticket.parse().ok().map(Who::Lane),
            (_, Some(host)) => Some(Who::Worker(host)),
            _ if name.starts_with("helper:") => Some(Who::Helper),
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
pub(crate) fn authorize(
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
    // A job's token or a worker's edits no channel, and is told who does.
    if !matches!(
        who,
        Who::Owner | Who::Admin | Who::Role(_) | Who::OwnerToken
    ) && edits_a_channel(command)
    {
        return refuse(CHANNEL_EDITORS);
    }
    if matches!(who, Who::Reviewer) && !reviewer_may(command) {
        return refuse(REVIEWER_ONLY);
    }
    if matches!(who, Who::Helper)
        && !crate::cli::reads_only(command)
        && !matches!(command, Command::Build(BuildCommand::Slot { .. }))
    {
        return refuse(HELPER_ONLY);
    }
    // The owner's token holds no row of the table but its own list
    // (identities.md, section 1); the store holds a wait or kill to its own
    // jobs.
    if matches!(who, Who::OwnerToken) {
        return match owner_token_may(command) {
            true => Ok(()),
            false => refuse(OWNER_TOKEN_ONLY),
        };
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
        Command::Outside { .. } => match who {
            Who::Role(_) => Ok(()),
            _ => refuse("ask for an outside GitHub post: only a role may"),
        },
        Command::Guide { .. } => Ok(()),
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
                Lane(_) if new.host.is_some() => refuse("mark a ticket for a host"),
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
                Owner | Admin => Ok(()),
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
            // The post about a failure noted without reopening goes to a
            // role (move.md section 4a).
            TicketCommand::Reopen(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("reopen a ticket"),
            },
            TicketCommand::Tier(_) => match who {
                Admin => Ok(()),
                _ if role => Ok(()),
                _ => refuse("set a ticket's tier"),
            },
            // Any role edits any open ticket, whoever filed it: the event
            // keeps the text it replaced (descriptions.md D3, D-88-1).
            TicketCommand::Edit(crate::cli::EditArgs { .. }) => match who {
                Owner | Admin => Ok(()),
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
                Owner | Admin => Ok(()),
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
                Owner | Admin => Ok(()),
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
        // too where waiting went (worker.md section 6b) and the pipeline's
        // measures, token counts only (D-233-1).
        // A status note on demand (roles.md section 3): a role, the owner
        // or admin starts one.
        Command::Status(StatusArgs { note: Some(_), .. }) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("start a status note: only a role, the owner or admin may"),
        },
        Command::Events(_)
        | Command::Status(_)
        | Command::Pipeline { .. }
        | Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Check { .. },
        })
        | Command::Waits(_)
        | Command::Stats { .. }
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
        Command::Finding { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("correct a finding's cause: only a role or admin rules"),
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
        // A helper job is an activation's, the chief's or the owner token's
        // (harness.md, section 1): only a role starts or reads one here (the
        // owner token was let through above), and yardd holds the start to
        // an activation or the chief, and a wait or kill to the caller's own.
        Command::Job {
            command: JobCommand::Run { .. },
        } => match who {
            _ if role => Ok(()),
            _ => {
                refuse("start a helper job: only an activation, the chief or the owner token does")
            }
        },
        Command::Job {
            command: JobCommand::Wait { .. } | JobCommand::Kill { .. } | JobCommand::Output { .. },
        } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse(
                "wait for, read output of or kill a helper job: only its caller or admin does",
            ),
        },
        // The server holds it to the repo's role, the chief and the owner.
        Command::Job {
            command: JobCommand::Log { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read a job's log: only the repo's role, the chief and the owner do"),
        },
        Command::Job {
            command: JobCommand::List { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read job machines: only a role, the owner or admin may"),
        },
        Command::Job { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("stop, move or show a ticket's jobs"),
        },
        // A lane takes and frees a build slot for its own ticket's job, and
        // a reviewer job for itself; yardd checks the job is the caller's.
        Command::Build(BuildCommand::Slot { .. }) => match who {
            Lane(_) | Who::Reviewer | Who::Helper => Ok(()),
            // `slot::caller` takes a placed role session's only.
            _ if role => Ok(()),
            _ => refuse("take a build slot: only a lane or a reviewer job does, for its own job"),
        },
        Command::Build(BuildCommand::Cache { .. }) => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("clear a repo's build cache"),
        },
        // A copy of the whole store leaves the host: the chief's role only.
        Command::Backup { .. } => match who {
            Admin => Ok(()),
            Who::Role(role) if config.role(role).chief => Ok(()),
            _ => refuse("back the store up: only admin and the chief's role do"),
        },
        // Read-only.
        Command::State {
            command: StateCommand::Check,
        } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("check the kept ticket state"),
        },
        Command::State { .. } => match who {
            Admin => Ok(()),
            Who::Role(role) if config.role(role).chief => Ok(()),
            _ => refuse("rebuild ticket state: only admin and the chief's role do"),
        },
        // Any role may deploy the tools it uses; no grant.
        Command::Tools { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("deploy tools"),
        },
        // Read-only: the commit of main to deploy yardd from, and how a
        // deploy goes (worker.md, section 9a).
        Command::Deploy {
            command: DeployCommand::Pick { .. } | DeployCommand::Status,
        } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read a deploy"),
        },
        // Deploying yard is the chief's.
        Command::Deploy {
            command:
                DeployCommand::Start { .. } | DeployCommand::Stop | DeployCommand::Rollback { .. },
        } => match who {
            Admin => Ok(()),
            Who::Role(name) if config.role(name).chief => Ok(()),
            _ => refuse("start, stop or roll back a deploy: only the chief's role and admin may"),
        },
        Command::Host {
            command:
                HostCommand::Rent { .. }
                | HostCommand::Sleep { .. }
                | HostCommand::Delete { .. }
                | HostCommand::List,
        } => match who {
            Admin => Ok(()),
            Who::Role(name) if config.role(name).chief => Ok(()),
            _ => refuse("manage rented hosts: only the chief's role and admin may"),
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
        // Anyone reads a shelf; a role or the owner changes one (console-api.md,
        // The channel's shelf).
        Command::Shelf {
            command: ShelfCommand::Ls { .. },
        } => Ok(()),
        Command::Shelf { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("change a channel's shelf: only a role or the owner may"),
        },
        // The command refuses a role that is not the repo's report owner
        // (console-api.md, Standing reports).
        Command::Report { .. } => match who {
            Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("write a standing report: only a role or admin may"),
        },
        // Anyone reads an entry; a role writes one where the write rule
        // lets it, the owner and admin anywhere (roles.md, section 2d). A
        // scope that does not parse is the command's refusal.
        Command::Entry { command } if command.reads() => Ok(()),
        Command::Entry { command } => match who {
            Owner | Admin => Ok(()),
            Who::Role(role) => {
                let scope = command.written_scope().map(crate::store::EntryScope::parse);
                match scope {
                    Some(Ok(scope)) => {
                        let repo_role = crate::cli::entry_repo_role(&scope, config);
                        match crate::store::may_write_entry(&scope, role, repo_role) {
                            true => Ok(()),
                            false => refuse(&format!(
                                "write an entry in {}: not its scope's role",
                                scope.word()
                            )),
                        }
                    }
                    _ => Ok(()),
                }
            }
            _ => refuse("write an entry: only a role or the owner may"),
        },
        // A role's rights are kept settings: no role adds or removes one
        // (roles.md, Amendment 2026-12-09).
        Command::Role {
            command: RoleCommand::List | RoleCommand::Show { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read role machines: only a role, the owner or admin may"),
        },
        Command::Role {
            command: RoleCommand::Add { .. } | RoleCommand::Remove { .. },
        } => match who {
            Admin => Ok(()),
            _ => refuse("add or remove a role: only admin does"),
        },
        // Where a role runs is the owner's choice (role-machines.md, section 1).
        Command::Role {
            command: RoleCommand::Host { .. } | RoleCommand::Move { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ => refuse("place or move a role: only the owner or admin does"),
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
        // A display name (console-api.md, "Display names"): as a picture, a
        // role sets only its own, by the name its token gives.
        Command::Role {
            command: RoleCommand::Name { by, .. },
        } => match who {
            Who::Role(own) => check(
                Ok(by.as_deref().is_none_or(|by| by == own)),
                "set another role's name",
            ),
            _ => refuse("set a role's name: only the role itself may"),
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
        Command::Post(post) if post.kind == PostKind::Decision => match who {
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
        Command::Edit(_)
        | Command::Post(_)
        | Command::Resolve(_)
        | Command::React(_)
        | Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Withdraw { .. },
        }) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            Lane(_) => refuse(
                "post to the board or resolve a thread: a lane asks through its job's result",
            ),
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
                CommitmentCommand::Done { id, .. }
                | CommitmentCommand::Drop { id, .. }
                | CommitmentCommand::Mark { id, .. },
                Who::Role(own),
            ) => check(
                facts.commitment_role(*id).map(|owner| owner == own),
                "change another role's commitment",
            ),
            _ => refuse("add, mark, finish or drop a commitment"),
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
        // A read of what a role's activation would be told.
        Command::Activation {
            command: ActivationCommand::Resume { .. },
        } => match who {
            Owner | Admin => Ok(()),
            _ => refuse("resume activations: only the owner or admin does"),
        },
        Command::Activation { .. } | Command::Improve { .. } => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("print, list, start or stop activations"),
        },
        // A role's journal is its own (roles.md, section 10): only a role
        // writes a line, from its activation or as the chief, which the store
        // checks; a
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
        // A named page is kept by its own role; the store holds the name to
        // the role that owns it (pages.md, "Named pages").
        Command::Page {
            command: PageCommand::Put { by, .. },
        } => match who {
            Who::Role(own) => check(
                Ok(by.as_deref().is_none_or(|by| by == own)),
                "keep a page as another role",
            ),
            _ => refuse("keep a page: only a configured role may"),
        },
        Command::Page {
            command: PageCommand::Remove { by, .. },
        } => match who {
            Admin => Ok(()),
            Who::Role(own) => check(
                Ok(by.as_deref().is_none_or(|by| by == own)),
                "remove a page as another role",
            ),
            _ => refuse("remove a page: only the role that owns it or admin may"),
        },
        Command::Page { .. }
        | Command::Search(crate::cli::SearchArgs { .. })
        | Command::Query(_)
        | Command::Find(_) => match who {
            Owner | Admin => Ok(()),
            _ if role => Ok(()),
            _ => refuse("search or query the store: only a role, the owner or admin may"),
        },
        // The skills pack (skills.md). A job's token reads only what its
        // node names, which the server holds it to.
        Command::Skill { .. } => match who {
            Owner | Admin | Lane(_) | Who::Reviewer => Ok(()),
            _ if role => Ok(()),
            _ => refuse("read the skills pack: only a role, a job, the owner or admin may"),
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
        // Any repo for admin and the chief; a role for the repo it is the
        // role of (repo-add.md section 4).
        Command::Repo {
            command: RepoCommand::Look(RepoLookArgs { repo, .. }),
        } => match who {
            Admin => Ok(()),
            Who::Role(role)
                if config.role(role).chief
                    || (config.repos.get(repo))
                        .is_some_and(|settings| settings.role.as_deref() == Some(role)) =>
            {
                Ok(())
            }
            _ => refuse(&format!(
                "look at {repo}: only admin, the chief and the repo's role do"
            )),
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
            repo,
            job,
            workflows,
            read_only,
            ..
        }) => match who {
            Who::Role(role) => {
                let named = config.repos.get(repo).is_some_and(|settings| {
                    config.role(role).chief
                        || settings.role.as_deref() == Some(role)
                        || settings.import.triage.as_deref() == Some(role)
                        || settings
                            .second_review
                            .as_ref()
                            .is_some_and(|second| second.role == role)
                });
                if !named && !(*read_only && !*workflows && config.repos.contains_key(repo)) {
                    refuse(&format!(
                        "get a GitHub token for {repo}: role is not named for this repo; a \
                         public repo can be read without a token, for example with `curl \
                         https://api.github.com/repos/<owner>/<name>`"
                    ))
                } else if *workflows && !holds_workflows(config, role) {
                    refuse("get a GitHub token with `workflows`: it needs the `workflows` grant")
                } else {
                    Ok(())
                }
            }
            _ if *workflows => {
                refuse("get a GitHub token with `workflows`: it needs the `workflows` grant")
            }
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
        // What a role's `yard gh` reports for the call log.
        Command::Gh(_) => match who {
            Who::Role(_) | Admin => Ok(()),
            _ => refuse("record `gh` requests"),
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
/// none. Never `administration`, `checks` or `statuses` write, which the
/// adapter's `scoped_token` refuses too. `None` for an actor that
/// gets none. Asked `read_only`, any actor that gets a token gets a lane's
/// set, `contents` read, and `workflows` is refused.
pub(crate) fn gh_token_permissions(
    actor: &Actor,
    workflows: bool,
    read_only: bool,
    config: &Config,
) -> Option<serde_json::Value> {
    if read_only {
        let set = gh_token_permissions(actor, workflows, false, config)?;
        return (set.get("workflows").is_none()).then(|| serde_json::json!({ "contents": "read" }));
    }
    let conductor = crate::ports::github::live::conductor_permissions();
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
        (Who::Admin | Who::Worker(_) | Who::Role(_), false) => Some(conductor),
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
pub(crate) fn claim_holder(actor: &Actor) -> Option<String> {
    match who(actor)? {
        Who::Worker(host) => Some(super::holder(host)),
        _ => None,
    }
}

/// Whether `command` is `yard job end`: the one command a reviewer job's
/// token permits, under every `enforce` value.
pub(crate) fn ends_a_job(command: &Command) -> bool {
    matches!(
        command,
        Command::Job {
            command: JobCommand::End { .. }
        }
    )
}

/// What a reviewer job's token is refused everything else with, after its
/// name and "may not".
pub(crate) const REVIEWER_ONLY: &str = "run anything but `yard job end` and `yard slot run`: a reviewer \
     job's token ends its own job and runs its builds only";

/// Whether a reviewer job's token may send `command`: `job end`, or `slot
/// run` and the take, claim and free it makes, each for its own job, which
/// yardd checks (`docs/design/pipeline.md`, section 2).
pub(crate) fn reviewer_may(command: &Command) -> bool {
    ends_a_job(command)
        || matches!(
            command,
            Command::Build(BuildCommand::Slot { .. }) | Command::Skill { .. }
        )
}

/// What a `--slot` helper job's token is refused everything else with,
/// after its name and "may not".
pub(crate) const HELPER_ONLY: &str = "write: a `--slot` helper job's token reads and runs its own \
     job's builds only, and its activation makes every write";

/// What the owner token is refused everything else with, after its name and
/// "may not".
pub(crate) const OWNER_TOKEN_ONLY: &str = "run anything but `yard job run`, `job wait`, `job output` and `job kill` on \
     its own jobs, `token rotate` and a role's reads: the owner token holds no role authority";

/// Whether the owner-held token may send `command`, under every `enforce`
/// value (identities.md, section 1; D-1211-1): its own helper jobs, the
/// rotate of itself, and the reads a role token has. Everything that
/// writes, ticket and board alike, is a role's or the console's.
pub(crate) fn owner_token_may(command: &Command) -> bool {
    use crate::cli::{LedgerCommand, PipelineCommand, SessionCommand};
    match command {
        Command::Job { command } => matches!(
            command,
            JobCommand::Run { .. }
                | JobCommand::Wait { .. }
                | JobCommand::Kill { .. }
                | JobCommand::Output { .. }
                | JobCommand::Log { .. }
        ),
        Command::Token { command } => matches!(command, TokenCommand::Rotate),
        Command::Ticket { command } => matches!(
            command,
            TicketCommand::Show(_)
                | TicketCommand::Template(_)
                | TicketCommand::List(_)
                | TicketCommand::Ready
        ),
        Command::Pipeline { command } => !matches!(command, PipelineCommand::Check { .. }),
        Command::Events(_)
        | Command::Status(StatusArgs {
            note: None,
            role: None,
            ..
        })
        | Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Check { .. },
        })
        | Command::Waits(_)
        | Command::Stats { .. }
        | Command::Flake { .. }
        | Command::Read(_)
        | Command::Wait(_)
        | Command::Archive { .. }
        | Command::Search(_)
        | Command::Query(_)
        | Command::Find(_)
        | Command::Skill { .. }
        | Command::Settings
        | Command::Export(ExportArgs {
            topic: Some(_),
            command: None,
            ..
        }) => true,
        Command::Milestone { command } => matches!(command, MilestoneCommand::List { .. }),
        Command::Page { command } => command.only_reads(),
        Command::Work { command } => matches!(command, WorkCommand::List),
        Command::Shelf { command } => matches!(command, ShelfCommand::Ls { .. }),
        Command::Role {
            command: RoleCommand::Mark { glyph, colour, .. },
        } => glyph.is_none() && colour.is_none(),
        Command::Commitment { command } => matches!(command, CommitmentCommand::List { .. }),
        Command::Lesson { command } => matches!(command, LessonCommand::List { .. }),
        Command::Ledger { command } => matches!(command, LedgerCommand::List { .. }),
        Command::Journal { command } => !matches!(command, JournalCommand::Add { .. }),
        Command::File { command } => {
            matches!(command, FileCommand::Get { .. } | FileCommand::Read { .. })
        }
        Command::Session { command } => matches!(
            command,
            SessionCommand::List { .. }
                | SessionCommand::Show { .. }
                | SessionCommand::Search { .. }
        ),
        Command::Activation { command } => matches!(
            command,
            ActivationCommand::Brief { .. }
                | ActivationCommand::List { .. }
                | ActivationCommand::Show { .. }
                | ActivationCommand::Cost { .. }
        ),
        _ => false,
    }
}

/// What a job's or a worker's token is refused `yard work edit` with, after
/// its name and "may not" (console-api.md, Channels).
pub(crate) const CHANNEL_EDITORS: &str =
    "edit a channel: only the owner, or a role that opened it, may";

/// Whether `command` is `yard work edit`.
pub(crate) fn edits_a_channel(command: &Command) -> bool {
    matches!(
        command,
        Command::Work {
            command: WorkCommand::Edit { .. }
        }
    )
}

/// Whether `command` sets a ticket's priority: `ticket priority`, or
/// `ticket new --priority`. A lane is refused it under every `enforce`
/// value (`docs/design/order.md`, section 2).
pub(crate) fn sets_priority(command: &Command) -> bool {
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
pub(crate) fn marks_fixes_main(command: &Command) -> bool {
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

/// Whether `command` files a ticket with a `host:` mark (`ticket new
/// --host`). A lane is refused it under every `enforce` value, as it is
/// `ticket mark` (`docs/design/identities.md`, section 3).
pub(crate) fn sets_host_mark(command: &Command) -> bool {
    matches!(
        command,
        Command::Ticket { command: TicketCommand::New(new) } if new.host.is_some()
    )
}

/// Whether `command` is a post to the lane: a note to the job doing a
/// ticket's work (`docs/design/harness.md` section 2).
pub(crate) fn notes_the_lane(command: &Command) -> bool {
    matches!(command, Command::Post(post) if post.to.iter().chain(&post.ask).any(|to| to == crate::store::LANE))
}

/// Whether the design added `command`: its row holds under every `enforce`
/// value. Every other command had a `warn` period.
pub(crate) fn always_applied(command: &Command) -> bool {
    // `ticket new --host` is `ticket mark` at filing: its row holds under
    // every `enforce` value, for every caller the table refuses.
    if sets_host_mark(command) {
        return true;
    }
    // A note to the lane reaches a running job as a message from yard
    // (`docs/design/harness.md` section 2): never a lane's, whatever
    // `enforce`. A lane's own post is refused in `Server::refuse`
    // (console-api.md, The board, "Who may post").
    if notes_the_lane(command) {
        return true;
    }
    // New with t-1562: a job edits no channel, whatever `enforce`.
    if edits_a_channel(command) {
        return true;
    }
    matches!(
        command,
        Command::Outside { .. }
            | Command::Token { .. }
            | Command::Owner { .. }
            | Command::Repo { .. }
            | Command::Edit(_)
            | Command::Push { .. }
            | Command::Backup { .. }
            | Command::State { .. }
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
            | Command::Gh(_)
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
            // New with t-1188: a role withdraws only its own question, so a
            // forged `--by` is refused whatever `enforce`, as an owner's
            // card is not another role's to remove.
            | Command::Card(crate::cli::CardArgs {
                command: crate::cli::CardCommand::Withdraw { .. }
            })
            // New with marks: its row holds under every `enforce` value.
            | Command::Role { .. }
            | Command::File { .. }
            // New with the journal (roles.md, section 10): a lane or a
            // stranger never reads a role's lines, whatever `enforce`.
            | Command::Journal { .. }
            // New with the shelf (console-api.md, The channel's shelf).
            | Command::Shelf { .. }
            // New with standing reports (console-api.md).
            | Command::Report { .. }
            // New with entries (roles.md, section 2d).
            | Command::Entry { .. }
            // New with the stand-up (roles.md, section 4).
            | Command::Ledger { .. }
            // New with status notes (t-1181): starting one holds under
            // every `enforce` value.
            | Command::Status(StatusArgs { note: Some(_), .. })
            // New with search and query (roles.md, section 10): the same.
            | Command::Search(crate::cli::SearchArgs { .. })
            | Command::Query(_)
            | Command::Page { .. }
            | Command::Find(_)
            // New with the skills pack (skills.md): the same.
            | Command::Skill { .. }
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
                    | ActivationCommand::Resume { .. }
                    | ActivationCommand::Stop { .. }
                    | ActivationCommand::CompactNote
                    | ActivationCommand::Restore
                    | ActivationCommand::Restored { .. }
                    // New with declared ends and a park's wait on a ticket (roles.md
                    // section 3; D-1156-1, D-1174-1).
                    | ActivationCommand::End { .. }
            }
    )
}

#[cfg(test)]
mod tests;
