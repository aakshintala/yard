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

/// Every known failure, for the dispatcher and the console alike.
pub(crate) const EXCEPTIONS: &[Exception] = &[
    // t-2135 carries the dispatcher part of t-2005, which was split.
    Exception {
        operation: TICK,
        axis: Axis::ClosedTickets,
        measure: Measure::Steps,
        ticket: "t-2135",
        reads: "`list_tickets` reads every ticket, closed too, many times a tick",
    },
    Exception {
        operation: TICK,
        axis: Axis::TicketEvents,
        measure: Measure::Steps,
        ticket: "t-2135",
        reads: "`Store::events` loads one ticket's whole history many times a tick",
    },
    Exception {
        operation: TICK,
        axis: Axis::TicketEvents,
        measure: Measure::EventRows,
        ticket: "t-2135",
        reads: "`Store::events` loads one ticket's whole history many times a tick",
    },
    Exception {
        operation: TICK,
        axis: Axis::EndedJobs,
        measure: Measure::Steps,
        ticket: "t-2164",
        reads: "five statements each scan every job",
    },
];

/// Hold `operation` to the bound on `axis`: `small` is its work at 1x that
/// history and `large` at 10x. A failure must be listed, and a listed one
/// must still fail.
pub(crate) fn hold(operation: &str, axis: Axis, small: &Taken, large: &Taken) {
    if let Err(why) = compare(EXCEPTIONS, operation, axis, small, large) {
        panic!("{why}\n1x: {small:?}\n10x: {large:?}");
    }
}

fn compare(
    listed: &[Exception],
    operation: &str,
    axis: Axis,
    small: &Taken,
    large: &Taken,
) -> Result<(), String> {
    let within_a_fifth = |small: usize, large: usize| large * 5 <= small * 6;
    let mut wrong = Vec::new();
    for (measure, passes) in [
        (Measure::Statements, large.selects <= small.selects),
        (Measure::Steps, within_a_fifth(small.steps, large.steps)),
        (
            Measure::EventRows,
            within_a_fifth(small.event_rows, large.event_rows),
        ),
    ] {
        let entry = listed
            .iter()
            .find(|e| e.operation == operation && e.axis == axis && e.measure == measure);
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
            assert_eq!(entry.operation, TICK, "{entry}");
            let id = entry.ticket.strip_prefix("t-").unwrap_or_default();
            assert!(id.parse::<u32>().is_ok(), "{entry}");
            assert!(!entry.reads.is_empty(), "{entry}");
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
