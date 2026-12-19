//! The store: the SQLite database and the only code that touches SQL.
//!
//! Each table group has its own file with its row types and its `impl Store`
//! block. The schema lives in `migrations/`, applied in name order at open.
//!
//! Edit it for: A schema change: add one file to `migrations/` and nothing
//! else. `build.rs` lists them in name order at compile time, so there is no
//! list to edit (see the Migrations section of `docs/contracts.md`).

mod activations;
pub mod alerts;
mod archive;
mod backup_copy;
mod backup_events;
mod baseline;
mod blocks;
mod board_search;
pub use board_search::{TicketHit, TopicHit, board_words};
mod brief_facts;
mod builds;
pub mod cards;
mod claims;
mod close_now;
pub use close_now::CloseDone;
mod commitments;
mod conditions;
mod cpu_readings;
mod decision_life;
pub use decision_life::{
    AnswerSubject, BEFORE_LIVES, DECISION_CONFIRMED, DECISION_ENDED, DECISION_USED, FOR_HEADLINE,
    KeepItem, Life, LifeEvent, LifeState, OLD_RECORDS_HEADLINE, ONCE_DAYS, SessionRecord, Terms,
};
mod decisions;
mod descriptions;
mod dispatch_stops;
pub use dispatch_stops::{DispatchStop, STOPPED as DISPATCH_STOPPED, error_key, stopped_why};
mod events;
mod experiment;
mod files;
mod finding_causes;
pub use finding_causes::{CauseReason, CauseSet};
mod filings;
pub use filings::{FLAKY_TITLE, FlakeLine, Quarantine, TRIAGE_ASKED};
mod flakes;
mod github_calls;
mod guard;
mod handoffs;
mod helpers;
mod host_serving;
pub use host_serving::{SERVES_NONE_AFTER_MS, serves_none_condition, serves_none_host};
mod host_workers;
mod import;
mod improve;
mod main_fixes;
pub use main_fixes::{MAIN_FIX_FILED, MAIN_FIX_NOTED, MainFix};
pub mod reviewer_forms;
pub use improve::{IMPROVE_LABEL, ImprovePeriod, SHARED_WORDS, normal_words, shared_run};
mod issue_sync;
mod journal;
mod lessons;
pub mod major;
mod marks;
mod merge_holds;
mod model_pins;
pub use merge_holds::{MergeHold, TICKET_MERGE_HOLD};
pub use model_pins::ModelPin;
mod milestones;
pub use milestones::{MILESTONE_RANKED, MilestoneRow, Ranked, series_label};
#[cfg(test)]
mod migration_checks;
mod overrides;
mod owner;
mod owner_said;
mod park_offers;
mod parks;
mod pause;
mod permissions;
pub use permissions::{Asked, ExpiredWhy, PermissionAsk, PermissionRequest};
mod fuel;
mod passes;
mod pickups;
mod pictures;
pub mod pipeline_stats;
mod posts;
mod push;
mod question_card;
mod quota;
mod reach;
mod store_lock;
#[cfg(test)]
pub(crate) use store_lock::held_elsewhere;
mod reactions;
mod read_only;
mod receipts;
mod reloads;
mod review_trust;
mod reviews;
mod roles;
mod rounds;
mod runs;
mod search;
mod sends;
mod service;
mod session_log;
mod session_read;
mod shelf;
pub use shelf::{ShelfItem, ShelfKind, ShelfPut};
mod severity;
mod supersede;
#[cfg(test)]
mod template;
pub use session_log::{SessionEvent, SessionRun};
pub use session_read::{RunFilter, SessionHit, SessionReader};
mod lane_sessions;
pub use lane_sessions::{LanePlace, LaneSession, lane_key};
mod sessions;
mod settings;
pub use sessions::{Compaction, Correction, RoleSession, Write, WriteKind};
pub use settings::{ADMIN, SettingEvent, SettingRow, holds as holds_settings};
mod slots;
mod split;
pub use split::{TICKET_SPLIT, TICKET_WHOLE, split_faults};
mod stale_parks;
mod standing;
mod standup;
mod stop_notice;
mod summaries;
pub use standing::STANDING_RESTORE_LINE;
pub use standup::{
    ChangeOp, FigureOf, LedgerEntry, LessonChange, Measured, Outcome, ProposedLesson, REPO_FIGURES,
    ROLE_FIGURES, SUMMARY_MAX_BYTES, number, standup_line, standup_name,
};
mod hand_verdicts;
mod tickets;
mod tokens;
mod tools;
pub use tools::{JobOnTools, ToolsMove, ToolsWanted};
mod triage;
mod verdicts;
pub use verdicts::{Forgave, VERDICT_MASKED, VERDICT_POSTED, VerdictMeasures};
mod waits;
mod wal;
mod workflow_edits;
mod workflow_question;
mod works;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::Type;
use rusqlite::{Connection, Row, Transaction, TransactionBehavior};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ports::clock::Clock;
use crate::types::{TicketId, Timestamp};

pub use activations::{
    ATTACH_STALE_SECS, Activating, Activation, ActivationState, EndReason, Ended, Exit, Started,
    WAKE_ON_FORMS, WakeOn,
};
pub use archive::{ARCHIVE_HITS, ArchiveHit, ArchiveRow};
pub(crate) use backup_copy::pre_migration_copy_time;
pub use backup_copy::{PRE_MIGRATION_KEEP, copy_stem, gunzip_copy, gzip_copy, hourly_copy_time};
pub use backup_events::BackupPushed;
pub use blocks::{BlockedReport, BlockedStat};
pub use brief_facts::EarlierActivation;
pub use builds::{BUILD_DAYS, Pair, RepoHostBuilds};
pub use claims::{Claim, Held, MergeLockKeeper};
pub use commitments::{
    Commitment, CommitmentState, TEXT_MAX_BYTES, TRIGGER_FORMS, Trigger, YARDD, age_words,
    days_from_civil, format_at, format_stamp, parse_at, parse_day, parse_stamp, stamp_before,
};
pub use conditions::{
    OpenCondition, WaitStat, harness_condition, harness_host, release_cleared, release_condition,
    release_headline,
};
pub use cpu_readings::{CPU_READING_DAYS, CpuPressure};
pub use decisions::{
    Decision, DecisionKind, Proof, RoleDecision, Ruled, Standing, round_limit_acknowledgement,
};
pub use events::EventRow;
pub use experiment::{
    CACHE_LIFETIME_MS, CostDay, LateWake, Miss, MissDay, MissKind, QualityDay, RulingRounds,
    SessionCompactions, SessionDay, SpecGapMiss,
};
pub use files::{
    BLOCKED_EVERY_MS, CHUNK_MAX_BYTES, FILE_ADDED, FILE_BLOCKED, FILE_NAME_MAX, FILE_REMOVED,
    FILES_PER_POST, FileKind, FileLimits, FilePart, FileRow, Purge, PurgeHash, UPLOAD_WAIT_MS,
    clean_name, files_report, kind_of, sync_files,
};
pub use flakes::{CAPTURE_FILED, ISSUE_REOPENED, QUIET, SightingHeld, TICKET_REOPENED};
pub use fuel::{Fuel, reset_words};
pub use github_calls::GithubCall;
pub use handoffs::{
    AUTHOR_NODES, CONFIGURED_FORM, Handoff, JOB_ENDED, QUESTION_KINDS, SESSION_NODES,
    earlier_handoffs_section, finding_key, form, node_of, reviewer_claims, validate,
};
pub use helpers::{CANCELLED, Delegated, Helper};
pub use host_workers::HostWorker;
pub use import::{FromLabels, GATE_BODY, IMPORT_BY, ImportedText, ImportedTicket, TicketNote};
pub use issue_sync::Published;
#[cfg(test)]
pub(crate) use journal::tests as journal_tests;
pub use journal::{JOURNAL_TEXT_MAX, JournalFilter, JournalLine, session_of};
pub use lessons::{
    ALWAYS_HEADING, Lesson, LessonKind, Matched, NewLesson, SCOPE_FORMS, Scope, Subject,
    SubjectKind, Wake, always_part_len, render_always,
};
pub use major::{
    DecisionRef, DecisionStanding, DecisionVerdict, conditions, reads_at, verdict_line,
};
pub use marks::{MARK_CHANGED, MARKS_JSON, Mark, MarkChange, MarkSet, RoleMark, mark_set};
pub use overrides::{
    OVERRIDE_RAN, OverrideRequest, RanScope, denied_command, open_denied_park, pending_override,
    pushed_source, ran_allowed, refused_twice,
};
pub use owner::{Challenge, Consumed, MAX_CHALLENGES, OwnerAnswer, OwnerCredential, Session};
pub use owner_said::{
    DECISION_RETRACTED, OwnerSaid, Retraction, SAID_AT_SLACK_MS, SessionAnswer, parse_said_at,
};
pub use parks::{
    BUILD_CLEARED, LaneMove, PARK_BUNDLED, PARK_MOVED, PARKED_SAVE_FAILED, Park, ParkMoves,
    ParkRouting, WIP_FAILED, WIP_SAVED, is_annotation, is_stop_event, is_wip, last_record,
    open_stop,
};
pub use passes::Pass;
pub use pause::Pause;
pub use pickups::Pickup;
#[cfg(test)]
pub use pictures::samples as picture_samples;
pub use pictures::{
    PICTURE_CLEARED, PICTURE_MAX_BYTES, PICTURE_SET, Picture, PictureSet, PictureType,
    check_picture, too_large as picture_too_large,
};
pub use posts::{
    BETWEEN_PAGE, BetweenPage, DmMarks, HEADLINE_MAX, MAIN_GREEN_HEADLINE, MAIN_RED_HEADLINE,
    NewPost, OWNER, Post, PostActivation, PostFilter, PostKind, QuestionBody, QuestionDiff,
    QuestionOption, Silent, Topic, Unstarted, check_headline, check_title, first_line,
    fit_headline, headed, outside_comments_headline, post_activations, red_main_title,
    replaced_text_headline, resolves,
};
pub use push::{PUSH_FAILED, PUSH_REMOVED, PUSH_SUBSCRIBED, PushDevice, PushSwitches};
pub use question_card::{ANSWER_MAX_BYTES, CardAnswer, QuestionCard};
pub use quota::QuotaReading;
pub use reach::{NewReach, Reach, ReachKind, RepoDecision, RepoDecisionState};
pub use reactions::{AGREE, NOT_ONE_EMOJI, ReactionGroup, WINDOW_MS, check_emoji};
pub use receipts::{ReceiptKey, command_hash};
pub use review_trust::{
    REVIEW_ASKED_AGAIN, REVIEW_PASS_FENCED, REVIEW_RECEIPT, REVIEW_RECEIPT_REFUSED, REVIEW_WORKER,
    Receipt, ReceiptAnswer, ReviewAnswer, Trust, is_review_note, is_review_record,
    may_write_review_record, record_actor,
};
pub use reviews::{Cause, Causes, FINDING_DEFERRED, Finding, FindingState, ReviewKind, Verdict};
pub use roles::RoleStatus;
pub use rounds::{ParkStat, RoundsReport};
pub use runs::{Job, LOST_ON_REGISTER, LOST_UNREAD, NOT_STARTED, Run, Spent, TokenSum};
pub use search::{
    IDENTITY_TABLES, JOURNAL_VIEW, QUERY_ROWS, QUERY_TABLES, QUERY_TIME, QueryRows, QueryTable,
    SEARCH_KINDS, SEARCH_LIMIT, SearchFilter, SearchHit,
};
pub use sends::{
    LANE, MESSAGE_DELIVERED, QueuedSend, RunningJob, author_side, frame, takes_decisions,
};
pub use service::{
    BrakeSpend, JobCostMedians, MainChange, MergedSpend, RepoSpends, Spend, UnfinishedJob,
};
pub use severity::{Marks, Severity};
pub use slots::{Caps, SlotHold};
pub use summaries::{Pressed, SummaryEnd, SummaryJob, SummaryLimits, SummaryView, cut};
pub use tickets::{
    Effective, HOLD_MAIN, HOLD_RELEASE, Hold, Milestones, Moved, NewTicket, PRIORITY_WHY_MAX,
    RETURNED, TICKET_BODY_CHANGED, TICKET_EDITED, TICKET_FIXES_MAIN, TICKET_MARKED,
    TICKET_NOT_HARNESS, TICKET_RETURNED, TICKET_RUN_MARKED, Ticket, TicketEdit, TicketKind,
    TicketState, UNKNOWN_FILER, mark_bar, run_bar,
};
pub use tokens::{NewToken, Revoke, Token};
pub use triage::{TriageFacts, Untriaged, WorkFacts};
pub use waits::{HeldReport, HeldStat, OpenWait, Reason, WaitRow, Waiting, YarddRun};
pub use workflow_edits::{BranchHeads, CLOSE_HELD, PUSH_HELD, ParkCommit};
pub use works::{NewWork, Work};

/// Every migration as `(name, sql)`, in name order: each file in
/// `migrations/`, listed by `build.rs`. The `migrations` table records which
/// names have run. Add a file named `<YYYYMMDDHHMM>_<slug>.sql` (UTC); never
/// edit one that has merged. Squash when more than 50 follow `0000_baseline`,
/// or on request: rewrite `0000_baseline.sql` as a fresh store's schema and
/// seed rows, delete the files it now holds and list them under a new
/// `## squash` line in `migrations/replaced.txt`; replace the `testdata/pre_squash*`
/// fixtures with ones the build before writes (contracts.md, Migrations).
const MIGRATIONS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// The part of a migration SQL cannot say, run in its transaction right
/// after its SQL: by the migration's name.
fn data_step(tx: &Transaction<'_>, name: &str, now: Timestamp) -> Result<(), StoreError> {
    match name {
        baseline::BASELINE => {
            baseline::set_generation(tx, baseline::squashes().len())?;
            blocks::start_record(tx, now)
        }
        _ => Ok(()),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "yardd{} owns the store {}: it is the one writer, so run this without --direct, \
         or stop yardd first",
        .pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
        .path.display()
    )]
    Owned {
        path: std::path::PathBuf,
        pid: Option<u32>,
    },
    #[error(
        "another process has the store {} open for writing, such as a `yard --direct` command: \
         wait for it to end, then start yardd",
        .path.display()
    )]
    OpenElsewhere { path: std::path::PathBuf },
    #[error("the store's owner lock {} cannot be used: {source}", path.display())]
    OwnerLock {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the backup before a migration could not be made in {}: {source}", path.display())]
    PreMigrationBackup {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error(
        "the database {} has a migration pending: open it with yardd or the yard CLI first, which keep a copy",
        .0.display()
    )]
    MigrationPending(std::path::PathBuf),
    #[error("the database could not be put in WAL mode (journal mode is {0})")]
    NotWal(String),
    #[error(
        "the database is older than migration 0000_baseline ({0}): open it first with a build from before the squash, then with this one"
    )]
    BeforeBaseline(String),
    #[error("the database has migration {0} applied, which this build does not know: it is newer")]
    UnknownMigration(String),
    /// A ticket's event row that does not parse, read by a brake or a stop
    /// (t-1090).
    #[error("ticket {ticket}'s event {seq} ({name}) cannot be read: {source}")]
    BadEvent {
        ticket: TicketId,
        seq: i64,
        name: String,
        source: serde_json::Error,
    },
    #[error("ticket {0} does not exist")]
    NoTicket(TicketId),
    #[error("ticket {0} is closed")]
    Closed(TicketId),
    #[error("ticket {ticket} is blocked by {}", list(.by))]
    Blocked { ticket: TicketId, by: Vec<TicketId> },
    #[error("ticket {0} is held: `yard ticket hold {0} --clear` lifts it")]
    Held(TicketId),
    #[error("ticket {ticket} is claimed by {holder} until {}", .expires_at.0)]
    AlreadyClaimed {
        ticket: TicketId,
        holder: String,
        expires_at: Timestamp,
    },
    #[error("ticket {ticket} cannot be blocked by {by}: {by} already waits on {ticket}")]
    Cycle { ticket: TicketId, by: TicketId },
    #[error("{holder} no longer holds the claim on ticket {ticket}")]
    ClaimLost { ticket: TicketId, holder: String },
    #[error("finding {finding} is not an open finding of ticket {ticket}")]
    NotOpen {
        ticket: TicketId,
        finding: crate::types::FindingId,
    },
    #[error("{reason}")]
    Refused { ticket: TicketId, reason: String },
    /// An owner answer recorded in session, or its retraction, refused.
    #[error("{0}")]
    OwnerSaid(String),
    #[error(
        "\"{0}\" is not a name: use lowercase letters, digits, hyphens and underscores, starting with a letter"
    )]
    BadName(String),
    #[error("all names everyone, so it cannot be a sender")]
    ReservedSender,
    #[error("the body is blank")]
    BlankPost,
    #[error("--major, --reach, --repo, --doc, --doc-ticket and --replaces are for a decision only")]
    ReachNotDecision,
    #[error("{0}")]
    ReachRefused(String),
    #[error("post {0} does not exist")]
    NoPost(i64),
    #[error("an answer must name the question it replies to, with --reply-to")]
    AnswerWithoutQuestion,
    #[error("post {0} is not a question, so an answer cannot reply to it")]
    NotAQuestion(i64),
    #[error("open questions are questions: no other kind can be filtered as open")]
    OpenNotQuestion,
    #[error("post {0} is in no topic: a topic starts at a root post")]
    NotInTopic(i64),
    #[error("thread {0} is settled already: its question is answered or yardd resolved it")]
    Settled(i64),
    /// A post into a topic written against a stale read: `newer` are the
    /// topic's posts after `seen`, `newest` the topic's newest post.
    #[error("newer posts since {seen}; read them and post again with --seen {newest}")]
    Stale {
        seen: i64,
        newest: i64,
        newer: Vec<Post>,
    },
    /// A `--seen` that names no post of the topic, or is on a root post.
    #[error("{0}")]
    BadSeen(String),
    #[error("{name} is not a party to topic {topic}, so cannot write in it")]
    NotAParty { name: String, topic: i64 },
    #[error("a post in topic {topic} by this sender goes to {derived}, not {given}")]
    WrongAddressee {
        given: String,
        derived: String,
        topic: i64,
    },
    #[error("name who the post is for, with --to")]
    NoAddressee,
    #[error("only yardd writes a post of kind due, when a commitment fires")]
    DueByPost,
    #[error("only yardd writes a post of kind park, when a ticket parks")]
    ParkByPost,
    #[error("only yardd writes a post of kind permission, when a role's session asks the owner")]
    PermissionByPost,
    #[error("permission request {0} does not exist")]
    NoPermission(i64),
    /// The request was answered or expired already (D-283-1, 3).
    #[error("permission request {0} is answered or expired already")]
    PermissionAnswered(i64),
    /// A board rule of threads with several members refused the post.
    #[error("{0}")]
    Board(String),
    /// A picture was refused: `code` is `type`, `size` or `dimensions`.
    #[error("{reason}")]
    Picture { code: &'static str, reason: String },
    /// A file was refused: `code` is `kind`, `size`, `files` or `missing`.
    #[error("{reason}")]
    File { code: &'static str, reason: String },
    /// A shelf write was refused (console-api.md, The channel's shelf):
    /// `code` is `ref`, `title`, `duplicate`, `work` or `missing`.
    #[error("{reason}")]
    Shelf { code: &'static str, reason: String },
    /// `files/` beside the database could not be read or written.
    #[error("files: {0}")]
    Files(String),
    #[error("\"{0}\" is not a trigger; the forms are: {forms}", forms = commitments::TRIGGER_FORMS)]
    BadTrigger(String),
    #[error("{0} is not in the future: act now instead")]
    PastTime(String),
    #[error("{role} has {cap} open commitments, the cap: mark one done or drop it first")]
    CommitmentCap { role: String, cap: u32 },
    /// A limit on repeating commitments (roles.md section 2a) refused it.
    #[error("{0}")]
    Repeat(String),
    /// `done` on a commitment with a time trigger that has not fired
    /// (roles.md section 2a).
    #[error("{0}")]
    NotFired(String),
    #[error("the text is blank")]
    BlankCommitmentText,
    #[error("the text is {0} bytes; at most {max} are allowed", max = commitments::TEXT_MAX_BYTES)]
    CommitmentTextTooLong(usize),
    #[error("commitment C-{0} does not exist")]
    NoCommitment(i64),
    #[error(
        "commitment C-{id} is {state}: only an open or fired one can be marked done or dropped"
    )]
    CommitmentNotLive { id: i64, state: String },
    #[error("\"{0}\" is not a scope; the forms are: {forms}", forms = lessons::SCOPE_FORMS)]
    BadScope(String),
    #[error(
        "\"park:{0}\" names no park reason; the reasons are: {reasons}",
        reasons = lessons::park_reasons().join(", ")
    )]
    BadParkReason(String),
    #[error("name at least one scope with --scope")]
    NoScope,
    #[error("the scope always cannot be combined with another scope")]
    AlwaysWithOthers,
    #[error(
        "\"{0}\" is not evidence: name a post P-<id>, an event E-<seq>, a miss M-<id>, an \
         activation A-<id>, a journal line J-<id> or a refusal R-<id>"
    )]
    BadEvidence(String),
    #[error("evidence {0} does not exist")]
    NoEvidence(String),
    /// `yard host resume` named no dispatch stop in force.
    #[error("{0}")]
    NoDispatchStop(String),
    #[error("a command lesson holds its command in a code span: `like this`")]
    NoCodeSpan,
    #[error("the text is blank")]
    BlankLessonText,
    #[error("the text is {0} bytes; at most {max} are allowed", max = commitments::TEXT_MAX_BYTES)]
    LessonTextTooLong(usize),
    #[error("a lesson is one paragraph on one line: the text has a line break")]
    LessonTextLines,
    #[error("lesson L-{0} does not exist")]
    NoLesson(i64),
    #[error("lesson L-{0} is retired: only a live lesson can be replaced, rescoped or retired")]
    LessonNotLive(i64),
    #[error("lesson L-{id} is {owner}'s, not {role}'s")]
    NotOwnLesson {
        id: i64,
        role: String,
        owner: String,
    },
    #[error(
        "lessons_always_max_bytes is {max}: the always part of a brief is {size} bytes now and \
         would be {with} bytes with this one; retire or narrow one first"
    )]
    AlwaysBudget {
        max: usize,
        size: usize,
        with: usize,
    },
    #[error(
        "\"{0}\" is not a subject: write topic:<id>, post:<id>, park:<seq>, due:<id> or improve"
    )]
    BadSubject(String),
    #[error("event E-{0} is not a parked event")]
    NoParkEvent(i64),
    #[error("no activation A-{0}")]
    NoActivation(i64),
    #[error("no session S-{0}")]
    NoSession(i64),
    #[error("journal line J-{0} does not exist")]
    NoJournalLine(i64),
    /// A journal rule refused the call (roles.md, section 10).
    #[error("{0}")]
    Journal(String),
    /// `yard search` or `yard query` refused or stopped the call
    /// (roles.md, section 10, Looking things up).
    #[error("{0}")]
    Lookup(String),
    /// `yard milestone rank` refused (console-api.md, Amendment 25).
    #[error("{0}")]
    Milestone(String),
    /// The session log's readers (harness.md section 3) refused the call.
    #[error("{0}")]
    SessionRefused(String),
    /// `yard set` refused: the value is out of bounds, fails the load
    /// check, or was set by admin (`docs/design/settings.md`).
    #[error("{0}")]
    SettingRefused(String),
    /// An activation or topic attach rule refused the call.
    #[error("{0}")]
    Activation(String),
    /// The decision guard refused a decision (roles.md section 5).
    #[error("{0}")]
    UnreadDecisions(String),
    #[error("\"{0}\" is not a kind of miss: context or commitment")]
    BadMissKind(String),
    #[error("say why, with --why")]
    BlankWhy,
    #[error("\"{0}\" is not a day: write YYYY-MM-DD")]
    BadDay(String),
    #[error("a count cannot be negative")]
    NegativeCount,
    #[error("{0} is not a role: the roles are surveyor, flywheel and switchyard")]
    UnknownRole(String),
    #[error("say what the role is doing: --doing is blank")]
    BlankDoing,
}

fn list(tickets: &[TicketId]) -> String {
    let names: Vec<String> = tickets.iter().map(TicketId::to_string).collect();
    names.join(", ")
}

/// The one handle on the database. Every method is one transaction.
pub struct Store {
    conn: Connection,
    /// Which store this is in the process: what tells two stores in memory
    /// apart, which have no file ([`Store::gate_key`]).
    instance: u64,
    clock: Arc<dyn Clock>,
    /// A job end, and events, waiting for the next write fenced by its
    /// ticket's claim.
    ending: std::cell::RefCell<runs::Pending>,
    /// Whether the job runner that starts activations is up, as the
    /// dispatcher last said: an alert to a role it cannot start is not
    /// reachable through an activation ([`Store::set_runner_up`]).
    runner_up: std::cell::Cell<bool>,
    /// Whether the post being written keeps configured host names: set
    /// around an alert whose subject is the hosts.
    keep_hosts: std::cell::Cell<bool>,
    /// Whether the post being written keeps out of the standing topics
    /// ([`Store::outside_standing`]).
    no_standing: std::cell::Cell<bool>,
    /// Who takes each park: from config in `yardd` and the CLI.
    routing: ParkRouting,
    /// Each repo's `environment_hints`, added to the park of its tickets.
    hints: std::collections::BTreeMap<String, Vec<crate::config::EnvironmentHint>>,
    /// The `[forms.<name>]` of config: what a job node's configured form
    /// checks a `yard job end` against.
    forms: std::collections::BTreeMap<String, crate::conductor::pipeline_load::FormSpec>,
    /// Each repo's `split_lines`: what a questions job's `estimate` is held
    /// against at `yard job end` (pipeline.md, "Splitting a big ticket").
    split_lines: std::collections::BTreeMap<String, u32>,
    /// The redactor every board post's body and headline go through on
    /// write (descriptions.md, section 4): from config in `yardd` and the
    /// CLI; a store opened without it redacts nothing.
    redactor: Option<crate::ports::github::redact::Known>,
    /// The GitHub tokens yardd holds now, which the redactor removes too:
    /// set where yardd writes a post for a caller that may have asked
    /// for one.
    held: Option<crate::ports::github::live::TokenCache>,
    /// The hosts whose claims (`run@<host>`) take only tickets marked for
    /// them whose text came from inside the team (identities.md section 3).
    /// [`Store::claim`] holds a claim to it inside its transaction. Empty
    /// for a store that claims for no host.
    only_marked: std::collections::BTreeSet<String>,
    /// How yardd reads a remote branch's head with its own token, to
    /// release a `workflow_edit` park: none in a store opened elsewhere.
    branch_heads: Option<workflow_edits::BranchHeads>,
    /// The tools repo (`[tools] repo`): a merge into it asks for a deploy.
    tools_repo: Option<String>,
    /// The config in force as of the last read of the stored settings that
    /// succeeded, kept for a read that fails after it (settings.md).
    pub(crate) last_settings: std::cell::RefCell<Option<Box<crate::config::Config>>>,
    /// The activation whose token this request carries, and its role: the
    /// posts that role writes are stamped with it (D-170-1, 1).
    activation: Option<(i64, String)>,
    /// The name the request's actor resolves to (`flywheel`, `owner`,
    /// `admin`, `lane:t-1`), set where yardd serves a call; `None` in a
    /// store opened by the CLI itself, whose caller is not known. Pick-ups
    /// by the caller are recorded for it (console-api.md, ticket 23).
    caller: Option<String>,
    /// The job key the caller's token was minted for, when it names one:
    /// what a lane's reads of the session log are held to (harness.md
    /// section 3).
    caller_job: Option<String>,
    /// The `[quota]` keys a condition's detail reads readings with: their
    /// floors and how old a feed reading may be (models.md section 3).
    quota: crate::config::Quota,
    /// `[owner] once_days`: how long a topic's `once` record, or a pending
    /// one, holds from when it was written.
    once_days: i64,
    /// The shared owner lock a writer other than `yardd` holds while this
    /// store is open, so `yardd` cannot start beside it (t-745).
    share: Option<store_lock::Share>,
    /// Activations this run of `yardd` saw still running: a job that ends
    /// `lost` later was not cut off by the start (D-1114-1, 2). Cleared when
    /// a run starts.
    seen_running: std::cell::RefCell<std::collections::BTreeSet<i64>>,
}

/// A number no other store of this process has.
pub(crate) fn next_instance() -> u64 {
    static INSTANCES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    INSTANCES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Store {
    /// Open, or create, the database file in WAL mode. A fresh store gets
    /// its schema; one with a migration pending is refused and left as it
    /// was, since only [`Store::open_backed_up`] writes the copy a migration
    /// is promised (deploy/INSTALL.md).
    pub fn open(path: &Path, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        #[cfg(test)]
        template::seed(path, clock.now());
        // Checked read-only before `connect`, which would switch a store in
        // rollback-journal mode to WAL for good.
        if path.metadata().is_ok_and(|meta| meta.len() > 0) {
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
            let peek = Connection::open_with_flags(path, flags)?;
            peek.busy_timeout(wal::BUSY_WAIT)?;
            if migration_pending(&peek, MIGRATIONS, &baseline::squashes())? {
                return Err(StoreError::MigrationPending(path.to_path_buf()));
            }
        }
        Store::prepare(Store::connect(path)?, clock)
    }

    /// [`Store::open`], but when a migration is pending (folding the records
    /// of the migrations `0000_baseline` replaced counts) it first writes a `VACUUM INTO` copy of the
    /// database to `backup_dir`, named `yard-before-<last applied
    /// migration>-<UTC time>.db`, so the binary that wrote the store can be
    /// put back. A
    /// fresh store has nothing to copy. Fails, leaving the store as it was,
    /// when the copy cannot be written.
    pub fn open_backed_up(
        path: &Path,
        clock: Arc<dyn Clock>,
        backup_dir: &Path,
    ) -> Result<Store, StoreError> {
        #[cfg(test)]
        template::seed(path, clock.now());
        let conn = Store::connect(path)?;
        if copy_name(&conn, MIGRATIONS, &baseline::squashes())?.is_none() {
            return Store::prepare(conn, clock);
        }
        // Two openers can both see the migration pending. One lock covers the
        // check, the copy and the migration, so the second finds it applied
        // and leaves the first's copy alone.
        let error = |source| StoreError::PreMigrationBackup {
            path: backup_dir.to_path_buf(),
            source,
        };
        std::fs::create_dir_all(backup_dir).map_err(error)?;
        let lock = std::fs::File::create(backup_dir.join("yard-upgrade.lock")).map_err(error)?;
        lock.lock().map_err(error)?;
        back_up_before_migrating(&conn, MIGRATIONS, backup_dir, clock.now())?;
        // The lock is released when `lock` drops, after the migration.
        Store::prepare(conn, clock)
    }

    /// [`Store::open_backed_up`] with the database and backup directory the
    /// config names: how `yardd` and the CLI open the live store.
    pub fn open_configured(
        config: &crate::config::Config,
        clock: Arc<dyn Clock>,
    ) -> Result<Store, StoreError> {
        let share = store_lock::share(&config.database)?;
        let mut store = Store::open_backed_up(&config.database, clock, &config.service.backup_dir)?;
        store.share = share;
        // Who gets each alert, as `yard set` left it
        // (`docs/design/settings.md`).
        let routing = match store.settings()?.iter().any(|row| row.ignored.is_none()) {
            false => config.park_routing(),
            true => routed(config, &store)?,
        };
        let store = store
            .try_with_routing(routing)?
            .with_environment_hints(config)
            .with_forms(config)
            .with_redactor(crate::ports::github::redact::Known::from_config(config))
            .with_tools_repo(config.tools.as_ref().map(|tools| tools.repo.clone()))
            .with_quota(config.quota.clone())
            .with_once_days(config.owner.once_days)
            // Until a caller that hears the workers says otherwise, a host
            // that runs through a worker is taken to take only marked
            // tickets, as `dispatcher::only_marked` takes one not heard from.
            .with_only_marked(
                config
                    .hosts
                    .keys()
                    .filter(|host| config.remote(host))
                    .cloned()
                    .collect(),
            );
        store.route_backfilled()?;
        store.alert_old_records()?;
        store.seed_milestones(&config.milestones())?;
        Ok(store)
    }

    fn connect(path: &Path) -> Result<Connection, StoreError> {
        // A new store is made 0600, which its `-wal` and `-shm` files copy,
        // so it is `yard`'s alone even outside its 0700 directory
        // (deploy/INSTALL.md, paths and modes). One that exists keeps its
        // mode, and a directory that is missing or closed is left to SQLite
        // to report.
        {
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path);
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(wal::BUSY_WAIT)?;
        wal::into_wal(&conn)?;
        // A test store never outlives an OS crash (template.rs).
        #[cfg(test)]
        conn.pragma_update(None, "synchronous", "OFF")?;
        Ok(conn)
    }

    /// A private database in memory, for tests.
    pub fn in_memory(clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        Store::prepare(Connection::open_in_memory()?, clock)
    }

    fn prepare(conn: Connection, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        let store = Store::bare(conn, clock)?;
        store.migrate()?;
        Ok(store)
    }

    /// A store over `conn` as it is: nothing migrated, nothing written.
    fn bare(conn: Connection, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let store = Store {
            conn,
            instance: next_instance(),
            clock,
            ending: Default::default(),
            seen_running: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            no_standing: std::cell::Cell::new(false),
            routing: ParkRouting::default(),
            hints: Default::default(),
            forms: Default::default(),
            split_lines: Default::default(),
            redactor: None,
            held: None,
            only_marked: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            quota: Default::default(),
            once_days: i64::from(decision_life::ONCE_DAYS),
            share: None,
        };
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        self.migrate_with(MIGRATIONS)
    }

    /// Fold the records of the migrations the baseline replaced into one of
    /// it, then apply in name order each migration not recorded, each in its
    /// own transaction with its record. A recorded name not in `migrations` is
    /// refused.
    fn migrate_with(&self, migrations: &[(&str, &str)]) -> Result<(), StoreError> {
        // Most opens find nothing to do: see that without the write lock,
        // which every open would otherwise queue for once per migration.
        if self.migrated(migrations)? {
            return Ok(());
        }
        self.fold(migrations, &baseline::squashes())?;
        for (name, sql) in migrations {
            let tx = self.transaction()?;
            // Checked under the write lock in every transaction, so a newer
            // build that commits between two of ours is seen before we apply
            // anything more.
            refuse_unknown(&tx, migrations)?;
            let applied: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)",
                [name],
                |row| row.get(0),
            )?;
            if !applied {
                tx.execute_batch(sql)?;
                data_step(&tx, name, self.now())?;
                tx.execute(
                    "INSERT INTO migrations (name, applied_at) VALUES (?1, ?2)",
                    rusqlite::params![name, self.now().0],
                )?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Whether every one of `migrations` is recorded and no other is, read
    /// in one deferred transaction, which takes no write lock.
    fn migrated(&self, migrations: &[(&str, &str)]) -> Result<bool, StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
        let recorded: i64 =
            tx.query_row("SELECT COUNT(*) FROM migrations", [], |row| row.get(0))?;
        // Equal counts with none unknown means each known name is recorded.
        // A baseline of an earlier squash still has folding to do.
        let squashed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)",
            [baseline::BASELINE],
            |row| row.get(0),
        )?;
        Ok(
            usize::try_from(recorded).is_ok_and(|count| count == migrations.len())
                && refuse_unknown(&tx, migrations).is_ok()
                && (!squashed || baseline::generation(&tx)? >= baseline::squashes().len()),
        )
    }

    /// Create the `migrations` table when it is missing, and fold the records
    /// of the migrations `squashes` replaced into one of the baseline. A store
    /// with tables and no `migrations` table predates recording migrations by
    /// name, so is older than the baseline: refused.
    fn fold(&self, migrations: &[(&str, &str)], squashes: &[Vec<&str>]) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let tracked: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
            [],
            |row| row.get(0),
        )?;
        if !tracked {
            let tables: i64 =
                tx.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
            if tables > 0 {
                return Err(StoreError::BeforeBaseline(
                    "it does not record its migrations by name".to_string(),
                ));
            }
            tx.execute_batch(
                "CREATE TABLE migrations (
                     name TEXT PRIMARY KEY,
                     applied_at INTEGER NOT NULL
                 ) STRICT",
            )?;
        }
        // A store from a newer build is refused before anything is folded.
        let known = |name: &str| {
            migrations.iter().any(|(known, _)| *known == name)
                || squashes.iter().flatten().any(|replaced| *replaced == name)
        };
        let unknown = {
            let mut statement = tx.prepare("SELECT name FROM migrations ORDER BY name")?;
            let recorded: Vec<String> = statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            recorded.into_iter().find(|name| !known(name))
        };
        if let Some(unknown) = unknown {
            return Err(StoreError::UnknownMigration(unknown));
        }
        baseline::fold(&tx, squashes)?;
        tx.commit()?;
        Ok(())
    }

    /// What the stores sharing one review gate share: the file, or, for a
    /// store in memory, which has no other opener, the store itself.
    pub fn gate_key(&self) -> String {
        match self.conn.path() {
            Some(path) if !path.is_empty() => path.to_string(),
            _ => format!("memory:{}", self.instance),
        }
    }

    /// A transaction that takes the write lock at once, so a check followed by
    /// a write inside it is atomic.
    fn transaction(&self) -> Result<Transaction<'_>, StoreError> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    /// A transaction, or `None` inside the caller's, which then commits or
    /// rolls back the work with its own: a signed console write runs the
    /// write in the transaction that consumes its challenge.
    fn join(&self) -> Result<Option<Transaction<'_>>, StoreError> {
        match self.conn.is_autocommit() {
            true => Ok(Some(self.transaction()?)),
            false => Ok(None),
        }
    }

    /// Run `f` in one transaction: committed when it returns `Ok`, rolled
    /// back otherwise. Store calls `f` makes join it.
    pub fn atomically<T, E: From<StoreError>>(
        &self,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let tx = self.transaction()?;
        let value = f()?;
        tx.commit().map_err(StoreError::from)?;
        Ok(value)
    }

    /// [`Store::atomically`], or inside the caller's transaction when one is
    /// open, which then commits or rolls back `f`'s work with its own.
    pub fn joined<T, E: From<StoreError>>(&self, f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let tx = self.join()?;
        let value = f()?;
        if let Some(tx) = tx {
            tx.commit().map_err(StoreError::from)?;
        }
        Ok(value)
    }

    /// The store's clock: the one time source a pass reads, so tests control it.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Let `duration` pass on the store's clock (a fake one moves on).
    pub fn sleep(&self, duration: Duration) {
        self.clock.sleep(duration);
    }

    /// Milliseconds the store's clock's time zone is ahead of UTC at `at`.
    pub fn utc_offset_ms(&self, at: Timestamp) -> i64 {
        self.clock.utc_offset_ms(at)
    }

    /// The database's size in bytes, its pages times their size: `db_bytes`
    /// on `GET /api/system`.
    pub fn db_bytes(&self) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
            [],
            |row| row.get(0),
        )?)
    }
}

/// The park routing of the config in force. Apart, so the config it
/// builds is on this frame's stack only when a value is set.
#[inline(never)]
fn routed(config: &crate::config::Config, store: &Store) -> Result<ParkRouting, StoreError> {
    Ok(crate::settings::in_force(config, store)?.park_routing())
}

/// Whether opening `conn` would migrate it: a `migrations` table with no
/// record (an initialization cut short) counts, as does pending work.
fn migration_pending(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
) -> Result<bool, StoreError> {
    let tracked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
        [],
        |row| row.get(0),
    )?;
    if !tracked {
        return Ok(false);
    }
    let empty: bool =
        conn.query_row("SELECT NOT EXISTS (SELECT 1 FROM migrations)", [], |row| {
            row.get(0)
        })?;
    Ok(empty || copy_name(conn, migrations, squashes)?.is_some())
}

/// The name of the last applied migration when opening would change the
/// stored schema, else `None`: a fresh store has nothing to copy, and one
/// with no `migrations` table is refused unchanged.
fn copy_name(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
) -> Result<Option<String>, StoreError> {
    let tracked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
        [],
        |row| row.get(0),
    )?;
    if !tracked {
        return Ok(None);
    }
    let last = {
        let mut statement = conn.prepare("SELECT name FROM migrations ORDER BY name")?;
        let recorded: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        // Folding is a change too: a recorded replaced name, or the baseline
        // of an earlier squash, is pending work.
        let folding = recorded
            .iter()
            .any(|done| squashes.iter().flatten().any(|name| name == done))
            || (recorded.iter().any(|done| done == baseline::BASELINE)
                && baseline::generation(conn)? < squashes.len());
        let pending = folding
            || migrations
                .iter()
                .any(|(name, _)| !recorded.iter().any(|done| done == name));
        match recorded.last() {
            Some(last) if pending => last.clone(),
            _ => return Ok(None),
        }
    };
    Ok(Some(last))
}

/// Whether the backup at `path` reads whole: `PRAGMA quick_check` through a
/// read-only connection, so the check writes nothing to it. The error says
/// what failed, or the first problem the check reports.
pub fn check_backup(path: &std::path::Path) -> Result<(), String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = rusqlite::Connection::open_with_flags(path, flags)
        .map_err(|error| format!("the backup does not open: {error}"))?;
    let answer: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|error| format!("the backup does not read: {error}"))?;
    match answer.as_str() {
        "ok" => Ok(()),
        problem => Err(format!("the backup fails its check: {problem}")),
    }
}

/// Write `dir/yard-before-<name from [`copy_name`]>-<UTC time>.db.gz`
/// when there is one. A name is never reused, and a later copy never sorts
/// before an earlier one: the time is `now` or, when a copy already in `dir`
/// is as new as that (two attempts in one second, or a wall clock stepped
/// back), the second after the newest copy. The copy is written under a
/// `.partial` name, gzipped and renamed once whole (`backup_copy`), so one a
/// crash cut short is never taken for a backup; leftovers of that kind are
/// removed first.
fn back_up_before_migrating(
    conn: &Connection,
    migrations: &[(&str, &str)],
    dir: &Path,
    now: Timestamp,
) -> Result<(), StoreError> {
    back_up_before_folding(conn, migrations, &baseline::squashes(), dir, now)
}

/// [`back_up_before_migrating`] for the squashes `squashes` lists.
fn back_up_before_folding(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
    dir: &Path,
    now: Timestamp,
) -> Result<(), StoreError> {
    let Some(last) = copy_name(conn, migrations, squashes)? else {
        return Ok(());
    };
    let error = |source| StoreError::PreMigrationBackup {
        path: dir.to_path_buf(),
        source,
    };
    std::fs::create_dir_all(dir).map_err(error)?;
    let mut newest = None;
    for entry in std::fs::read_dir(dir).map_err(error)? {
        let entry = entry.map_err(error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("yard-before-") && name.ends_with(".partial") {
            std::fs::remove_file(entry.path()).map_err(error)?;
        }
        newest = newest.max(pre_migration_copy_time(&name));
    }
    let at = match newest {
        Some(newest) if newest.0 / 1_000 >= now.0.div_euclid(1_000) => Timestamp(newest.0 + 1_000),
        _ => now,
    };
    let partial = dir.join(format!(
        "yard-before-{last}-{}.db.partial",
        commitments::file_stamp(at)
    ));
    let copied = conn
        .execute("VACUUM INTO ?1", [partial.to_string_lossy()])
        .map_err(StoreError::from);
    let zipped = copied.and_then(|_| gzip_copy(&partial).map_err(error));
    if zipped.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    zipped.map(drop)
}

/// Err naming a recorded migration that `migrations` does not list.
fn refuse_unknown(conn: &Connection, migrations: &[(&str, &str)]) -> Result<(), StoreError> {
    let mut statement = conn.prepare("SELECT name FROM migrations ORDER BY name")?;
    let recorded: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    match recorded
        .into_iter()
        .find(|name| !migrations.iter().any(|(known, _)| known == name))
    {
        Some(unknown) => Err(StoreError::UnknownMigration(unknown)),
        None => Ok(()),
    }
}

/// The text a snake_case enum is stored as: the same word it has in JSON.
fn text<T: Serialize>(value: &T) -> Result<String, StoreError> {
    match serde_json::to_value(value)? {
        Value::String(word) => Ok(word),
        other => Err(StoreError::Json(serde::ser::Error::custom(format!(
            "{other} is not stored as text"
        )))),
    }
}

/// Read a column written by [`text`].
fn parsed<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let word: String = row.get(index)?;
    serde_json::from_value(Value::String(word)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;

    use super::Store;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::{NewTicket, Ticket, TicketKind};
    use crate::types::{TicketId, Timestamp};

    /// Makes every later read of the stored settings fail.
    pub(crate) fn break_settings(store: &Store) {
        store.conn.execute_batch("DROP TABLE settings").unwrap();
    }

    /// Makes every later read of a piece of work fail with a database error.
    pub(crate) fn break_works(store: &Store) {
        store.conn.execute_batch("DROP TABLE works").unwrap();
    }

    /// Make post `post` name `replaces` as the post it replaces, past the
    /// store's refusal of a second replacement: data from before it.
    pub(crate) fn set_replaces(store: &Store, post: i64, replaces: i64) {
        store
            .conn
            .execute(
                "UPDATE posts SET replaces = ?2 WHERE id = ?1",
                [post, replaces],
            )
            .unwrap();
    }

    /// A `yardd` card in the thread of `topic`, with its headline and
    /// detail stored apart from its body, as a park's notice is.
    pub(crate) fn yardd_reply(
        store: &Store,
        topic: i64,
        to: &str,
        (headline, body, detail): (&str, &str, &str),
    ) -> super::Post {
        store
            .insert_post(super::Post {
                id: 0,
                at: store.now(),
                sender: super::YARDD.to_string(),
                addressee: to.to_string(),
                kind: super::PostKind::Post,
                ticket: None,
                reply_to: Some(topic),
                body: super::headed(headline, body),
                topic: Some(topic),
                tags: Vec::new(),
                decision: None,
                detail: Some(detail.to_string()),
                card: None,
                card_text: None,
                card_answer: None,
            })
            .unwrap()
    }

    pub(crate) fn store() -> (Store, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::in_memory(clock.clone())
            .unwrap()
            .with_routing(routing());
        (store, clock)
    }

    /// The routing of a config with no `[roles]` table whose one repo,
    /// `example/widgets` as in `yard.example.toml`, names flywheel its
    /// role: a park on a [`new_ticket`] goes to flywheel.
    pub(crate) fn routing() -> super::ParkRouting {
        super::ParkRouting {
            repo_roles: [("example/widgets".to_string(), "flywheel".to_string())].into(),
            ..Default::default()
        }
    }

    pub(crate) fn new_ticket(title: &str, blocked_by: &[TicketId]) -> NewTicket {
        NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            tier: crate::types::Tier::Normal,
            blocked_by: blocked_by.to_vec(),
        }
    }

    pub(crate) fn ticket(store: &Store, title: &str, blocked_by: &[TicketId]) -> Ticket {
        store.new_ticket(&new_ticket(title, blocked_by)).unwrap()
    }

    /// Every row of every table but `migrations`, in rowid order, as text:
    /// two stores with equal dumps hold the same data.
    pub(crate) fn dump(store: &Store) -> String {
        dump_conn(&store.conn)
    }

    /// [`dump`] of a connection: a store file before `Store` opens it.
    pub(crate) fn dump_conn(conn: &rusqlite::Connection) -> String {
        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'table'
                   AND name NOT LIKE 'sqlite_%' AND name <> 'migrations' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut out = String::new();
        for table in tables {
            let mut statement = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let columns = statement.column_count();
            let mut rows: Vec<String> = statement
                .query_map([], |row| {
                    let mut line = String::new();
                    for i in 0..columns {
                        let value: rusqlite::types::Value = row.get(i)?;
                        line += &format!("{value:?}|");
                    }
                    Ok(line)
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            rows.sort();
            out += &format!("{table}:\n{}\n", rows.join("\n"));
        }
        out
    }

    /// An ended, settled activation of `role` on a ticketless post subject,
    /// started at `started` and ended at `ended` (ms), with `figures` as
    /// its tokens in, cache read, cache write, tokens out and wall time,
    /// and `hash` as its stable part's hash. Returns its id.
    pub(crate) fn ended_activation(
        store: &Store,
        role: &str,
        (started, ended): (i64, i64),
        figures: [Option<i64>; 5],
        hash: &str,
    ) -> i64 {
        let [tokens_in, cache_read, cache_write, tokens_out, wall_ms] = figures;
        store
            .conn
            .query_row(
                "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                     queued_at, started_at, ended_at, tokens_in, cache_read, cache_write,
                     tokens_out, wall_ms, stable_hash)
                 VALUES (?1, 'improve', NULL, 'ended', 'settled', ?2, ?2, ?3, ?4, ?5, ?6, ?7,
                     ?8, ?9)
                 RETURNING id",
                rusqlite::params![
                    role,
                    started,
                    ended,
                    tokens_in,
                    cache_read,
                    cache_write,
                    tokens_out,
                    wall_ms,
                    hash
                ],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// A running activation of `role` on a ticketless post subject.
    /// Returns its id.
    pub(crate) fn running_activation(store: &Store, role: &str) -> i64 {
        let id = ended_activation(store, role, (0, 1), [None; 5], "h");
        store
            .conn
            .execute(
                "UPDATE activations SET state = 'running', end_reason = NULL, ended_at = NULL
                 WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        id
    }

    /// Mark activation `id` as resuming `resumes`'s harness session, as a
    /// resume (`docs/design/roles.md`, section 10) will.
    pub(crate) fn set_resumed(store: &Store, id: i64, resumes: i64) {
        store
            .conn
            .execute(
                "UPDATE activations SET resumes = ?2, resumed = 1 WHERE id = ?1",
                rusqlite::params![id, resumes],
            )
            .unwrap();
    }

    /// Mark activation `id` as following `earlier` without resuming its
    /// harness session: a fresh conversation.
    pub(crate) fn set_follows(store: &Store, id: i64, earlier: i64) {
        store
            .conn
            .execute(
                "UPDATE activations SET resumes = ?2, resumed = 0 WHERE id = ?1",
                rusqlite::params![id, earlier],
            )
            .unwrap();
    }

    /// Run `sql` on the store's connection: a fixture no command writes.
    pub(crate) fn execute(store: &Store, sql: &str, params: impl rusqlite::Params) {
        store.conn.execute(sql, params).unwrap();
    }

    /// Mark lesson `id` as last loaded into a brief at `at`, as an
    /// activation's start will.
    pub(crate) fn set_applied(store: &Store, id: i64, at: i64) {
        store
            .conn
            .execute(
                "UPDATE lessons SET last_applied_at = ?2 WHERE id = ?1",
                rusqlite::params![id, at],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ports::clock::SystemClock;

    #[test]
    fn open_uses_wal_and_reopening_keeps_the_data() {
        let path = crate::testing::temp_path("store-test.db");
        let _ = std::fs::remove_file(&path);
        {
            let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
            let mode: String = store
                .conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            store.new_ticket(&testing::new_ticket("kept", &[])).unwrap();
        }
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        assert_eq!(store.list_tickets().unwrap().len(), 1);
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn opening_a_migrated_store_takes_no_write_lock() {
        let path = crate::testing::temp_path("store-busy.db");
        let _ = std::fs::remove_file(&path);
        drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
        // Another connection holds the write lock for the whole open.
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();

        let begun = std::time::Instant::now();
        let opened = Store::open(&path, Arc::new(SystemClock));
        assert!(opened.is_ok(), "{:?}", opened.err());
        assert!(begun.elapsed() < Duration::from_secs(1));

        writer.execute_batch("ROLLBACK").unwrap();
        drop((opened, writer));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    pub(super) fn names(store: &Store) -> Vec<String> {
        recorded(&store.conn)
    }

    /// The names `conn`'s `migrations` table records, in name order.
    pub(super) fn recorded(conn: &Connection) -> Vec<String> {
        let mut statement = conn
            .prepare("SELECT name FROM migrations ORDER BY name")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    pub(super) fn known() -> Vec<String> {
        MIGRATIONS
            .iter()
            .map(|(name, _)| name.to_string())
            .collect()
    }

    /// A copy of `testdata/pre_squash.db`, which the migrations
    /// `0000_baseline` replaced wrote: all of them recorded, and one ticket.
    pub(super) fn store_from_before(dir: &Path) -> std::path::PathBuf {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("yard.db");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/testdata/pre_squash.db"),
            &path,
        )
        .unwrap();
        path
    }

    #[test]
    fn a_fresh_store_records_every_migration_once() {
        let (store, _) = testing::store();
        assert_eq!(names(&store), known());
        store.migrate().unwrap();
        assert_eq!(names(&store), known());
    }

    #[test]
    fn the_list_is_every_file_in_the_directory_in_name_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/migrations");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter_map(|name| name.strip_suffix(".sql").map(str::to_string))
            .collect();
        files.sort();
        assert_eq!(known(), files);
    }

    pub(super) fn backups(dir: &Path) -> Vec<String> {
        let mut found: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .filter(|name| name.ends_with(".db.gz"))
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        found
    }

    /// The gzipped copy at `path`, gunzipped beside it: the file to open.
    pub(super) fn unzipped(path: &Path) -> std::path::PathBuf {
        let to = path.with_extension("restored");
        let _ = std::fs::remove_file(&to);
        crate::store::gunzip_copy(path, &to).unwrap();
        to
    }

    /// 2026-12-03T12:00:00Z.
    const NOON: Timestamp = Timestamp(1_796_299_200_000);

    #[test]
    fn a_pending_migration_is_preceded_by_a_copy_that_the_old_list_opens() {
        let dir = crate::testing::temp_path("pre-migration");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("yard.db");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&dir).unwrap();
        {
            let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
            store.new_ticket(&testing::new_ticket("kept", &[])).unwrap();
        }
        let last = known().pop().unwrap();
        let mut list = MIGRATIONS.to_vec();
        list.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
        let conn = Store::connect(&path).unwrap();
        back_up_before_migrating(&conn, &list, &backup_dir, NOON).unwrap();
        let store = Store::prepare(conn, Arc::new(SystemClock)).unwrap();
        store.migrate_with(&list).unwrap();
        drop(store);
        let copy = format!("yard-before-{last}-20261203T120000Z.db.gz");
        assert_eq!(backups(&backup_dir), std::slice::from_ref(&copy));
        let old = Store::open(&unzipped(&backup_dir.join(copy)), Arc::new(SystemClock)).unwrap();
        assert_eq!(names(&old), known());
        assert_eq!(old.list_tickets().unwrap().len(), 1);
        drop(old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crash_between_two_pending_migrations_keeps_the_copy_from_before_both() {
        let dir = crate::testing::temp_path("crash-between");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("yard.db");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&dir).unwrap();
        drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
        let last = known().pop().unwrap();
        // Both sort before the last recorded migration, so the name of the
        // last applied one does not change when the first is applied.
        let first = (
            "000000000001_first",
            "CREATE TABLE first (x INTEGER) STRICT;",
        );
        let second = (
            "000000000002_second",
            "CREATE TABLE second (x INTEGER) STRICT;",
        );
        let mut upgrade = MIGRATIONS.to_vec();
        upgrade.extend([first, second]);
        // The first start copies, applies `first` and crashes before `second`.
        let conn = Store::connect(&path).unwrap();
        back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
        let store = Store::prepare(conn, Arc::new(SystemClock)).unwrap();
        let mut crashed = MIGRATIONS.to_vec();
        crashed.push(first);
        store.migrate_with(&crashed).unwrap();
        drop(store);
        // The next start, in the same second, copies the half-migrated store.
        let conn = Store::connect(&path).unwrap();
        back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
        drop(conn);
        let before = format!("yard-before-{last}-20261203T120000Z.db.gz");
        assert_eq!(
            backups(&backup_dir),
            [
                before.clone(),
                format!("yard-before-{last}-20261203T120001Z.db.gz")
            ]
        );
        let old = Store::open(&unzipped(&backup_dir.join(before)), Arc::new(SystemClock)).unwrap();
        assert_eq!(names(&old), known());
        drop(old);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wall_clock_stepped_back_still_sorts_the_later_copy_last() {
        let dir = crate::testing::temp_path("step-back");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("yard.db");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&dir).unwrap();
        drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
        let mut upgrade = MIGRATIONS.to_vec();
        upgrade.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
        let conn = Store::connect(&path).unwrap();
        let later = Timestamp(NOON.0 + 3_600_000);
        back_up_before_migrating(&conn, &upgrade, &backup_dir, later).unwrap();
        // The clock is an hour back: the copy must still be the newest.
        back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
        drop(conn);
        let mut times: Vec<_> = backups(&backup_dir)
            .iter()
            .map(|name| pre_migration_copy_time(name).unwrap())
            .collect();
        times.sort();
        assert_eq!(times, [later, Timestamp(later.0 + 1_000)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_cut_short_is_removed_and_never_counted_as_a_backup() {
        let dir = crate::testing::temp_path("cut-short");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("yard.db");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        drop(Store::open(&path, Arc::new(SystemClock)).unwrap());
        let last = known().pop().unwrap();
        let cut = backup_dir.join(format!("yard-before-{last}-20261203T115959Z.db.partial"));
        std::fs::write(&cut, "half").unwrap();
        let zipped = backup_dir.join(format!("yard-before-{last}-20261203T115959Z.db.gz.partial"));
        std::fs::write(&zipped, "half").unwrap();
        let mut upgrade = MIGRATIONS.to_vec();
        upgrade.push(("299912312359_next", "CREATE TABLE next (x INTEGER) STRICT;"));
        let conn = Store::connect(&path).unwrap();
        back_up_before_migrating(&conn, &upgrade, &backup_dir, NOON).unwrap();
        drop(conn);
        assert!(!cut.exists() && !zipped.exists());
        let mut left: Vec<String> = std::fs::read_dir(&backup_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [format!("yard-before-{last}-20261203T120000Z.db.gz")]);
        assert_eq!(
            pre_migration_copy_time("yard-before-x-20261203T120000Z.db.partial"),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_up_to_date_or_fresh_store_makes_no_copy() {
        let dir = crate::testing::temp_path("no-copy");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let backup_dir = dir.join("backups");
        drop(Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap());
        drop(Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).unwrap());
        assert!(backups(&backup_dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openers_that_race_to_upgrade_leave_a_copy_from_before_the_upgrade() {
        for round in 0..20 {
            let dir = crate::testing::temp_path(&format!("race-{round}"));
            let path = store_from_before(&dir);
            // A real store is in WAL mode already; switching modes is a
            // separate race that the fixture would otherwise hit.
            drop(Store::connect(&path).unwrap());
            let backup_dir = dir.join("backups");
            let start = Arc::new(std::sync::Barrier::new(6));
            let openers: Vec<_> = (0..6)
                .map(|_| {
                    let (path, backup_dir, start) =
                        (path.clone(), backup_dir.clone(), start.clone());
                    std::thread::spawn(move || {
                        start.wait();
                        drop(
                            Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir)
                                .unwrap(),
                        );
                    })
                })
                .collect();
            for opener in openers {
                opener.join().unwrap();
            }
            let found = backups(&backup_dir);
            assert_eq!(found.len(), 1, "round {round}: {found:?}");
            let copy = Connection::open(unzipped(&backup_dir.join(&found[0]))).unwrap();
            assert!(
                !recorded(&copy).contains(&baseline::BASELINE.to_string()),
                "round {round}: the copy was taken after the upgrade"
            );
            drop(copy);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_copy_that_cannot_be_written_leaves_the_store_unmigrated() {
        let dir = crate::testing::temp_path("copy-fails");
        let path = store_from_before(&dir);
        // A file where the backup directory should be.
        let backup_dir = dir.join("backups");
        std::fs::write(&backup_dir, "").unwrap();
        let error = Store::open_backed_up(&path, Arc::new(SystemClock), &backup_dir).err();
        assert!(matches!(error, Some(StoreError::PreMigrationBackup { .. })));
        let conn = Connection::open(&path).unwrap();
        assert!(!recorded(&conn).contains(&baseline::BASELINE.to_string()));
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_migration_that_sorts_before_an_applied_one_is_still_applied() {
        let (store, _) = testing::store();
        let mut list = MIGRATIONS.to_vec();
        list.push((
            "202612021200_later",
            "CREATE TABLE later (x INTEGER) STRICT;",
        ));
        store.migrate_with(&list).unwrap();
        list.insert(
            MIGRATIONS.len(),
            (
                "202612011200_earlier",
                "CREATE TABLE earlier (x INTEGER) STRICT;",
            ),
        );
        store.migrate_with(&list).unwrap();
        let recorded = names(&store);
        assert!(recorded.contains(&"202612011200_earlier".to_string()));
        store
            .conn
            .execute("INSERT INTO earlier (x) VALUES (1)", [])
            .unwrap();
        store.migrate_with(&list).unwrap();
        assert_eq!(names(&store).len(), MIGRATIONS.len() + 2);
    }

    #[test]
    fn a_recorded_name_this_build_does_not_know_is_refused() {
        let (store, _) = testing::store();
        store
            .conn
            .execute(
                "INSERT INTO migrations (name, applied_at) VALUES ('209901010000_future', 0)",
                [],
            )
            .unwrap();
        let error = store.migrate().unwrap_err();
        assert!(
            matches!(&error, StoreError::UnknownMigration(name) if name == "209901010000_future")
        );
        assert!(error.to_string().contains("209901010000_future"));
    }

    #[test]
    fn a_name_recorded_between_two_migrations_stops_the_rest() {
        let (store, _) = testing::store();
        // The first migration stands in for a newer build committing its own
        // record just before our next transaction begins.
        let list = [
            (
                "202612021200_first",
                "INSERT INTO migrations (name, applied_at) VALUES ('209901010000_future', 0);",
            ),
            ("202612021300_second", "CREATE TABLE second (x INTEGER);"),
        ];
        let mut all = MIGRATIONS.to_vec();
        all.extend(list);
        // `future` is unknown to `all`, so the check in the second transaction fails.
        let error = store.migrate_with(&all).unwrap_err();
        assert!(
            matches!(&error, StoreError::UnknownMigration(name) if name == "209901010000_future")
        );
        assert!(!names(&store).contains(&"202612021300_second".to_string()));
    }
}
