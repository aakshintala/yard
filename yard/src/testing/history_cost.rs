//! The history-cost bound on one whole operation, and the single list of the
//! operations known to break it (docs/design/console-api.md, "A read costs
//! what it returns").
//!
//! Edit for: a new operation held to the bound, or an entry in [`EXCEPTIONS`].
//! An entry leaves the list with the fix that makes its case pass. The
//! counter is in `store/work.rs`; each operation's fixture is beside its own
//! tests, the dispatcher tick's in `dispatcher/tests/history_cost.rs`.

use std::fmt;

use crate::store::testing::Taken;

/// One whole dispatcher tick, with the passes it starts.
pub(crate) const TICK: &str = "dispatcher tick";

/// A kind of history that grows while the open work stays the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    ClosedTickets,
    TicketEvents,
    SessionEvents,
    EndedJobs,
}

/// What must not grow with history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Measure {
    /// Prepared SELECTs: none may be added.
    Statements,
    /// SQL VM steps: at most 20% more.
    Steps,
    /// Rows of event content read into Rust: at most 20% more, so a history
    /// loaded whole and filtered there shows.
    EventRows,
    /// A GET must not prepare any store write, even an empty DELETE.
    Writes,
}

/// One case known to break the bound, and the open ticket that fixes it.
#[derive(Debug)]
pub(crate) struct Exception {
    pub operation: &'static str,
    pub axis: Axis,
    pub measure: Measure,
    /// An open ticket: when it closes, the case passes and the entry goes.
    pub ticket: &'static str,
    /// The reads that grow.
    pub reads: &'static str,
    /// A write exception permits only this table, never arbitrary store writes.
    pub write_table: Option<&'static str>,
}

impl fmt::Display for Exception {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, {:?}, {:?} ({}: {})",
            self.operation, self.axis, self.measure, self.ticket, self.reads
        )
    }
}

macro_rules! exception {
    ($operation:expr, $axis:ident, $measure:ident, $ticket:literal, $reads:literal $(, $table:literal)?) => {
        Exception {
            operation: $operation,
            axis: Axis::$axis,
            measure: Measure::$measure,
            ticket: $ticket,
            reads: $reads,
            write_table: exception!(@table $($table)?),
        }
    };
    (@table) => { None };
    (@table $table:literal) => { Some($table) };
}

/// Every known failure, for the dispatcher and the console alike.
pub(crate) const EXCEPTIONS: &[Exception] = &[
    exception!(
        TICK,
        ClosedTickets,
        Steps,
        "t-2434",
        "`list_tickets` reads every ticket, closed too, many times a tick"
    ),
    exception!(
        TICK,
        TicketEvents,
        Steps,
        "t-2435",
        "`Store::events` loads one ticket's whole history each tick"
    ),
    exception!(
        TICK,
        TicketEvents,
        EventRows,
        "t-2435",
        "`Store::events` loads one ticket's whole history each tick"
    ),
    exception!(
        TICK,
        EndedJobs,
        Steps,
        "t-2436",
        "five statements each scan every job"
    ),
    exception!(
        "/api/system",
        TicketEvents,
        Steps,
        "t-2613",
        "lane/running/merging reads load full ticket events through standing and tickets::read"
    ),
    exception!(
        "/api/system",
        TicketEvents,
        EventRows,
        "t-2613",
        "lane/running/merging reads load full ticket events through standing and tickets::read"
    ),
    exception!(
        "/api/status",
        TicketEvents,
        Steps,
        "t-2613",
        "host_lanes calls standing twice, loading full ticket events"
    ),
    exception!(
        "/api/status",
        TicketEvents,
        EventRows,
        "t-2613",
        "host_lanes calls standing twice, loading full ticket events"
    ),
    exception!(
        "/api/tickets",
        TicketEvents,
        Steps,
        "t-2613",
        "tickets::read_open calls read, loading full ticket events"
    ),
    exception!(
        "/api/tickets",
        TicketEvents,
        EventRows,
        "t-2613",
        "tickets::read_open calls read, loading full ticket events"
    ),
    exception!(
        "/api/tickets/{id}",
        TicketEvents,
        Steps,
        "t-2613",
        "tickets::read and detail history rendering each load full ticket events"
    ),
    exception!(
        "/api/tickets/{id}",
        TicketEvents,
        EventRows,
        "t-2613",
        "tickets::read and detail history rendering each load full ticket events"
    ),
    exception!(
        "/api/topics/{id}",
        TicketEvents,
        Steps,
        "t-2613",
        "refs ticket state calls tickets::read, loading full ticket events"
    ),
    exception!(
        "/api/topics/{id}",
        TicketEvents,
        EventRows,
        "t-2613",
        "refs ticket state calls tickets::read, loading full ticket events"
    ),
    exception!(
        "/api/activity",
        ClosedTickets,
        Steps,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity",
        ClosedTickets,
        EventRows,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity",
        TicketEvents,
        Steps,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity",
        TicketEvents,
        EventRows,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity?all=1",
        ClosedTickets,
        Steps,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity?all=1",
        ClosedTickets,
        EventRows,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity?all=1",
        TicketEvents,
        Steps,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/activity?all=1",
        TicketEvents,
        EventRows,
        "t-2614",
        "events_since loads all names/payloads before activity filters names in Rust"
    ),
    exception!(
        "/api/rounds",
        ClosedTickets,
        Steps,
        "t-2615",
        "rounds statistics, including parks_since/unassisted/round_models, scan events by name/time"
    ),
    exception!(
        "/api/rounds",
        TicketEvents,
        Steps,
        "t-2615",
        "rounds statistics, including parks_since/unassisted/round_models, scan events by name/time"
    ),
    exception!(
        "/api/reports",
        ClosedTickets,
        Steps,
        "t-2615",
        "report_figures reads filed dates, merge figures and parks_since across history"
    ),
    exception!(
        "/api/reports",
        TicketEvents,
        Steps,
        "t-2615",
        "report_figures reads merge figures and parks_since across event history"
    ),
    exception!(
        "/api/reports",
        EndedJobs,
        Steps,
        "t-2615",
        "report_figures reads ended jobs joined to runs/tickets/activations"
    ),
    exception!(
        "/api/roles/{name}/activations",
        ClosedTickets,
        Steps,
        "t-2615",
        "cost_days park-answer statistics scan unrelated unparked-event candidates"
    ),
    exception!(
        "/api/roles/{name}/activations",
        TicketEvents,
        Steps,
        "t-2615",
        "cost_days park-answer statistics scan unrelated unparked-event candidates"
    ),
    exception!(
        "/api/roles/{name}/activations",
        EndedJobs,
        Steps,
        "t-2615",
        "cost_days standalone-helper aggregates scan non-helper jobs too"
    ),
    exception!(
        "/api/system",
        ClosedTickets,
        Steps,
        "t-2616",
        "models queries in store/quota.rs scan events by name"
    ),
    exception!(
        "/api/topics/{id}",
        ClosedTickets,
        Steps,
        "t-2616",
        "refs::of calls tickets_filed_from, joining tickets to activations"
    ),
    exception!(
        "/api/status",
        EndedJobs,
        Steps,
        "t-2616",
        "jobs_without_cost/jobs_at_zero scan historical jobs"
    ),
    exception!(
        "/api/sessions/{run}/events",
        SessionEvents,
        Steps,
        "t-2089",
        "show_session_run loads the whole run before applying after"
    ),
    exception!(
        "/api/sessions/{run}/events",
        SessionEvents,
        EventRows,
        "t-2089",
        "show_session_run loads the whole run before applying after"
    ),
    exception!(
        "/api/inbox",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/inbox",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/inbox",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/inbox",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/direct/{role}",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/direct/{role}",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/direct/{role}",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/direct/{role}",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=closed",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=closed",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=closed",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=closed",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=any",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=any",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=any",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?state=any",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?role=flywheel",
        ClosedTickets,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?role=flywheel",
        TicketEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?role=flywheel",
        SessionEvents,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
    exception!(
        "/api/topics?role=flywheel",
        EndedJobs,
        Writes,
        "t-2088",
        "live_topics deletes live_roots on a GET; a defect, not a lookup record",
        "live_roots"
    ),
];

/// Hold `operation` to the bound on `axis`: `small` is its work at 1x that
/// history and `large` at 10x. A failure must be listed, and a listed one
/// must still fail.
pub(crate) fn hold(operation: &str, axis: Axis, small: &Taken, large: &Taken) {
    if let Err(why) = compare(EXCEPTIONS, operation, axis, small, large) {
        panic!("{why}\n1x: {small:?}\n10x: {large:?}");
    }
}

pub(crate) fn compare(
    listed: &[Exception],
    operation: &str,
    axis: Axis,
    small: &Taken,
    large: &Taken,
) -> Result<(), String> {
    let within_a_fifth = |small: usize, large: usize| large * 5 <= small * 6;
    let mut wrong = Vec::new();
    let mut measures = vec![
        (Measure::Statements, large.selects <= small.selects),
        (Measure::Steps, within_a_fifth(small.steps, large.steps)),
        (
            Measure::EventRows,
            within_a_fifth(small.event_rows, large.event_rows),
        ),
    ];
    if operation != TICK {
        measures.push((Measure::Writes, small.writes == 0 && large.writes == 0));
    }
    for (measure, passes) in measures {
        let entry = listed
            .iter()
            .find(|e| e.operation == operation && e.axis == axis && e.measure == measure);
        if measure == Measure::Writes
            && let Some(entry) = entry
        {
            for taken in [small, large] {
                let allowed = entry
                    .write_table
                    .and_then(|table| taken.write_tables.get(table))
                    .copied()
                    .unwrap_or(0);
                if allowed != taken.writes {
                    wrong.push(format!(
                        "{operation}: Writes outside {:?}: {:?}",
                        entry.write_table, taken.write_tables
                    ));
                }
            }
        }
        match (passes, entry) {
            (true, Some(entry)) => wrong.push(format!(
                "this case passes now, so take it off the exception list: {entry}"
            )),
            (false, None) => wrong.push(format!(
                "{operation}: {measure:?} grow with {axis:?}; bound the read, or list it with its own open ticket"
            )),
            _ => {}
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

mod tests {
    use super::*;

    fn taken(selects: usize, steps: usize, event_rows: usize) -> Taken {
        Taken {
            selects,
            steps,
            event_rows,
            ..Taken::default()
        }
    }

    fn entry(measure: Measure) -> Exception {
        Exception {
            operation: TICK,
            axis: Axis::EndedJobs,
            measure,
            ticket: "t-1",
            reads: "a read",
            write_table: None,
        }
    }

    fn jobs(listed: &[Exception], large: &Taken) -> Result<(), String> {
        compare(listed, TICK, Axis::EndedJobs, &taken(10, 1_000, 50), large)
    }

    #[test]
    fn each_measure_over_its_bound_fails_unless_listed() {
        jobs(&[], &taken(10, 1_200, 60)).unwrap();
        for (measure, large) in [
            (Measure::Statements, taken(11, 1_000, 50)),
            (Measure::Steps, taken(10, 1_201, 50)),
            (Measure::EventRows, taken(10, 1_000, 61)),
        ] {
            let why = jobs(&[], &large).unwrap_err();
            assert!(why.contains(&format!("{measure:?} grow")), "{why}");
            jobs(&[entry(measure)], &large).unwrap();
        }
        // The first event row loaded is growth too.
        let none = taken(10, 1_000, 0);
        compare(&[], TICK, Axis::EndedJobs, &none, &taken(10, 1_000, 1)).unwrap_err();
        // GET writes are forbidden even with no growth, including writes in
        // just the baseline. A tracked write must still occur after its fix.
        let clean = Taken::default();
        let write = Taken {
            writes: 1,
            write_tables: [("live_roots".into(), 1)].into(),
            ..Taken::default()
        };
        let listed = Exception {
            operation: "/api/nav",
            measure: Measure::Writes,
            write_table: Some("live_roots"),
            ..entry(Measure::Writes)
        };
        for (small, large) in [(&clean, &write), (&write, &clean), (&write, &write)] {
            assert!(
                compare(&[], "/api/nav", Axis::EndedJobs, small, large)
                    .unwrap_err()
                    .contains("Writes")
            );
            compare(
                std::slice::from_ref(&listed),
                "/api/nav",
                Axis::EndedJobs,
                small,
                large,
            )
            .unwrap();
        }
        // A known live_roots defect must never hide another store write,
        // whether that write replaces it or accompanies it, at either size.
        for extra in [
            Taken {
                writes: 1,
                write_tables: [("tickets".into(), 1)].into(),
                ..Taken::default()
            },
            Taken {
                writes: 2,
                write_tables: [("live_roots".into(), 1), ("tickets".into(), 1)].into(),
                ..Taken::default()
            },
        ] {
            for (small, large) in [(&extra, &write), (&write, &extra)] {
                let why = compare(
                    std::slice::from_ref(&listed),
                    "/api/nav",
                    Axis::EndedJobs,
                    small,
                    large,
                )
                .unwrap_err();
                assert!(
                    why.contains("Writes outside") && why.contains("tickets"),
                    "{why}"
                );
            }
        }
        assert!(
            compare(&[listed], "/api/nav", Axis::EndedJobs, &clean, &clean)
                .unwrap_err()
                .contains("take it off")
        );
    }

    #[test]
    fn an_entry_whose_case_passes_fails_as_stale() {
        let why = jobs(&[entry(Measure::Steps)], &taken(10, 1_000, 50)).unwrap_err();
        assert!(why.contains("take it off the exception list"), "{why}");
        assert!(why.contains("t-1"), "{why}");
    }

    /// An entry covers its own operation, axis and measure and no other.
    #[test]
    fn an_entry_excuses_only_its_own_case() {
        let large = taken(10, 2_000, 50);
        jobs(&[entry(Measure::EventRows)], &large).unwrap_err();
        for other in [
            Exception {
                operation: "another",
                ..entry(Measure::Steps)
            },
            Exception {
                axis: Axis::ClosedTickets,
                ..entry(Measure::Steps)
            },
        ] {
            jobs(&[other], &large).unwrap_err();
        }
    }

    /// An entry for an operation no test runs would never be found stale.
    #[test]
    fn every_entry_names_a_held_operation_and_a_ticket_once() {
        for (n, entry) in EXCEPTIONS.iter().enumerate() {
            assert!(
                entry.operation == TICK
                    || crate::service::console::history_cost_operations()
                        .contains(&entry.operation.split('?').next().unwrap()),
                "{entry}"
            );
            let id = entry.ticket.strip_prefix("t-").unwrap_or_default();
            assert!(id.parse::<u32>().is_ok(), "{entry}");
            assert!(!entry.reads.is_empty(), "{entry}");
            assert_eq!(
                entry.write_table.is_some(),
                entry.measure == Measure::Writes,
                "{entry}"
            );
            assert!(
                !EXCEPTIONS[..n]
                    .iter()
                    .any(|e| e.operation == entry.operation
                        && e.axis == entry.axis
                        && e.measure == entry.measure),
                "listed twice: {entry}"
            );
        }
    }
}
