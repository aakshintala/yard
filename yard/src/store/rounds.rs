//! The fix-round figures of `GET /api/rounds` (`docs/design/review-rounds.md`,
//! section 1e): over the tickets that merged in a window, how many fix
//! rounds each took and what caused them.

use rusqlite::params;

use super::{Cause, Store, StoreError};
use crate::types::{TicketId, Timestamp};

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
}

/// The records that make a merge assisted when they fall between its claim
/// and its merge (parks.md section 5, D-158-1): a stop, or a write by a
/// person or role that changes what the pipeline does with the ticket.
/// Every other record leaves it unassisted, among them those that only
/// order or label it: `ticket.marked`, `ticket.not_harness`,
/// `placement.moved`, `ticket.fixes_main`, `role.mark_changed` and
/// `rounds.acknowledged`. A priority, a block or unblock, and a reply in a
/// topic write no event on the ticket, nor does a hold, which a running
/// ticket refuses.
pub const ASSISTED: &[&str] = &[
    "parked",
    crate::dispatcher::SPEND_STOPPED,
    crate::dispatcher::UNPARKED,
    "questions.answered",
    "findings.settled",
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

/// The value at percentile `p` (of 100) of `sorted`, by nearest rank.
fn nearest_rank(sorted: &[i64], p: usize) -> i64 {
    let rank = (sorted.len() * p).div_ceil(100).max(1);
    sorted[rank - 1]
}

impl Store {
    /// `parks[]` of `GET /api/rounds` (parks.md section 5, D-158-1): every
    /// park that began since `since`, on a merged ticket or not, per
    /// reason, most first. A park runs from the `parked` or `spend.stopped`
    /// record that stops the ticket to its `unparked` or `close.requested`,
    /// or to now while it is open; a stop while the ticket is already
    /// stopped is the same park, under its first reason.
    pub fn park_report(&self, since: Timestamp) -> Result<Vec<ParkStat>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events WHERE name IN ('parked', ?1) AND at >= ?2",
        )?;
        let tickets: Vec<i64> = statement
            .query_map(params![crate::dispatcher::SPEND_STOPPED, since.0], |row| {
                row.get(0)
            })?
            .collect::<Result<_, _>>()?;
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
        for ticket in tickets {
            let mut ended: Vec<String> = Vec::new();
            let mut open: Option<(String, i64)> = None;
            for event in self.events(TicketId(ticket))? {
                if let Some(reason) = super::parks::stop_reason(&event.name, &event.payload) {
                    open.get_or_insert((reason, event.at.0));
                } else if matches!(
                    event.name.as_str(),
                    crate::dispatcher::UNPARKED | "close.requested"
                ) && let Some((reason, start)) = open.take()
                {
                    count(&reason, start, event.at.0, ended.contains(&reason));
                    ended.push(reason);
                }
            }
            if let Some((reason, start)) = open {
                count(&reason, start, now, ended.contains(&reason));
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
                }
            })
            .collect();
        parks.sort_by(|a, b| b.count.cmp(&a.count).then(a.reason.cmp(&b.reason)));
        Ok(parks)
    }

    /// `unassisted` of `GET /api/rounds` (parks.md section 5, D-158-1): of
    /// the tickets whose `merge.done` is since `since`, how many have no
    /// [`ASSISTED`] record between their first `claim.done` (their first
    /// record, with none) and that merge; and how many tickets that is of.
    pub fn unassisted(&self, since: Timestamp) -> Result<(u32, u32), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events WHERE name = 'merge.done' AND at >= ?1",
        )?;
        let merged: Vec<i64> = statement
            .query_map(params![since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut unassisted = 0;
        for ticket in &merged {
            let events = self.events(TicketId(*ticket))?;
            let claim = events
                .iter()
                .position(|event| event.name == "claim.done")
                .unwrap_or(0);
            let merge = events
                .iter()
                .rposition(|event| event.name == "merge.done")
                .unwrap_or(events.len());
            let assisted = events[claim..merge]
                .iter()
                .any(|event| ASSISTED.contains(&event.name.as_str()));
            unassisted += u32::from(!assisted);
        }
        Ok((unassisted, merged.len() as u32))
    }

    pub fn rounds_report(&self, since: Timestamp) -> Result<RoundsReport, StoreError> {
        let mut report = RoundsReport::default();
        let mut tickets = self.conn.prepare(
            "SELECT DISTINCT ticket_id FROM events WHERE name = 'merge.done' AND at >= ?1",
        )?;
        let mut fixes = self
            .conn
            .prepare("SELECT payload FROM events WHERE ticket_id = ?1 AND name = 'fix.done'")?;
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
    use crate::ports::job_runner::JobKind;
    use crate::store::testing::{store, ticket};
    use crate::store::{Held, ReviewKind, WaitStat};
    use crate::types::CommitSha;
    use crate::types::TicketId;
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
        for _ in 0..6 {
            store.append_event(ids[2], "fix.done", &json!({})).unwrap();
        }
        // A ticket that has not merged is not counted.
        let open = ticket(&store, "open", &[]).id;
        store.append_event(open, "fix.done", &json!({})).unwrap();
        for id in &ids {
            store.append_event(*id, "merge.done", &json!({})).unwrap();
        }
        let report = store.rounds_report(Timestamp(0)).unwrap();
        assert_eq!(report.tickets, 3);
        assert_eq!(report.per_ticket, [1, 1, 0, 0, 1]);
        assert_eq!(report.fix_rounds, 7);
        assert!((rounds_of(&report, Cause::Implementation) - 2.0 / 3.0).abs() < 1e-9);
        assert!((rounds_of(&report, Cause::TestGap) - 1.0 / 3.0).abs() < 1e-9);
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
        let (store, clock) = store();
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
        // `a` is stopped for spend and still is: it runs to now.
        store.append_event(a, "spend.stopped", &json!({})).unwrap();
        clock.advance(3 * minute);
        let parks = store.park_report(since).unwrap();
        assert_eq!(
            parks,
            vec![
                ParkStat {
                    reason: "ci_failed".to_string(),
                    count: 2,
                    median_secs: 120,
                    p90_secs: 600,
                    repeat_share: 50,
                },
                ParkStat {
                    reason: "spend.stopped".to_string(),
                    count: 1,
                    median_secs: 180,
                    p90_secs: 180,
                    repeat_share: 0,
                },
            ]
        );
        // From the start the old park counts too, and `a`'s second is still
        // a repeat.
        let all = store.park_report(Timestamp(0)).unwrap();
        assert_eq!((all[0].count, all[0].repeat_share), (3, 33));
    }

    #[test]
    fn waits_count_openings_time_open_and_the_most_tickets_held_cut_to_the_window() {
        let (store, clock) = store();
        let minute = Duration::from_secs(60);
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        // Opened before the window, closed 5 minutes into it.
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
                    open_secs: (5 + 4) * 60,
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
