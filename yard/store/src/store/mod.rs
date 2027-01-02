//! The store: the SQLite database and the only code that touches SQL.
//!
//! Each table group has its own file with its row types and its `impl Store`
//! block. Shared test helpers live in `testing.rs`; edit that file for
//! store test support. The schema lives in `migrations/`, applied in name order at open.
//!
//! Edit it for: A schema change: add one file to `migrations/` and nothing
//! else. `build.rs` lists them in name order at compile time, so there is no
//! list to edit (see the Migrations section of `docs/contracts.md`).

mod activation_host;
mod activations;
pub mod admission;
pub mod alerts;
mod app_approvals;
mod app_notifications;
pub use app_notifications::{
    AppNotificationDevice, AppNotificationPage, NewAppNotification, WaitingAppNotification,
};
mod app_reports;
mod archive;
mod asked;
mod backup_copy;
mod backup_events;
mod baseline;
mod blocks;
mod board_search;
pub mod event_read;
mod role_lost_hosts;
mod role_moves;
mod role_placements;
mod role_reads;
pub use board_search::{
    BoardHit, BoardKey, BoardPlace, BoardQuery, TicketHit, TopicHit, board_words,
};
pub use posts::{BetweenFilter, FILLED_PAGE_BYTES, FilledPage, TopicNav, TopicPage};
pub use pr_written::PrWritten;
pub use role_lost_hosts::{HostThread, Leave};
pub use role_moves::{MoveAnswer, MoveAsk, RoleMove};
pub use role_placements::{Placement, RemoteMapping, RoleMapping, RoleRoute};
mod brief_facts;
mod builds;
pub mod cards;
mod check_machines;
mod check_sightings;
mod remover_alert;
pub use check_machines::{
    CHECK_MACHINE_RESERVED, CHECK_MACHINE_STARTED, CHECK_MACHINE_USAGE, CheckMachineReservation,
    CheckMachineResult, CheckMachineRun, CheckMachineStart, CheckMachineUsage, NO_RESULT_LIMIT,
};
mod claims;
mod close_note;
mod close_now;
mod comments;
pub use close_now::{CloseDone, withdrawn_line};
mod commitments;
mod conditions;
mod cpu_readings;
mod days;
mod decision_life;
pub use decision_life::{
    AnswerSubject, BEFORE_LIVES, DECISION_CONFIRMED, DECISION_ENDED, DECISION_USED, FOR_HEADLINE,
    KeepItem, Life, LifeEvent, LifeState, OLD_RECORDS_HEADLINE, ONCE_DAYS, SessionRecord, Terms,
    Withheld, recorder_only_note,
};
mod decisions;
mod host_hours;
pub use host_hours::LastClosed;
mod host_label;
mod host_placement;
pub use host_label::HostAsk;
mod deploys;
pub use deploys::{Deploy, DeployStep, Ending as DeployEnding, HostCaps, Stop as DeployStop};
mod descriptions;
mod edit_jobs;
pub use edit_jobs::{EditJob, EditResult, GateResult};
mod dispatch_stops;
mod events;
mod experiment;
mod fact_triggers;
mod factory;
mod files;
mod finding_causes;
mod finds;
pub use finding_causes::{CauseReason, CauseSet};
pub use finds::{Find, FindSource, NewFind};
mod failure_groups;
#[cfg(any(test, feature = "test-support"))]
pub use failure_groups::FAILURE_GROUPED;
mod filings;
#[cfg(any(test, feature = "test-support"))]
pub use filings::TRIAGE_ASKED;
pub use filings::{FLAKY_TITLE, Quarantine};
mod flakes;
mod github_calls;
mod guard;
mod handoffs;
mod headline_writes;
mod helpers;
mod host_serving;
pub mod machine_asks;
#[cfg(test)]
#[path = "machine_asks_tests.rs"]
mod machine_asks_tests;
pub mod machines;
#[cfg(test)]
#[path = "machines_tests.rs"]
mod machines_tests;
pub use host_serving::{SERVES_NONE_AFTER_MS, serves_none_condition, serves_none_host};
mod host_workers;
mod import;
mod improve;
mod live_pages;
mod main_fixes;
pub use main_fixes::{MAIN_FIX_FILED, MAIN_FIX_NOTED, MainFix};
pub mod reviewer_forms;
pub use improve::{IMPROVE_LABEL, ImprovePeriod};
mod entries;
mod error;
pub use error::StoreError;
mod issue_sync;
pub use entries::{Entry, EntryRow, EntryRowKind, EntryScope, may_write_entry};
mod job_skills;
mod journal;
mod lessons;
mod local_time;
pub mod major;
mod marks;
mod merge_holds;
mod migrate;
pub mod render;

#[cfg(test)]
use migrate::back_up_before_folding;
use migrate::{back_up_before_migrating, copy_name};
pub use migrate::{check_backup, marking};
mod model_pins;
pub mod pace;
pub use merge_holds::{MergeHold, MergeStop, TICKET_MERGE_HOLD};
// Compatibility path; production runner records now use values directly.
#[allow(unused_imports)]
pub use model_pins::ModelPin;
mod fuel;
#[cfg(test)]
mod migration_checks;
mod milestones;
mod overrides;
mod owner;
mod owner_availability;
pub use owner_availability::OwnerAvailability;
mod owner_rulings;
#[cfg(test)]
mod unread_marks_tests;
pub use owner_rulings::OwnerRuling;

pub mod outside;
mod owner_said;
mod park_offers;
mod park_until;
mod park_waits;
mod parks;
mod passes;
mod pause;
mod pickups;
mod pictures;
pub mod pipeline_stats;
mod posts;
mod role_names;
#[cfg(any(test, feature = "test-support"))]
pub use posts::measured_post_reads;
mod pr_written;
mod push;
mod question_card;
mod quota;
mod reach;
mod store_lock;
#[cfg(any(test, feature = "test-support"))]
pub use store_lock::held_elsewhere;
mod reactions;
mod read_only;
mod receipts;
mod reloads;
mod report_figures;
mod review_trust;
mod reviews;
mod role_sheet;
mod roles;
mod round_alerts;
mod rounds;
mod runs;
mod search;
pub use search::{count_at, query_at, starts_a_select};
pub mod second_review;
mod sends;
mod service;
mod session_log;
mod session_log_complete;
mod session_read;
mod shelf;
mod stale_quarantine;
pub use shelf::{ShelfItem, ShelfKind, ShelfPlace, ShelfPut};
mod severity;
mod supersede;
#[cfg(any(test, feature = "test-support"))]
mod template;
#[cfg(any(test, feature = "test-support"))]
mod test_runtime;
pub use session_log::{SessionEvent, SessionRun};
pub use session_read::RunFilter;
mod lane_sessions;
pub use lane_sessions::{LanePlace, LaneSession, lane_key};
mod role_sweeps;
pub use role_sweeps::SweepItem;
mod sessions;
mod settings;
pub use headline_writes::{Write, WriteKind};
pub use sessions::{Compaction, RoleSession};
pub use settings::{ADMIN, SettingEvent, SettingRow, holds as holds_settings};
mod slots;
mod split;
pub use split::{SplitLimit, TICKET_SPLIT, TICKET_WHOLE, lacks_split, split_faults};
mod stale_parks;
mod status_notes;
pub use status_notes::{StatusNote, status_slug};
mod standing;
#[cfg(any(test, feature = "test-support"))]
pub use posts::moved_conversation;
mod standing_reports;
mod standup;
mod standup_empty;
mod stop_notice;
#[cfg(any(test, feature = "test-support"))]
pub use standing::STANDING_RESTORE_LINE;
pub use standing::direct_by_subscribers;
pub use standup::{
    FigureOf, LedgerEntry, Outcome, ProposedLesson, StandupState, number, standup_name,
};
mod hand_verdicts;
mod thread_costs;
mod thread_moves;
mod thread_picks;
mod thread_skills;
#[cfg(any(test, feature = "test-support"))]
pub use thread_costs::ThreadRow;
pub use thread_costs::{MOVE_REASONS, ThreadCosts};
#[cfg(any(test, feature = "test-support"))]
pub use thread_moves::ThreadMove;
pub use thread_picks::RunPicks;
pub use thread_skills::{DueSkills, HeldSkills, PostSkill, SkillPacks};
mod machine_sign_ins;
pub mod ticket_state;
mod tickets;
mod tokens;
pub use machine_sign_ins::MachineSignIn;
mod tool_checks;
pub use tool_checks::{ToolAlertAudience, ToolCheck};
mod tools;
pub use tools::{ToolsMove, ToolsWanted};
mod triage;
mod typed_answer;
mod verdicts;
mod wake_models;
mod warmups;
pub use parks::{KeptStop, stop_reason};
pub use verdicts::VERDICT_POSTED;
pub use warmups::{OpenWarmup, WarmupDay, WarmupEnd};
mod speed_figures;
mod waits;
mod wal;
mod work_edit;
mod workflow_alerts;
mod workflow_edits;
mod workflow_question;
mod yardd_samples;
mod yardd_work;
#[cfg(any(test, feature = "test-support"))]
pub use work_edit::WORK_EDITED;
pub use work_edit::WorkEdit;
mod works;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use remover_alert::StoreTx;
use rusqlite::types::Type;
use rusqlite::{Connection, Row};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::values::clock::Clock;
use crate::values::ids::Timestamp;

pub use activations::{
    ATTACH_STALE_SECS, Activating, Activation, ActivationState, DECLARED_WHY_MAX, Declare,
    Declared, EndReason, Ended, Exit, PostReach, Started, WAKE_ON_FORMS, WakeOn,
};
pub use app_approvals::{AppApproval, AppStarted};
pub use archive::ArchiveRow;
#[cfg(any(test, feature = "test-support"))]
pub use backup_copy::gzip_copy;
pub use backup_copy::{
    COMPRESS_ARG, COPY_SUFFIXES, PRE_MIGRATION_KEEP, compress_copy, compress_in_a_child,
    compress_main, copy_reader, copy_stem, hourly_copy_time, is_compressed, unpack_copy,
};
pub use backup_copy::{copy_schema, own_binary, pre_migration_copy_time};
pub use backup_events::BackupPushed;
pub use brief_facts::EarlierActivation;
pub use builds::{Pair, RepoHostBuilds};
pub use claims::blocker_allows_pass;
pub use claims::{Claim, Held, MergeLockKeeper};
pub use commitments::{
    CLOSED_BY_READ, CiEnd, Commitment, CommitmentState, Counts, ReleaseTarget, ReleaseWait,
    TEXT_MAX_BYTES, TRIGGER_FORMS, Trigger, YARDD, age_words, days_from_civil, format_at,
    format_stamp, parse_at, parse_day, parse_stamp, stamp_before,
};
#[cfg(any(test, feature = "test-support"))]
pub use conditions::WaitStat;
#[cfg(any(test, feature = "test-support"))]
pub use conditions::harness_condition;
pub use conditions::{OpenCondition, harness_host, release_condition};
pub use cpu_readings::CPU_READING_DAYS;
pub use decisions::{Decision, DecisionKind, Proof, RoleDecision, Ruled, past_max_round_refusal};
pub use events::{EventKey, EventRow, TestKey};
pub use experiment::{CostDay, QualityDay, SessionDay};
#[cfg(any(test, feature = "test-support"))]
pub use experiment::{LateWake, SessionCompactions};
pub use files::{
    BLOCKED_EVERY_MS, CHUNK_MAX_BYTES, FILE_ADDED, FILE_BLOCKED, FILE_NAME_MAX, FILE_REMOVED,
    FILES_PER_POST, FileKind, FileLimits, FilePart, FileRow, Purge, PurgeHash, UPLOAD_WAIT_MS,
    clean_name, files_report, kind_of, sync_files, used_hashes,
};
#[cfg(any(test, feature = "test-support"))]
pub use flakes::QUIET;
pub use flakes::{ISSUE_REOPENED, TICKET_REOPENED};
pub use fuel::reset_words;
pub use github_calls::GithubCall;
pub use handoffs::{
    CONFIGURED_FORM, Handoff, JobEnd, MAX_FORM_BYTES, QUESTION_KINDS, REVIEWER_CLAIMS,
    UNREPRODUCED_SHOWN, WHY_NO_TEST, earlier_handoffs_section, finding_key, form, reviewer_claims,
    why_no_test,
};
#[cfg(any(test, feature = "test-support"))]
pub use handoffs::{node_of, validate};
pub use helpers::{CANCELLED, Delegated, Helper, KEPT_NAMED};
#[cfg(any(test, feature = "test-support"))]
pub use import::GATE_BODY;
pub use import::{FromLabels, ImportedText, ImportedTicket};
pub use issue_sync::{IssueImport, IssueMark, Published, github_time};
#[cfg(any(test, feature = "test-support"))]
pub use journal::tests as journal_tests;
pub use journal::{JournalFilter, JournalLine, session_of};
pub use lessons::whole_word;
pub use lessons::{
    ALWAYS_HEADING, Lesson, LessonKind, Matched, NewLesson, SCOPE_FORMS, Scope, Subject,
    SubjectKind, Wake, always_part_len, park_reasons, render_always,
};
pub use live_pages::{LivePage, PAGE_NAME_MAX_BYTES};
pub use local_time::instant_of;
pub use local_time::{shown_at, shown_trigger};
pub use major::DecisionStanding;
pub use marks::{RoleMark, mark_set};
pub use overrides::{
    DENIAL_CORRECTED, DenialRecovery, OVERRIDE_RAN, OverrideRequest, RefusedCall, denied_command,
    denied_seen, open_denied_park, pushed_source,
};
#[cfg(any(test, feature = "test-support"))]
pub use owner::MAX_CHALLENGES;
pub use owner::{Consumed, OwnerAnswer, OwnerCredential};
pub use owner_said::{
    DECISION_RETRACTED, OwnerSaid, Retraction, SAID_AT_SLACK_MS, SessionAnswer, parse_said_at,
};
pub use park_until::Until;
pub use park_waits::TicketWait;
pub use parks::{
    BUILD_CLEARED, FormInputs, LaneMove, MoveWhy, PARK_BUNDLED, PARK_MOVED, PARKED_SAVE_FAILED,
    Park, ParkMoves, ParkRouting, WIP_FAILED, WIP_SAVED, is_annotation, is_stop_event, is_wip,
    last_record, open_stop,
};
pub use pause::Pause;
pub use pickups::Pickup;
#[cfg(any(test, feature = "test-support"))]
pub use pictures::samples as picture_samples;
pub use pictures::{PICTURE_MAX_BYTES, check_picture, too_large as picture_too_large};
pub use posts::{
    BETWEEN_PAGE, BetweenPage, HEADLINE_MAX, MAIN_GREEN_HEADLINE, MAIN_RED_HEADLINE, NewPost,
    OWNER, POST_EDITED, Post, PostActivation, PostEdit, PostFilter, PostKind, PostVersion,
    QuestionBody, QuestionDiff, QuestionOption, QuestionState, Silent, TEMPLATE_HEADLINE_CHARS,
    TEMPLATE_LINE_CHARS, TEMPLATE_LINES, TEMPLATE_TEXT_BYTES, Topic, Unstarted,
    check_question_title, check_title, first_line, fit_headline, fit_template, fit_text, headed,
    outside_comments_headline, post_activations, red_main_title, replaced_text_headline, resolves,
};
#[cfg(any(test, feature = "test-support"))]
pub use push::{PUSH_FAILED, PUSH_REMOVED};
pub use push::{PushDevice, PushSwitches};
pub use question_card::{ANSWER_MAX_BYTES, QuestionCard};
pub use quota::QuotaReading;
pub use reach::{NewReach, Reach, ReachKind, RepoDecision, RepoDecisionState};
pub use receipts::{ReceiptKey, command_hash};
pub use review_trust::{
    REVIEW_ASKED_AGAIN, REVIEW_PASS_FENCED, REVIEW_RECEIPT, REVIEW_RECEIPT_REFUSED, REVIEW_WORKER,
    Receipt, ReceiptAnswer, ReviewAnswer, Trust, is_review_note, is_review_record,
    may_write_review_record, record_actor,
};
pub use reviews::{
    Cause, Causes, FINDING_DEFERRED, Finding, FindingState, NewFindings, ReviewKind, Verdict,
};
pub use role_names::Labels;
pub use roles::{RoleState, RoleStatus};
pub use runs::{Job, LOST_ON_REGISTER, LOST_UNREAD, NOT_STARTED, Spent};
pub use search::{QUERY_ROWS, QueryLimits, QueryRows, QueryTable, SearchFilter};
pub use sends::{LANE, author_side, frame, takes_decisions};
#[cfg(any(test, feature = "test-support"))]
pub use sends::{MESSAGE_DELIVERED, QueuedSend};
pub use service::{BrakeSpend, RepoSpends, UnfinishedJob};
pub use severity::{Marks, Severity};
pub use slots::{Caps, SlotHold, SlotWait};
pub use speed_figures::{AppSpeedFigure, AppSpeedSummary, RequestTallies};
pub use stale_quarantine::entry_ticket;
pub use tickets::{
    Effective, ExternalHold, HOLD_MAIN, HOLD_RELEASE, Hold, Milestones, Moved, NewExternalHold,
    NewTicket, PRIORITY_WHY_MAX, RETURNED, SUMMARY_MAX, TICKET_BODY_CHANGED, TICKET_EDITED,
    TICKET_FIXES_MAIN, TICKET_MARKED, TICKET_NOT_HARNESS, TICKET_RETURNED, TICKET_RUN_MARKED,
    TICKET_SUMMARY, Ticket, TicketEdit, TicketKind, TicketState, UNKNOWN_FILER, bad_summary,
    mark_bar, run_bar,
};
pub use tokens::{NewToken, Revoke, Token};
#[cfg(any(test, feature = "test-support"))]
pub use waits::WaitRow;
pub use waits::{OpenWait, Reason, Waiting};
pub use workflow_edits::{BranchHeads, PUSH_HELD};
#[cfg(any(test, feature = "test-support"))]
pub use workflow_edits::{CLOSE_HELD, ParkCommit};
pub use works::{NewWork, Work};
pub use yardd_samples::YarddSample;
pub use yardd_work::{WorkKind, WorkWindow};

/// Every migration as `(name, sql)`, in name order: each file in
/// `migrations/`, listed by `build.rs`. The `migrations` table records which
/// names have run. Add a file named `<YYYYMMDDHHMM>_<slug>.sql` (UTC); never
/// edit one that has merged. Squash when more than 50 follow `0000_baseline`,
/// or on request: rewrite `0000_baseline.sql` as a fresh store's schema and
/// seed rows, delete the files it now holds and list them under a new
/// `## squash` line in `migrations/replaced.txt`; replace the `testdata/pre_squash*`
/// fixtures with ones the build before writes (contracts.md, Migrations).
const MIGRATIONS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

/// The one handle on the database. Every method is one transaction.
pub struct Store {
    conn: Connection,
    /// Which store this is in the process: what tells two stores in memory
    /// apart, which have no file ([`Store::gate_key`]).
    instance: u64,
    /// Waiters shared by connections to this store for this process's lifetime.
    merge_waiters: Arc<std::sync::Mutex<claims::MergeWaiters>>,
    clock: Arc<dyn Clock>,
    /// The histories kept while a dispatcher pass runs
    /// ([`Store::keep_histories`]).
    histories: std::cell::RefCell<Option<events::Histories>>,
    /// A job end, and events, waiting for the next write fenced by its
    /// ticket's claim.
    ending: std::cell::RefCell<runs::Pending>,
    /// Whether the job runner that starts activations is up, as the
    /// dispatcher last said: an alert to a role it cannot start is not
    /// reachable through an activation ([`Store::set_runner_up`]).
    runner_up: std::cell::Cell<bool>,
    /// Set on a read-only open of a store with no `ticket_stops` table:
    /// a stop is then read from the ticket's events.
    stops_unkept: bool,
    /// Whether the post being written keeps configured host names: set
    /// around an alert whose subject is the hosts.
    keep_hosts: std::cell::Cell<bool>,
    /// What the redactor has replaced since [`Store::take_masks`] was last
    /// called: `yard post` tells its sender (t-1896).
    masks: std::cell::Cell<crate::values::redact::Masks>,
    /// Whether the post being written is not recorded as Direct
    /// ([`Store::outside_standing`]).
    no_standing: std::cell::Cell<bool>,
    /// The asker, while the reply being written is the owner's typed answer
    /// to its question ([`Store::before_answer`]).
    answer_follows: std::cell::RefCell<Option<String>>,
    /// The asker, while the post being written is the note that closes its
    /// question ([`Store::close_with_note`]).
    closing_note: std::cell::RefCell<Option<String>>,
    /// The post that the one being written quotes ([`Store::with_quote`]).
    quoting: std::cell::Cell<Option<i64>>,
    /// The pick the post being written came with ([`Store::with_pick`]).
    // Boxed: callers hold a `Store` on the stack, up to clippy's frame limit.
    pending_pick: std::cell::RefCell<Option<thread_picks::PendingPick>>,
    /// The skills the post being written brings ([`Store::with_skills`]).
    pending_skills: std::cell::RefCell<Option<thread_skills::PendingSkills>>,
    /// Set while an owner's own post queues activations (`caused_by`).
    owner_wake: std::cell::Cell<bool>,
    /// Set while a post queues activations, including nested post wakes.
    post_wake: std::cell::Cell<bool>,
    /// Who takes each park: from config in `yardd` and the CLI.
    routing: ParkRouting,
    /// Each repo's `environment_hints`, added to the park of its tickets.
    hints:
        std::collections::BTreeMap<String, Vec<crate::values::environment_hint::EnvironmentHint>>,
    /// The `[forms.<name>]` of config: what a job node's configured form
    /// checks a `yard job end` against.
    forms: std::collections::BTreeMap<String, crate::values::pipeline_load::FormSpec>,
    /// Each repo's `split_lines`: what a questions job's `estimate` is held
    /// against at `yard job end` (pipeline.md, "Splitting a big ticket").
    split_lines: std::collections::BTreeMap<String, u32>,
    /// The pipelines config loaded and each repo's choice among them: what
    /// an unpark of a park past `max_round` reads the limit now in force
    /// from. Empty in a store opened without config.
    pipelines: Option<(
        crate::values::pipeline_load::Loaded,
        std::collections::BTreeMap<String, Option<crate::values::pipeline_load::PipelineSetting>>,
    )>,
    /// The redactor every board post's body and headline go through on
    /// write (descriptions.md, section 4): from config in `yardd` and the
    /// CLI; a store opened without it redacts nothing.
    redactor: Option<crate::values::redact::Known>,
    /// The GitHub tokens yardd holds now, which the redactor removes too:
    /// set where yardd writes a post for a caller that may have asked
    /// for one.
    held: Option<crate::values::tokens::LiveTokens>,
    /// The secret remover could not be built and the chief is not told yet
    /// ([`Store::remover_failed`]).
    remover_alert_due: std::cell::Cell<bool>,
    /// The hosts whose claims (`run@<host>`) take only tickets marked for
    /// them whose text came from inside the team (identities.md section 3).
    /// [`Store::claim`] holds a claim to it inside its transaction. Empty
    /// for a store that claims for no host.
    only_marked: std::collections::BTreeSet<String>,
    /// The configured hosts that run inside `yardd`: they are connected
    /// with no worker of their own (worker.md).
    access_only: std::collections::BTreeSet<String>,
    local_hosts: std::collections::BTreeSet<String>,
    /// How yardd reads a remote branch's head with its own token, to
    /// release a `workflow_edit` park: none in a store opened elsewhere.
    branch_heads: Option<workflow_edits::BranchHeads>,
    /// The tools repo (`[tools] repo`): a merge into it asks for a deploy.
    tools_repo: Option<String>,
    /// What the store's opener keeps with it for as long as it is open, in
    /// a type of its own ([`Store::kept_by_opener`]).
    opener: std::cell::RefCell<Option<Box<dyn std::any::Any + Send>>>,
    /// The activation whose token this request carries, and its role: the
    /// posts that role writes are stamped with it (D-170-1, 1).
    activation: Option<(i64, String)>,
    /// The name the request's actor resolves to (`flywheel`, `owner`,
    /// `admin`, `lane:t-1`), set where yardd serves a call; `None` in a
    /// store opened by the CLI itself, whose caller is not known. Pick-ups
    /// by the caller are recorded for it (console-api.md, ticket 23).
    caller: Option<String>,
    /// The role with `chief = true`, set from the config: the one caller
    /// that writes a journal line outside an activation.
    chief: Option<String>,
    /// The job key the caller's token was minted for, when it names one:
    /// what a lane's reads of the session log are held to (harness.md
    /// section 3).
    caller_job: Option<String>,
    /// The `[quota]` keys a condition's detail reads readings with: their
    /// floors and how old a feed reading may be (models.md section 3).
    quota: crate::values::quota::Quota,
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
pub fn next_instance() -> u64 {
    static INSTANCES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    INSTANCES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Connections opened on this thread, for dispatcher diagnostics and tests.
/// Storage records its own observations; no callback into its callers.
pub mod connection_counts {
    use std::cell::Cell;

    thread_local! {
        static OPENED: Cell<u64> = const { Cell::new(0) };
    }

    pub fn opened() {
        OPENED.with(|count| count.set(count.get() + 1));
    }

    pub fn now() -> u64 {
        OPENED.with(Cell::get)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub mod open_counts {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    static COUNTS: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub fn watch(path: &Path) {
        COUNTS.lock().unwrap().insert(path.to_owned(), 0);
    }

    pub fn count(path: &Path) -> usize {
        *COUNTS.lock().unwrap().get(path).unwrap()
    }

    pub(super) fn opened(path: &Path) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            *count += 1;
        }
    }
}

/// The page cache each connection may keep, in KiB. `yardd` holds one
/// connection for every pass, wait and slot take under way, and SQLite's
/// default of 2,000 KiB made those caches most of what they held (t-3302).
const CACHE_KIB: i64 = 512;

impl Store {
    /// Open, or create, the database file in WAL mode. A fresh store gets
    /// its schema; one with a migration pending is refused and left as it
    /// was, since only [`Store::open_backed_up`] writes the copy a migration
    /// is promised (deploy/INSTALL.md).
    pub fn open(path: &Path, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if test_runtime::enabled() {
            template::seed(path, clock.now());
        }
        if migrate::pending_at(path)? {
            return Err(StoreError::MigrationPending(path.to_path_buf()));
        }
        Store::prepare(Store::connect(path)?, clock)
    }

    /// [`Store::open`], but when a migration is pending (folding the records
    /// of the migrations `0000_baseline` replaced counts) it first writes a `VACUUM INTO` copy of the
    /// database to `backup_dir`, named `yard-before-<last applied
    /// migration>-<UTC time>.db.zst`, so the binary that wrote the store can be
    /// put back. A
    /// fresh store has nothing to copy. Fails, leaving the store as it was,
    /// when the copy cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_backed_up(
        path: &Path,
        clock: Arc<dyn Clock>,
        backup_dir: &Path,
    ) -> Result<Store, StoreError> {
        Store::open_backed_up_for(path, clock, backup_dir, ParkRouting::default().roles)
    }

    /// [`Store::open_backed_up`] where the configured roles are `roles`,
    /// which a migration's data step may read ([`Store::is_role`]).
    fn open_backed_up_for(
        path: &Path,
        clock: Arc<dyn Clock>,
        backup_dir: &Path,
        roles: Vec<String>,
    ) -> Result<Store, StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if test_runtime::enabled() {
            template::seed(path, clock.now());
        }
        let conn = Store::connect(path)?;
        if copy_name(&conn, MIGRATIONS, &baseline::squashes())?.is_none() {
            return Store::prepare_for(conn, clock, roles);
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
        Store::prepare_for(conn, clock, roles)
    }

    /// [`Store::open_backed_up`] for the store at `path` that `yardd` and the
    /// CLI share: the shared lock is taken before the database is touched and
    /// is held for as long as the store. `roles` are the configured roles,
    /// which go in before a migration runs. The caller installs what it read
    /// from its config, then calls [`Store::settle_opening`].
    pub fn open_shared(
        path: &Path,
        clock: Arc<dyn Clock>,
        backup_dir: &Path,
        roles: Vec<String>,
    ) -> Result<Store, StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        open_counts::opened(path);
        let share = store_lock::share(path)?;
        let mut store = Store::open_backed_up_for(path, clock, backup_dir, roles)?;
        store.share = share;
        Ok(store)
    }

    /// The writes that end an opening, once the store has its routing, chief
    /// and redactor: old parks get their takers, old records their alerts,
    /// and the milestones of `lists` are seeded.
    pub fn settle_opening(&self, lists: &Milestones) -> Result<(), StoreError> {
        self.route_backfilled()?;
        self.alert_old_records()?;
        self.seed_milestones(lists)
    }

    /// Read or change what the store's opener keeps with it as a `T`, made
    /// empty at first use. The store itself never looks inside. `with` must
    /// not call this again.
    pub fn kept_by_opener<T: Default + Send + 'static, R>(
        &self,
        with: impl FnOnce(&mut T) -> R,
    ) -> R {
        let mut slot = self.opener.borrow_mut();
        let mut kept: Box<T> = slot
            .take()
            .and_then(|kept| kept.downcast().ok())
            .unwrap_or_default();
        let read = with(&mut kept);
        *slot = Some(kept);
        read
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
        connection_counts::opened();
        conn.busy_timeout(wal::BUSY_WAIT)?;
        wal::into_wal(&conn)?;
        conn.pragma_update(None, "cache_size", -CACHE_KIB)?;
        // A test store never outlives an OS crash (template.rs).
        #[cfg(any(test, feature = "test-support"))]
        if test_runtime::enabled() {
            conn.pragma_update(None, "synchronous", "OFF")?;
        }
        Ok(conn)
    }

    /// A private database in memory, for tests.
    pub fn in_memory(clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if test_runtime::enabled()
            && let Some(store) = template::in_memory(&clock)
        {
            return store;
        }
        Store::prepare(Connection::open_in_memory()?, clock)
    }

    fn prepare(conn: Connection, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        Store::prepare_for(conn, clock, ParkRouting::default().roles)
    }

    /// [`Store::prepare`] where the configured roles are `roles`.
    fn prepare_for(
        conn: Connection,
        clock: Arc<dyn Clock>,
        roles: Vec<String>,
    ) -> Result<Store, StoreError> {
        let mut store = Store::bare(conn, clock)?;
        store.routing.roles = roles;
        store.migrate()?;
        Ok(store)
    }

    /// A store over `conn` as it is: nothing migrated, nothing written.
    fn bare(conn: Connection, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        days::add_zone_date(&conn, clock.clone())?;
        #[cfg(any(test, feature = "test-support"))]
        let mut conn = conn;
        #[cfg(any(test, feature = "test-support"))]
        if test_runtime::enabled() {
            work::install(&mut conn);
        }
        let instance = next_instance();
        let merge_waiters = claims::merge_waiters(&conn, instance);
        let store = Store {
            conn,
            instance,
            merge_waiters,
            clock,
            histories: Default::default(),
            ending: Default::default(),
            seen_running: Default::default(),
            runner_up: std::cell::Cell::new(true),
            stops_unkept: false,
            keep_hosts: std::cell::Cell::new(false),
            masks: Default::default(),
            no_standing: std::cell::Cell::new(false),
            answer_follows: Default::default(),
            closing_note: Default::default(),
            quoting: Default::default(),
            pending_pick: Default::default(),
            pending_skills: Default::default(),
            owner_wake: Default::default(),
            post_wake: Default::default(),
            routing: ParkRouting::default(),
            hints: Default::default(),
            forms: Default::default(),
            split_lines: Default::default(),
            pipelines: None,
            redactor: None,
            held: None,
            remover_alert_due: Default::default(),
            only_marked: Default::default(),
            access_only: Default::default(),
            local_hosts: Default::default(),
            branch_heads: None,
            tools_repo: None,
            opener: Default::default(),
            activation: None,
            caller: None,
            chief: None,
            caller_job: None,
            quota: Default::default(),
            once_days: i64::from(decision_life::ONCE_DAYS),
            share: None,
        };
        Ok(store)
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
    fn transaction(&self) -> Result<StoreTx<'_>, StoreError> {
        StoreTx::begin(self)
    }

    /// A transaction, or `None` inside the caller's, which then commits or
    /// rolls back the work with its own: a signed console write runs the
    /// write in the transaction that consumes its challenge.
    fn join(&self) -> Result<Option<StoreTx<'_>>, StoreError> {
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

    /// One deferred snapshot for a console read's whole-channel facts and
    /// page rows. Nested reads participate in the caller's transaction.
    pub fn reading<T>(
        &self,
        read: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let snapshot = if self.conn.is_autocommit() {
            Some(rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Deferred,
            )?)
        } else {
            None
        };
        let result = read()?;
        if let Some(snapshot) = snapshot {
            snapshot.commit()?;
        }
        Ok(result)
    }

    /// The store's clock: the one time source a pass reads, so tests control it.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Time on the store's clock that never steps back: for a wait's length.
    pub fn monotonic(&self) -> Duration {
        self.clock.monotonic()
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

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod work;

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub mod testing;

#[cfg(test)]
mod tests;
