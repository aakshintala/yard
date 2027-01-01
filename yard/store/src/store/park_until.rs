//! The trigger a `yard job stop --until` leaves on a ticket, which unparks
//! it with no run (`docs/design/parks.md`, section 2, "A stop can say when
//! to unpark").
//!
//! Holds: the triggers `--until` takes and where one stands, which a merge
//! hold's `--until` shares; their checks before anything stops, the trigger
//! held while the stop runs and pending once it is recorded, what
//! drops it, and the tick that fires it or starts the taker when it can no
//! longer fire.
//!
//! Edit it for: what `--until` takes, when it fires and what ends it.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use super::commitments::{TRIGGER_FORMS, YARDD, due_refused, resolve_in};
use super::lessons::{Subject, SubjectKind};
use super::posts::{OWNER, PostKind};
use super::{NewPost, Store, StoreError, TicketState, Trigger};
use crate::values::ids::TicketId;

/// A held trigger older than this is a command's that died: no stop takes
/// as long.
const HELD_MS: i64 = 24 * 60 * 60 * 1_000;

/// What `--until` waits for: a one-shot trigger of roles.md section 2a.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum When {
    /// A form commitments take too.
    Shared(Trigger),
    /// The `answer` to the question with this post id.
    Answered(i64),
    /// The next `unparked` on the ticket.
    Unparked(TicketId),
    /// The end of the alert with this post id.
    Resolved(i64),
}

impl When {
    pub(super) fn parse(written: &str) -> Result<When, StoreError> {
        let parts: Vec<&str> = written.split(':').collect();
        let bad = || StoreError::BadTrigger(written.to_string());
        let post = |id: &str| id.parse().ok().filter(|id| *id > 0).ok_or_else(bad);
        match parts[..] {
            ["question", id, "answered"] => Ok(When::Answered(post(id)?)),
            ["alert", id, "resolved"] => Ok(When::Resolved(post(id)?)),
            ["ticket", id, "unparked"] => id
                .parse()
                .or_else(|_| format!("t-{id}").parse())
                .map(When::Unparked)
                .map_err(|_| bad()),
            _ => Trigger::parse(written).map(When::Shared),
        }
    }

    /// The ticket the trigger names, if any.
    pub(super) fn ticket(&self) -> Option<TicketId> {
        match self {
            When::Shared(trigger) => trigger.ticket(),
            When::Unparked(ticket) => Some(*ticket),
            When::Answered(_) | When::Resolved(_) => None,
        }
    }
}

/// A trigger checked and held, not yet pending, with what the record held
/// then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Until {
    /// Its row in `park_untils_held`; 0 for one that is pending.
    pub(super) held: i64,
    /// The trigger as stored, and as every surface shows it.
    pub trigger: String,
    pub(super) set_seq: i64,
    pub(super) set_post: i64,
    pub(super) set_at: i64,
}

/// A pending row.
pub(super) struct Pending {
    pub(super) ticket: TicketId,
    pub(super) by: String,
    pub(super) until: Until,
    pub(super) met: bool,
    /// The ticket whose park notices do not count: a stop's own.
    pub(super) skip_parks: Option<TicketId>,
}

/// Where a trigger stands.
pub(super) enum Stands {
    Waiting,
    Fired,
    /// It can no longer fire, and why.
    Never(String),
}

impl Store {
    /// Check `written` as the `--until` of a stop of `ticket` by `by`,
    /// before anything stops, and hold it: a fact met from here on counts.
    /// [`Store::set_until`] makes it pending with the stop's record, and
    /// [`Store::discard_until`] ends it when no stop was recorded. Refused: a
    /// repeating form, a trigger on the stopped ticket, one of its jobs or a
    /// post about it, one that has happened or can no longer happen, and a
    /// host `hosts` does not name.
    pub fn check_until(
        &self,
        ticket: TicketId,
        by: &str,
        written: &str,
        hosts: &[String],
    ) -> Result<Until, StoreError> {
        // The checks, the baselines and the held row are one transaction, so
        // nothing happens between them.
        self.joined(|| self.hold_until(ticket, by, written, hosts))
    }

    fn hold_until(
        &self,
        ticket: TicketId,
        by: &str,
        written: &str,
        hosts: &[String],
    ) -> Result<Until, StoreError> {
        let refused = |why: String| {
            StoreError::Board(format!(
                "--until {written} is refused: {why}; nothing was stopped"
            ))
        };
        let now = self.now();
        let (stored, when) = self.read_until(written, Some(ticket), &refused)?;
        if matches!(when, When::Shared(Trigger::CiEnded(_))) {
            return Err(refused("only a commitment waits for ci_ended".to_string()));
        }
        if matches!(when, When::Shared(Trigger::MainGreen { .. })) {
            return Err(refused("only a commitment waits for main".to_string()));
        }
        if matches!(when, When::Shared(Trigger::RunEnded { .. })) {
            return Err(refused("only a commitment waits for a run".to_string()));
        }
        if matches!(when, When::Shared(Trigger::Released { .. })) {
            return Err(refused("only a commitment waits for a release".to_string()));
        }
        if when.ticket() == Some(ticket) {
            return Err(refused(format!("it is on {ticket}, the ticket stopped")));
        }
        if let When::Shared(Trigger::JobEnded(job)) = when
            && self.jobs(ticket)?.iter().any(|row| row.id.0 == job)
        {
            return Err(refused(format!("job {job} is a job of {ticket}, stopped")));
        }
        let (set_seq, set_post) = self.conn.query_row(
            "SELECT (SELECT COALESCE(MAX(seq), 0) FROM events),
                    (SELECT COALESCE(MAX(id), 0) FROM posts)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut pending = Pending {
            ticket,
            by: by.to_string(),
            until: Until {
                held: 0,
                trigger: stored,
                set_seq,
                set_post,
                set_at: now.0,
            },
            met: false,
            skip_parks: Some(ticket),
        };
        let hosts: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
        match self.stands(&pending, &when, &hosts)? {
            Stands::Waiting => {}
            Stands::Fired => return Err(refused("it has happened already".to_string())),
            Stands::Never(why) => {
                return Err(refused(format!("it can no longer happen: {why}")));
            }
        }
        self.conn.execute(
            "DELETE FROM park_untils_held WHERE set_at < ?1",
            [now.0 - HELD_MS],
        )?;
        let until = &mut pending.until;
        until.held = self.conn.query_row(
            "INSERT INTO park_untils_held (trigger, set_at) VALUES (?1, ?2) RETURNING id",
            params![until.trigger, until.set_at],
            |row| row.get(0),
        )?;
        Ok(pending.until)
    }

    /// Parse `written` as a one-shot `--until`, returning it as stored: `in:`
    /// resolved, a reply's topic as its root. A post, question, alert or
    /// topic it names is read here; one about `stopped` is refused.
    pub(super) fn read_until(
        &self,
        written: &str,
        stopped: Option<TicketId>,
        refused: &dyn Fn(String) -> StoreError,
    ) -> Result<(String, When), StoreError> {
        if written.starts_with("every:") || written.contains('*') {
            return Err(refused(
                "it matches more than once, and --until takes a one-shot trigger".to_string(),
            ));
        }
        let forms = |error| match error {
            StoreError::BadTrigger(_) => refused(format!(
                "it is not a one-shot trigger; the forms are: {TRIGGER_FORMS}, \
                 question:<id>:answered, ticket:<id>:unparked, alert:<id>:resolved; \
                 for example at:2027-01-07T09:00"
            )),
            error => error,
        };
        let mut stored = resolve_in(written, self.now()).map_err(forms)?;
        let mut when = When::parse(&stored).map_err(forms)?;
        if matches!(when, When::Shared(Trigger::Post(PostKind::Due, _))) {
            return Err(due_refused());
        }
        if let When::Shared(Trigger::TopicClosed(id)) | When::Answered(id) | When::Resolved(id) =
            when
        {
            let post = self.post(id)?;
            let root = self.topic(id)?.root;
            if let Some(ticket) = stopped
                && (post.ticket == Some(ticket) || root.ticket == Some(ticket))
            {
                return Err(refused(format!(
                    "post {id} is about {ticket}, the ticket stopped"
                )));
            }
            match when {
                When::Answered(_) if post.kind != PostKind::Question => {
                    return Err(refused(format!("post {id} is not a question")));
                }
                When::Resolved(_) if post.kind != PostKind::Alert || root.id != id => {
                    return Err(refused(format!("post {id} is not an alert that resolves")));
                }
                When::Shared(_) if root.sender == OWNER => {
                    return Err(refused(format!(
                        "the owner started topic {} and only the owner or idle close closes it",
                        root.id
                    )));
                }
                When::Shared(_) => {
                    when = When::Shared(Trigger::TopicClosed(root.id));
                    stored = format!("topic:{}:closed", root.id);
                }
                _ => {}
            }
        }
        Ok((stored, when))
    }

    /// Make `until`, held by [`Store::check_until`], pending on `ticket` for
    /// the stop by `by`, in place of the pending trigger, which it returns.
    /// Called in the transaction that records the stop.
    pub fn set_until(
        &self,
        ticket: TicketId,
        by: &str,
        until: &Until,
    ) -> Result<Option<String>, StoreError> {
        self.joined(|| {
            let replaced = self.pending_until(ticket)?;
            self.conn.execute(
                "INSERT OR REPLACE INTO park_untils
                 (ticket_id, trigger, stopped_by, set_seq, set_post, set_at, met_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                         (SELECT met_at FROM park_untils_held WHERE id = ?7))",
                params![
                    ticket.0,
                    until.trigger,
                    by,
                    until.set_seq,
                    until.set_post,
                    until.set_at,
                    until.held
                ],
            )?;
            self.discard_until(until)?;
            Ok(replaced)
        })
    }

    /// End the hold on `until`: its command recorded no stop.
    pub fn discard_until(&self, until: &Until) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM park_untils_held WHERE id = ?1", [until.held])?;
        Ok(())
    }

    /// The trigger `ticket` unparks on, while one is pending.
    pub fn pending_until(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT trigger FROM park_untils WHERE ticket_id = ?1 AND outcome IS NULL",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The newest event when the pending trigger of `ticket` was set.
    pub(super) fn pending_until_seq(&self, ticket: TicketId) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT set_seq FROM park_untils WHERE ticket_id = ?1 AND outcome IS NULL",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// When the trigger of `ticket` ended as one that can no longer fire:
    /// the stale clock starts there (parks.md section 4).
    pub(super) fn until_never_at(&self, ticket: TicketId) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT ended_at FROM park_untils WHERE ticket_id = ?1 AND outcome = 'never'",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Drop the pending trigger of `ticket`, returning it.
    pub(super) fn drop_until(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let pending = self.pending_until(ticket)?;
        if pending.is_some() {
            self.end_until(ticket, "dropped")?;
        }
        Ok(pending)
    }

    /// Note that the fact `trigger` waits for is met, on each held and
    /// pending row, for one the tables do not keep or do not order: a free
    /// host, a deploy or the next end of a ticket's job.
    pub(super) fn meet_until(&self, trigger: &str) -> Result<(), StoreError> {
        let waiting: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM park_untils
                            WHERE trigger = ?1 AND outcome IS NULL AND met_at IS NULL)
                 OR EXISTS (SELECT 1 FROM park_untils_held
                            WHERE trigger = ?1 AND met_at IS NULL)
                 OR EXISTS (SELECT 1 FROM merge_holds
                            WHERE until_trigger = ?1 AND until_met_at IS NULL)",
            [trigger],
            |row| row.get(0),
        )?;
        if !waiting {
            return Ok(());
        }
        let met = params![trigger, self.now().0];
        self.joined(|| {
            self.conn.execute(
                "UPDATE park_untils SET met_at = ?2
                 WHERE trigger = ?1 AND outcome IS NULL AND met_at IS NULL",
                met,
            )?;
            self.conn.execute(
                "UPDATE park_untils_held SET met_at = ?2 WHERE trigger = ?1 AND met_at IS NULL",
                met,
            )?;
            self.conn.execute(
                "UPDATE merge_holds SET until_met_at = ?2
                 WHERE until_trigger = ?1 AND until_met_at IS NULL",
                met,
            )?;
            Ok(())
        })
    }

    /// A job of `ticket` ended: meet each `ticket:<id>:job_ended` on it,
    /// however its ticket is written. Marked in the job end's transaction:
    /// `ended_at` does not say whether the end came before the trigger was
    /// set or after it in the same millisecond.
    pub(super) fn meet_job_ended(&self, ticket: TicketId) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT trigger FROM park_untils
             WHERE outcome IS NULL AND trigger LIKE 'ticket:%:job_ended'
             UNION SELECT trigger FROM park_untils_held
             WHERE trigger LIKE 'ticket:%:job_ended'
             UNION SELECT until_trigger FROM merge_holds
             WHERE until_trigger LIKE 'ticket:%:job_ended'",
        )?;
        let waiting = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for trigger in &waiting {
            if Trigger::parse(trigger).ok() == Some(Trigger::TicketJobEnded(ticket)) {
                self.meet_until(trigger)?;
            }
        }
        Ok(())
    }

    /// Drop, fire or give up each pending trigger. The dispatcher calls it
    /// on each tick, with the names of the configured hosts.
    pub fn settle_untils(&self, hosts: &[String]) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id, stopped_by, trigger, set_seq, set_post, set_at,
                    met_at IS NOT NULL
             FROM park_untils WHERE outcome IS NULL ORDER BY ticket_id",
        )?;
        let pending = statement
            .query_map([], |row| {
                Ok(Pending {
                    ticket: TicketId(row.get(0)?),
                    by: row.get(1)?,
                    until: Until {
                        held: 0,
                        trigger: row.get(2)?,
                        set_seq: row.get(3)?,
                        set_post: row.get(4)?,
                        set_at: row.get(5)?,
                    },
                    met: row.get(6)?,
                    skip_parks: Some(TicketId(row.get(0)?)),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let hosts: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
        for row in &pending {
            self.joined(|| self.settle_until(row, &hosts))?;
        }
        Ok(())
    }

    fn settle_until(&self, listed: &Pending, hosts: &BTreeSet<&str>) -> Result<(), StoreError> {
        // A stop can replace the listed trigger before this transaction begins.
        // Judge the current row, including any fact met since the listing.
        let row = self
            .conn
            .query_row(
                "SELECT stopped_by, trigger, set_seq, set_post, set_at, met_at IS NOT NULL
             FROM park_untils WHERE ticket_id = ?1 AND outcome IS NULL",
                [listed.ticket.0],
                |row| {
                    Ok(Pending {
                        ticket: listed.ticket,
                        by: row.get(0)?,
                        until: Until {
                            held: 0,
                            trigger: row.get(1)?,
                            set_seq: row.get(2)?,
                            set_post: row.get(3)?,
                            set_at: row.get(4)?,
                        },
                        met: row.get(5)?,
                        skip_parks: Some(listed.ticket),
                    })
                },
            )
            .optional()?;
        let Some(row) = row else {
            return Ok(());
        };
        let row = &row;
        let ticket = row.ticket;
        // The taker's action wins over a trigger met on the same tick.
        if !self.park_still_parked(ticket, row.until.set_seq)? {
            return self.end_until(ticket, "dropped");
        }
        let taker = match self.open_park(ticket)? {
            Some(park) => park.addressee,
            None => self.stopped_taker(ticket)?,
        };
        if self.acted_on_park(ticket, &taker, row.until.set_at)? {
            return self.end_until(ticket, "dropped");
        }
        // The pass parks the ticket after the stop: until then, wait.
        let Some(kept) = self.kept_stop(ticket)? else {
            return Ok(());
        };
        let stop = &kept.row;
        if kept.reason != "stopped" {
            return match stop.seq > row.until.set_seq {
                true => self.end_until(ticket, "dropped"),
                false => Ok(()),
            };
        }
        let when = When::parse(&row.until.trigger)?;
        let (seq, why) = (stop.seq, self.stands(row, &when, hosts)?);
        let why = match why {
            Stands::Waiting => return Ok(()),
            Stands::Never(why) => format!("it can no longer fire: {why}"),
            Stands::Fired => {
                let why = format!("{} fired", row.until.trigger);
                match self.unpark_why(ticket, YARDD, false, Some(&why), || Ok(())) {
                    Ok(_) => return self.end_until(ticket, "fired"),
                    Err(StoreError::Refused { reason, .. }) => {
                        format!("it fired and the unpark was refused: {reason}")
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        self.end_until(ticket, "never")?;
        if taker == OWNER {
            return Ok(());
        }
        // No post of yardd's in a thread starts its addressee, so the run is
        // queued on the park itself.
        if self.activating(&taker).is_some() {
            self.queue_activation(
                &taker,
                Subject::of(SubjectKind::Park, Some(seq)),
                Some(ticket),
                false,
                YARDD,
            )?;
        }
        self.new_post_headed(
            &NewPost {
                sender: YARDD.to_string(),
                addressee: Some(taker),
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: format!(
                    "{ticket}, stopped by {}, was to unpark when {}, but {why}. It stays parked \
                     `stopped` for you.",
                    row.by, row.until.trigger
                ),
            },
            &[],
            &format!("{ticket} stays parked: its --until did not unpark it"),
        )?;
        Ok(())
    }

    fn end_until(&self, ticket: TicketId, outcome: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE park_untils SET outcome = ?2, ended_at = ?3
             WHERE ticket_id = ?1 AND outcome IS NULL",
            params![ticket.0, outcome, self.now().0],
        )?;
        Ok(())
    }

    /// Where `row`'s trigger, `when`, stands, from what the record holds.
    pub(super) fn stands(
        &self,
        row: &Pending,
        when: &When,
        hosts: &BTreeSet<&str>,
    ) -> Result<Stands, StoreError> {
        match when {
            When::Shared(trigger) => self.shared_stands(row, trigger, hosts),
            When::Answered(id) => {
                let topic = self.topic(*id)?;
                let question = self.post(*id)?;
                Ok(if topic.is_answered(&question) {
                    Stands::Fired
                } else if topic.awaits_answer(&question) {
                    Stands::Waiting
                } else {
                    Stands::Never(format!("question {id} was resolved with no answer"))
                })
            }
            When::Unparked(on) => {
                self.ticket(*on)?;
                Ok(
                    if self
                        .first_named(*on, &["unparked"], row.until.set_seq)?
                        .is_some()
                    {
                        Stands::Fired
                    } else if self.ticket(*on)?.state == TicketState::Closed {
                        Stands::Never(format!("{on} is closed"))
                    } else {
                        Stands::Waiting
                    },
                )
            }
            // The line that clears an alert resolves its topic.
            When::Resolved(id) => Ok(match self.topic(*id)?.open {
                true => Stands::Waiting,
                false => Stands::Fired,
            }),
        }
    }

    fn shared_stands(
        &self,
        row: &Pending,
        trigger: &Trigger,
        hosts: &BTreeSet<&str>,
    ) -> Result<Stands, StoreError> {
        let has = |ticket: TicketId, name: &str| -> Result<bool, StoreError> {
            self.ticket(ticket)?;
            Ok(self.last_event_named(ticket, name)?.is_some())
        };
        let fired = match trigger {
            Trigger::Closed(on) => has(*on, "after_merge.done")?,
            Trigger::Merged(on) => self.merged(*on)?,
            Trigger::Parked(on, _) => {
                self.ticket(*on)?;
                let mut after = row.until.set_seq;
                loop {
                    let page = self.named_page(*on, &["parked"], after, 128)?;
                    let Some(last) = page.last() else {
                        break false;
                    };
                    after = last.seq;
                    if page.iter().any(|event| trigger.matches(event)) {
                        break true;
                    }
                }
            }
            // A stop's notice is part of the stop.
            Trigger::Post(kind, on) => self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts
                     WHERE id > ?1 AND kind = ?2 AND addressee IN (?3, 'all')
                       AND (?4 IS NULL OR ticket = ?4)
                       AND NOT (kind = 'park' AND ticket IS ?5))",
                params![
                    row.until.set_post,
                    super::text(kind)?,
                    row.by,
                    on.map(|on| on.0),
                    row.skip_parks.map(|ticket| ticket.0)
                ],
                |found| found.get(0),
            )?,
            Trigger::TopicClosed(id) => !self.topic(*id)?.open,
            Trigger::At(at) => *at <= self.now(),
            Trigger::Live(on) => self.live(*on)?,
            Trigger::JobEnded(job) => {
                let ended: Option<Option<i64>> = self
                    .conn
                    .query_row("SELECT ended_at FROM jobs WHERE id = ?1", [job], |found| {
                        found.get(0)
                    })
                    .optional()?;
                let Some(ended) = ended else {
                    return Ok(Stands::Never(format!("there is no job {job}")));
                };
                ended.is_some()
            }
            Trigger::HostFree(host) => {
                if !hosts.contains(host.as_str()) {
                    let named: Vec<&str> = hosts.iter().copied().collect();
                    return Ok(Stands::Never(format!(
                        "{host} is not a configured host; the hosts are {}",
                        named.join(", ")
                    )));
                }
                row.met
            }
            // Only a merge hold's `--until` holds `ci_ended` or `main:`.
            Trigger::TicketJobEnded(_)
            | Trigger::DeployDone
            | Trigger::CiEnded(_)
            | Trigger::MainGreen { .. }
            | Trigger::RunEnded { .. }
            | Trigger::Released { .. } => row.met,
        };
        if fired {
            return Ok(Stands::Fired);
        }
        let Some(on) = trigger.ticket() else {
            return Ok(Stands::Waiting);
        };
        if self.ticket(on)?.state != TicketState::Closed {
            return Ok(Stands::Waiting);
        }
        // A merged ticket still finishes after its merge and goes live.
        let after_merge = matches!(trigger, Trigger::Closed(_) | Trigger::Live(_));
        Ok(match self.merged(on)? {
            true if after_merge => Stands::Waiting,
            true => Stands::Never(format!("{on} is closed")),
            false => Stands::Never(format!("{on} closed unmerged")),
        })
    }
}

#[cfg(test)]
mod tests;
