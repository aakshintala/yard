//! The store: the SQLite database and the only code that touches SQL.
//!
//! Each table group has its own file with its row types and its `impl Store`
//! block. The schema lives in `migrations/`, applied in name order at open.
//!
//! Edit it for: A schema change: add one file to `migrations/` and nothing
//! else. `build.rs` lists them in name order at compile time, so there is no
//! list to edit (see the Migrations section of `docs/contracts.md`).

mod activation_host;
mod activations;
pub mod alerts;
mod app_reports;
mod archive;
mod asked;
mod backup_copy;
mod backup_events;
mod baseline;
mod blocks;
mod board_search;
pub use board_search::{
    BoardHit, BoardKey, BoardPlace, BoardQuery, TicketHit, TopicHit, board_words,
};
pub(crate) use posts::{BetweenFilter, TopicNav, TopicPage};
mod brief_facts;
mod builds;
pub mod cards;
mod check_sightings;
mod claims;
mod close_note;
mod close_now;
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
mod deploys;
pub use deploys::{Deploy, DeployStep, Ending as DeployEnding, HostCaps, Stop as DeployStop};
mod descriptions;
mod edit_jobs;
pub use edit_jobs::{EditJob, EditResult, GateResult};
mod dispatch_stops;
pub use dispatch_stops::{DispatchStop, STOPPED as DISPATCH_STOPPED, error_key, stopped_why};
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
pub use failure_groups::{CI_TESTS_FAILED, FAILURE_GROUPED};
mod filings;
pub use filings::{FLAKY_TITLE, FlakeLine, Quarantine, TRIAGE_ASKED};
mod flakes;
mod github_calls;
mod guard;
mod handoffs;
mod headline_writes;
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
mod entries;
mod error;
pub use error::StoreError;
mod issue_sync;
pub use entries::{
    ENTRY_NAME_MAX, ENTRY_TEXT_MAX, Entry, EntryRow, EntryRowKind, EntryScope, check_entry_name,
    may_write_entry,
};
mod journal;
mod lessons;
mod local_time;
pub mod major;
mod marks;
mod merge_holds;
mod migrate;
#[cfg(test)]
use migrate::back_up_before_folding;
pub use migrate::check_backup;
use migrate::{back_up_before_migrating, copy_name};
mod model_pins;
pub(crate) mod pace;
pub use merge_holds::{MergeHold, MergeStop, TICKET_MERGE_HOLD};
pub use model_pins::ModelPin;
mod milestones;
pub use milestones::{MILESTONE_RANKED, MilestoneRow, Ranked, series_label};
mod fuel;
#[cfg(test)]
mod migration_checks;
mod overrides;
mod owner;
mod owner_rulings;
#[cfg(test)]
mod unread_marks_tests;
pub use owner_rulings::OwnerRuling;
#[cfg(test)]
mod board_memory_tests;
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
#[cfg(test)]
pub(crate) use posts::measured_post_reads;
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
mod report_figures;
mod review_trust;
pub use report_figures::{DayFigures, LeadTime, ReportFigures};
mod reviews;
mod role_sheet;
pub use role_sheet::{RoleJobs, SheetJob, StuckCause};
mod roles;
mod round_alerts;
mod rounds;
mod runs;
mod search;
pub mod second_review;
mod sends;
mod service;
mod session_log;
mod session_read;
mod shelf;
mod stale_quarantine;
pub use shelf::{ShelfItem, ShelfKind, ShelfPlace, ShelfPut};
mod severity;
mod supersede;
#[cfg(test)]
mod template;
pub use session_log::{SessionEvent, SessionRun};
pub use session_read::{RunFilter, SessionHit, SessionReader};
mod lane_sessions;
pub use lane_sessions::{LanePlace, LaneSession, lane_key};
mod role_sweeps;
pub use role_sweeps::{SweepCost, SweepItem, SweepWait};
mod sessions;
mod settings;
pub use headline_writes::{Write, WriteKind};
pub use sessions::{Compaction, Correction, RoleSession};
pub use settings::{ADMIN, SettingEvent, SettingRow, holds as holds_settings};
mod slots;
mod split;
pub use split::{TICKET_SPLIT, TICKET_WHOLE, split_faults};
mod stale_parks;
mod status_notes;
pub use status_notes::{StatusNote, StatusPrep, status_slug};
mod standing;
#[cfg(test)]
#[cfg(test)]
pub(crate) use posts::moved_conversation;
mod standing_reports;
mod standup;
mod stop_notice;
pub use standing::{STANDING_RESTORE_LINE, direct_by_subscribers};
pub use standup::{
    ChangeOp, FigureOf, LedgerEntry, LessonChange, Measured, Outcome, ProposedLesson, REPO_FIGURES,
    ROLE_FIGURES, SUMMARY_MAX_BYTES, StandupState, number, standup_line, standup_name,
};
mod hand_verdicts;
mod thread_moves;
mod thread_picks;
pub use thread_moves::ThreadMove;
mod tickets;
mod tokens;
mod tools;
pub use tools::{JobOnTools, ToolsMove, ToolsWanted};
mod triage;
mod typed_answer;
mod verdicts;
mod wake_models;
mod warmups;
pub(crate) use parks::stop_reason;
pub use verdicts::{Forgave, VERDICT_MASKED, VERDICT_POSTED, VerdictMeasures};
pub use warmups::{OpenWarmup, RecentSession, WarmupDay, WarmupEnd};
mod waits;
mod wal;
mod work_edit;
mod workflow_alerts;
mod workflow_edits;
mod workflow_question;
mod yardd_samples;
pub use work_edit::{Edited, WORK_EDITED, WorkEdit, WorkEvent};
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
use crate::types::Timestamp;

pub use activations::{
    ATTACH_STALE_SECS, Activating, Activation, ActivationState, DECLARED_WHY_MAX, Declare,
    Declared, EndReason, Ended, Exit, PostReach, Started, WAKE_ON_FORMS, WakeOn,
};
pub use archive::{ARCHIVE_HITS, ArchiveHit, ArchiveRow};
#[cfg(test)]
pub(crate) use backup_copy::gzip_copy;
pub use backup_copy::{
    COMPRESS_ARG, COPY_SUFFIXES, PRE_MIGRATION_KEEP, compress_copy, compress_in_a_child,
    compress_main, copy_reader, copy_stem, hourly_copy_time, is_compressed, unpack_copy,
};
pub(crate) use backup_copy::{copy_schema, pre_migration_copy_time};
pub use backup_events::BackupPushed;
pub use blocks::{BlockedReport, BlockedStat};
pub use brief_facts::EarlierActivation;
pub use builds::{BUILD_DAYS, Pair, RepoHostBuilds};
pub use check_sightings::CheckSighting;
pub(crate) use claims::blocker_allows_pass;
pub use claims::{Claim, Held, MergeLockKeeper};
pub use commitments::{
    CiEnd, Commitment, CommitmentState, TEXT_MAX_BYTES, TRIGGER_FORMS, Trigger, YARDD, age_words,
    days_from_civil, format_at, format_stamp, parse_at, parse_day, parse_stamp, stamp_before,
};
pub use conditions::{
    OpenCondition, WaitStat, harness_condition, harness_host, release_cleared, release_condition,
    release_headline,
};
pub use cpu_readings::{CPU_READING_DAYS, CpuPressure};
pub use days::{Day, hold_end};
pub use decisions::{
    Decision, DecisionKind, Proof, RoleDecision, Ruled, Standing, past_max_round_refusal,
    round_limit_acknowledgement,
};
pub use events::EventRow;
pub use experiment::{
    CACHE_LIFETIME_MS, CostDay, LateWake, Miss, MissDay, MissKind, QualityDay, RulingRounds,
    SessionCompactions, SessionDay, SpecGapMiss,
};
pub use files::{
    BLOCKED_EVERY_MS, CHUNK_MAX_BYTES, FILE_ADDED, FILE_BLOCKED, FILE_NAME_MAX, FILE_REMOVED,
    FILES_PER_POST, FileKind, FileLimits, FilePart, FileRow, Purge, PurgeHash, UPLOAD_WAIT_MS,
    clean_name, files_report, kind_of, sync_files, used_hashes,
};
pub use flakes::{CAPTURE_FILED, ISSUE_REOPENED, QUIET, SightingHeld, TICKET_REOPENED};
pub use fuel::{Fuel, reset_words};
pub use github_calls::{GithubAllowance, GithubCall, GithubRouteCount};
pub use handoffs::{
    AUTHOR_NODES, CONFIGURED_FORM, Handoff, JOB_ENDED, QUESTION_KINDS, REVIEWER_CLAIMS,
    SESSION_NODES, earlier_handoffs_section, finding_key, form, node_of, reviewer_claims, validate,
};
pub use helpers::{CANCELLED, Delegated, Helper, KEPT_NAMED, SlotHelper};
pub use host_workers::HostWorker;
pub use import::{FromLabels, GATE_BODY, IMPORT_BY, ImportedText, ImportedTicket, TicketNote};
pub use issue_sync::{IssueImport, Published, github_time};
#[cfg(test)]
pub(crate) use journal::tests as journal_tests;
pub use journal::{JOURNAL_TEXT_MAX, JournalFilter, JournalLine, session_of};
pub(crate) use lessons::whole_word;
pub use lessons::{
    ALWAYS_HEADING, Lesson, LessonKind, Matched, NewLesson, SCOPE_FORMS, Scope, Subject,
    SubjectKind, Wake, always_part_len, park_reasons, render_always,
};
pub(crate) use local_time::instant_of;
pub use local_time::{shown_at, shown_trigger};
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
pub use park_until::Until;
pub use park_waits::TicketWait;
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
    BETWEEN_PAGE, BetweenPage, HEADLINE_MAX, MAIN_GREEN_HEADLINE, MAIN_RED_HEADLINE, NewPost,
    OWNER, POST_EDITED, Post, PostActivation, PostEdit, PostFilter, PostKind, PostVersion,
    QuestionBody, QuestionDiff, QuestionOption, Silent, TEMPLATE_HEADLINE_CHARS,
    TEMPLATE_LINE_CHARS, TEMPLATE_LINES, TEMPLATE_TEXT_BYTES, Topic, Unstarted,
    check_question_title, check_title, first_line, fit_headline, fit_template, fit_text, headed,
    outside_comments_headline, post_activations, red_main_title, replaced_text_headline, resolves,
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
pub use reviews::{
    Cause, Causes, FINDING_DEFERRED, Finding, FindingState, NewFindings, ReviewKind, Verdict,
};
pub use role_names::{Labels, ROLE_NAME_CLEARED, ROLE_NAME_MAX, ROLE_NAME_SET};
pub use roles::{RoleState, RoleStatus};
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
pub use slots::{Caps, SlotHold, SlotWait};
pub use stale_quarantine::{StaleQuarantine, entry_ticket};
pub use tickets::{
    Effective, ExternalHold, HOLD_MAIN, HOLD_RELEASE, Hold, Milestones, Moved, NewExternalHold,
    NewTicket, PRIORITY_WHY_MAX, RETURNED, SUMMARY_MAX, TICKET_BODY_CHANGED, TICKET_EDITED,
    TICKET_FIXES_MAIN, TICKET_MARKED, TICKET_NOT_HARNESS, TICKET_RETURNED, TICKET_RUN_MARKED,
    TICKET_SUMMARY, Ticket, TicketEdit, TicketKind, TicketState, UNKNOWN_FILER, bad_summary,
    mark_bar, run_bar,
};
pub use tokens::{NewToken, Revoke, Token};
pub use triage::{TriageFacts, Untriaged, WorkFacts};
pub use waits::{HeldReport, HeldStat, OpenWait, Reason, WaitRow, Waiting, YarddRun};
pub use workflow_edits::{BranchHeads, CLOSE_HELD, PUSH_HELD, ParkCommit};
pub use works::{NewWork, Work};
pub use yardd_samples::{YARDD_SAMPLE_DAYS, YarddSample};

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
    /// Whether the post being written keeps configured host names: set
    /// around an alert whose subject is the hosts.
    keep_hosts: std::cell::Cell<bool>,
    /// What the redactor has replaced since [`Store::take_masks`] was last
    /// called: `yard post` tells its sender (t-1896).
    masks: std::cell::Cell<crate::ports::github::redact::Masks>,
    /// Whether the post being written is not recorded as Direct
    /// ([`Store::outside_standing`]).
    no_standing: std::cell::Cell<bool>,
    /// The asker, while the reply being written is the owner's typed answer
    /// to its question ([`Store::before_answer`]).
    answer_follows: std::cell::RefCell<Option<String>>,
    /// The asker, while the post being written is the note that closes its
    /// question ([`Store::close_with_note`]).
    closing_note: std::cell::RefCell<Option<String>>,
    /// Set while an owner's own post queues activations (`caused_by`).
    owner_wake: std::cell::Cell<bool>,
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
    /// The pipelines config loaded and each repo's choice among them: what
    /// an unpark of a park past `max_round` reads the limit now in force
    /// from. Empty in a store opened without config.
    pipelines: Option<(
        crate::conductor::pipeline_load::Loaded,
        std::collections::BTreeMap<
            String,
            Option<crate::conductor::pipeline_load::PipelineSetting>,
        >,
    )>,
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
    /// The configured hosts that run inside `yardd`: they are connected
    /// with no worker of their own (worker.md).
    local_hosts: std::collections::BTreeSet<String>,
    /// How yardd reads a remote branch's head with its own token, to
    /// release a `workflow_edit` park: none in a store opened elsewhere.
    branch_heads: Option<workflow_edits::BranchHeads>,
    /// The tools repo (`[tools] repo`): a merge into it asks for a deploy.
    tools_repo: Option<String>,
    /// The config in force as of the last read of the stored settings that
    /// succeeded, kept for a read that fails after it (settings.md).
    pub(crate) last_settings: std::cell::RefCell<Option<Arc<crate::config::Config>>>,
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

#[cfg(test)]
pub(crate) mod open_counts {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    static COUNTS: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) fn watch(path: &Path) {
        COUNTS.lock().unwrap().insert(path.to_owned(), 0);
    }

    pub(crate) fn count(path: &Path) -> usize {
        *COUNTS.lock().unwrap().get(path).unwrap()
    }

    pub(super) fn opened(path: &Path) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            *count += 1;
        }
    }
}

impl Store {
    /// Open, or create, the database file in WAL mode. A fresh store gets
    /// its schema; one with a migration pending is refused and left as it
    /// was, since only [`Store::open_backed_up`] writes the copy a migration
    /// is promised (deploy/INSTALL.md).
    pub fn open(path: &Path, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        #[cfg(test)]
        template::seed(path, clock.now());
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
        #[cfg(test)]
        template::seed(path, clock.now());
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

    /// [`Store::open_backed_up`] with the database and backup directory the
    /// config names: how `yardd` and the CLI open the live store.
    pub fn open_configured(
        config: &crate::config::Config,
        clock: Arc<dyn Clock>,
    ) -> Result<Store, StoreError> {
        #[cfg(test)]
        open_counts::opened(&config.database);
        let share = store_lock::share(&config.database)?;
        // The roles go in before a migration runs: no setting `yard set`
        // stores adds or removes one, so the config alone names them.
        let mut store = Store::open_backed_up_for(
            &config.database,
            clock,
            &config.service.backup_dir,
            config.role_names().into_iter().map(String::from).collect(),
        )?;
        store.share = share;
        // Who gets each alert, as `yard set` left it
        // (`docs/design/settings.md`).
        let routing = match store.settings()?.iter().any(|row| row.ignored.is_none()) {
            false => config.park_routing(),
            true => routed(config, &store)?,
        };
        let store = store
            .try_with_routing(routing)?
            .with_chief(config.chief())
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
            )
            .with_local_hosts(
                config
                    .hosts
                    .keys()
                    .filter(|host| !config.remote(host))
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
        crate::dispatcher::counts::store_opened();
        conn.busy_timeout(wal::BUSY_WAIT)?;
        wal::into_wal(&conn)?;
        // A test store never outlives an OS crash (template.rs).
        #[cfg(test)]
        conn.pragma_update(None, "synchronous", "OFF")?;
        Ok(conn)
    }

    /// A private database in memory, for tests.
    pub fn in_memory(clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        #[cfg(test)]
        if let Some(store) = template::in_memory(&clock) {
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
        #[cfg(test)]
        let mut conn = conn;
        #[cfg(test)]
        work::install(&mut conn);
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
            keep_hosts: std::cell::Cell::new(false),
            masks: Default::default(),
            no_standing: std::cell::Cell::new(false),
            answer_follows: Default::default(),
            closing_note: Default::default(),
            owner_wake: Default::default(),
            routing: ParkRouting::default(),
            hints: Default::default(),
            forms: Default::default(),
            split_lines: Default::default(),
            pipelines: None,
            redactor: None,
            held: None,
            only_marked: Default::default(),
            local_hosts: Default::default(),
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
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

    /// One deferred snapshot for a console read's whole-channel facts and
    /// page rows. Nested reads participate in the caller's transaction.
    pub(crate) fn reading<T>(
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

/// The park routing of the config in force. Apart, so the config it
/// builds is on this frame's stack only when a value is set.
#[inline(never)]
fn routed(config: &crate::config::Config, store: &Store) -> Result<ParkRouting, StoreError> {
    Ok(crate::settings::in_force(config, store)?.park_routing())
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
mod work;

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::Store;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::{NewTicket, Ticket, TicketKind};
    use crate::types::{TicketId, Timestamp};

    /// Seed unrelated posts for a test of an activation's write list. The
    /// posts trigger records each write just as it does for a normal post.
    pub(crate) fn seed_activation_posts(store: &Store, activation: i64, count: i64) {
        store.conn.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 WHERE ?2 > 0 UNION ALL SELECT x + 1 FROM n WHERE x < ?2)
             INSERT INTO posts (at, sender, addressee, kind, body, activation)
             SELECT ?1, 'flywheel', 'surveyor', 'post', 'hello', ?3 FROM n",
            rusqlite::params![store.now().0, count, activation],
        ).unwrap();
    }

    pub(crate) use super::work::{Taken, count_operation};

    /// Replace the clock on an in-memory fixture.
    pub(crate) fn set_clock(store: &mut Store, clock: Arc<dyn crate::ports::clock::Clock>) {
        store.clock = clock;
    }

    /// The work a store does from now on, as [`count_work`] counts it.
    #[derive(Clone, Default)]
    pub(crate) struct Work {
        /// Each `SELECT` the store prepares, subqueries counted: its
        /// statements.
        pub selects: Arc<AtomicUsize>,
        /// Its SQL steps, in thousands.
        pub steps: Arc<AtomicUsize>,
    }

    impl Work {
        /// `(selects, steps in thousands)` so far.
        pub(crate) fn taken(&self) -> (usize, usize) {
            (
                self.selects.load(Ordering::SeqCst),
                self.steps.load(Ordering::SeqCst),
            )
        }
    }

    /// Count the statements `store` prepares and the SQL steps it runs from
    /// now on: the cost of a read, without timing it.
    pub(crate) fn count_work(store: &mut Store) -> Work {
        use rusqlite::hooks::{AuthAction, Authorization};
        let work = Work::default();
        let selects = work.selects.clone();
        store
            .conn
            .authorizer(Some(move |context: rusqlite::hooks::AuthContext<'_>| {
                if matches!(context.action, AuthAction::Select) {
                    selects.fetch_add(1, Ordering::SeqCst);
                }
                Authorization::Allow
            }))
            .unwrap();
        let steps = work.steps.clone();
        store
            .conn
            .progress_handler(
                1000,
                Some(move || {
                    steps.fetch_add(1, Ordering::SeqCst);
                    false
                }),
            )
            .unwrap();
        work
    }

    /// Merges the search index into one segment. How many segments the last
    /// writes left varies with their number, and SQLite's own lookups in
    /// each are counted by [`count_work`]: call it first to compare searches.
    pub(crate) fn merge_search_index(store: &Store) {
        store
            .conn
            .execute_batch("INSERT INTO board_text (board_text) VALUES ('optimize')")
            .unwrap();
    }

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
                fyi: Vec::new(),
                decision: None,
                detail: Some(detail.to_string()),
                card: None,
                card_text: None,
                card_answer: None,
                turn: false,
                revision: 1,
                edited: false,
            })
            .unwrap()
    }

    /// `store` with `role` activating, writing as a running activation of
    /// it, and that activation's id.
    pub(crate) fn as_running_activation(store: Store, role: &str) -> (Store, i64) {
        let mut routing = store.routing.clone();
        routing.activating.insert(
            role.to_string(),
            super::Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_minutes: 30,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        let store = store.with_routing(routing);
        let subject = super::Subject::parse("improve").unwrap();
        let row = store.start_activation(role, subject, "owner").unwrap();
        let started = super::Started {
            key: row.job_key(),
            ..super::Started::default()
        };
        store.mark_running(row.id, &started).unwrap();
        (store.with_activation(row.id, role), row.id)
    }

    /// Copy a store built by [`store`] to an independent test connection.
    /// Both use the same test routing and fixed initial clock.
    pub(crate) fn copy_store(source: &Store) -> Store {
        let (mut copy, _) = store();
        let backup = rusqlite::backup::Backup::new(&source.conn, &mut copy.conn).unwrap();
        backup
            .run_to_completion(128, std::time::Duration::ZERO, None)
            .unwrap();
        drop(backup);
        copy
    }

    pub(crate) fn store() -> (Store, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::in_memory(clock.clone())
            .unwrap()
            .with_routing(routing());
        (store, clock)
    }

    /// The routing of `yard.example.toml`, its three roles and what each
    /// takes, less its repo's role.
    pub(crate) fn team() -> super::ParkRouting {
        use crate::config::RoleList;
        let switchyard = RoleList::of(&["switchyard"]);
        let flywheel = RoleList::of(&["flywheel"]);
        super::ParkRouting {
            roles: ["surveyor", "flywheel", "switchyard"]
                .map(String::from)
                .to_vec(),
            workflows: vec!["switchyard".to_string()],
            unknown_filer: "surveyor".to_string(),
            triage: "surveyor".to_string(),
            ratifiers: [
                ("surveyor", "flywheel"),
                ("flywheel", "surveyor"),
                ("switchyard", "surveyor"),
            ]
            .map(|(role, ratifier)| (role.to_string(), ratifier.to_string()))
            .into(),
            alerts: crate::config::Alerts {
                host: switchyard.clone(),
                github_repo: switchyard.clone(),
                ci_queued: switchyard.clone(),
                activation_failed: switchyard.clone(),
                token_cap: flywheel.clone(),
                quota: flywheel.clone(),
                idle: flywheel,
                github: RoleList::of(&["switchyard", "flywheel"]),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// [`team`] with its set-up roles, so a card to the owner names them,
    /// and with its one repo, `example/widgets`, as flywheel's: a park
    /// on a [`new_ticket`] goes to flywheel.
    pub(crate) fn routing() -> super::ParkRouting {
        super::ParkRouting {
            set_up: ["flywheel", "surveyor", "switchyard"]
                .map(String::from)
                .to_vec(),
            repo_roles: [("example/widgets".to_string(), "flywheel".to_string())].into(),
            ..team()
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

    /// `count` activations of `role` queued at `at`, each its own row.
    pub(crate) fn queued_activations(store: &Store, role: &str, count: usize, at: i64) {
        for _ in 0..count {
            let id = ended_activation(store, role, (at, at), [None; 5], "h");
            store
                .conn
                .execute(
                    "UPDATE activations SET state = 'queued', end_reason = NULL,
                         started_at = NULL, ended_at = NULL
                     WHERE id = ?1",
                    rusqlite::params![id],
                )
                .unwrap();
        }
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

    /// A kept helper of a running activation of `role`, whose token is
    /// `token`, that ended done with its text at `log`.
    pub(crate) fn ended_kept_helper(
        store: Store,
        role: &str,
        token: &str,
        log: &std::path::Path,
    ) -> (Store, crate::types::JobId) {
        let activation = running_activation(&store, role);
        // Not `improve`, whose activations may not run a job.
        execute(
            &store,
            "UPDATE activations SET subject_kind = 'post', subject_id = 1 WHERE id = ?1",
            [activation],
        );
        let hash = crate::service::actor::hash(token);
        store
            .issue_activation_token(activation, role, &hash, Timestamp(i64::MAX))
            .unwrap();
        let store = store.with_activation(activation, role);
        let (helper, _) = store.new_kept_helper("model-a", 1).unwrap();
        store
            .finish_helper(
                helper.id,
                crate::ports::job_runner::JobState::Succeeded,
                &log.display().to_string(),
                (None, &Default::default()),
                None,
            )
            .unwrap();
        (store, helper.id)
    }

    /// A running activation of `role` on `ticket`, started at `at`.
    pub(crate) fn running_on_ticket(store: &Store, role: &str, ticket: i64, at: i64) {
        let id = ended_activation(store, role, (at, at), [None; 5], "h");
        store
            .conn
            .execute(
                "UPDATE activations SET state = 'running', end_reason = NULL, ended_at = NULL,
                     ticket = ?2
                 WHERE id = ?1",
                rusqlite::params![id, ticket],
            )
            .unwrap();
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

    /// Run a bulk test fixture without per-row triggers. The fixture must
    /// explicitly populate their derived rows and compare against real writes.
    pub(crate) fn without_triggers<T>(store: &Store, f: impl FnOnce() -> T) -> T {
        use rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER;
        struct Restore<'a>(&'a rusqlite::Connection, bool);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0
                    .set_db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER, self.1)
                    .unwrap();
            }
        }
        let enabled = store
            .conn
            .db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER)
            .unwrap();
        store
            .conn
            .set_db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
            .unwrap();
        let _restore = Restore(&store.conn, enabled);
        f()
    }

    /// Run `sql` on the store's connection: a fixture no command writes.
    pub(crate) fn execute(store: &Store, sql: &str, params: impl rusqlite::Params) {
        store.conn.execute(sql, params).unwrap();
    }

    /// Add `n` of each row that the deliverer's pass and the store's open
    /// have no work for: jobs that ended, posts, park notices, park threads
    /// that are settled, open threads, and owner's answers with a life.
    pub(crate) fn seed_settled_rows(store: &Store, n: i64) {
        let old = ticket(store, "settled rows", &[]).id;
        let run = store.start_run(old, "lane-host").unwrap();
        let rows = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)";
        let post = "INSERT INTO posts (at, sender, addressee, kind, ticket, body)";
        store
            .atomically(|| {
                execute(
                    store,
                    &format!(
                        "INSERT INTO jobs (run_id, kind, key, handle, state, started_at, ended_at)
                         {rows} SELECT ?2, 'build', 'settled-' || i, 'settled-' || i, 'done', 1, 2
                         FROM n"
                    ),
                    [n, run.0],
                );
                for (kind, body) in [
                    ("post", "ordinary"),
                    ("park", "stopped in build: a notice"),
                    ("park", "stopped in build: a thread"),
                    ("post", "a thread"),
                ] {
                    execute(
                        store,
                        &format!(
                            "{post} {rows} SELECT 1, 'yardd', 'flywheel', '{kind}', ?2, '{body}'
                             FROM n"
                        ),
                        [n, old.0],
                    );
                }
                execute(
                    store,
                    "INSERT INTO topic_roots (root)
                     SELECT id FROM posts WHERE ticket = ?1 AND body LIKE '%a thread'",
                    [old.0],
                );
                execute(
                    store,
                    "INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body, detail)
                     SELECT 1, 'yardd', 'all', 'event', id, id, 'Resolved', 'card resolved'
                     FROM posts WHERE ticket = ?1 AND kind = 'park' AND body LIKE '%a thread'",
                    [old.0],
                );
                execute(
                    store,
                    &format!(
                        "INSERT INTO decisions (ticket_id, n, kind, text, at, recorded_by,
                                                said_at, life)
                         {rows} SELECT ?2, i, 'owner_session', 'Yes.', 1, 'surveyor', 1, 'once'
                         FROM n"
                    ),
                    [n, old.0],
                );
                Ok::<_, super::StoreError>(())
            })
            .unwrap();
    }

    /// How SQLite runs `sql`, whose parameters are all bound to 1: a line for
    /// each table it reads, naming the index it uses.
    pub(crate) fn query_plan(store: &Store, sql: &str) -> Vec<String> {
        let mut explain = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let ones = vec![1; explain.parameter_count()];
        explain
            .query_map(rusqlite::params_from_iter(ones), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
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
mod tests;
