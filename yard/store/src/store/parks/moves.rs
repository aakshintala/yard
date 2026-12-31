//! Moving parks between takers and placed tickets between hosts.
//! Edit this module for park and placement move operations.

use super::*;

/// The event a role appends to hand a park to another taker: `yard park move
/// <ticket> --to <role> --why <text>` handed the park to `to` (a role or
/// `owner`). `{from, to, by, why}`. Refused for a ticket that is not parked.
pub const PARK_MOVED: &str = "park.moved";

/// How often parks with `reason` were moved from `from` to `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkMoves {
    pub reason: String,
    pub from: String,
    pub to: String,
    pub moves: u32,
}

/// Whether the record shows the ticket's branch pushed: a push step's
/// success, or a head pushed by hand that a role adopted.
fn pushed(events: &[EventRow]) -> bool {
    events
        .iter()
        .any(|event| event.name == "push.done" || event.name == "head.adopted")
}

impl Store {
    /// `park_moves[]` of `GET /api/rounds` (parks.md section 5): the
    /// `park.moved` records since `since`, counted per reason of the park
    /// they moved and per pair of roles, most moves first.
    pub fn park_moves(&self, since: Timestamp) -> Result<Vec<ParkMoves>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events INDEXED BY events_park_moved
                 WHERE name = 'park.moved' AND at >= ?1 ORDER BY ticket_id",
        )?;
        let tickets: Vec<i64> = statement
            .query_map(rusqlite::params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut counts: Vec<ParkMoves> = Vec::new();
        for ticket in tickets {
            let mut reason = String::new();
            let mut after = i64::MIN;
            loop {
                let page = self.named_page(
                    TicketId(ticket),
                    &[
                        "parked",
                        crate::values::constants::SPEND_STOPPED,
                        PARK_MOVED,
                    ],
                    after,
                    128,
                )?;
                let Some(last) = page.last() else {
                    break;
                };
                after = last.seq;
                for event in page {
                    if let Some(stopped) = stop_reason(&event.name, &event.payload) {
                        reason = stopped;
                    }
                    if event.name != PARK_MOVED || event.at < since {
                        continue;
                    }
                    let role =
                        |key: &str| event.payload[key].as_str().unwrap_or_default().to_string();
                    let (from, to) = (role("from"), role("to"));
                    let same = |seen: &&mut ParkMoves| {
                        (&seen.reason, &seen.from, &seen.to) == (&reason, &from, &to)
                    };
                    match counts.iter_mut().find(same) {
                        Some(seen) => seen.moves += 1,
                        None => counts.push(ParkMoves {
                            reason: reason.clone(),
                            from,
                            to,
                            moves: 1,
                        }),
                    }
                }
            }
        }
        counts.sort_by(|a, b| {
            b.moves
                .cmp(&a.moves)
                .then_with(|| (&a.reason, &a.from, &a.to).cmp(&(&b.reason, &b.from, &b.to)))
        });
        Ok(counts)
    }

    /// `yard park move`: hand the park of a parked ticket to `to`, a role or
    /// `owner`. Appends `park.moved` (`from`, `to`, `by`, `ruling`), resolves
    /// a park thread of old naming the new taker and why, and sends `to` a
    /// notice of the stop in no thread, in one transaction after `guard`.
    /// Refused for a ticket that is not parked. `ruling` is the reason
    /// (console-api.md, "A ruling"): a role must give one, which the CLI
    /// checks; an owner's or admin's move may give none. A record from
    /// before t-1036 holds it as `why`.
    pub fn move_park(
        &self,
        ticket: TicketId,
        to: &str,
        by: &str,
        ruling: Option<&str>,
        guard: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        if ruling.is_some_and(|ruling| ruling.trim().is_empty()) {
            return Err(StoreError::BlankWhy);
        }
        let ruling = ruling.map(str::trim);
        let said = ruling.map_or(String::new(), |ruling| format!(": {ruling}"));
        if to != super::super::OWNER && !self.routing.roles.iter().any(|role| role == to) {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "{to} is not a role: the taker is one of {} or owner",
                    self.routing.roles.join(", ")
                ),
            });
        }
        let tx = self.join()?;
        guard().map_err(|reason| StoreError::Refused { ticket, reason })?;
        if let Some(reason) = self.removed_role(to)? {
            return Err(StoreError::Refused { ticket, reason });
        }
        let events = self.events_named(ticket, &super::STOP_RECORDS)?;
        let parked = open_stop(&events);
        let (Some(stop), Some(root)) = (parked, self.open_park(ticket)?) else {
            return Err(StoreError::Refused {
                ticket,
                reason: format!("{ticket} is not parked"),
            });
        };
        let stop = events[stop].clone();
        let reason = stop_reason(&stop.name, &stop.payload).unwrap_or_default();
        let mut payload = serde_json::json!({
            "from": root.addressee,
            "to": to,
            "by": by,
        });
        if let Some(ruling) = ruling {
            payload["ruling"] = serde_json::Value::String(ruling.to_string());
        }
        // The new taker decides: a stop's `--until` goes with the old one.
        if let Some(trigger) = self.drop_until(ticket)? {
            payload["dropped_until"] = serde_json::Value::String(trigger);
        }
        let row = self.append_event(ticket, PARK_MOVED, &payload)?;
        let text = format!("moved to {to} by {by}{said}");
        self.resolve_park_thread(Some(root.clone()), &text)?;
        let count = events
            .iter()
            .filter(|event| stop_reason(&event.name, &event.payload).as_deref() == Some(&reason))
            .count();
        let detail = self.park_body(&stop, &reason, count)?;
        let mover = match to == super::super::OWNER {
            true => self.labels()?.label(by).to_string(),
            false => by.to_string(),
        };
        let detail = format!("{detail}\nmoved by {mover}{said}");
        let moved = super::super::cards::Moved {
            by: by.to_string(),
            why: ruling.unwrap_or_default().to_string(),
            at: self.now(),
        };
        let card = self.park_card(&stop, &reason, to, Some(&moved), detail)?;
        let post = self.yardd_post(
            Some(ticket),
            to,
            PostKind::Park,
            None,
            (&card.body(), card.parked_detail()),
            &card.first,
        )?;
        self.record_park_alert(post.id, &stop)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// `yard ticket mark <ticket> host:<to>` on a ticket placed on `from`
    /// (parks.md section 3, "Moving a placed ticket"; D-199-1). In one
    /// transaction: set the mark, release every claim on the ticket, append
    /// `placement.moved` {`from`, `to`, `by`, `saved`}, and when the ticket
    /// is parked its park stays open with its taker.
    ///
    /// Refused while a job of the ticket has not ended, for a park that
    /// holds a commit on the old host (`workflow_edit`), and unless a
    /// `wip.saved` follows the last job's end or `from_branch` gives the
    /// unsaved work up. `saved` is the saved commit, `none` when no job has
    /// ended, or, with `from_branch`, what the record shows saved: `branch`
    /// when the branch was pushed, else the newest `wip.saved` commit, else
    /// `none` (D-396-1). A move that gave work up carries `after_job`.
    pub fn move_placement(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        by: &str,
        from_branch: bool,
    ) -> Result<EventRow, StoreError> {
        match self.move_ticket(ticket, from, to, by, Mover::Mark { from_branch })? {
            LaneMove::Moved(row) => Ok(row),
            LaneMove::NoSave | LaneMove::Ready => {
                unreachable!("only a lane wait move stops for a save or is dry")
            }
        }
    }

    /// `yardd`'s move of `ticket` from `from` to `to` after it waited for a
    /// lane on `from` (parks.md section 3, Moved after a
    /// lane wait): `placement.moved` with `by: "yardd"` and `why:
    /// "lane_wait"`, no host mark, every claim released, all in one
    /// transaction, with no post (console-api.md, What `yardd` posts).
    /// Work the record does not show saved is never given up:
    /// [`LaneMove::NoSave`], and nothing is written.
    /// `why` names which of `yardd`'s rules moves it.
    pub fn move_off(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        why: MoveWhy,
    ) -> Result<LaneMove, StoreError> {
        let mover = Mover::Wait { why, dry: false };
        self.move_ticket(ticket, from, to, YARDD, mover)
    }

    /// [`Store::move_off`] for a ticket that waited `age` for a
    /// build slot (`why: "slot_wait"`): its wait goes with it, that old.
    pub fn move_after_slot_wait(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        age: std::time::Duration,
    ) -> Result<LaneMove, StoreError> {
        let why = MoveWhy::SlotWait(age);
        let mover = Mover::Wait { why, dry: false };
        self.move_ticket(ticket, from, to, YARDD, mover)
    }

    /// Whether [`Store::move_off`] would give no work up for
    /// `ticket`: [`LaneMove::Ready`], or [`LaneMove::NoSave`]. Writes nothing,
    /// so the dispatcher can say why a ticket stays before any host is chosen.
    pub fn lane_move_saved(&self, ticket: TicketId, from: &str) -> Result<LaneMove, StoreError> {
        let why = MoveWhy::LaneWait;
        let mover = Mover::Wait { why, dry: true };
        self.move_ticket(ticket, from, "", YARDD, mover)
    }

    fn move_ticket(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        by: &str,
        mover: Mover,
    ) -> Result<LaneMove, StoreError> {
        let from_branch = matches!(mover, Mover::Mark { from_branch: true });
        let refuse = |why: String| StoreError::Refused {
            ticket,
            reason: format!("{ticket} not moved from {from} to {to}: {why}"),
        };
        let tx = self.join()?;
        if let Some(job) = self.unfinished_jobs(ticket)?.first() {
            return Err(refuse(format!(
                "job {} has not ended; cancel it first with `yard job cancel`",
                job.id.0
            )));
        }
        let events = self.events(ticket)?;
        // The caller read `from` before this transaction began: a move that
        // committed since has changed it, and this one is decided on stale
        // state (and would delete the claim the new host took).
        if let Some(now) =
            crate::values::admission_history::placed(&events).filter(|now| *now != from)
        {
            return Err(refuse(format!(
                "it is placed on {now} now, not {from}; read it again and mark it once more"
            )));
        }
        // The dispatcher chose the ticket before this transaction began: a
        // role may have marked, held, blocked, parked or closed it since, and
        // a move then would override that choice.
        if matches!(mover, Mover::Wait { .. }) {
            let now = self.ticket(ticket)?;
            let why = if now.state != super::super::tickets::TicketState::Open {
                Some("it is not open")
            } else if now.host_mark.is_some() {
                Some("a role marked it for a host")
            } else if crate::values::admission_history::stopped(&events).is_some() {
                Some("it is parked")
            } else if self.is_held(ticket)? {
                Some("it is held")
            } else if !self.open_blockers(ticket)?.is_empty() {
                Some("it is blocked")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(refuse(format!("{why} now, and a wait move leaves it")));
            }
        }
        if let Some(stop) = open_stop(&events)
            && stop_reason(&events[stop].name, &events[stop].payload).as_deref()
                == Some("workflow_edit")
        {
            return Err(refuse(format!(
                "it is parked workflow_edit, and the commit the park holds is on {from}; \
                 get it with `yard park bundle {ticket} --out <file>`"
            )));
        }
        let SaveRecord {
            reviewers,
            last_job,
            given_up,
            last_wip,
        } = save_record(&self.jobs(ticket)?, &events);
        let after_reviewer = |event: &EventRow| after_one_of(event, &reviewers);
        let saved = match last_job {
            None => "none".to_string(),
            Some(_) if given_up => "branch".to_string(),
            Some(job) => {
                let current = saved_after(last_wip, job);
                match (current, from_branch) {
                    (Some(saved), false) => saved.to_string(),
                    // `--from-branch` gives up the unsaved work, not work the
                    // record shows saved: the pushed branch, else the newest
                    // save, else nothing.
                    (_, true) if self.ticket(ticket)?.branch.is_some() || pushed(&events) => {
                        "branch".to_string()
                    }
                    (_, true) => events
                        .iter()
                        .rev()
                        .find(|event| event.name == WIP_SAVED)
                        .and_then(|event| event.payload["commit"].as_str())
                        .unwrap_or("none")
                        .to_string(),
                    (None, false) if matches!(mover, Mover::Wait { .. }) => {
                        return Ok(LaneMove::NoSave);
                    }
                    (None, false) => {
                        let why = match last_wip {
                            Some(event) if event.name == WIP_FAILED => format!(
                                "the save after job {job} failed ({})",
                                event.payload["error"].as_str().unwrap_or("no reason given")
                            ),
                            Some(_) => format!("the last save is older than job {job}"),
                            None => format!("job {job} ended and nothing saved its work"),
                        };
                        return Err(refuse(format!(
                            "{why}, so the saved work may be stale; give --from-branch to \
                             give it up and start from the branch's head, or from the newest \
                             save when nothing is pushed"
                        )));
                    }
                }
            }
        };
        if let Mover::Wait { dry: true, .. } = mover {
            return Ok(LaneMove::Ready);
        }
        if let Mover::Mark { .. } = mover {
            self.set_host_mark(ticket, Some(to), by)?;
        }
        self.conn
            .execute("DELETE FROM claims WHERE ticket_id = ?1", [ticket.0])?;
        // A ticket leaving for a host's own work waits no longer for a slot
        // on that host. A review's wait is on the review worker, so it stays.
        if let Mover::Wait {
            why: MoveWhy::OwnWork,
            ..
        } = mover
            && let Some(wait) = self.slot_wait(ticket)?
            && let Some(job) = self.jobs(ticket)?.iter().find(|job| job.key == wait.job)
            && !self.job_to_review_worker(job.id)?
        {
            self.conn.execute(
                "UPDATE slot_waits SET since_ms = NULL WHERE ticket = ?1",
                [ticket.0],
            )?;
        }
        let mut payload = serde_json::json!({ "from": from, "to": to, "by": by, "saved": saved });
        if let Mover::Wait { why, .. } = mover {
            payload["why"] = serde_json::json!(match why {
                MoveWhy::LaneWait => "lane_wait",
                MoveWhy::SlotWait(_) => "slot_wait",
                MoveWhy::OwnWork => "own_work",
                MoveWhy::LinuxCi => "linux_ci",
            });
            if let MoveWhy::SlotWait(age) = why {
                let age = i64::try_from(age.as_millis()).unwrap_or(i64::MAX);
                self.conn.execute(
                    "UPDATE slot_waits SET since_ms = ?2 WHERE ticket = ?1",
                    rusqlite::params![ticket.0, self.now().0.saturating_sub(age)],
                )?;
            }
        }
        let saved_after_last = events
            .iter()
            .rev()
            .find(|event| event.name == WIP_SAVED && !after_reviewer(event))
            .is_some_and(|event| {
                event.payload["commit"].as_str() == Some(saved.as_str())
                    && event.payload["after_job"].as_i64() == last_job
            });
        if last_job.is_some() && !saved_after_last {
            // The last job whose work this move gave up: a later move needs
            // a save after a job that ends after it, or `--from-branch`.
            payload["after_job"] = serde_json::json!(last_job);
        }
        let row = self.append_event(ticket, crate::values::constants::PLACEMENT_MOVED, &payload)?;
        // The `placement.moved` event, on the ticket's Activity, is the
        // record of the move: `yardd` posts no note of it (console-api.md,
        // "What `yardd` posts").
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(LaneMove::Moved(row))
    }
}

/// Why `yardd` moves a placed ticket.
#[derive(Debug, Clone, Copy)]
pub enum MoveWhy {
    /// It waited for a lane or a job slot.
    LaneWait,
    /// It waited this long for a build slot.
    SlotWait(std::time::Duration),
    /// Its host's own work waits.
    OwnWork,
    /// CI failed only on Linux.
    LinuxCi,
}

/// Who moves a placed ticket: a role's mark, or `yardd` for one of
/// [`MoveWhy`].
#[derive(Debug, Clone, Copy)]
enum Mover {
    Mark {
        from_branch: bool,
    },
    /// `yardd`'s own, for one of [`MoveWhy`].
    Wait {
        why: MoveWhy,
        dry: bool,
    },
}

/// What [`Store::move_off`] did.
#[derive(Debug)]
pub enum LaneMove {
    /// Moved: the `placement.moved` row.
    Moved(EventRow),
    /// Not moved: no `wip.saved` follows the last job's end.
    NoSave,
    /// A dry run found nothing to stop the move.
    Ready,
}
