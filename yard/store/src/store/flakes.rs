//! Flake tickets (`docs/design/move.md`, section 4a): a capture ticket filed
//! on a `cause_not_found` park, the quiet close of a ticket whose sighting
//! hold has lasted, and its reopening on the next sighting.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{EventRow, Hold, Moved, NewTicket, Store, StoreError, Ticket, TicketState};
use crate::values::ids::{CommitSha, TicketId, Timestamp};

/// The close reason of a ticket whose sighting hold lasted the repo's
/// `quiet_close` days and base-branch runs.
pub const QUIET: &str = "quiet";

/// The event a capture appends on its parent.
pub const CAPTURE_FILED: &str = "capture.filed";

/// The event a sighting appends on a ticket closed [`QUIET`] that it opens.
pub const TICKET_REOPENED: &str = "ticket.reopened";

/// `{test, on}`: on a flake ticket whose close, of any reason, was asked for
/// and has not finished, a sighting of `test` on ticket `on`; the close, once
/// finished, opens the ticket again (move.md section 4a). Or, on an open
/// ticket with no close asked for that `test`'s flake ticket closed into, or
/// that main's quarantine directory names `test` under, a sighting of `test`,
/// which files nothing (t-978). A sighting on a head without the merged fix
/// carries `commit` and `lacks_fix: true` and does not reopen the ticket.
/// A branch's own repeated failure, on a ticket closed or closing, carries
/// `commit` and `excepted: true` and does not reopen it either (D-1520-1);
/// there is one for each ticket `on` since the last close.
/// A sighting of a test main's quarantine names
/// also carries `quarantine: true` (the failure groups read only that as the
/// quarantine's ticket). Written by `Store::file_seen_before`,
/// `Store::file_seen_unless_quarantined` and `Store::reopen_failed_flakes`;
/// the conductor reads it as no event.
pub const FLAKE_SIGHTED: &str = "flake.sighted";

/// The event the poll appends once the issue of a reopened ticket is open
/// on GitHub again.
pub const ISSUE_REOPENED: &str = "issue.reopened";

/// An open ticket's `sighting` hold, as the quiet close reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SightingHeld {
    pub ticket: TicketId,
    /// When the hold was set. A sighting ends the hold, so no sighting on
    /// the issue is newer while the hold stands: this is the quiet clock's
    /// start.
    pub since: Timestamp,
    /// When `yardd` last asked GitHub for the base-branch runs since then.
    pub runs_asked_at: Option<Timestamp>,
}

impl Store {
    /// Count reopenings without loading the ticket's history.
    pub fn reopen_count(&self, ticket: TicketId) -> Result<u64, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM events WHERE ticket_id = ?1 AND name = ?2",
            params![ticket.0, TICKET_REOPENED],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    /// The merged fix of this test's flake ticket, if applicable to its current run.
    pub fn merged_fix(
        &self,
        repo: &str,
        test: &str,
    ) -> Result<Option<(TicketId, CommitSha)>, StoreError> {
        let Some(ticket) = self.flake_ticket_in(repo, test)? else {
            return Ok(None);
        };
        Ok(self
            .merged_fix_of(ticket, test)?
            .map(|(commit, _)| (ticket, commit)))
    }

    /// The merged fix `ticket` holds for `test`, with when its merge was
    /// recorded.
    pub(super) fn merged_fix_of(
        &self,
        ticket: TicketId,
        test: &str,
    ) -> Result<Option<(CommitSha, Timestamp)>, StoreError> {
        if self.filed_as_host(ticket, test)? {
            return Ok(None);
        }
        let events =
            self.events_named(ticket, &[TICKET_REOPENED, "close.requested", "merge.done"])?;
        let start = events
            .iter()
            .rposition(|event| event.name == TICKET_REOPENED)
            .map_or(0, |i| i + 1);
        let run = &events[start..];
        if last_close_reason(run).as_deref() == Some(QUIET) {
            return Ok(None);
        }
        let current = run.iter().rev().find(|event| event.name == "merge.done");
        let closing = self.ticket(ticket)?.state == TicketState::Closed
            || (run.iter().any(|event| event.name == "close.requested")
                && self.close_requested()?.contains(&ticket));
        let merged = current.or_else(|| {
            closing
                .then(|| {
                    events[..start]
                        .iter()
                        .rev()
                        .find(|event| event.name == "merge.done")
                })
                .flatten()
        });
        Ok(merged.and_then(|event| {
            let commit = event.payload.get("commit").and_then(Value::as_str)?;
            Some((CommitSha(commit.to_string()), event.at))
        }))
    }

    /// Record a pre-fix sighting once, without reopening or filing a ticket.
    pub fn note_lacks_fix(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
        commit: &CommitSha,
    ) -> Result<(), StoreError> {
        let seen = self
            .events_named(ticket, &[FLAKE_SIGHTED])?
            .iter()
            .any(|event| {
                event.name == FLAKE_SIGHTED
                    && event.payload["test"] == test
                    && event.payload["on"] == on.to_string()
                    && event.payload["commit"] == commit.0
                    && event.payload["lacks_fix"] == true
            });
        if !seen {
            self.append_event(
                ticket,
                FLAKE_SIGHTED,
                &json!({"test": test, "on": on, "commit": commit, "lacks_fix": true}),
            )?;
        }
        Ok(())
    }
    /// File `new` as the capture ticket of `parent`, filed by `by`, and in
    /// the same transaction append `capture.filed` and `unparked` to the
    /// parent and put its `sighting` hold. `check` reads the parent's record
    /// inside the transaction; when it refuses, nothing is written. The
    /// parent's claim is not checked: `check` finds it parked, and a parked
    /// ticket keeps its claim and runs no job; the hold keeps the next pass
    /// off it.
    pub fn capture(
        &self,
        parent: TicketId,
        new: &NewTicket,
        by: &str,
        summary: (&str, bool),
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<(Ticket, Vec<EventRow>), StoreError> {
        let tx = self.transaction()?;
        if self.ticket(parent)?.state == TicketState::Closed {
            return Err(StoreError::Closed(parent));
        }
        check().map_err(|reason| StoreError::Refused {
            ticket: parent,
            reason,
        })?;
        self.insert_hold(parent, &Hold::Sighting)?;
        let capture = self.new_ticket_moved_by(Some(by), new, &Moved::default())?;
        self.file_summary(capture.id, summary.0, summary.1)?;
        let filed = json!({ "capture": capture.id, "by": by });
        let unparked = json!({ "by": by });
        let rows = vec![
            self.append_event(parent, CAPTURE_FILED, &filed)?,
            self.append_event(parent, crate::values::constants::UNPARKED, &unparked)?,
        ];
        tx.commit()?;
        Ok((capture, rows))
    }

    /// The ticket whose `capture.filed` names `capture`, when one does.
    pub fn capture_parent(&self, capture: TicketId) -> Result<Option<TicketId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT ticket_id FROM events
                 WHERE name = ?1 AND json_extract(payload, '$.capture') = ?2
                 ORDER BY seq LIMIT 1",
                params![CAPTURE_FILED, capture.to_string()],
                |row| row.get(0).map(TicketId),
            )
            .optional()?)
    }

    /// The open tickets of `repo` that carry a `sighting` hold, by id.
    pub fn sighting_held(&self, repo: &str) -> Result<Vec<SightingHeld>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT holds.ticket_id, holds.set_at, holds.runs_asked_at FROM holds
             JOIN tickets ON tickets.id = holds.ticket_id
             WHERE holds.kind = 'sighting' AND tickets.repo = ?1 AND tickets.state = ?2
             ORDER BY holds.ticket_id",
        )?;
        let held = statement
            .query_map(params![repo, super::text(&TicketState::Open)?], |row| {
                Ok(SightingHeld {
                    ticket: TicketId(row.get(0)?),
                    since: Timestamp(row.get(1)?),
                    runs_asked_at: row.get::<_, Option<i64>>(2)?.map(Timestamp),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(held)
    }

    /// Record that `yardd` asked GitHub for the base-branch runs of
    /// `ticket`'s sighting hold now.
    pub fn runs_asked(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE holds SET runs_asked_at = ?2 WHERE ticket_id = ?1 AND kind = 'sighting'",
            params![ticket.0, self.now().0],
        )?;
        Ok(())
    }

    /// Ask for `ticket` to close [`QUIET`], by `yardd`, in one transaction,
    /// when it is open, its `sighting` hold is the one set at `since` (the
    /// hold whose age and runs were judged: a hold set again is another) and
    /// no close request of any reason is open. A close already asked for is
    /// left alone, so a close of another reason keeps its reason and a
    /// request is made once. Returns whether it asked.
    pub fn close_quiet(&self, ticket: TicketId, since: Timestamp) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        let set_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT set_at FROM holds WHERE ticket_id = ?1 AND kind = 'sighting'",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        if set_at != Some(since.0)
            || self.ticket(ticket)?.state == TicketState::Closed
            || self.close_requested()?.contains(&ticket)
        {
            return Ok(false);
        }
        let close = json!({ "reason": QUIET, "by": super::commitments::YARDD });
        self.append_event(ticket, "close.requested", &close)?;
        tx.execute("DELETE FROM claims WHERE ticket_id = ?1", [ticket.0])?;
        tx.commit()?;
        Ok(true)
    }

    /// When `ticket`'s `sighting` hold was set, when it has one.
    pub fn sighting_set_at(&self, ticket: TicketId) -> Result<Option<Timestamp>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT set_at FROM holds WHERE ticket_id = ?1 AND kind = 'sighting'",
                [ticket.0],
                |row| row.get(0).map(Timestamp),
            )
            .optional()?)
    }

    /// When the close of `ticket` was asked for, if it is closed and that
    /// close was [`QUIET`]: a comment posted after it is a sighting that
    /// opens the ticket again, whether or not the poll saw it before the
    /// close finished.
    pub fn quiet_closed_at(&self, ticket: TicketId) -> Result<Option<Timestamp>, StoreError> {
        if !self.closed_quiet(ticket)? {
            return Ok(None);
        }
        Ok(self
            .newest_named(ticket, &["close.requested"], i64::MAX)?
            .first()
            .map(|event| event.at))
    }

    /// Whether `ticket` is closed and its last close was [`QUIET`].
    pub fn closed_quiet(&self, ticket: TicketId) -> Result<bool, StoreError> {
        if self.ticket(ticket)?.state != TicketState::Closed {
            return Ok(false);
        }
        Ok(
            last_close_reason(&self.events_named(ticket, &["close.requested"])?).as_deref()
                == Some(QUIET),
        )
    }

    /// Open again a ticket closed [`QUIET`]: state `open`, no hold of any
    /// kind (so it is ready) and `ticket.reopened` by `by`, in the caller's
    /// transaction or its own. Any other ticket is left as it is. Returns
    /// whether it opened it.
    pub fn reopen_quiet(&self, ticket: TicketId, by: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            if !self.closed_quiet(ticket)? {
                return Ok(false);
            }
            self.reopen(ticket, &json!({ "by": by }))?;
            Ok(true)
        })
    }

    /// Reopen a merge-closed ticket on a newly imported GitHub sighting.
    /// The issue's reopening is the sighting producer's indication that its
    /// failing head contains the fix.
    pub fn reopen_merged_sighting(
        &self,
        ticket: TicketId,
        at: Timestamp,
    ) -> Result<bool, StoreError> {
        self.joined(|| {
            if self.ticket(ticket)?.state != TicketState::Closed {
                return Ok(false);
            }
            let events = self.events_named(
                ticket,
                &[
                    TICKET_REOPENED,
                    "after_merge.issue_closed",
                    "merge.done",
                    "close.requested",
                ],
            )?;
            let run = events
                .rsplit(|event| event.name == TICKET_REOPENED)
                .next()
                .unwrap_or(&[]);
            if !run
                .iter()
                .any(|event| event.name == "after_merge.issue_closed")
            {
                return Ok(false);
            }
            let Some((merge_position, merge)) = run
                .iter()
                .enumerate()
                .find(|(_, event)| event.name == "merge.done")
            else {
                return Ok(false);
            };
            if at <= merge.at
                || run
                    .iter()
                    .position(|event| event.name == "close.requested")
                    .is_some_and(|close| close < merge_position)
            {
                return Ok(false);
            }
            self.reopen(ticket, &json!({ "by": super::commitments::YARDD }))?;
            Ok(true)
        })
    }

    /// Open closed `ticket` again with `reopened` as its `ticket.reopened`:
    /// state `open`, no hold of any kind, in the caller's transaction.
    fn reopen(&self, ticket: TicketId, reopened: &Value) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE tickets SET state = ?2 WHERE id = ?1",
            params![ticket.0, super::text(&TicketState::Open)?],
        )?;
        self.clear_hold(ticket, None)?;
        self.open_blocks_of(ticket)?;
        self.append_event(ticket, TICKET_REOPENED, reopened)?;
        Ok(())
    }

    /// Open again `ticket`, the closed flake ticket of `test`, because yard
    /// recorded `test` failing on ticket `on` (D-1213-1): whatever its close
    /// reason, unless the test's newest filing is a host ticket closed for a
    /// reason other than [`QUIET`], which a new flake ticket replaces.
    /// `ticket.reopened` carries `test`, `on`, the close's `reason` (`fixed`
    /// for a close by merge with none) and `fix`, the PR that merged before
    /// the close or `null`; and a note to the repo's role on the ticket says
    /// the same. Like a quiet reopen, the ticket starts again at its claim
    /// and diagnosis. In the caller's transaction or its own. Returns
    /// whether it opened it.
    pub fn reopen_sighted(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
    ) -> Result<bool, StoreError> {
        self.reopen_sighted_by(ticket, test, on, super::commitments::YARDD)
    }

    fn reopen_sighted_by(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
        by: &str,
    ) -> Result<bool, StoreError> {
        self.joined(|| {
            let row = self.ticket(ticket)?;
            if row.state != TicketState::Closed {
                return Ok(false);
            }
            let events =
                self.events_named(ticket, &[TICKET_REOPENED, "close.requested", "merge.done"])?;
            // A hand close of a reopened ticket retains its earlier fix.
            let current = events
                .iter()
                .rposition(|event| event.name == TICKET_REOPENED)
                .map_or(0, |at| at + 1);
            let run = &events[current..];
            let reason = last_close_reason(run).unwrap_or_else(|| "fixed".to_string());
            if reason != QUIET && self.filed_as_host(ticket, test)? {
                return Ok(false);
            }
            let fix = run
                .iter()
                .rev()
                .find(|event| event.name == "merge.done")
                .or_else(|| {
                    (reason != QUIET)
                        .then(|| {
                            events[..current]
                                .iter()
                                .rev()
                                .find(|event| event.name == "merge.done")
                        })
                        .flatten()
                })
                .and_then(|event| event.payload.get("pr").and_then(Value::as_u64));
            let reopened = json!({
                "by": by,
                "test": test,
                "on": on,
                "reason": reason,
                "fix": fix,
            });
            self.reopen(ticket, &reopened)?;
            // One post template (console-api.md): a short headline, the
            // failure and the close on lines of their own.
            // A reason yard gives (`fixed`, `quiet`) says how it closed; any
            // other is the note of whoever closed it, and about that close.
            let note = (reason != "fixed" && reason != QUIET).then_some(&reason);
            let mut body = format!(
                "Reopened: its test failed again\n\n\
                 Test: {test}, failed on {on}\nClosed"
            );
            if note.is_none() {
                body.push_str(&format!(" as {reason}"));
            }
            if let Some(pr) = fix {
                body.push_str(&format!(" after its fix, PR #{pr}, merged"));
            }
            body.push_str(". It starts again at diagnose.");
            if let Some(note) = note {
                body.push_str(&format!("\n\nNote from the earlier close:\n{note}"));
            }
            self.new_post(&super::NewPost {
                sender: super::commitments::YARDD.to_string(),
                addressee: Some(self.repo_role(&row.repo)),
                kind: super::PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body,
            })?;
            Ok(true)
        })
    }

    /// The tests CI failed on `on` for good (a `wait_ci.failed`'s `tests` and
    /// `new`, in the verdict's spelling or not): each one whose flake ticket
    /// in `on`'s repo is closed opens it again ([`Store::reopen_sighted`]),
    /// and one whose ticket is open or closing is noted on it, as a sighting
    /// that passed its rerun is (D-1213-1). One transaction. Returns the
    /// tickets opened.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reopen_failed_flakes(
        &self,
        on: TicketId,
        failed: &[String],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.reopen_failed_flakes_with_lacks(on, failed, &CommitSha(String::new()), &[], &[])
    }

    /// As `reopen_failed_flakes`, preserving sightings from heads lacking a
    /// fix, and only noting the `excepted` tests on a ticket closed or
    /// closing ([`Store::note_excepted`]).
    pub fn reopen_failed_flakes_with_lacks(
        &self,
        on: TicketId,
        failed: &[String],
        commit: &CommitSha,
        lacks: &[String],
        excepted: &[String],
    ) -> Result<Vec<TicketId>, StoreError> {
        self.joined(|| {
            let repo = self.ticket(on)?.repo;
            let mut opened = Vec::new();
            for name in failed {
                let test = crate::values::failure_identity::identity(name);
                let Some(known) = self.flake_ticket_in(&repo, test)? else {
                    continue;
                };
                if known == on {
                    continue;
                }
                if lacks.iter().any(|name| name == test) {
                    self.note_lacks_fix(known, test, on, commit)?;
                    continue;
                }
                if excepted.iter().any(|name| name == test)
                    && (self.ticket(known)?.state == TicketState::Closed
                        || self.close_requested()?.contains(&known))
                {
                    self.note_excepted(known, test, on, commit)?;
                    continue;
                }
                if self.reopen_sighted(known, test, on)? {
                    opened.push(known);
                } else {
                    self.note_sighting_in_close(known, test, on)?;
                    self.note_sighting_closed_into(known, test, on)?;
                }
            }
            Ok(opened)
        })
    }

    /// Note on `ticket`, closed or closing, that `test` failed on `on` in a
    /// way that does not reopen it (D-1520-1): once for each `on` since the
    /// last close. The second ticket noted posts once to the repo's role,
    /// naming both and the command that reopens it.
    fn note_excepted(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
        commit: &CommitSha,
    ) -> Result<(), StoreError> {
        let noted = self.excepted_since_close(ticket)?;
        if noted.iter().any(|(_, seen)| *seen == on.to_string()) {
            return Ok(());
        }
        let payload = json!({"test": test, "on": on, "commit": commit, "excepted": true});
        self.append_event(ticket, FLAKE_SIGHTED, &payload)?;
        let [(_, first)] = noted.as_slice() else {
            return Ok(());
        };
        let role = self.repo_role(&self.ticket(ticket)?.repo);
        let body = format!(
            "{test} failed on {first} and {on} since {ticket} closed; reopen it if neither \
             change explains it\n\n\
             yard ticket reopen {ticket} --by {role}"
        );
        self.new_post(&super::NewPost {
            sender: super::commitments::YARDD.to_string(),
            addressee: Some(role),
            kind: super::PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body,
        })?;
        Ok(())
    }

    /// The `(test, on)` of each excepted sighting on `ticket` since its last
    /// reopening, oldest first.
    fn excepted_since_close(&self, ticket: TicketId) -> Result<Vec<(String, String)>, StoreError> {
        let events = self.events_named(ticket, &[TICKET_REOPENED, FLAKE_SIGHTED])?;
        let start = events
            .iter()
            .rposition(|event| event.name == TICKET_REOPENED)
            .map_or(0, |at| at + 1);
        Ok(events[start..]
            .iter()
            .filter(|event| event.name == FLAKE_SIGHTED && event.payload["excepted"] == true)
            .filter_map(|event| {
                let text = |key: &str| event.payload[key].as_str().map(str::to_string);
                Some((text("test")?, text("on")?))
            })
            .collect())
    }

    /// `yard ticket reopen`: open a closed ticket again on the newest
    /// excepted sighting noted since its close, as that sighting would have.
    /// Refused on a ticket not closed or with no such sighting.
    pub fn reopen_by_hand(&self, ticket: TicketId, by: &str) -> Result<(), StoreError> {
        self.joined(|| {
            let refused = |reason: &str| StoreError::Refused {
                ticket,
                reason: reason.to_string(),
            };
            if self.ticket(ticket)?.state != TicketState::Closed {
                return Err(refused("it is not closed"));
            }
            let Some((test, on)) = self.excepted_since_close(ticket)?.pop() else {
                return Err(refused(
                    "no failure was noted on it since it closed without reopening it",
                ));
            };
            let on = on
                .parse()
                .map_err(|_| refused("its sighting names no ticket"))?;
            if !self.reopen_sighted_by(ticket, &test, on, by)? {
                return Err(refused("its test was filed again as a host ticket"));
            }
            Ok(())
        })
    }

    /// Whether the newest filing of `test` that names `ticket` is a
    /// `host.filed`.
    fn filed_as_host(&self, ticket: TicketId, test: &str) -> Result<bool, StoreError> {
        let name: Option<String> = self
            .conn
            .query_row(
                "SELECT name FROM events
                 WHERE name IN ('flake.filed', 'host.filed')
                   AND json_extract(payload, '$.test') = ?1
                   AND json_extract(payload, '$.ticket') = ?2
                 ORDER BY seq DESC LIMIT 1",
                params![test, ticket.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(name.as_deref() == Some("host.filed"))
    }

    /// Note on a flake ticket that `test` was sighted, on ticket `on`, while
    /// its close (of any reason) was asked for and has not finished: opening
    /// it now would do nothing, so the close, once it has finished, opens it
    /// again ([`Store::reopen_if_sighted_in_close`]). Nothing is noted for a
    /// ticket with no close under way.
    pub fn note_sighting_in_close(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
    ) -> Result<(), StoreError> {
        if self.ticket(ticket)?.state != TicketState::Closed
            && self.close_requested()?.contains(&ticket)
        {
            let payload = json!({ "test": test, "on": on });
            self.append_event(ticket, FLAKE_SIGHTED, &payload)?;
        }
        Ok(())
    }

    /// Note on `ticket`, open with no close asked for, a sighting of `test`
    /// on ticket `on` when `test` is tracked there because its flake ticket
    /// closed into it (`yard ticket close --into`): the newest filing of
    /// `test` says so.
    pub fn note_sighting_closed_into(
        &self,
        ticket: TicketId,
        test: &str,
        on: TicketId,
    ) -> Result<(), StoreError> {
        if self.ticket(ticket)?.state == TicketState::Closed
            || self.close_requested()?.contains(&ticket)
        {
            return Ok(());
        }
        let into: Option<bool> = self
            .conn
            .query_row(
                "SELECT json_extract(payload, '$.from') IS NOT NULL FROM events
                 WHERE name IN ('flake.filed', 'host.filed')
                   AND json_extract(payload, '$.test') = ?1
                 ORDER BY seq DESC LIMIT 1",
                [test],
                |row| row.get(0),
            )
            .optional()?;
        if into == Some(true) {
            let payload = json!({ "test": test, "on": on });
            self.append_event(ticket, FLAKE_SIGHTED, &payload)?;
        }
        Ok(())
    }

    /// `id` closes into `into`: for each test whose flake ticket
    /// ([`Store::flake_ticket`]) is `id`, a `flake.filed` on `id`'s record
    /// names the test and `into`, with `from` = `id`, so the test is tracked
    /// on `into` from now on. In the caller's transaction.
    pub(super) fn close_into(&self, id: TicketId, into: TicketId) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT json_extract(payload, '$.test') FROM events
             WHERE name = 'flake.filed' AND json_extract(payload, '$.ticket') = ?1
             ORDER BY 1",
        )?;
        let mut tests = statement
            .query_map([id.to_string()], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let title = self.ticket(id)?.title;
        if let Some(test) = title.strip_prefix(super::FLAKY_TITLE)
            && !tests.iter().any(|known| known == test)
        {
            tests.push(test.to_string());
        }
        for test in tests {
            // The test is the source's while it is the current flake ticket,
            // or while the source's own earlier `--into` handed it over (a
            // close still under way, repeated with another target).
            if self.flake_ticket(&test)? == Some(id) || self.handed_over_by(&test, id)? {
                let filed = json!({ "test": test, "ticket": into, "from": id });
                self.append_event(id, "flake.filed", &filed)?;
            }
        }
        Ok(())
    }

    /// Whether the newest filing of `test` is a hand-over from `id`.
    fn handed_over_by(&self, test: &str, id: TicketId) -> Result<bool, StoreError> {
        let from: Option<String> = self
            .conn
            .query_row(
                "SELECT json_extract(payload, '$.from') FROM events
                 WHERE name = 'flake.filed' AND json_extract(payload, '$.test') = ?1
                 ORDER BY seq DESC LIMIT 1",
                [test],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(from.is_some_and(|from| from == id.to_string()))
    }

    /// Open `ticket` again when it has just closed and a flake was sighted
    /// after this run's close request or merge, excluding pre-fix sightings.
    /// A previous reopening also bounds the current run (move.md section 4a).
    /// A [`QUIET`] close opens as a quiet reopen; any other as
    /// [`Store::reopen_sighted`] does, naming the last sighting. Returns whether it did.
    pub fn reopen_if_sighted_in_close(&self, ticket: TicketId) -> Result<bool, StoreError> {
        if self.ticket(ticket)?.state != TicketState::Closed {
            return Ok(false);
        }
        let events = self.events_named(
            ticket,
            &[
                TICKET_REOPENED,
                "close.requested",
                "merge.done",
                FLAKE_SIGHTED,
            ],
        )?;
        let run_start = events
            .iter()
            .rposition(|event| event.name == "ticket.reopened")
            .map_or(0, |at| at + 1);
        let boundary = events[run_start..]
            .iter()
            .position(|event| matches!(event.name.as_str(), "close.requested" | "merge.done"));
        let sighted = events
            .iter()
            .skip(run_start + boundary.map_or(0, |at| at + 1))
            .rfind(|event| {
                event.name == FLAKE_SIGHTED
                    && event.payload["lacks_fix"] != true
                    && event.payload["excepted"] != true
            });
        let Some(sighted) = sighted else {
            return Ok(false);
        };
        if last_close_reason(&events).as_deref() == Some(QUIET) {
            return self.reopen_quiet(ticket, super::commitments::YARDD);
        }
        let test = sighted
            .payload
            .get("test")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let on = sighted
            .payload
            .get("on")
            .and_then(Value::as_str)
            .and_then(|on| on.parse().ok())
            .unwrap_or(ticket);
        self.reopen_sighted(ticket, test, on)
    }

    /// Whether `ticket` was reopened and its issue not yet opened again on
    /// GitHub.
    pub fn issue_reopen_owed(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self
            .newest_named(ticket, &[TICKET_REOPENED, ISSUE_REOPENED], i64::MAX)?
            .last()
            .is_some_and(|event| event.name == TICKET_REOPENED))
    }
}

/// The reason of the last `close.requested` in `events`.
fn last_close_reason(events: &[EventRow]) -> Option<String> {
    events
        .iter()
        .rev()
        .find(|event| event.name == "close.requested")
        .and_then(|event| event.payload.get("reason").and_then(Value::as_str))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use crate::store::testing::{count_operation, store, ticket};
    use serde_json::json;

    #[test]
    fn quiet_close_time_does_not_load_unrelated_history() {
        let (mut store, _) = store();
        let id = ticket(&store, "flake", &[]).id;
        let close = store
            .append_event(id, "close.requested", &json!({"reason": "quiet"}))
            .unwrap();
        store.close_ticket(id).unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = count_operation(&mut store);
        assert_eq!(store.quiet_closed_at(id).unwrap(), Some(close.at));
        assert!(operation.taken().event_rows < 20);
    }
}
