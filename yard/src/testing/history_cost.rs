//! Application history-cost assertions and operation-registration checks.

use crate::store::testing::Taken;
pub(crate) use crate::store::testing::history_cost::*;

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
