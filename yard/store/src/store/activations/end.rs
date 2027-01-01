//! Ending an activation (`docs/design/roles.md`, section 3, "How an
//! activation ends"): the end a session declares of itself, the reason the
//! store reads when its job exits, and whether it runs again or alerts.
//!
//! Holds: `EndReason`, what `yard activation end` declares, what the engine
//! read of an ended job, and the store calls that declare and record an end.
//!
//! Edit it for: an end reason, `yard activation end`, when an end is
//! retried, or the failed-twice alert.

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::{Activation, ActivationState, failed_key};
use crate::store::commitments::{CommitmentState, YARDD};
use crate::store::lessons::{Subject, SubjectKind, Wake};
use crate::store::posts::OWNER;
use crate::store::{PostKind, Store, StoreError, TicketState, text};
use crate::values::ids::Timestamp;

/// How an activation ended (section 3, "How an activation ends"; D-169-1, 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Settled,
    Waiting,
    Unsettled,
    Timeout,
    Failed,
    /// `yard activation stop` ended it: not restarted, no alert.
    Stopped,
    /// The harness compacted its session and `restore` did not record it
    /// (section 10): its session is reset and it is restarted once.
    Compacted,
    /// `yardd` found it still running when it started, and its job had
    /// been cut off with no exit recorded (`lost`) by the restart
    /// (D-1114-1): restarted, never counted toward "failed twice".
    Interrupted,
}

impl EndReason {
    /// Whether an activation that ended so is started once more.
    pub fn retried(self) -> bool {
        matches!(
            self,
            EndReason::Unsettled
                | EndReason::Timeout
                | EndReason::Failed
                | EndReason::Compacted
                | EndReason::Interrupted
        )
    }
}

/// An end an activation declared of itself (section 3, "How an activation
/// ends"; D-1156-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Declared {
    /// `settled` or `waiting`.
    pub end: EndReason,
    /// The name it waits on, for `waiting`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Its `--why` line.
    pub why: String,
    pub at: Timestamp,
    /// The post `yard topic pass` was made on, when the declaration is a
    /// pass (D-1142-1; an alias of `--settled`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post: Option<i64>,
}

/// What `yard activation end` declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declare {
    /// Nothing more is owed on the subject.
    Settled,
    /// The subject waits on this configured role, or the owner.
    WaitingOn(String),
}

/// The longest `--why` line a declaration stores, in bytes after trimming.
pub const DECLARED_WHY_MAX: usize = 300;

/// Why the engine ends an activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The job ended: succeeded is `DONE` or `DONE_WITH_CONCERNS`.
    Job { succeeded: bool },
    /// Stopped at `activation_max_minutes`.
    Timeout,
    /// Stopped by `yard activation stop`.
    Stopped,
    /// Stopped because its session was compacted and `restore` did not
    /// record it (section 10).
    Compacted,
    /// Its job was cut off by a restart of `yardd`, which found it still
    /// running when it started (D-1114-1).
    Interrupted,
}

/// What the engine read of the job when it ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ended {
    pub log: Option<String>,
    /// Last stderr line, read by the local activation runner for the host hold.
    pub startup_error: Option<String>,
    /// The job's reported total; None when it reported none.
    pub tokens: Option<u64>,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    /// The job's wall time as its record gives it.
    pub wall_ms: Option<u64>,
    pub cost_usd: Option<f64>,
    /// Whether `cost_usd` is the harness session's total so far (P-467).
    pub cost_per_session: Option<bool>,
    /// The context in tokens the job's newest turn read (section 10).
    pub last_context: Option<u64>,
    /// How many of its owner messages, counted from the last, the session
    /// was not seen to take; None when the job did not say.
    pub owner_unread: Option<u32>,
    /// How the job's harness ended when not well, as `Usage::failure` says.
    pub failure: Option<String>,
    /// When one shell command first failed twice with the same error text,
    /// in milliseconds since the epoch.
    pub repeated_error_at: Option<i64>,
}

// A cost is read from JSON, which has no NaN.
impl Eq for Ended {}

impl Store {
    /// `yard activation hand-up` (D-1777-1 point 3): running activation
    /// `id` leaves its subject to the normal model, which follows its clean
    /// exit. Refused from a run already on it.
    pub fn hand_up_activation(&self, id: i64, why: &str) -> Result<(), StoreError> {
        self.hand_up(id, why, false)
    }

    /// [`Store::hand_up_activation`] for an earlier answer the owner said
    /// was wrong (`--corrected`).
    pub fn hand_up_corrected(&self, id: i64, why: &str) -> Result<(), StoreError> {
        self.hand_up(id, why, true)
    }

    fn hand_up(&self, id: i64, why: &str, corrected: bool) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let why = self.check_hand_up(id, why)?;
        self.record_hand_up(id, &why, corrected)?;
        tx.commit()?;
        Ok(())
    }

    /// Records a hand-up by run `id` whose `why` [`Store::check_hand_up`]
    /// has checked: the line, and the run's move. Opens no transaction of
    /// its own, so a caller's transaction holds it.
    pub(in crate::store) fn record_hand_up(
        &self,
        id: i64,
        why: &str,
        corrected: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET hand_up = ?2 WHERE id = ?1",
            params![id, why],
        )?;
        // In an owner's thread this is the move, unless one is recorded
        // already: the first sign stored stands.
        let sign = match corrected {
            true => "corrected",
            false => "asked",
        };
        self.record_run_move(id, sign)
    }

    /// The reason of a hand-up by run `id`, refused from one that may make
    /// none.
    pub(in crate::store) fn check_hand_up(&self, id: i64, why: &str) -> Result<String, StoreError> {
        let refused = |why: String| Err(StoreError::Activation(why));
        let why = why.trim();
        if why.is_empty() || why.contains(['\n', '\r']) || why.len() > DECLARED_WHY_MAX {
            return refused(format!(
                "--why is one line of 1 to {DECLARED_WHY_MAX} bytes"
            ));
        }
        if self.activation(id)?.state != ActivationState::Running {
            return refused(format!("A-{id} is not running"));
        }
        if !self.hand_over(id)?.wake_model {
            return refused(format!(
                "A-{id} is on your role's normal model: decide it here"
            ));
        }
        if self.run_picked(id)? {
            return refused(format!(
                "the owner picked this model for this thread: answer what you can and say in \
                 your reply that the rest needs Opus (A-{id} does not hand up)"
            ));
        }
        Ok(why.to_string())
    }

    /// `yard activation end` (section 3; D-1156-1): running activation `id`
    /// declares its own end, with a one-line `why`. The last declaration
    /// stands. `--settled` is refused, saying what is open, while the store
    /// holds the subject open: a park still parked, an unanswered alert
    /// whose cause yardd closes, another alert not ended, or a commitment
    /// not done or dropped; an improve run settles by its report.
    /// `--waiting-on` names a configured role or the owner.
    pub fn declare_activation_end(
        &self,
        id: i64,
        declare: &Declare,
        why: &str,
    ) -> Result<Activation, StoreError> {
        let refused = |why: String| Err(StoreError::Activation(why));
        let why = why.trim();
        if why.is_empty() {
            return refused("--why is empty: say in one line why".to_string());
        }
        if why.contains(['\n', '\r']) {
            return refused("--why is more than one line".to_string());
        }
        if why.len() > DECLARED_WHY_MAX {
            return refused(format!("--why is over {DECLARED_WHY_MAX} bytes"));
        }
        let tx = self.transaction()?;
        let row = self.activation(id)?;
        if row.state != ActivationState::Running {
            return refused(format!("A-{id} is not running"));
        }
        let subject = row.subject()?;
        let (end, on) = match declare {
            Declare::Settled => {
                if subject.kind == SubjectKind::Improve {
                    return refused(
                        "an improve run settles by its report: write it with the command your \
                         brief names"
                            .to_string(),
                    );
                }
                if let Some(open) = self.held_open(&row, subject)? {
                    return refused(open);
                }
                (EndReason::Settled, None)
            }
            Declare::WaitingOn(name) => {
                if name != OWNER && !self.routing.roles.iter().any(|role| role == name) {
                    return refused(format!("{name} is neither a configured role nor the owner"));
                }
                (EndReason::Waiting, Some(name.clone()))
            }
        };
        self.write_declaration(id, end, on.as_deref(), why, None)?;
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The one write of a declared end, for `yard activation end` and its
    /// alias `yard topic pass` (`pass` is the post it was made on). The
    /// last declaration replaces the one before it, pass included.
    pub(in crate::store) fn write_declaration(
        &self,
        id: i64,
        end: EndReason,
        on: Option<&str>,
        why: &str,
        pass: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET declared = ?2, declared_on = ?3, declared_why = ?4,
                 declared_at = ?5, pass_post = ?6, post_after_settled = 0,
                 post_after_settled_owner = 0, wait_ticket = NULL, wait_why = NULL
             WHERE id = ?1",
            params![id, text(&end)?, on, why, self.now().0, pass],
        )?;
        Ok(())
    }

    /// What the store still holds open on `row`'s subject, which settles by
    /// its own command, worded for a refused `--settled`; None when the
    /// subject is a post or thread the store cannot judge (D-1156-1, 2).
    pub(in crate::store) fn held_open(
        &self,
        row: &Activation,
        subject: Subject,
    ) -> Result<Option<String>, StoreError> {
        let Some(id) = subject.id else {
            return Ok(None);
        };
        if self.subject_is_alert(subject)? {
            let post = self.post(id)?;
            let root = post.topic.unwrap_or(id);
            let alert = self.alert_of_post(root)?;
            let open = match &alert {
                Some(alert) => alert.ended_at.is_none(),
                None => self.topic(root)?.open,
            };
            if !open {
                return Ok(None);
            }
            let root_post = self.post(root)?;
            if root_post.addressee != row.role {
                return Ok(Some(format!(
                    "the alert #{root} is still open: it is addressed to {}, not {}; ask its recipient to deal with it",
                    root_post.addressee, row.role
                )));
            }
            match self.check_alert_close(&root_post, &row.role) {
                Err(StoreError::Board(_)) => {
                    if self.alert_delivery_answered(root)? {
                        return Ok(None);
                    }
                    return Ok(Some(format!(
                        "the alert #{root} is still open: reply with yard post --reply-to {root}, then end again"
                    )));
                }
                Err(err) => return Err(err),
                Ok(()) => {}
            }
            let hand = alert.as_ref().is_some_and(|alert| alert.owner.is_none());
            return Ok(Some(if hand {
                format!(
                    "the alert #{root} is still open: close it with yard resolve {root} --by {}, or hand it on with yard alert hand {root} --why <why>",
                    row.role
                )
            } else {
                format!(
                    "the alert #{root} is still open: close it with yard resolve {root} --by {}",
                    row.role
                )
            }));
        }
        Ok(match subject.kind {
            SubjectKind::Alerts => (!self.current_alert_batch_members(id)?.is_empty())
                .then(|| "the alert batch still has current unanswered alerts".to_string()),
            SubjectKind::Park => match row.ticket {
                Some(ticket) if self.park_still_parked(ticket, id)? => Some(format!(
                    "{ticket}'s park is still open: unpark it, answer it, or close the ticket"
                )),
                _ => None,
            },
            SubjectKind::Due => {
                if subject.wake == Some(Wake::Sweep) {
                    let open: Vec<String> = self
                        .current_sweep_items(id)?
                        .iter()
                        .filter(|item| item.needs_answer())
                        .map(crate::store::SweepItem::name)
                        .collect();
                    return Ok((!open.is_empty()).then(|| {
                        format!(
                            "still open: {}: unpark, answer, close or write a yard note on each stopped ticket, \
                             reply to each alert, pass a role post with yard topic pass <post> --why <reason> when no answer is needed, and mark each reminder done or drop it \
                             with yard commitment",
                            open.join(", ")
                        )
                    }));
                }
                // A plain due subject is the commitment itself; a repeating
                // trigger's fire is its due post, which opens with the
                // commitment's name.
                if subject.wake == Some(Wake::Reminders) {
                    let open: Vec<String> = self
                        .current_reminders(id)?
                        .iter()
                        .filter(|one| !one.repeat)
                        .map(crate::store::Commitment::name)
                        .collect();
                    return Ok((!open.is_empty()).then(|| {
                        format!(
                            "reminders still open: {}: mark each done or drop it with yard \
                             commitment",
                            open.join(", ")
                        )
                    }));
                }
                let commitment = match subject.wake {
                    None => Some(self.commitment(id)?),
                    Some(Wake::Fire) => self.fire_commitment(id)?,
                    Some(_) => None,
                };
                commitment.and_then(|commitment| {
                    matches!(
                        commitment.state,
                        CommitmentState::Open | CommitmentState::Fired
                    )
                    .then(|| {
                        format!(
                            "commitment {} is still open: mark it done or drop it with yard \
                             commitment",
                            commitment.name()
                        )
                    })
                })
            }
            _ => None,
        })
    }

    /// The commitment a fire's due post `post` is about: its body names it
    /// after the headline, `C-<id>: <text>`.
    pub fn fire_commitment(
        &self,
        post: i64,
    ) -> Result<Option<crate::store::Commitment>, StoreError> {
        let body = self.post(post)?.body;
        let id = body
            .split("\n\nC-")
            .nth(1)
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .and_then(|digits| digits.parse::<i64>().ok());
        match id {
            Some(id) => Ok(Some(self.commitment(id)?)),
            None => Ok(None),
        }
    }

    /// End a running activation, or a queued one whose start failed: record its end reason, read from the
    /// store, and what its job reported, in one transaction. An
    /// `unsettled`, `timeout` or `failed` end queues one restart (a
    /// `timeout` or `failed` one's resumes its session when it may,
    /// docs/design/roles.md, section 5); a second in a row alerts `owner` instead. A `stopped` end starts
    /// nothing. Another end with a new event on the subject while it ran
    /// queues a new activation.
    pub fn end_activation(
        &self,
        id: i64,
        exit: Exit,
        ended: &Ended,
    ) -> Result<Activation, StoreError> {
        let tx = self.transaction()?;
        // A post still on its way when the session ended was not read in
        // it: it starts the activation again as it would have
        // (`docs/design/harness.md` section 2).
        let current = self.activation_placement_current(id)?;
        if current && self.activation(id)?.state != ActivationState::Ended {
            self.end_pending_sends(id)?;
        }
        let row = self.activation(id)?;
        if row.state == ActivationState::Ended {
            return Err(StoreError::Activation(format!("A-{id} has already ended")));
        }
        let reason = match (current, exit) {
            (false, _) => EndReason::Stopped,
            (true, exit) => match exit {
                Exit::Stopped => EndReason::Stopped,
                Exit::Timeout => EndReason::Timeout,
                Exit::Compacted => EndReason::Compacted,
                Exit::Interrupted => EndReason::Interrupted,
                Exit::Job { succeeded } => self.end_reason(&row, succeeded)?,
            },
        };
        if current && let Some(placed) = self.placed(id)? {
            self.activation_host_ended_on(&placed.host, reason, ended)?;
        }
        let now = self.now();
        let figure = |value: Option<u64>| value.map(|value| value as i64);
        self.conn.execute(
            "UPDATE activations SET state = 'ended', end_reason = ?2, ended_at = ?3, log = ?4,
                 tokens = ?5, usage_unknown = ?6, tokens_in = ?7, tokens_out = ?8,
                 cache_read = ?9, cache_write = ?10, wall_ms = ?11, cost_usd = ?12,
                 cost_per_session = ?13, last_context = ?14
             WHERE id = ?1",
            params![
                id,
                text(&reason)?,
                now.0,
                ended.log,
                figure(ended.tokens),
                ended.tokens.is_none(),
                figure(ended.tokens_in),
                figure(ended.tokens_out),
                figure(ended.cache_read),
                figure(ended.cache_write),
                figure(ended.wall_ms),
                ended.cost_usd,
                ended.cost_per_session,
                figure(ended.last_context),
            ],
        )?;
        // Retain late usage/logs as history, but never settle messages, end
        // the replacement's conversation, retry or publish an old outcome.
        if !current {
            self.revoke_activation_tokens(id)?;
            let row = self.activation(id)?;
            tx.commit()?;
            return Ok(row);
        }
        // A model answers only once it has every message it was started with,
        // so a run that used tokens or ended well took them all. Of any
        // other that did not say, none is known to be read.
        let answered = matches!(exit, Exit::Job { succeeded: true })
            || ended
                .tokens
                .or(row.tokens.map(|n| n.max(0) as u64))
                .is_some_and(|tokens| tokens > 0);
        match ended.owner_unread {
            None if answered => {}
            unread => self.end_owner_messages(id, unread)?,
        }
        self.keep_placed_helpers(id)?;
        self.revoke_activation_tokens(id)?;
        // A stop stops the kept helpers too, so nothing waits for them.
        if reason == EndReason::Stopped {
            self.drop_kept(id)?;
        }
        let run = crate::values::transcript::TranscriptSize::of_run(
            ended.last_context,
            ended
                .log
                .as_deref()
                .and_then(crate::local_effects::transcript_bytes),
        );
        self.session_ended(row.session_id, now, run, row.resumed)?;
        let subject = row.subject()?;
        let role_restart = reason == EndReason::Stopped
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM activation_role_restarts WHERE activation = ?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )?;
        self.conn.execute(
            "DELETE FROM activation_role_restarts WHERE activation = ?1",
            [id],
        )?;
        let mut answered_owner = false;
        if role_restart {
            for root in self.subject_roots(&row.role, subject, row.ticket)? {
                answered_owner |= self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM posts p LEFT JOIN posts parent ON parent.id = p.reply_to
                     WHERE p.activation = ?1 AND p.reply_to IS NOT NULL AND p.topic = ?2
                       AND (parent.sender = 'owner' OR p.addressee = 'owner'
                            OR EXISTS(SELECT 1 FROM json_each(p.tags) WHERE value = 'owner')
                            OR EXISTS(SELECT 1 FROM posts o WHERE (o.id = ?2 OR o.topic = ?2)
                                      AND o.id < p.id AND o.sender = 'owner')))",
                    params![id, root],
                    |row| row.get::<_, bool>(0),
                )?;
            }
        }
        let restart_unanswered = role_restart && !answered_owner;
        // A role that runs well again ends its failed-twice alerts
        // (console-api.md, Alerts a role acts on).
        if matches!(reason, EndReason::Settled | EndReason::Waiting) {
            self.end_failing(&row.role)?;
            // Any other end lists them again in the next brief (D-1475-1).
            if !self.hand_over(id)?.moves() {
                self.use_met_listings(id)?;
            }
        }
        // A compacted session lost its state: the subject starts again
        // fresh, and the role is told what the activation wrote (section 10).
        let writes = match reason {
            EndReason::Compacted => {
                if let Some(session) = row.session_id {
                    self.conn.execute(
                        "UPDATE sessions SET job = NULL, reset_at = ?2, reset_by = ?3,
                             reset_why = ?4
                         WHERE id = ?1",
                        params![
                            session,
                            now.0,
                            YARDD,
                            format!("A-{id} was compacted without its state put back")
                        ],
                    )?;
                }
                Some(self.activation_writes(id)?)
            }
            _ => None,
        };
        // A run that handed up, was sent what needs the normal model, or
        // showed trouble in an owner's thread is followed by one run on it,
        // in place of any restart or resume.
        self.record_move_of_ended_run(id, ended.repeated_error_at)?;
        self.move_on_trouble(&row, reason, ended)?;
        let hand = self.hand_over(id)?;
        if hand.forces_normal() {
            self.move_session_to_normal(id)?;
        }
        // Ordinary batches return their members to a later sweep. A failed
        // handed-over run instead gets its own restart for the owed ruling.
        // Preparation runs always end after their first run (t-1772).
        let reminders = self.is_reminder_run(subject)?;
        let prep = subject.kind == SubjectKind::StatusPrep;
        let handed_failure = hand.handed_from.is_some()
            && matches!(reason, EndReason::Failed | EndReason::Timeout)
            && (subject.kind == SubjectKind::Alerts || reminders);
        if (subject.kind == SubjectKind::Alerts || reminders || prep) && !handed_failure {
            if restart_unanswered {
                let next = self.insert_activation(
                    &row.role,
                    subject,
                    row.ticket,
                    row.uncapped,
                    YARDD,
                    None,
                    row.standup,
                )?;
                self.carry_owner_cause(id, next, true)?;
                self.wake_ended_kept()?;
                let row = self.activation(id)?;
                tx.commit()?;
                return Ok(row);
            }
            if let Some(writes) = &writes {
                let (card, more) = crate::store::alerts::writes_list::compacted_card(
                    &row.role,
                    id,
                    self.subject_words(subject, row.ticket)?,
                    writes,
                );
                let post = self.write_card(PostKind::Alert, &row.role, row.ticket, None, &card)?;
                self.continue_card(&post, &more)?;
            }
            if hand.moves() {
                self.hand_over_batch(&row, subject)?;
            } else if reminders {
                self.end_reminder_run(subject, reason)?;
            } else if prep {
                self.finish_status_prep(subject.id.unwrap_or_default())?;
            } else {
                self.end_alert_batch(subject.id.unwrap_or_default())?;
            }
            self.wake_ended_kept()?;
            let row = self.activation(id)?;
            tx.commit()?;
            return Ok(row);
        }
        // While a live session is attached to its thread, nothing starts
        // for it: no restart and no follow-up (section 8).
        let attached = self.thread_attached(&row)?;
        // An event came while it ran: whatever it ended as, it starts a
        // fresh one (section 5). A stop dropped the ones before it.
        let mut follow_up = row.again || restart_unanswered;
        // Its ticket or subject is over, or is itself a failure alert: a
        // failed end alerts no one and restarts nothing (D-1075-1).
        let over = reason.retried()
            && !handed_failure
            && self.subject_settled(&row, subject, reason == EndReason::Timeout)?;
        let mut settled_post_owner = false;
        if over {
            // A declaration does not settle a later wake, but a closed ticket
            // or resolved thread still suppresses the follow-up.
            let mut without_declaration = row.clone();
            without_declaration.declared = None;
            let (post_wake, owner): (bool, bool) = self.conn.query_row(
                "SELECT post_after_settled, post_after_settled_owner FROM activations WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            follow_up = reason == EndReason::Timeout
                && post_wake
                && !self.subject_settled(&without_declaration, subject, true)?;
            settled_post_owner = follow_up && owner;
        } else if reason.retried() {
            // A restart of a resume that failed is the activation's first
            // fresh start, not a second try: it gets its own restart. The
            // resume of an `unsettled` end is that end's one restart, so a
            // failure of it starts fresh and the fresh start's end is the
            // second in a row. An interrupted activation is skipped in the
            // count: it is no failure, and does not reset it either
            // (D-1114-1, 3).
            let failed_resume = row.resumed && reason == EndReason::Failed;
            let second_try = reason != EndReason::Interrupted && !failed_resume && {
                let mut earlier = row.retry_of;
                loop {
                    let Some(id) = earlier else {
                        break false;
                    };
                    let earlier_row = self.activation(id)?;
                    if earlier_row.end_reason == Some(EndReason::Interrupted) {
                        earlier = earlier_row.retry_of;
                        continue;
                    }
                    // A failed resume is the free one unless it resumed an
                    // unsettled end: its predecessor, past any interrupted
                    // one, is then a restart, not the first try.
                    let mut before = earlier_row.retry_of;
                    while let Some(id) = before {
                        let row = self.activation(id)?;
                        if row.end_reason != Some(EndReason::Interrupted) {
                            break;
                        }
                        before = row.retry_of;
                    }
                    break !(earlier_row.resumed
                        && earlier_row.end_reason == Some(EndReason::Failed)
                        && before.is_none());
                }
            };
            // A shared part can contain alerts even after they were answered;
            // inspect its frozen membership before returning anything to a sweep.
            let has_alert = handed_failure
                && subject.wake == Some(Wake::Sweep)
                && self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM role_batch_members WHERE batch = ?1 AND kind = 'alert' AND handed = 0)",
                    [subject.id],
                    |row| row.get::<_, bool>(0),
                )?;
            if second_try && handed_failure {
                if reminders {
                    self.end_reminder_run(subject, reason)?;
                } else {
                    self.end_alert_batch(subject.id.unwrap_or_default())?;
                }
            }
            match second_try {
                // A failure alert's own activation alerts no one, however
                // it ends twice, and restarts no more (D-1075-1, 4).
                true if subject.kind == SubjectKind::Alerts
                    || has_alert
                    || self.subject_is_alert(subject)? => {}
                true => self.failed_twice(&row, subject, reason, writes.as_deref())?,
                false => {
                    if let Some(writes) = &writes {
                        let (card, more) = crate::store::alerts::writes_list::compacted_card(
                            &row.role,
                            id,
                            self.subject_words(subject, row.ticket)?,
                            writes,
                        );
                        let post =
                            self.write_card(PostKind::Alert, &row.role, row.ticket, None, &card)?;
                        // A list too long for the detail goes on in the
                        // alert's topic, before the end is recorded (D-527-1).
                        self.continue_card(&post, &more)?;
                    }
                    if !attached && !hand.moves() {
                        // A restart is of the same stand-up (section 4).
                        let next = self.insert_activation(
                            &row.role,
                            subject,
                            row.ticket,
                            row.uncapped || self.owner_post_uncapped(None, Some(id))?,
                            YARDD,
                            Some(id),
                            row.standup,
                        )?;
                        self.carry_owner_cause(id, next, true)?;
                        // It takes over the same earlier run.
                        if let Some(from) = hand.handed_from {
                            self.set_handed_from(next, from)?;
                        }
                    }
                    // The restart reads the new event too.
                    follow_up = false;
                }
            }
        }
        if (follow_up || hand.moves()) && !attached {
            let next = self.insert_activation(
                &row.role,
                subject,
                row.ticket,
                (restart_unanswered && row.uncapped)
                    || settled_post_owner
                    || self.owner_post_uncapped(None, Some(id))?,
                YARDD,
                None,
                row.standup,
            )?;
            self.carry_owner_cause(id, next, restart_unanswered)?;
            if settled_post_owner {
                self.mark_owner_caused(next)?;
            }
            if hand.moves() {
                self.set_handed_from(next, id)?;
            }
        }
        // A run's lesson changes with no stand-up, and an objection's
        // exchange (section 4).
        self.standup_activation_ended(&row)?;
        // A kept helper that ended while it ran was its own to read; unread,
        // it starts the role again (section 3, "An activation delegates").
        // After the restart and the follow-up, so it folds into them.
        self.wake_ended_kept()?;
        let row = self.activation(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Move `row`'s owner thread up when its run on a cheaper model showed
    /// trouble (roles.md section 10, "Owner threads"): a repeated command
    /// failure, or an end `failed`, `timeout` or `unsettled` that neither
    /// the harness nor the host caused.
    fn move_on_trouble(
        &self,
        row: &Activation,
        reason: EndReason,
        ended: &Ended,
    ) -> Result<(), StoreError> {
        let id = row.id;
        if reason == EndReason::Stopped
            || !self.hand_over(id)?.wake_model
            || self.owner_thread_of(id)?.is_none()
            || self.run_picked(id)?
        {
            return Ok(());
        }
        // A usage limit, a harness process that died, a lost lease, or a
        // launch that used nothing is not the model's doing.
        let interrupted = matches!(ended.failure.as_deref(), Some("limit" | "cut" | "lost"))
            || (reason == EndReason::Failed && ended.tokens == Some(0));
        let failed = !interrupted
            && matches!(
                reason,
                EndReason::Failed | EndReason::Timeout | EndReason::Unsettled
            );
        let sign = match (ended.repeated_error_at.is_some(), failed) {
            (true, _) => "repeated_error",
            (false, true) => "run_failed",
            (false, false) => return Ok(()),
        };
        self.conn
            .execute("UPDATE activations SET to_normal = 1 WHERE id = ?1", [id])?;
        self.record_run_move(id, sign)
    }

    /// `row` ended badly twice: raise its role's failed-twice alert, or add
    /// its work to the one open (console-api.md, Alerts a role acts on).
    fn failed_twice(
        &self,
        row: &Activation,
        subject: Subject,
        reason: EndReason,
        writes: Option<&[String]>,
    ) -> Result<(), StoreError> {
        let id = row.id;
        // One that failed before it got a machine is told of by its role's
        // first choice, as it would have been placed.
        let host = match self.placed(id)? {
            Some(placed) => placed.host,
            None => self.role_default_host(&row.role)?,
        };
        if self.activations_held_on(&host)? {
            return Ok(());
        }
        let reason = text(&reason)?;
        let doing = self.subject_words(subject, row.ticket)?;
        let work = self.alert_work_of(subject, row.ticket)?;
        if let Some(alert) = self.failing_alert(&row.role)? {
            let doing: String = doing
                .iter()
                .map(|part| match part {
                    crate::store::cards::Part::Words(text)
                    | crate::store::cards::Part::Fill(text) => text.as_str(),
                })
                .collect();
            let mut line = format!(
                "Also failed twice on {doing} on {}, not restarted: it ended {} both times.",
                crate::values::host_names::shown_host(&host),
                crate::store::cards::ended_words(&reason)
            );
            if let Some(writes) = writes {
                line.push_str(&format!("\nA-{id} wrote:\n{}", writes.join("\n")));
            }
            return self.add_failed_work(&alert, &work, &line);
        }
        let looker = self
            .routing
            .yardd_replies_to
            .clone()
            .unwrap_or_else(|| self.routing.unknown_filer.clone());
        let looker = self.set_up_role(&looker, Some(&row.role));
        let labels = crate::store::Labels::marks();
        let mut card = crate::store::cards::failed_twice_card(
            &row.role,
            &host,
            doing,
            &reason,
            looker.as_deref(),
            &labels,
        );
        card.detail = Some(format!(
            "activation A-{id} of {} on {} for {subject} ended {reason} twice in a row",
            labels.label(&row.role),
            crate::values::host_names::shown_host(&host)
        ));
        // The last stop of a compacted chain: one alert carries both the
        // failure and the writes (D-207-1).
        let mut more = Vec::new();
        if let Some(writes) = writes {
            card.evidence
                .push(crate::store::alerts::writes_list::writes_evidence(
                    id, writes,
                ));
            let held = card.detail.as_ref().map_or(0, |detail| detail.len() + 2);
            let room = crate::store::cards::POST_MAX_BYTES.saturating_sub(card.held_len() + held);
            if let (Some(detail), Some(list)) = (
                &mut card.detail,
                crate::store::alerts::writes_list::writes_detail(id, writes, room),
            ) {
                detail.push_str(&format!("\n\n{}", list.detail));
                more = list.more;
            }
        }
        let key = failed_key(&row.role, subject, row.ticket);
        let raise = crate::store::alerts::Raise {
            kind: crate::store::alerts::AlertKind::ActivationFailed,
            key: key.clone(),
            card,
            ticket: row.ticket,
            subject: Some(row.role.clone()),
            away: None,
        };
        let post = self.raise_alert_on(raise, &host)?;
        // A list too long for the detail goes on in the alert's topic, and
        // in each copy's (D-527-1).
        if let Some(post) = post {
            if let Some(alert) = self.open_alert(&key)? {
                self.count_first_work(alert.id, &work)?;
            }
            self.continue_card(&post, &more)?;
            for copy in self.alert_copies(&key)? {
                self.continue_card(&self.post(copy)?, &more)?;
            }
        }
        Ok(())
    }

    /// Whether the work of `row` is over (D-1075-1). A commitment's
    /// own state decides this even when its associated ticket is closed.
    pub(super) fn subject_settled(
        &self,
        row: &Activation,
        subject: Subject,
        timeout: bool,
    ) -> Result<bool, StoreError> {
        if subject.kind == SubjectKind::Due
            && matches!(subject.wake, None | Some(Wake::Fire))
            && let Some(id) = subject.id
        {
            let commitment = match subject.wake {
                Some(Wake::Fire) => self.fire_commitment(id)?,
                _ => Some(self.commitment(id)?),
            };
            if let Some(commitment) = commitment {
                return Ok(matches!(
                    commitment.state,
                    CommitmentState::Done | CommitmentState::Dropped
                ));
            }
        }
        if let Some(ticket) = row.ticket
            && self.ticket(ticket)?.state == TicketState::Closed
        {
            return Ok(true);
        }
        let Some(id) = subject.id else {
            return Ok(false);
        };
        Ok(match subject.kind {
            SubjectKind::Topic | SubjectKind::Post => {
                let post = self.post(id)?;
                let root = post.topic.unwrap_or(id);
                let yardd_alert = subject.kind == SubjectKind::Post
                    && post.kind == PostKind::Alert
                    && post.sender == YARDD
                    && post.addressee == row.role;
                // An ordinary run on a stand-up answers the owner's new
                // request; the stand-up's earlier close does not answer it.
                let ordinary_standup =
                    row.standup.is_none() && self.standup_of_topic(root)?.is_some();
                let cutoff = if subject.kind == SubjectKind::Topic {
                    self.conn.query_row(
                        "SELECT COALESCE(MAX(id), ?1) FROM posts
                         WHERE (id = ?1 OR topic = ?1) AND sender != ?2 AND at <= ?3",
                        params![root, row.role, row.queued_at.0],
                        |row| row.get::<_, i64>(0),
                    )?
                } else {
                    id
                };
                (!ordinary_standup && self.refuse_settled(root).is_err())
                    || (timeout
                        && row
                            .declared
                            .as_ref()
                            .is_some_and(|declared| declared.end == EndReason::Settled))
                    || (!timeout
                        && !yardd_alert
                        && self.conn.query_row(
                            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = ?1 AND id > ?3
                                        AND (reply_to = ?2 OR topic = ?2))",
                            params![row.role, id, cutoff],
                            |row| row.get(0),
                        )?)
            }
            SubjectKind::Park => match row.ticket {
                Some(ticket) => self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND seq > ?2
                                    AND name IN ('unparked', 'close.requested'))",
                    params![ticket.0, id],
                    |row| row.get(0),
                )?,
                None => false,
            },
            SubjectKind::Alerts => self.current_alert_batch_members(id)?.is_empty(),
            SubjectKind::Due
            | SubjectKind::Improve
            | SubjectKind::Status
            | SubjectKind::StatusPrep => false,
        })
    }

    /// Whether `subject` is a failure alert, or a thread of one: no alert
    /// is raised about an alert (D-1075-1, 4).
    fn subject_is_alert(&self, subject: Subject) -> Result<bool, StoreError> {
        let Some(id) = subject.id else {
            return Ok(false);
        };
        Ok(match (subject.kind, subject.wake) {
            (SubjectKind::Topic | SubjectKind::Post, _) | (SubjectKind::Due, Some(Wake::Post)) => {
                let post = self.post(id)?;
                post.kind == PostKind::Alert
                    || self.post(post.topic.unwrap_or(id))?.kind == PostKind::Alert
            }
            _ => false,
        })
    }

    /// Section 3's end reason of a job that exited.
    fn end_reason(&self, row: &Activation, succeeded: bool) -> Result<EndReason, StoreError> {
        let subject = row.subject()?;
        // The role declared its end with `yard activation end`: on a clean
        // exit the last declaration stands, whatever it wrote after it
        // (D-1156-1, 2). `--settled` was refused while the store still held
        // the subject open.
        // A hand-up is how the run ends: its subject is the next one's.
        if succeeded && self.hand_over(row.id)?.hand_up.is_some() {
            return Ok(EndReason::Settled);
        }
        if succeeded && let Some(declared) = &row.declared {
            return Ok(declared.end);
        }
        // A repeating commitment stays open through its fires: a clean exit
        // settles the fire, any other ends it `failed` (section 3).
        if subject.kind == SubjectKind::Due && subject.wake == Some(Wake::Fire) {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        // A stand-up activation replies only when it has something: ending
        // with no write is the usual end, so a clean exit settles it
        // (section 4).
        if row.standup.is_some() && subject.kind == SubjectKind::Topic {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        // A status note posts only when the owner has something to read:
        // ending with no post is a settled end, so a clean exit settles it
        // (section 3, "The status note"; t-1181). So does the run before it:
        // it may leave every park it was given.
        if matches!(subject.kind, SubjectKind::Status | SubjectKind::StatusPrep) {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Failed,
            });
        }
        let reminders = matches!(subject.wake, Some(Wake::Reminders | Wake::Sweep));
        let wake = subject.kind == SubjectKind::Due && subject.wake.is_some() && !reminders;
        // A `wake_on` match has nothing to settle: a clean exit settles it,
        // any other is `unsettled` (D-169-1, 5).
        // A self-improvement run settles by posting its report, the next
        // run's input (section 4); a clean exit with none is `unsettled`, and
        // any other exit is `failed`, whatever it posted first: a failed run
        // is not the last run (D-173-1, 5).
        if subject.kind == SubjectKind::Improve {
            if !succeeded {
                return Ok(EndReason::Failed);
            }
            return Ok(match self.improve_reported(row.id)? {
                true => EndReason::Settled,
                false if self.awaits_kept(row, subject)? => EndReason::Waiting,
                false => EndReason::Unsettled,
            });
        }
        if wake {
            return Ok(match succeeded {
                true => EndReason::Settled,
                false => EndReason::Unsettled,
            });
        }
        if !succeeded {
            return Ok(EndReason::Failed);
        }
        let id = subject.id.unwrap_or_default();
        // A repeating commitment stays open through its fires: a clean exit
        // settles the fire (section 3).
        if subject.kind == SubjectKind::Due && !reminders && self.commitment(id)?.repeat {
            return Ok(EndReason::Settled);
        }
        let settled = match subject.kind {
            SubjectKind::Topic => {
                let topic = self.topic(id)?;
                if topic.waits_on_other(&row.role) {
                    return Ok(EndReason::Waiting);
                }
                !topic.open
            }
            // A post nobody can reply to (no topic, not a root: a notice)
            // settles on the clean exit; any other, on the role's reply, or
            // once its thread is resolved: an alert whose cause ended, as a
            // second review's on the head's approval (t-1158).
            SubjectKind::Post
                if matches!(
                    self.refuse_settled(self.post(id)?.topic.unwrap_or(id)),
                    Err(StoreError::Settled(_))
                ) =>
            {
                true
            }
            SubjectKind::Post
                if {
                    let post = self.post(id)?;
                    post.kind == PostKind::Alert
                        && post.sender == YARDD
                        && post.addressee == row.role
                } =>
            {
                return Ok(match self.awaits_kept(row, subject)? {
                    true => EndReason::Waiting,
                    false => EndReason::Unsettled,
                });
            }
            SubjectKind::Post => self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = ?1 AND id > ?2
                                AND (reply_to = ?2 OR topic = ?2))
                     OR EXISTS (SELECT 1 FROM posts p WHERE p.id = ?2 AND p.topic IS NULL
                                AND p.id NOT IN (SELECT root FROM topic_roots))",
                params![row.role, id],
                |row| row.get(0),
            )?,
            SubjectKind::Park => {
                let ticket = row.ticket.ok_or(StoreError::NoParkEvent(id))?;
                let parked = self.park_still_parked(ticket, id)?;
                // `yard activation end --waiting-on <ticket>`: the park
                // stays parked until that ticket merges or closes, whose
                // merge or close wakes the role on it again (D-1174-1).
                if parked && row.wait.is_some() {
                    return Ok(EndReason::Waiting);
                }
                !parked
            }
            SubjectKind::Due if subject.wake == Some(Wake::Sweep) => !self
                .current_sweep_items(id)?
                .iter()
                .any(crate::store::SweepItem::needs_answer),
            SubjectKind::Due if reminders => {
                self.current_reminders(id)?.iter().all(|one| one.repeat)
            }
            SubjectKind::Due => matches!(
                self.commitment(id)?.state,
                CommitmentState::Done | CommitmentState::Dropped
            ),
            SubjectKind::Alerts => self.current_alert_batch_members(id)?.is_empty(),
            SubjectKind::Improve | SubjectKind::Status | SubjectKind::StatusPrep => true,
        };
        if !settled
            && (self.awaits_kept(row, subject)?
                || self.awaits_opened_topic(row)?
                || self.awaits_its_writes(row)?)
        {
            return Ok(EndReason::Waiting);
        }
        Ok(match settled {
            true => EndReason::Settled,
            false => EndReason::Unsettled,
        })
    }

    /// Whether a kept helper `row` started, or one of its role's for its
    /// subject, still has its commitment open: its end starts the role again
    /// (section 3, `waiting`).
    fn awaits_kept(&self, row: &Activation, subject: Subject) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM commitments
                            WHERE state = 'open' AND subject_kind IS NOT NULL AND role = ?2
                              AND (activation = ?1
                                   OR (subject_kind = ?3 AND subject_id IS ?4)))",
            params![row.id, row.role, text(&subject.kind)?, subject.written_id()],
            |row| row.get(0),
        )?)
    }

    /// Whether an activation of `role` runs on `subject`.
    pub(in crate::store) fn runs_on(
        &self,
        role: &str,
        subject: Subject,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM activations
                            WHERE role = ?1 AND state = 'running' AND subject_id IS ?3
                              AND (subject_kind = ?2
                                   OR (subject_kind IN ('post', 'topic')
                                       AND ?2 IN ('post', 'topic'))))",
            params![role, text(&subject.kind)?, subject.written_id()],
            |row| row.get(0),
        )?)
    }

    /// Whether the subject of `row`, an ended activation, can take another
    /// one for its kept helper's end: its ticket is open, its park still
    /// parked, its thread open and with no live session attached, its
    /// commitment not closed. An alert sweep, a stand-up, a self-improvement
    /// run, a status note and the run before one are over with their
    /// activation.
    pub(in crate::store) fn takes_activation(
        &self,
        row: &Activation,
        subject: Subject,
    ) -> Result<bool, StoreError> {
        if self.activating(&row.role).is_none() || row.standup.is_some() {
            return Ok(false);
        }
        if let Some(ticket) = row.ticket
            && self.ticket(ticket)?.state == TicketState::Closed
        {
            return Ok(false);
        }
        if self.subject_attached(&row.role, subject, row.ticket)? {
            return Ok(false);
        }
        let Some(id) = subject.id else {
            return Ok(false);
        };
        Ok(match subject.kind {
            SubjectKind::Topic | SubjectKind::Post => {
                let root = self.post(id)?.topic.unwrap_or(id);
                match self.refuse_settled(root) {
                    Ok(()) => true,
                    Err(StoreError::Settled(_)) => false,
                    Err(err) => return Err(err),
                }
            }
            SubjectKind::Park => match row.ticket {
                Some(ticket) => self.park_still_parked(ticket, id)?,
                None => false,
            },
            SubjectKind::Due if subject.wake.is_none() => matches!(
                self.commitment(id)?.state,
                CommitmentState::Open | CommitmentState::Fired
            ),
            SubjectKind::Due if matches!(subject.wake, Some(Wake::Reminders | Wake::Sweep)) => {
                false
            }
            SubjectKind::Due => true,
            SubjectKind::Alerts
            | SubjectKind::Improve
            | SubjectKind::Status
            | SubjectKind::StatusPrep => false,
        })
    }

    /// Whether `row` opened a topic on its own ticket while it ran, and
    /// another role owes the next post in it (section 3, `waiting`).
    fn awaits_opened_topic(&self, row: &Activation) -> Result<bool, StoreError> {
        let (Some(ticket), Some(started)) = (row.ticket, row.started_at) else {
            return Ok(false);
        };
        let mut statement = self.conn.prepare(
            "SELECT id FROM posts
             WHERE sender = ?1 AND ticket = ?2 AND topic IS NULL AND at >= ?3
               AND kind IN ('question', 'post')",
        )?;
        let roots = statement
            .query_map(params![row.role, ticket.0, started.0], |row| {
                row.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for root in roots {
            let topic = self.topic(root)?;
            if topic.waits_on_other(&row.role) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `row`, about its subject, posted to another name or added a
    /// commitment, and nothing addressed to its role has arrived since
    /// (section 3, `waiting`; D-1071-1). A write is about the subject when
    /// it carries the activation's ticket, or no ticket. A post to `all`
    /// counts only when it carries the activation's ticket and another name
    /// was a recipient when it was written (t-1156): it was put to that name.
    fn awaits_its_writes(&self, row: &Activation) -> Result<bool, StoreError> {
        let ticket = row.ticket.map(|ticket| ticket.0);
        let (last, last_post): (Option<i64>, Option<i64>) = self.conn.query_row(
            "SELECT MAX(at), MAX(post) FROM (
                 SELECT at, id AS post FROM posts p
                 WHERE activation = ?1 AND sender = ?2
                   AND (ticket IS NULL OR ticket IS ?3)
                   AND (addressee NOT IN (?2, 'all', '')
                        OR (addressee = 'all' AND ?3 IS NOT NULL AND ticket = ?3
                            AND EXISTS (SELECT 1 FROM post_recipients r
                                        WHERE r.post = p.id
                                          AND r.name NOT IN (?2, 'all'))))
                 UNION ALL
                 SELECT created_at AS at, NULL AS post FROM commitments
                 WHERE activation = ?1 AND (ticket IS NULL OR ticket IS ?3)
                   AND (subject_kind IS NULL OR state = 'open'))",
            params![row.id, row.role, ticket],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let Some(last) = last else {
            return Ok(false);
        };
        let arrived: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts p
                            WHERE (p.at > ?2 OR (p.at = ?2 AND p.kind <> 'park' AND p.id > ?3)) AND p.sender <> ?1 AND p.kind <> 'closed'
                              AND (p.addressee = ?1
                                   OR EXISTS (SELECT 1 FROM post_recipients r
                                              WHERE r.post = p.id AND r.name = ?1)))",
            params![row.role, last, last_post.unwrap_or(0)],
            |row| row.get(0),
        )?;
        Ok(!arrived)
    }
}
