//! The fix-round figures of `GET /api/rounds` (`docs/design/review-rounds.md`,
//! section 1e): over the tickets that merged in a window, how many fix
//! rounds each took and what caused them.

use rusqlite::params;

use super::{Cause, Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// Fix rounds over a window. A fix round is a `fix.done`, as the position
/// fold counts them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoundsReport {
    /// Tickets whose `merge.done` is in the window.
    pub tickets: u32,
    /// Tickets by fix-round count: 0, 1, 2, 3, 4 or more.
    pub per_ticket: [u32; 5],
    /// Every fix round of those tickets, one that was sent no findings (a CI
    /// fix) included: the denominator of a cause's share.
    pub fix_rounds: u32,
    /// Rounds by cause: a round sent `n` findings gives 1/`n` to each one's
    /// cause. A round sent none (a CI fix) gives nothing.
    pub by_cause: Vec<(Cause, f64)>,
    /// The rounds of those tickets at the `fix_ci` node: a `fix.done` of
    /// node `fix_ci` and a `fix_ci.flake` each count one
    /// (`docs/design/ci-throughput.md`, section 7, measure 3).
    pub fix_ci_rounds: u32,
}

/// One park reason's line of `parks[]` (`docs/design/parks.md`, section 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkStat {
    pub reason: String,
    /// Parks with this reason that began in the window.
    pub count: u32,
    /// Median and 90th percentile length, nearest rank, whole seconds; an
    /// open park runs to now.
    pub median_secs: i64,
    pub p90_secs: i64,
    /// Repeats over `count`, in whole percent: a repeat is a park whose
    /// ticket had an earlier, ended park with the same reason.
    pub repeat_share: i64,
    /// The lengths summed, whole seconds: the ticket-hours of the reason.
    pub total_secs: i64,
}

/// The records that make a merge assisted when they fall between its claim
/// and its merge (parks.md section 5, D-158-1): a stop, or a write by a
/// person or role that changes what the pipeline does with the ticket.
/// Every other record leaves it unassisted, among them those that only
/// order or label it: `ticket.marked`, `ticket.not_harness`,
/// `placement.moved`, `ticket.fixes_main`, `role.mark_changed` and
/// `rounds.acknowledged`. A priority, a block or unblock, and a reply in a
/// topic write no event on the ticket, nor does a hold, which a running
/// ticket refuses. A decision post on the ticket that a role wrote
/// (`yard note`) writes no event either; [`Store::unassisted`] counts it.
/// A `parked` at `plan_review`, and the plain `unparked` that accepts it,
/// are not counted (D-1260-1).
pub const ASSISTED: &[&str] = &[
    "parked",
    crate::values::constants::SPEND_STOPPED,
    crate::values::constants::UNPARKED,
    "questions.answered",
    "findings.settled",
    "findings.cause_set",
    super::parks::PARK_MOVED,
    super::TICKET_EDITED,
    super::TICKET_BODY_CHANGED,
    "tier.set",
    "job.stopped",
    "diagnose.again",
    "head.adopted",
    super::OVERRIDE_RAN,
    super::DECISION_RETRACTED,
];

/// One line of `round_models[]` of `GET /api/rounds` (`docs/design/models.md`,
/// section 5): the model an author job of a merged ticket was picked on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundModel {
    pub ticket: TicketId,
    /// 0 for a build, `n` for fix round `n`.
    pub round: u32,
    pub model: Option<String>,
    pub provider: Option<String>,
    /// Whether the pick passed an entry over: not the list's first.
    pub fallback: bool,
}

/// One park of a ticket; `start` and `end` are in milliseconds.
pub(super) struct Park {
    pub reason: String,
    pub start: i64,
    /// `None` while it is open.
    pub end: Option<i64>,
}

/// The value at percentile `p` (of 100) of `sorted`, by nearest rank.
pub(super) fn nearest_rank(sorted: &[i64], p: usize) -> i64 {
    let rank = (sorted.len() * p).div_ceil(100).max(1);
    sorted[rank - 1]
}

impl Store {
    /// `parks[]` of `GET /api/rounds` (parks.md section 5, D-158-1): every
    /// park that began since `since`, on a merged ticket or not, per
    /// reason, most first. A park runs from the `parked` record that stops
    /// the ticket to its `unparked`, `close.requested` or `after_merge.done`
    /// (a ticket may close while parked), or to now while it is open; a
    /// `parked` record while the ticket is already parked is the same park.
    /// A `spend.stopped` is no park here: `unassisted` counts it.
    pub fn park_report(&self, since: Timestamp) -> Result<Vec<ParkStat>, StoreError> {
        let now = self.now().0;
        // Per reason: each park's length in ms, and how many were repeats.
        let mut by_reason: Vec<(String, Vec<i64>, u32)> = Vec::new();
        let mut count = |reason: &str, start: i64, end: i64, repeat: bool| {
            if start < since.0 {
                return;
            }
            let index = match by_reason.iter().position(|(seen, _, _)| seen == reason) {
                Some(index) => index,
                None => {
                    by_reason.push((reason.to_string(), Vec::new(), 0));
                    by_reason.len() - 1
                }
            };
            by_reason[index].1.push(end - start);
            by_reason[index].2 += u32::from(repeat);
        };
        for parks in self.parks_since(since, None)? {
            let mut ended: Vec<String> = Vec::new();
            for park in parks {
                let end = park.end.unwrap_or(now);
                let repeat = ended.contains(&park.reason);
                count(&park.reason, park.start, end, repeat);
                if park.end.is_some() {
                    ended.push(park.reason);
                }
            }
        }
        let mut parks: Vec<ParkStat> = by_reason
            .into_iter()
            .map(|(reason, mut lengths, repeats)| {
                lengths.sort_unstable();
                let n = lengths.len() as u32;
                ParkStat {
                    reason,
                    count: n,
                    median_secs: nearest_rank(&lengths, 50).max(0) / 1000,
                    p90_secs: nearest_rank(&lengths, 90).max(0) / 1000,
                    repeat_share: (f64::from(repeats) / f64::from(n) * 100.0).round() as i64,
                    total_secs: lengths.iter().map(|ms| ms.max(&0)).sum::<i64>() / 1000,
                }
            })
            .collect();
        parks.sort_by(|a, b| b.count.cmp(&a.count).then(a.reason.cmp(&b.reason)));
        Ok(parks)
    }

    /// The parks, oldest first, of each ticket that has a `parked` record at
    /// or after `since`; its parks from before `since` are among them. A park
    /// runs from the `parked` record that stops the ticket to its
    /// `unparked`, `close.requested` or `after_merge.done`; a `parked` record
    /// while the ticket is already parked is the same park.
    /// Only `repo`'s tickets when it names one.
    pub(super) fn parks_since(
        &self,
        since: Timestamp,
        repo: Option<&str>,
    ) -> Result<Vec<Vec<Park>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events INDEXED BY events_parked
             WHERE name = 'parked' AND at >= ?1
                 AND (?2 IS NULL OR ticket_id IN (SELECT id FROM tickets WHERE repo = ?2))
             ORDER BY ticket_id",
        )?;
        let tickets: Vec<i64> = statement
            .query_map(params![since.0, repo], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut all = Vec::with_capacity(tickets.len());
        for ticket in tickets {
            all.push(self.park_stretches(TicketId(ticket))?);
        }
        Ok(all)
    }

    /// Every park of `ticket`, oldest first.
    pub(super) fn park_stretches(&self, ticket: TicketId) -> Result<Vec<Park>, StoreError> {
        let mut parks: Vec<Park> = Vec::new();
        let mut after = i64::MIN;
        loop {
            let page = self.named_page(
                ticket,
                &["parked", "unparked", "close.requested", "after_merge.done"],
                after,
                128,
            )?;
            let Some(last) = page.last() else {
                break;
            };
            after = last.seq;
            for event in page {
                let open = parks.last_mut().filter(|park| park.end.is_none());
                if event.name == "parked" {
                    if open.is_none() {
                        let reason = event.payload["reason"].as_str().unwrap_or_default();
                        parks.push(Park {
                            reason: reason.to_string(),
                            start: event.at.0,
                            end: None,
                        });
                    }
                } else if let Some(park) = open {
                    park.end = Some(event.at.0);
                }
            }
        }
        Ok(parks)
    }

    /// `unassisted` of `GET /api/rounds` (parks.md section 5, D-158-1): of
    /// the tickets whose `merge.done` is since `since`, how many have no
    /// [`ASSISTED`] record between their first `claim.done` (their first
    /// record, with none) and that merge; and how many tickets that is of.
    pub fn unassisted(&self, since: Timestamp) -> Result<(u32, u32), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events INDEXED BY events_merged
             WHERE name = 'merge.done' AND at >= ?1 ORDER BY ticket_id",
        )?;
        let merged: Vec<i64> = statement
            .query_map(params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut unassisted = 0;
        for ticket in &merged {
            let id = TicketId(*ticket);
            let mut names = ASSISTED.to_vec();
            names.extend(["claim.done", "merge.done", "ticket.placed"]);
            let mut events = Vec::new();
            let mut after = i64::MIN;
            loop {
                let page = self.named_page(id, &names, after, 128)?;
                let Some(last) = page.last() else { break };
                after = last.seq;
                events.extend(page);
            }
            let first_claim = events.iter().position(|event| event.name == "claim.done");
            let claim = first_claim.unwrap_or(0);
            let merge = events
                .iter()
                .rposition(|event| event.name == "merge.done")
                .unwrap_or(events.len());
            let (mut from, to) = match (events.get(claim), events.get(merge)) {
                (Some(claim), Some(merge)) => (claim.at.0, merge.at.0),
                _ => (0, i64::MAX),
            };
            if first_claim.is_none() {
                from = self.conn.query_row(
                    "SELECT at FROM events WHERE ticket_id = ?1 ORDER BY seq LIMIT 1",
                    [*ticket],
                    |row| row.get(0),
                )?;
            }
            // `yard note` writes a decision post and `yard decide` a decision
            // row, neither an event, and the next brief carries both
            // (`conductor::drive::amendments`): a hand, as a ruling is.
            let noted: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE kind = 'decision' AND ticket = ?1
                     AND sender <> ?2 AND (reach IS NULL OR reach = 'ticket')
                     AND at BETWEEN ?3 AND ?4)
                 OR EXISTS (SELECT 1 FROM decisions WHERE ticket_id = ?1
                     AND at BETWEEN ?3 AND ?4)",
                params![ticket, super::commitments::YARDD, from, to],
                |row| row.get(0),
            )?;
            // A `plan_review` park is a planned stop, and a plain unpark of it
            // accepts the plan: neither is a hand (D-1260-1). A ruling on it
            // is, by its `ruling` and its decision row, and a replan
            // placement is, by its `ticket.placed` (its own unpark, which
            // carries no ruling, is not counted as the accept).
            let mut reviewing = false;
            let assisted = noted
                || events[claim..merge].iter().any(|event| {
                    let review = event.name == "parked"
                        && event.payload["reason"].as_str() == Some("plan_review");
                    let accept = reviewing
                        && event.name == crate::values::constants::UNPARKED
                        && event.payload["ruling"].is_null();
                    if event.name == "parked" || event.name == crate::values::constants::UNPARKED {
                        reviewing = review;
                    }
                    let replan = reviewing && event.name == "ticket.placed";
                    replan || (!review && !accept && ASSISTED.contains(&event.name.as_str()))
                });
            unassisted += u32::from(!assisted);
        }
        Ok((unassisted, merged.len() as u32))
    }

    /// `round_models[]` of `GET /api/rounds`: for each ticket whose
    /// `merge.done` is since `since`, each `build.done` (round 0) and
    /// `fix.done` (its `round`, else its place among the fixes) in record
    /// order, with the model, provider and fallback of the job it names, as
    /// the job's row and its latest `job.model_picked` record them.
    pub fn round_models(&self, since: Timestamp) -> Result<Vec<RoundModel>, StoreError> {
        let mut tickets = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events INDEXED BY events_merged
             WHERE name = 'merge.done' AND at >= ?1 ORDER BY ticket_id",
        )?;
        let merged: Vec<i64> = tickets
            .query_map(params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut lines = Vec::new();
        for ticket in merged {
            let ticket = TicketId(ticket);
            let jobs = self.jobs(ticket)?;
            let mut events = Vec::new();
            let mut after = i64::MIN;
            loop {
                let page = self.named_page(
                    ticket,
                    &["job.model_picked", "build.done", "fix.done"],
                    after,
                    128,
                )?;
                let Some(last) = page.last() else { break };
                after = last.seq;
                events.extend(page);
            }
            let fallback = |job: i64| {
                events
                    .iter()
                    .rev()
                    .find(|e| {
                        e.name == "job.model_picked" && e.payload["job"].as_i64() == Some(job)
                    })
                    .is_some_and(|e| super::quota::is_fallback(&e.payload))
            };
            let mut fixes = 0;
            for event in &events {
                let round = match event.name.as_str() {
                    "build.done" => 0,
                    "fix.done" => {
                        fixes += 1;
                        event.payload["round"]
                            .as_u64()
                            .map_or(fixes, |round| round as u32)
                    }
                    _ => continue,
                };
                let id = event.payload["job"].as_i64();
                let row = jobs.iter().find(|job| Some(job.id.0) == id);
                lines.push(RoundModel {
                    ticket,
                    round,
                    model: row.and_then(|job| job.model.clone()),
                    provider: row.and_then(|job| job.provider.clone()),
                    fallback: id.is_some_and(fallback),
                });
            }
        }
        Ok(lines)
    }

    pub fn rounds_report(&self, since: Timestamp) -> Result<RoundsReport, StoreError> {
        let mut report = RoundsReport::default();
        let mut tickets = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events INDEXED BY events_merged
             WHERE name = 'merge.done' AND at >= ?1 ORDER BY ticket_id",
        )?;
        let mut fixes = self
            .conn
            .prepare("SELECT payload FROM events WHERE ticket_id = ?1 AND name = 'fix.done'")?;
        let mut fix_ci = self.conn.prepare(
            "SELECT COUNT(*) FROM events WHERE ticket_id = ?1 AND (name IN ('fix_ci.flake', 'fix_ci.blocked') \
             OR (name = 'fix.done' AND json_extract(payload, '$.node') = 'fix_ci'))",
        )?;
        let mut cause = self
            .conn
            .prepare("SELECT cause FROM findings WHERE id = ?1")?;
        let merged: Vec<i64> = tickets
            .query_map(params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for ticket in merged {
            let payloads: Vec<String> = fixes
                .query_map(params![ticket], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            report.tickets += 1;
            report.fix_ci_rounds +=
                fix_ci.query_row(params![ticket], |row| row.get::<_, u32>(0))?;
            report.per_ticket[payloads.len().min(4)] += 1;
            report.fix_rounds += payloads.len() as u32;
            for payload in payloads {
                let payload: serde_json::Value = serde_json::from_str(&payload)?;
                let ids: Vec<i64> = payload["findings"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(|id| id.as_i64()).collect())
                    .unwrap_or_default();
                for id in &ids {
                    let word: Option<String> = cause
                        .query_row(params![id], |row| row.get(0))
                        .unwrap_or(None);
                    // NULL, or a finding gone, reads as `implementation`.
                    let cause = word
                        .and_then(|word| serde_json::from_value(word.into()).ok())
                        .unwrap_or_default();
                    let share = 1.0 / ids.len() as f64;
                    match report.by_cause.iter_mut().find(|(seen, _)| *seen == cause) {
                        Some((_, rounds)) => *rounds += share,
                        None => report.by_cause.push((cause, share)),
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{DecisionKind, Held, ReviewKind, WaitStat};
    use crate::values::ids::CommitSha;
    use crate::values::ids::TicketId;
    use crate::values::runner::JobKind;
    use std::time::Duration;

    fn rounds_of(report: &RoundsReport, cause: Cause) -> f64 {
        report
            .by_cause
            .iter()
            .find(|(seen, _)| *seen == cause)
            .map_or(0.0, |(_, rounds)| *rounds)
    }

    #[test]
    fn a_report_buckets_merged_tickets_by_fix_rounds_and_splits_a_round_across_its_findings() {
        let (store, _) = store();
        let ids: Vec<_> = (0..3)
            .map(|n| ticket(&store, &format!("t{n}"), &[]).id)
            .collect();
        let held = Held {
            ticket: ids[1],
            holder: "lane-a",
            lease: Duration::from_secs(60),
        };
        store.claim(ids[1], "lane-a", held.lease).unwrap();
        let run = store.start_run(ids[1], "host").unwrap();
        let job = store.new_job(run, ids[1], JobKind::Review).unwrap().id;
        let bodies = [
            ("a".to_string(), Cause::Implementation),
            ("b".to_string(), Cause::Implementation),
            ("c".to_string(), Cause::TestGap),
        ];
        let (_, findings) = store
            .record_review(
                held,
                ReviewKind::Code,
                &CommitSha("c1".to_string()),
                job,
                &bodies,
                |review, found| {
                    Ok((
                        "review.done".to_string(),
                        json!({"review": review, "findings": found}),
                    ))
                },
            )
            .unwrap();
        store
            .append_event(ids[1], "fix.done", &json!({"findings": findings}))
            .unwrap();
        // A CI fix sent no findings and still is a round.
        for _ in 0..4 {
            store.append_event(ids[2], "fix.done", &json!({})).unwrap();
        }
        // Two of them at the fix_ci node, and a flake rerun that is a
        // fix_ci round with no `fix.done`.
        for _ in 0..2 {
            store
                .append_event(ids[2], "fix.done", &json!({"node": "fix_ci"}))
                .unwrap();
        }
        store
            .append_event(ids[2], "fix_ci.flake", &json!({"job": 1}))
            .unwrap();
        // A ticket that has not merged is not counted.
        let open = ticket(&store, "open", &[]).id;
        store.append_event(open, "fix.done", &json!({})).unwrap();
        store
            .append_event(open, "fix.done", &json!({"node": "fix_ci"}))
            .unwrap();
        for id in &ids {
            store.append_event(*id, "merge.done", &json!({})).unwrap();
        }
        let report = store.rounds_report(Timestamp(0)).unwrap();
        assert_eq!(report.tickets, 3);
        assert_eq!(report.per_ticket, [1, 1, 0, 0, 1]);
        assert_eq!(report.fix_rounds, 7);
        assert_eq!(report.fix_ci_rounds, 3);
        assert!((rounds_of(&report, Cause::Implementation) - 2.0 / 3.0).abs() < 1e-9);
        assert!((rounds_of(&report, Cause::TestGap) - 1.0 / 3.0).abs() < 1e-9);
    }

    /// `round_models`: a merged ticket's build is round 0 and each fix its
    /// round, with the model and provider of the job each names and whether
    /// its pick was a fallback; an unmerged ticket gives none.
    #[test]
    fn each_round_of_a_merged_ticket_carries_the_model_it_was_picked_on() {
        use crate::values::ids::Tier;
        use crate::values::runner::JobModel;

        let (mut store, _) = store();
        let id = ticket(&store, "merged", &[]).id;
        let open = ticket(&store, "open", &[]).id;
        let run = store.start_run(id, "host").unwrap();
        let job = |model: &str, provider: &str, skipped: serde_json::Value| {
            let job = store.new_job(run, id, JobKind::Build).unwrap().id;
            let entry = JobModel {
                model: model.to_string(),
                family: "f".to_string(),
                provider: provider.to_string(),
                harness: None,
            };
            store.set_job_model(job, &entry, Tier::Normal).unwrap();
            store
                .append_event(
                    id,
                    "job.model_picked",
                    &json!({"job": job, "model": model, "provider": provider, "skipped": skipped}),
                )
                .unwrap();
            job
        };
        let build = job("a", "p1", json!([]));
        let fix = job("b", "p2", json!([{"model": "a", "why": "p1 depleted"}]));
        events(
            &store,
            id,
            &[
                ("build.done", json!({"job": build, "commit": "c1"})),
                ("fix.done", json!({"job": fix, "commit": "c2", "round": 1})),
                ("merge.done", json!({})),
            ],
        );
        store
            .append_event(open, "build.done", &json!({"job": build}))
            .unwrap();
        let line = |round, model: &str, provider: &str, fallback| RoundModel {
            ticket: id,
            round,
            model: Some(model.to_string()),
            provider: Some(provider.to_string()),
            fallback,
        };
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        assert_eq!(
            store.round_models(Timestamp(0)).unwrap(),
            vec![line(0, "a", "p1", false), line(1, "b", "p2", true)]
        );
        assert!(operation.taken().event_rows < 10);
    }

    fn events(store: &Store, id: TicketId, names: &[(&str, serde_json::Value)]) {
        for (name, payload) in names {
            store.append_event(id, name, payload).unwrap();
        }
    }

    #[test]
    fn a_merge_with_a_park_a_stop_or_a_role_s_unpark_between_claim_and_merge_is_assisted() {
        let (store, _) = store();
        let claim = ("claim.done", json!({}));
        let merge = ("merge.done", json!({}));
        let plain = ticket(&store, "plain", &[]).id;
        // A tier set before the claim, and an acknowledgement or a mark
        // after it, leave a merge unassisted.
        events(
            &store,
            plain,
            &[
                ("tier.set", json!({"tier": "high"})),
                claim.clone(),
                ("rounds.acknowledged", json!({"by": "flywheel"})),
                ("ticket.marked", json!({"by": "flywheel", "host": null})),
                merge.clone(),
            ],
        );
        let parked = ticket(&store, "parked", &[]).id;
        events(
            &store,
            parked,
            &[
                claim.clone(),
                ("parked", json!({"reason": "ci_failed"})),
                ("unparked", json!({"by": "yardd"})),
                merge.clone(),
            ],
        );
        let noted = ticket(&store, "noted", &[]).id;
        events(
            &store,
            noted,
            &[
                claim.clone(),
                (
                    "unparked",
                    json!({"by": "flywheel", "note": "use the cache"}),
                ),
                merge.clone(),
            ],
        );
        assert_eq!(store.unassisted(Timestamp(0)).unwrap(), (1, 3));
        let spent = ticket(&store, "spent", &[]).id;
        events(
            &store,
            spent,
            &[
                claim,
                ("spend.stopped", json!({})),
                ("unparked", json!({"by": "flywheel"})),
                merge,
            ],
        );
        assert_eq!(store.unassisted(Timestamp(0)).unwrap(), (1, 4));
    }

    #[test]
    fn parks_are_counted_by_park_time_with_their_lengths_and_repeats() {
        let (mut store, clock) = store();
        let minute = Duration::from_secs(60);
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let park = |id, reason: &str| {
            store
                .append_event(id, "parked", &json!({"reason": reason}))
                .unwrap();
        };
        let unpark = |id| {
            store
                .append_event(id, "unparked", &json!({"by": "flywheel"}))
                .unwrap();
        };
        // An old ci_failed park on `a`, before the window, ended.
        park(a, "ci_failed");
        // Cross a page boundary with one open park and unrelated history.
        for _ in 0..130 {
            park(a, "ci_failed");
            store.append_event(a, "padding", &json!({})).unwrap();
        }
        clock.advance(minute);
        unpark(a);
        let since = Timestamp(store.now().0 + 1);
        clock.advance(minute);
        // In the window: `a` parks ci_failed again (a repeat) for 2 minutes,
        // a second record while parked being the same park.
        park(a, "ci_failed");
        clock.advance(minute);
        park(a, "ci_failed");
        clock.advance(minute);
        unpark(a);
        // `b` parks ci_failed for 10 minutes, not a repeat.
        park(b, "ci_failed");
        clock.advance(10 * minute);
        store
            .append_event(b, "close.requested", &json!({}))
            .unwrap();
        // `a` is stopped for spend and still is: no park, as no `parked`
        // record began it.
        store.append_event(a, "spend.stopped", &json!({})).unwrap();
        clock.advance(3 * minute);
        let operation = crate::store::testing::count_operation(&mut store);
        let parks = store.park_report(since).unwrap();
        assert!(operation.taken().event_rows < 140);
        drop(operation);
        assert_eq!(
            parks,
            vec![ParkStat {
                reason: "ci_failed".to_string(),
                count: 2,
                median_secs: 120,
                p90_secs: 600,
                repeat_share: 50,
                total_secs: 720,
            },]
        );
        // From the start the old park counts too, and `a`'s second is still
        // a repeat.
        let all = store.park_report(Timestamp(0)).unwrap();
        assert_eq!((all[0].count, all[0].repeat_share), (3, 33));
    }

    #[test]
    fn a_ticket_that_closes_while_parked_ends_its_park_at_the_close() {
        use crate::store::Held;

        let (store, clock) = store();
        let minute = Duration::from_secs(60);
        let lease = Duration::from_secs(600);
        let id = ticket(&store, "a", &[]).id;
        store.claim(id, "lane-a", lease).unwrap();
        store
            .append_event(id, "parked", &json!({"reason": "round_limit"}))
            .unwrap();
        clock.advance(2 * minute);
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        store
            .finish_ticket(held, None, |_| {
                Ok(("after_merge.done".to_string(), json!({})))
            })
            .unwrap();
        // Time after the close does not lengthen the park.
        clock.advance(60 * minute);
        let parks = store.park_report(Timestamp(0)).unwrap();
        assert_eq!(parks.len(), 1);
        assert_eq!((parks[0].count, parks[0].median_secs), (1, 120));
    }

    #[test]
    fn a_role_s_note_between_claim_and_merge_assists_one_before_the_claim_does_not() {
        let (store, clock) = store();
        let step = Duration::from_secs(1);
        let before = ticket(&store, "before", &[]).id;
        let during = ticket(&store, "during", &[]).id;
        store
            .note(before, "flywheel", "use the cache", None)
            .unwrap();
        clock.advance(step);
        for id in [before, during] {
            store.append_event(id, "claim.done", &json!({})).unwrap();
        }
        clock.advance(step);
        store
            .note(during, "flywheel", "use the cache", None)
            .unwrap();
        clock.advance(step);
        for id in [before, during] {
            store.append_event(id, "merge.done", &json!({})).unwrap();
        }
        assert_eq!(store.unassisted(Timestamp(0)).unwrap(), (1, 2));
    }

    #[test]
    fn a_decision_recorded_between_claim_and_merge_assists_one_before_the_claim_does_not() {
        let (store, clock) = store();
        let step = Duration::from_secs(1);
        let before = ticket(&store, "before", &[]).id;
        let during = ticket(&store, "during", &[]).id;
        let decide = |id| {
            store
                .record_decision(
                    id,
                    DecisionKind::Role,
                    "use the cache",
                    None,
                    Some("flywheel"),
                    None,
                )
                .unwrap();
        };
        decide(before);
        clock.advance(step);
        for id in [before, during] {
            store.append_event(id, "claim.done", &json!({})).unwrap();
        }
        clock.advance(step);
        decide(during);
        clock.advance(step);
        for id in [before, during] {
            store.append_event(id, "merge.done", &json!({})).unwrap();
        }
        assert_eq!(store.unassisted(Timestamp(0)).unwrap(), (1, 2));
    }

    #[test]
    fn a_wait_span_opened_before_the_window_is_not_counted_and_one_inside_keeps_its_peak() {
        let (store, clock) = store();
        let minute = Duration::from_secs(60);
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let c = ticket(&store, "c", &[]).id;
        // `github` held three tickets before the window and one in it.
        for id in [a, b, c] {
            store.condition_hold("github", id).unwrap();
        }
        // `host:box` was held by two before the window and closed in it.
        store.condition_set("host:box", &[a, b], None).unwrap();
        clock.advance(10 * minute);
        let since = store.now();
        clock.advance(minute);
        store.condition_release("github", b).unwrap();
        store.condition_release("github", c).unwrap();
        store.condition_close("host:box").unwrap();
        // `ci` opened inside the window, held by three at once, then closed.
        for id in [a, b, c] {
            store.condition_hold("ci", id).unwrap();
        }
        clock.advance(minute);
        store.condition_close("ci").unwrap();
        let (waits, _) = store.wait_report(since).unwrap();
        let names: Vec<_> = waits.iter().map(|w| w.condition.as_str()).collect();
        assert_eq!(names, ["ci"]);
        assert_eq!((waits[0].opened, waits[0].peak_tickets), (1, 3));
        assert_eq!(waits[0].open_secs, 60);
    }

    #[test]
    fn the_daily_delete_drops_closed_spans_and_the_cut_only_moves_forward() {
        let (store, clock) = store();
        let minute = Duration::from_secs(60);
        let a = ticket(&store, "a", &[]).id;
        store.condition_hold("old", a).unwrap();
        clock.advance(minute);
        store.condition_close("old").unwrap();
        clock.advance(10 * minute);
        store.condition_hold("open", a).unwrap();
        store.condition_hold("new", a).unwrap();
        clock.advance(minute);
        store.condition_close("new").unwrap();
        clock.advance(minute);
        // The cut falls after `old` closed and before `open` and `new` opened.
        let cut = Timestamp(store.now().0 - 8 * 60_000);
        // Only `old` closed before the cut; `open` is not closed.
        assert_eq!(store.prune_condition_spans(cut).unwrap(), 1);
        let (waits, from) = store.wait_report(Timestamp(0)).unwrap();
        assert_eq!(from, cut);
        let names: Vec<_> = waits.iter().map(|w| w.condition.as_str()).collect();
        assert_eq!(names, ["open", "new"]);
        // An earlier cut deletes nothing and does not move it back.
        assert_eq!(store.prune_condition_spans(Timestamp(5)).unwrap(), 0);
        assert_eq!(store.wait_report(Timestamp(0)).unwrap().1, cut);
    }

    #[test]
    fn waits_count_openings_time_open_and_the_most_tickets_held_by_spans_opened_in_the_window() {
        let (store, clock) = store();
        let minute = Duration::from_secs(60);
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        // Opened before the window: not counted.
        store.condition_hold("github", a).unwrap();
        clock.advance(10 * minute);
        let since = store.now();
        clock.advance(5 * minute);
        store.condition_close("github").unwrap();
        // Opened in the window, held by two at once, still open.
        store.condition_hold("github", a).unwrap();
        store.condition_hold("github", b).unwrap();
        store.condition_release("github", a).unwrap();
        clock.advance(minute);
        store.condition_set("host:box", &[a], None).unwrap();
        clock.advance(2 * minute);
        store.condition_close("host:box").unwrap();
        clock.advance(minute);
        let (waits, from) = store.wait_report(since).unwrap();
        assert_eq!(from, since);
        assert_eq!(
            waits,
            vec![
                WaitStat {
                    condition: "github".to_string(),
                    opened: 1,
                    open_secs: 4 * 60,
                    peak_tickets: 2,
                },
                WaitStat {
                    condition: "host:box".to_string(),
                    opened: 1,
                    open_secs: 2 * 60,
                    peak_tickets: 1,
                },
            ]
        );
    }

    #[test]
    fn no_wait_time_is_counted_before_the_spans_were_recorded() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        clock.advance(Duration::from_secs(600));
        store.condition_hold("github", a).unwrap();
        clock.advance(Duration::from_secs(60));
        // The migration ran at the store's start, 1000 ms.
        let (waits, from) = store.wait_report(Timestamp(0)).unwrap();
        assert_eq!(from, Timestamp(1_000));
        assert_eq!(waits[0].open_secs, 60);
    }
}
