//! Running one pass, recording its wait, parks, and the spend brake.

use super::*;
use crate::StoreConfig;

/// Run one pass over a ticket [`admit`] let in, then stop counting it as
/// running and note when it may run again: after the time GitHub asked for
/// on a rate limit, after the configured wait on any other wait or an
/// error, at once otherwise. The `limits.pass_errors`th error in a row, as
/// the config the pass began with sets it (D-265-1), parks the
/// ticket with `pass_failed` and the error's text; the ticket counts as
/// running until the park is written, and the error count clears only once
/// it is. The count is the larger of this process's own and the ticket's
/// stored runs that ended in an error, so a restart does not reset it.
///
/// A panic in the conductor's pass counts as an error, kept in memory only:
/// it leaves no run with an outcome. A panic anywhere else in this function
/// also stops counting the ticket as running, and it runs again after the
/// configured wait.
pub fn pass(
    lanes: &dyn Lanes,
    shared: &Shared,
    clock: &Arc<dyn Clock>,
    config: &Config,
    id: TicketId,
) -> Result<Report, ConductorError> {
    let wait = Duration::from_secs(config.service.wait_secs);
    let _cpu = shared.work.cpu_span("dispatcher pass");
    // Declared before any lock this pass takes, so it drops after them.
    let _unwind = Unwind {
        shared,
        clock,
        id,
        wait,
    };
    let span = shared.work.span(&**clock, "dispatcher pass");
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| lanes.pass(id, shared)))
        .unwrap_or_else(|panic| Err(ConductorError::Panicked(said(&*panic).to_string())));
    // Here, not at the return: its clock read comes before the park's append.
    drop(span);
    // The pass is gone, so no merge call of it is under way, whatever it
    // ended with (a panic inside the call leaves its record). A pass that
    // never held the pass lock (a pass-lock refusal, as an error or a wait)
    // began no call: clearing here would delete another pass's in-flight
    // fence and let a merge hold land while its GitHub call can still merge.
    let never_ran = matches!(
        &result,
        Err(ConductorError::PassRunning(_))
            | Ok(Report {
                outcome: Outcome::Wait {
                    on: Wait::PassRunning,
                    ..
                },
                ..
            })
    );
    if !never_ran
        && let Err(error) =
            Store::open_configured(config, clock.clone()).and_then(|s| s.end_merge(id))
    {
        eprintln!("yardd: ending {id}'s merge record: {error}");
    }
    let stored = match &result {
        Err(error) if uncounted(error) => None,
        Ok(_) => None,
        Err(_) => stored_errors(config, clock, id)
            .inspect_err(|error| eprintln!("yardd: reading {id}'s errors in a row: {error}"))
            .ok(),
    };
    let again = match &result {
        Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::RateLimited(asked) | Wait::Held(asked, _),
                    ..
                },
            ..
        }) => Some(*asked),
        Ok(Report {
            outcome: Outcome::Wait { .. },
            ..
        })
        | Err(_) => Some(wait),
        Ok(_) => None,
    };
    // A waiter survives only a job-cap refusal or a build-slot hold. A
    // different outcome cannot launch now, even if this pass asked earlier.
    // A pass-lock refusal belongs to the other pass and changes nothing.
    let keeps_wait = matches!(
        &result,
        Ok(Report {
            outcome: Outcome::Wait {
                on: Wait::BuildSlot(_)
                    | Wait::Held(
                        _,
                        crate::ports::HeldBy::JobCap { .. }
                            | crate::ports::HeldBy::BuildSlot { .. }
                    ),
                ..
            },
            ..
        })
    );
    let build_slot_wait = matches!(
        &result,
        Ok(Report {
            outcome: Outcome::Wait {
                on: Wait::BuildSlot(_)
                    | Wait::Held(_, crate::ports::HeldBy::BuildSlot { .. })
                    | Wait::HostCheck { .. },
                ..
            },
            ..
        })
    );
    let on = shared.lock().on_host.get(&id).cloned();
    if let Err(error) = record_wait(config, shared, clock, id, &result, on.as_deref()) {
        eprintln!("yardd: recording why {id} waits: {error}");
    }
    for host in on
        .iter()
        .map(String::as_str)
        .chain([crate::store::REVIEW_WORKER])
        .filter(|_| !never_ran)
    {
        let slots = shared.slots(host);
        slots.clear_restored_disk_wait(id);
        if keeps_wait {
            slots.end_pass(id);
        } else {
            slots.forget_job_waiter(id);
            // Admission may have kept a slot for a job this pass never
            // started (order.md section 4).
            slots.drop_unstarted(id);
        }
    }
    let now = clock.monotonic();
    let mut state = shared.lock();
    if let Some(notice) = no_model_notice(&mut state.no_model, id, &result) {
        eprintln!("yardd: {notice}");
    }
    match again {
        Some(after) => state.not_before.insert(id, now + after),
        None => state.not_before.remove(&id),
    };
    if !never_ran {
        if build_slot_wait {
            state.build_slot_waits.insert(id);
        } else {
            state.build_slot_waits.remove(&id);
        }
    }
    let failed = match &result {
        // Another pass over the ticket is at work, or the claim went (a
        // close request drops it): neither is this pass failing.
        Err(error) if uncounted(error) => None,
        Err(error) => count_error(&mut state, config, id, stored, &error.to_string()),
        Ok(_) => {
            state.errors.remove(&id);
            None
        }
    };
    // A ticket being parked still counts as running, so no pass starts
    // before the park is in the record.
    let Some(error) = failed else {
        state.running.remove(&id);
        shared.wake.retry_slots(&mut state);
        return result;
    };
    drop(state);
    let parked = park_failed(config, clock, id, &error);
    let mut state = shared.lock();
    match parked {
        // The count clears only once the park is in: a park that failed is
        // tried again on the next error.
        Ok(()) => {
            state.errors.remove(&id);
            drop(state);
            // No pass waits on the ticket's jobs now: stop them so their
            // build slots free.
            stop_jobs(lanes, shared, id, None);
        }
        Err(park) => {
            state.running.remove(&id);
            drop(state);
            eprintln!(
                "yardd: parking {id} after {} errors: {park}",
                config.limits.pass_errors
            );
        }
    }
    result
}

/// Count one error of `id`'s passes; the error's text when it is the
/// `limits.pass_errors`th in a row, which parks the ticket.
fn count_error(
    state: &mut crate::service::State,
    config: &Config,
    id: TicketId,
    stored: Option<(i64, u32)>,
    error: &str,
) -> Option<String> {
    let (since, count) = state.errors.entry(id).or_insert((0, 0));
    // An unpark since the last error starts the count again.
    if let Some((unparked, _)) = stored
        && unparked != *since
    {
        (*since, *count) = (unparked, 0);
    }
    *count = (*count + 1).max(stored.map_or(0, |(_, count)| count));
    (*count >= config.limits.pass_errors).then(|| error.to_string())
}

/// A ticket the tick cannot judge because a row of its record does not parse
/// (t-1090) fails as a pass would: it waits the configured wait, the error
/// counts in its streak, and the `pass_errors`th in a row parks it
/// `pass_failed`. No pass runs.
pub(super) fn unread_failed(
    lanes: &dyn Lanes,
    shared: &Shared,
    clock: &Arc<dyn Clock>,
    config: &Config,
    id: TicketId,
    error: &StoreError,
) {
    eprintln!("yardd: {id} not launched: {error}");
    let stored = stored_errors(config, clock, id).ok();
    let again = clock.monotonic() + Duration::from_secs(config.service.wait_secs);
    let mut state = shared.lock();
    state.build_slot_waits.remove(&id);
    state.not_before.insert(id, again);
    let Some(text) = count_error(&mut state, config, id, stored, &error.to_string()) else {
        return;
    };
    drop(state);
    match park_failed(config, clock, id, &text) {
        Ok(()) => {
            shared.lock().errors.remove(&id);
            stop_jobs(lanes, shared, id, None);
        }
        Err(park) => eprintln!("yardd: parking {id}: {park}"),
    }
}

impl Dispatcher {
    /// Whether a ready ticket's first job has no entry that may run on
    /// quota's account, with why each provider is out: the first job its
    /// record puts next (its questions, its diagnosis or its build), at the
    /// ticket's tier. An entry the ticket's `not-harness` marks pass over, or
    /// that `host` refuses the harness of, may not run whatever its provider
    /// reads, as the pick the job makes rules it out. A job after the first
    /// is not judged here: a ticket that can ask its questions asks them, and
    /// its build waits on its own pass. `None` when the first job has an
    /// entry that may run, or has none for a reason that is not quota's.
    /// An event of the ticket that does not parse is an error, never a
    /// skipped row (t-1090).
    pub(super) fn out_of_quota(
        &self,
        quota: &crate::ports::job_runner::QuotaView,
        ticket: &Ticket,
        host: &str,
    ) -> Result<Option<(JobKind, Vec<String>)>, StoreError> {
        if quota.is_clear() {
            return Ok(None);
        }
        let facts = self.store.facts_at_head(ticket.id)?;
        Ok((|| {
            let step = match place(self.config.shape(ticket), &facts, None).position {
                Position::Run(step) | Position::Wait { step, .. } => step,
                _ => return None,
            };
            let kind = match step {
                Step::Claim | Step::Questions => JobKind::Questions,
                Step::Diagnose => JobKind::Diagnose,
                Step::Build => JobKind::Build,
                Step::Plan => JobKind::Plan,
                Step::PlanVerify => JobKind::PlanVerify,
                _ => return None,
            };
            let tier = facts.job_tier(ticket.tier, kind);
            let list = self.config.models.of(kind)?.get(tier);
            // By the list and the marks alone: the entries left and the reasons
            // quota gives for the rest.
            let mut out: Vec<String> = Vec::new();
            let mut free = false;
            for entry in list {
                let marked = self
                    .config
                    .harness_for(&entry.model)
                    .is_some_and(|(harness, _)| {
                        ticket.not_harness.iter().any(|mark| mark == harness)
                    });
                match (
                    marked,
                    quota.bar(&entry.provider(), entry.quota_key.as_deref()),
                ) {
                    (true, _) => {}
                    (false, Some(why)) if !out.contains(why) => out.push(why.clone()),
                    (false, Some(_)) => {}
                    (false, None) => free = true,
                }
            }
            if !free {
                return (!out.is_empty()).then_some((kind, out));
            }
            // An entry is left by the marks: the host's refusals and the job's
            // own pick decide whether one may run.
            let pick = self
                .lanes
                .pick(&self.store, ticket.id, host, kind, tier, quota)?;
            if pick.chosen.is_some() {
                return None;
            }
            let mut out: Vec<String> = Vec::new();
            for (_, why) in &pick.skipped {
                if quota.gives(why) && !out.contains(why) {
                    out.push(why.clone());
                }
            }
            (!out.is_empty()).then_some((kind, out))
        })())
    }
}

/// Whether `id` is parked, held, or blocked without a pushed head or a job
/// under way: it waits on
/// no limit and has no row of `ticket_waits` (worker.md section 6b). A close
/// runs past these stops, as admission lets it.
pub(super) fn stands_down(store: &Store, id: TicketId, closing: bool) -> Result<bool, StoreError> {
    Ok(!closing
        && (stopped(&store.lane_records(id)?).is_some()
            || store.is_held(id)?
            || store.blocker_stops(id)?))
}

/// The row of a ticket `admit` let in to run on `on`, with nothing holding
/// it. The wait its last pass ended in is over: a ticket holding a lane has
/// no row while its pass runs (it opens its own if it waits again, and a job
/// it starts is no wait), and one that took no lane waits on the tick until
/// its job starts, now holding one. The tick and `yard run` both write it,
/// so an explicit pass ends the previous wait as a tick's does.
pub(crate) fn admitted_row(
    store: &Store,
    id: TicketId,
    on: &str,
) -> Result<Option<Waiting>, StoreError> {
    Ok(match store.open_wait(id)? {
        Some(open) if open.holds_lane => None,
        _ => Some(Waiting::new(Reason::Tick).on(on).holding(true)),
    })
}

/// Make `row` the open row of `id`, or end its row when `row` is `None` or
/// the ticket may not wait now: it is closed, parked, held or blocked before
/// starting. The
/// check and the write are one transaction, so a ticket stopped between a
/// scan or a callback deciding its row and this write keeps no open row
/// (worker.md section 6b). A ticket waiting on GitHub's checks without a lane
/// ([`Standing::Released`]) keeps its row, which is the only record of that:
/// its pass ends it ([`take_lane_back`]) or records the next wait.
pub(crate) fn write_wait(
    store: &Store,
    id: TicketId,
    row: Option<&Waiting>,
) -> Result<(), StoreError> {
    store.joined(|| {
        let open = store.ticket(id)?.state == TicketState::Open;
        let closing = store.close_requested()?.contains(&id);
        if !open || stands_down(store, id, closing)? {
            store.wait_end(id)?;
            return Ok(());
        }
        if standing(store, id)? == Standing::Released {
            return Ok(());
        }
        // One whose merge hold or overlap ended still waits to merge while
        // admission refuses it a lane.
        if row.is_some_and(|row| !row.holds_lane)
            && store.open_wait(id)?.is_some_and(|open| {
                !open.holds_lane && open.cause.as_deref() == Some(waits::HOLD_OVER)
            })
        {
            return Ok(());
        }
        match row {
            Some(waiting) => store.wait_set(id, waiting)?,
            None => store.wait_end(id)?,
        };
        Ok(())
    })
}

/// End the row of a ticket waiting on GitHub's checks without a lane, so it
/// counts against its host's lanes again from now: over the cap, its repo's
/// `lanes` and other repos' holds if need be, since its pass goes on to work
/// (worker.md section 6a). It does nothing for a ticket that is not
/// [`Standing::Released`], and so does a ticket at a merge hold or overlap
/// wait that still stands. One whose hold or overlap has ended is not let
/// back here: it waits for a free lane, and `false` tells its pass to stop.
/// The caller holds neither the state lock nor a store transaction.
pub(crate) fn take_lane_back(
    store: &Store,
    config: &Config,
    shared: &Shared,
    id: TicketId,
) -> Result<bool, StoreError> {
    let _admitting = shared.admission();
    store.joined(|| {
        let Some(open) = store.open_wait(id)?.filter(|open| !open.holds_lane) else {
            return Ok(true);
        };
        // The tick ended the wait while this pass ran.
        if open.cause.as_deref() == Some(waits::HOLD_OVER) {
            return Ok(false);
        }
        if standing(store, id)? != Standing::Released {
            return Ok(true);
        }
        if waits::off_lane_at_merge(&open.reason, open.cause.as_deref())
            && !merge_wait_stands(store, config, &open)?
        {
            wait_for_a_lane(store, open)?;
            return Ok(false);
        }
        store.wait_end(id)?;
        Ok(true)
    })
}

/// Whether the merge hold or overlap a lane-less row waits on still stands.
pub(super) fn merge_wait_stands(
    store: &Store,
    config: &Config,
    open: &OpenWait,
) -> Result<bool, StoreError> {
    let id = open.ticket;
    Ok(match open.cause.as_deref() {
        Some(waits::OVERLAP) => {
            let repo = store.ticket(id)?.repo;
            let minutes = config
                .repos
                .get(&repo)
                .map_or(240, |repo| repo.overlap_wait_minutes);
            overlap_stands(
                store,
                config,
                id,
                Duration::from_secs(minutes.saturating_mul(60)),
            )?
        }
        _ => store.merge_hold(id)?.is_some(),
    })
}

/// From now `open`'s ticket waits for a lane, ahead of the tickets not yet
/// started (worker.md section 6a).
fn wait_for_a_lane(store: &Store, open: OpenWait) -> Result<(), StoreError> {
    let mut row = Waiting::new(Reason::Merge)
        .cause(waits::HOLD_OVER)
        .holding(false);
    row.host = open.host;
    row.detail = open.detail;
    store.wait_set(open.ticket, &row)?;
    Ok(())
}

/// Whether `id`, whose pass on `host` ended waiting on GitHub's checks, waits
/// without a lane: it is held there, no job of it runs, and fewer than the
/// host's `ci_released` other tickets do (worker.md section 6a). The caller
/// holds the admission lock, so two passes ending together count each other.
fn releases(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    id: TicketId,
) -> Result<bool, StoreError> {
    let held = store.held_by(&holder(host))?;
    if !held.contains(&id) || !store.unfinished_jobs(id)?.is_empty() {
        return Ok(false);
    }
    let lanes = caps(store, config, shared, host)?.lanes;
    let most = crate::config::Host::ci_released_of(config, host, lanes) as usize;
    let mut others = 0;
    for other in held {
        if other != id
            && standing(store, other)? == Standing::Released
            && !waits_at_merge(store, other)?
        {
            others += 1;
        }
    }
    Ok(others < most)
}

/// Whether a ticket at a merge hold or overlap wait keeps its lane: a job of
/// it has not ended, or its work is not saved, which the row then says.
fn keeps_lane(store: &Store, id: TicketId, waiting: &mut Waiting) -> Result<bool, StoreError> {
    let unsaved = store.unsaved_work(id)?;
    if unsaved {
        let why = "keeps its lane: its work is not saved";
        waiting.detail = Some(match waiting.detail.take() {
            Some(detail) => format!("{detail}; {why}"),
            None => why.to_string(),
        });
    }
    Ok(unsaved || !store.unfinished_jobs(id)?.is_empty())
}

/// Before lanes are counted: a ticket that waits at merge without a lane and
/// whose merge hold was cleared, or whose overlap wait is over, waits for a
/// lane from now, ahead of the tickets not yet started (worker.md section
/// 6a).
pub(super) fn end_merge_waits(
    store: &Store,
    config: &Config,
    shared: &Shared,
) -> Result<(), StoreError> {
    // The rows are read and replaced under one lock and transaction: a pass
    // cannot take its lane back between the two.
    let _admitting = shared.admission();
    store.joined(|| {
        for open in store.open_waits()? {
            if open.holds_lane || !waits::off_lane_at_merge(&open.reason, open.cause.as_deref()) {
                continue;
            }
            if !merge_wait_stands(store, config, &open)? {
                wait_for_a_lane(store, open)?;
            }
        }
        Ok(())
    })
}

/// Record why the ticket waits after its pass (worker.md section 6b): a
/// pass that ended in a wait opens the row with its reason, or keeps it
/// when the reason is the same; one that went on ends it; one that failed
/// waits as `backoff`. A park ended the row with its record; another pass
/// at work, or a lost claim, is not this pass's to record. A wait on GitHub's
/// checks gives the lane up when the host's bound allows ([`releases`]).
fn record_wait(
    config: &Config,
    shared: &Shared,
    clock: &Arc<dyn Clock>,
    id: TicketId,
    result: &Result<Report, ConductorError>,
    host: Option<&str>,
) -> Result<(), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let mut waiting = match result {
        Ok(Report {
            outcome:
                Outcome::Wait {
                    on: Wait::PassRunning | Wait::Lane | Wait::Moving,
                    ..
                }
                | Outcome::Park(_),
            ..
        }) => return Ok(()),
        Ok(Report {
            outcome: Outcome::Wait { on, .. },
            ..
        }) => {
            let queued =
                matches!(on, Wait::ChecksPending) && crate::conductor::checks_queued(&store, id)?;
            wait_waiting(on, queued, host)
        }
        Ok(Report {
            outcome: Outcome::Done,
            ..
        }) => {
            store.wait_end(id)?;
            return Ok(());
        }
        Err(error) if uncounted(error) => return Ok(()),
        Err(_) => {
            let waiting = Waiting::new(Reason::Backoff);
            match host {
                Some(host) => waiting.on(host),
                None => waiting,
            }
        }
    };
    // A job slot can refuse a new ticket before it is placed, too. Its
    // structured refusal knows whether it was placed; do not infer that
    // from the selected host or rewrite placed waits.
    if matches!(
        result,
        Ok(Report {
            outcome: Outcome::Wait {
                on: Wait::Held(_, crate::ports::HeldBy::JobCap { placed: false, .. }),
                ..
            },
            ..
        })
    ) {
        waiting.host = hosts::sole_host(config, shared, &store.ticket(id)?);
    }
    // The pass took time: its ticket may have been held, blocked or parked
    // since, and its record ended the row. Checked and written together, and
    // no admission or other pass counts lanes in between.
    let _admitting = shared.admission();
    store.joined(|| {
        // A recovering slot wait carries the timeout's structured cause,
        // not necessarily `full`. Read it beside the row write so another
        // timeout cannot make the display describe an older cause.
        if matches!(
            result,
            Ok(Report {
                outcome: Outcome::Wait {
                    on: Wait::BuildSlot(_),
                    ..
                },
                ..
            })
        ) && let Some(wait) = store.slot_wait(id)?
            && wait.since_ms.is_some()
        {
            waiting.cause = Some(wait.cause);
        }
        if stands_down(&store, id, false)? {
            store.wait_end(id)?;
            return Ok(());
        }
        // A `no_model` wait gives its lane up (models.md section 4), and so
        // does a `dispatch_stopped` one (amendment 2026-12-11) and a blocker.
        // A merge hold or an overlap wait gives it up too, unless a job runs
        // or the work is not saved (worker.md section 6a).
        let at_merge = waits::off_lane_at_merge(waiting.reason.name(), waiting.cause.as_deref());
        let kept = at_merge && keeps_lane(&store, id, &mut waiting)?;
        let holds = kept
            || !matches!(waiting.reason, Reason::NoModel | Reason::DispatchStopped)
                && !at_merge
                && waiting.cause.as_deref() != Some("blocker")
                && store.is_claimed(id)?
                && matches!(standing(&store, id)?, Standing::Taking | Standing::Released)
                && !match host {
                    Some(host) if waits::on_checks(waiting.reason.name()) => {
                        releases(&store, config, shared, host, id)?
                    }
                    _ => false,
                };
        store.wait_set(id, &waiting.holding(holds))?;
        Ok(())
    })
}

/// What to tell the operator when a pass ended in [`Wait::NoModel`]: the
/// step and that no entry is usable, once per distinct reason. `told` holds
/// the last reason told per ticket and clears when the ticket's pass ends any
/// other way.
pub(super) fn no_model_notice(
    told: &mut HashMap<TicketId, String>,
    id: TicketId,
    result: &Result<Report, ConductorError>,
) -> Option<String> {
    let Ok(Report {
        outcome: Outcome::Wait {
            step,
            on: Wait::NoModel(why),
        },
        ..
    }) = result
    else {
        told.remove(&id);
        return None;
    };
    (told.insert(id, why.clone()).as_ref() != Some(why))
        .then(|| format!("ticket {id} waits at {step}: no model entry is usable: {why}"))
}

/// Stop the jobs of a ticket yardd has just stopped, or only those under
/// `keys`, which counts as running until this returns, so no pass a release
/// lets in starts beside the stop. A job whose stop fails stays in
/// `unstopped`, for the next tick to try again; a stop of all the ticket's
/// jobs that fails before they are listed leaves the ticket in `unlisted`.
pub(super) fn stop_jobs(lanes: &dyn Lanes, shared: &Shared, id: TicketId, keys: Option<&[String]>) {
    let stopped = lanes.stop_jobs(id, keys, shared);
    let mut state = shared.lock();
    if keys.is_none() {
        note_stop(&mut state, id, &stopped);
    } else if let Err(error) = &stopped {
        eprintln!("yardd: stopping {id}'s jobs: {error}");
    }
    state.running.remove(&id);
}

/// Record the result of a stop of all of `id`'s jobs: a stop that failed
/// before the jobs were listed leaves the ticket in `unlisted`, for the next
/// tick to try again, and one that got through takes it out.
pub fn note_stop(state: &mut State, id: TicketId, stopped: &Result<(), ServiceError>) {
    match stopped {
        Ok(()) => state.unlisted.remove(&id),
        Err(error) => {
            eprintln!("yardd: stopping {id}'s jobs: {error}");
            state.unlisted.insert(id)
        }
    };
}

/// Errors that neither count toward `limits.pass_errors` nor reset the count:
/// another pass over the ticket is running, or the pass lost its claim, as a
/// close request makes it.
fn uncounted(error: &ConductorError) -> bool {
    matches!(error, ConductorError::PassRunning(_)) || error.claim_lost()
}

/// Undoes a pass's admission when the pass unwinds from a panic: on a
/// normal return [`pass`] does it.
struct Unwind<'a> {
    shared: &'a Shared,
    clock: &'a Arc<dyn Clock>,
    id: TicketId,
    wait: Duration,
}

impl Drop for Unwind<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let again = self.clock.monotonic() + self.wait;
        let mut state = self.shared.lock();
        state.running.remove(&self.id);
        state.build_slot_waits.remove(&self.id);
        state.not_before.insert(self.id, again);
    }
}

/// The seq of the ticket's latest `unparked` (0 if none), and how many of its
/// stored runs in a row ended in an error since.
fn stored_errors(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
) -> Result<(i64, u32), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let since = store
        .newest_named(id, &[UNPARKED], i64::MAX)?
        .first()
        .map_or(0, |event| event.seq);
    Ok((since, store.errors_in_a_row(id, since)?))
}

/// Park the ticket with `pass_failed`, at the step its record puts it at.
/// Appended by `yardd`, which holds no claim: the pass that failed may have
/// lost it, and the park is a record either way.
fn park_failed(
    config: &Config,
    clock: &Arc<dyn Clock>,
    id: TicketId,
    error: &str,
) -> Result<(), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let seen = format!(
        "{} passes in a row ended in an error; the last: {error}",
        config.limits.pass_errors
    );
    park_here(&store, id, ParkReason::PassFailed, seen)
}

/// Park the ticket with `reason`, at the step its record puts it at, from
/// outside a pass: appended by `yardd`, which holds no claim.
pub fn park_here(
    store: &Store,
    id: TicketId,
    reason: ParkReason,
    seen: String,
) -> Result<(), StoreError> {
    park(store, id, reason, seen, None)
}

/// [`park_here`], with `stopped_by` in the payload when a hand stopped it.
fn park(
    store: &Store,
    id: TicketId,
    reason: ParkReason,
    seen: String,
    stopped_by: Option<&str>,
) -> Result<(), StoreError> {
    let ticket = store.ticket(id)?;
    // An unreadable event is no reason not to park: it may be the error. It
    // is logged and counted, and left out.
    let facts = crate::conductor::event_read::lenient_facts(store, id)?;
    let step = match place(Shape::from(&ticket), &facts, None).position {
        Position::Run(step) | Position::Wait { step, .. } => step,
        Position::Park(report) => report.step,
        Position::Finished => Step::AfterMerge,
    };
    let report = ParkReport {
        step,
        reason,
        seen,
        logs: Vec::new(),
    };
    let (name, mut payload) = Event::Parked(store.hinted(&ticket.repo, report)).to_row()?;
    if let (Some(by), serde_json::Value::Object(map)) = (stopped_by, &mut payload) {
        map.insert("stopped_by".to_string(), by.into());
    }
    store.append_event(id, &name, &payload)?;
    Ok(())
}

/// Stop a lane: park `id` with reason `stopped` and revoke its lane tokens
/// as `by`, in one transaction (or the caller's). The claim stays, so the
/// park holds the ticket; a token the stopped lane holds is refused at once,
/// whatever the lease says, and the lane started after the unpark gets a new
/// one (D-159-1).
pub fn park_stopped(store: &Store, id: TicketId, by: &str, seen: String) -> Result<(), StoreError> {
    store.joined(|| {
        park(store, id, ParkReason::Stopped, seen, Some(by))?;
        store.revoke_lane_tokens(id, by)?;
        Ok(())
    })
}

/// What each repo's tickets spent, as one pass reads it.
pub type Medians = HashMap<String, RepoSpends>;

/// The spend brake: stop the ticket when its cost passes `factor`
/// (`limits.spend_factor`) times the upper median cost of its repo's merged tickets of the same
/// effective tier, by appending [`SPEND_STOPPED`], so it catches a ticket
/// costing far more than its peers, not a large one. With fewer than
/// [`MIN_MERGED`] such tickets, the median of all the repo's merged tickets
/// is used (D-547-1, superseding the same-model grouping of
/// DECISION-t243-1). A ticket that escalated to a dearer model may now trip
/// the brake; that is an outlier worth a look. Cost is each model job's
/// recorded cost, and a started job with none at the median of its step and
/// tier, else of its step, else $0 ([`BrakeSpend`]), on both sides. Checked
/// at launch and before each job starts. Wall time is not spend and is not
/// braked on. An unpark arms the brake again: it stops the ticket once more
/// past its cost at the last stop plus the limit (DECISION-spend-1).
pub fn brake(
    store: &Store,
    ticket: TicketId,
    medians: &mut Medians,
    factor: u32,
) -> Result<bool, StoreError> {
    brake_noting(store, ticket, medians, factor, None)
}

/// [`brake`], with `note` in the stop's payload when it stops: what yardd
/// was about to do, as `(was about to send a CI fix round for <checks>)`
/// (repos.md, `rerun_failed_checks`).
pub fn brake_noting(
    store: &Store,
    ticket: TicketId,
    medians: &mut Medians,
    factor: u32,
    note: Option<&str>,
) -> Result<bool, StoreError> {
    let events = store.events_named(ticket, &[SPEND_STOPPED, UNPARKED])?;
    let last_stop = events.iter().rposition(|event| event.name == SPEND_STOPPED);
    if last_stop.is_some_and(|at| !events[at..].iter().any(|event| event.name == UNPARKED)) {
        return Ok(false); // the stop still holds
    }
    let repo = store.ticket(ticket)?.repo;
    if !medians.contains_key(&repo) {
        medians.insert(repo.clone(), store.repo_spends(&repo)?);
    }
    let spends = &medians[&repo];
    let tier = store.effective_tier(ticket)?;
    let same_tier: Vec<BrakeSpend> = spends
        .merged
        .iter()
        .filter(|merged| merged.tier == tier)
        .map(|merged| merged.spend)
        .collect();
    let all: Vec<BrakeSpend> = spends.merged.iter().map(|merged| merged.spend).collect();
    let (median_of, sample, median) = match median(&same_tier) {
        Some(median) => ("tier", same_tier.len(), median),
        None => match median(&all) {
            Some(median) => ("all", all.len(), median),
            None => return Ok(false),
        },
    };
    // A stop from the old token brake recorded no cost: its cost is
    // rebuilt from the jobs started by then.
    let stopped_at = match last_stop.map(|at| &events[at]) {
        None => 0.0,
        Some(stop) => match stop.payload["cost_usd"].as_f64() {
            Some(cost) => cost,
            None => {
                store
                    .brake_spend(ticket, &spends.medians, Some(stop.at))?
                    .cost_usd
            }
        },
    };
    let spend = store.brake_spend(ticket, &spends.medians, None)?;
    // A cost of zero is a cost, so a median of $0 stops a ticket that spent
    // anything.
    if spend.cost_usd <= stopped_at + f64::from(factor) * median.cost_usd {
        return Ok(false);
    }
    let payload = json!({
        "measure": "cost",
        "tokens": spend.tokens,
        "median_tokens": median.tokens,
        "cost_usd": spend.cost_usd,
        "median_cost_usd": median.cost_usd,
        "median_of": median_of,
        "median_tier": if median_of == "tier" { Some(tier) } else { None },
        "median_sample": sample,
        "estimated_share": spend.runner_estimated_usd / spend.cost_usd,
        "estimated_jobs": spend.estimated_jobs,
        "jobs_at_zero": spend.zero_jobs,
        "factor": factor,
    });
    let mut payload = payload;
    if let Some(note) = note {
        payload["note"] = json!(note);
    }
    store.append_event(ticket, SPEND_STOPPED, &payload)?;
    Ok(true)
}

/// A sweep keeps its repo to itself: it does not start beside another lane
/// in its repo, and nothing starts in a repo where a sweep is in flight.
/// Tickets carry no paths yet, so the repo stands for the sweep's paths.
pub(super) fn sweep_conflict<'a>(
    ticket: &Ticket,
    in_flight: impl Iterator<Item = &'a Ticket>,
) -> bool {
    in_flight
        .filter(|other| other.repo == ticket.repo)
        .any(|other| ticket.kind == TicketKind::Sweep || other.kind == TicketKind::Sweep)
}

/// The upper median tokens and cost of merged tickets, measure by measure;
/// `None` with fewer than [`MIN_MERGED`].
pub(super) fn median(spends: &[BrakeSpend]) -> Option<BrakeSpend> {
    if spends.len() < MIN_MERGED {
        return None;
    }
    let mut tokens: Vec<i64> = spends.iter().map(|spend| spend.tokens).collect();
    tokens.sort_unstable();
    let mut costs: Vec<f64> = spends.iter().map(|spend| spend.cost_usd).collect();
    costs.sort_unstable_by(f64::total_cmp);
    Some(BrakeSpend {
        tokens: tokens[tokens.len() / 2],
        cost_usd: costs[costs.len() / 2],
        ..BrakeSpend::default()
    })
}

/// `name` cut at a character boundary to at most `max` bytes, with "…"
/// appended when it was cut.
pub(super) fn cut_name(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let mut end = max - "…".len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &name[..end])
}
