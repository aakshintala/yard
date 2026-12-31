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
pub const TICK: &str = "dispatcher tick";

/// A kind of history that grows while the open work stays the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    ClosedTickets,
    TicketEvents,
    SessionEvents,
    EndedJobs,
}

/// What must not grow with history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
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
pub struct Exception {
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

// An entry is written with this; none is listed now.
#[allow(unused_macros)]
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
pub const EXCEPTIONS: &[Exception] = &[];

/// Hold `operation` to the bound on `axis`: `small` is its work at 1x that
/// history and `large` at 10x. A failure must be listed, and a listed one
/// must still fail.
pub fn hold(operation: &str, axis: Axis, small: &Taken, large: &Taken) {
    if let Err(why) = compare(EXCEPTIONS, operation, axis, small, large) {
        panic!("{why}\n1x: {small:?}\n10x: {large:?}");
    }
}

pub fn compare(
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
