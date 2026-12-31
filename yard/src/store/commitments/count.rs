//! `count:<n>` commitments: "when this query's number reaches n" (roles.md
//! section 2a). The dispatcher runs the checks (`dispatcher/count_checks.rs`).
//!
//! Edit it for: What `yard commitment add --when count:<n>` takes, refuses
//! and stores, and what a check's result changes and fires.

use rusqlite::params;

use super::super::posts::check_sender;
use super::{Commitment, CommitmentState, Store, StoreError, check_budget, check_text, text_of};

/// The most open `count:` commitments a role holds.
const COUNT_MAX: usize = 10;

/// The checks in a row that must fail for a commitment to report it.
const COUNT_FAILURES: i64 = 3;

/// The most bytes of a failed check's error the event line gives.
const ERROR_BYTES: usize = 400;

/// The time between check boundaries with the shared sweep off.
const BOUNDARY_MS: i64 = 600_000;

/// One open `count:` commitment, as its check needs it.
pub(crate) struct CountCheck {
    pub(crate) id: i64,
    pub(crate) role: String,
    pub(crate) query: String,
}

/// The `n` of `count:<n>`, at least 1.
fn threshold(trigger: &str) -> Result<i64, StoreError> {
    trigger
        .strip_prefix("count:")
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            StoreError::Count(format!(
                "\"{trigger}\" is refused: write count:<n>, with n at least 1"
            ))
        })
}

impl Store {
    /// The time between check boundaries, in milliseconds: the shared
    /// sweep's, or ten minutes with it off.
    pub(crate) fn count_boundary_ms(&self) -> i64 {
        match self.routing.sweep.minutes {
            0 => BOUNDARY_MS,
            minutes => minutes as i64 * 60_000,
        }
    }

    /// The open `count:` commitments, to check in this order.
    pub(crate) fn count_checks(&self) -> Result<Vec<CountCheck>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, role, count_query FROM commitments
             WHERE state = ?1 AND count_query IS NOT NULL ORDER BY id",
        )?;
        let rows = statement.query_map([text_of(CommitmentState::Open)?], |row| {
            Ok(CountCheck {
                id: row.get(0)?,
                role: row.get(1)?,
                query: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Store what a check of commitment `id` read, and fire it: when the
    /// number is at `n` and the last one seen was below, or when this is the
    /// third failure in a row. One no longer open is left alone.
    pub(crate) fn record_count(
        &self,
        id: i64,
        read: Result<i64, String>,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let commitment = self.commitment(id)?;
            if commitment.state != CommitmentState::Open {
                return Ok(());
            }
            let n = threshold(&commitment.trigger)?;
            let line = match read {
                Ok(count) => {
                    let armed: bool = self.conn.query_row(
                        "SELECT count_armed FROM commitments WHERE id = ?1",
                        [id],
                        |row| row.get(0),
                    )?;
                    self.conn.execute(
                        "UPDATE commitments SET count_last = ?2, count_read_at = ?3,
                             count_failures = 0, count_armed = ?4
                         WHERE id = ?1",
                        params![id, count, self.now().0, count < n],
                    )?;
                    (armed && count >= n).then(|| format!("count is {count}, n is {n}"))
                }
                Err(error) => {
                    let failures: i64 = self.conn.query_row(
                        "UPDATE commitments SET count_failures = count_failures + 1
                         WHERE id = ?1 RETURNING count_failures",
                        [id],
                        |row| row.get(0),
                    )?;
                    (failures == COUNT_FAILURES).then(|| {
                        let end = error.floor_char_boundary(ERROR_BYTES);
                        format!(
                            "count check failed {COUNT_FAILURES} times in a row: {}",
                            error[..end].replace('\n', " ")
                        )
                    })
                }
            };
            if let Some(line) = line {
                self.fire(&commitment, &line, None)?;
            }
            Ok(())
        })
    }

    /// Add a `count:<n>` commitment for `role`, reading `query` once under
    /// the role's query permissions. Refused, writing nothing, on a bad `n`
    /// or text, a query that is refused, fails, runs past its second or does
    /// not return one whole number, the role's limits, and for a one-time
    /// one whose number is already at `n`. A repeating one (`repeat`, which
    /// takes the role's `budget`) already at `n` may fire only after a check
    /// finds it below.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_count_commitment(
        &self,
        role: &str,
        trigger: &str,
        query: &str,
        text: &str,
        cap: u32,
        repeat: bool,
        budget: Option<u64>,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        let n = threshold(trigger)?;
        check_text(text)?;
        if repeat {
            check_budget(role, budget)?;
        }
        if let Some(why) = self.removed_role(role)? {
            return Err(StoreError::Board(why));
        }
        // Read before the write transaction: the query has its own
        // connection and may take its whole second.
        let count = self.count_as(role, query)?;
        let armed = count < n;
        if !armed && !repeat {
            return Err(StoreError::Count(format!(
                "the number is {count}, already at {n} or more: act now instead"
            )));
        }
        self.joined(|| {
            let held: Vec<String> = self
                .commitments(Some(role), &[CommitmentState::Open])?
                .iter()
                .filter(|commitment| commitment.query.is_some())
                .map(Commitment::name)
                .collect();
            if held.len() >= COUNT_MAX {
                return Err(StoreError::Count(format!(
                    "{role} holds {} count: commitments, the most a role may hold \
                     ({COUNT_MAX}): {}; drop one first",
                    held.len(),
                    held.join(", ")
                )));
            }
            if repeat {
                self.check_repeat_room(role)?;
            }
            self.check_cap(role, cap)?;
            let now = self.now();
            let id = self.conn.query_row(
                "INSERT INTO commitments
                 (role, trigger, text, state, created_at, created_by, repeat, activation,
                  count_query, count_last, count_read_at, count_failures, count_armed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?1, ?6, ?7, ?8, ?9, ?5, 0, ?10) RETURNING id",
                params![
                    role,
                    trigger,
                    text,
                    text_of(CommitmentState::Open)?,
                    now.0,
                    repeat,
                    self.activation_of(role),
                    query,
                    count,
                    armed
                ],
                |row| row.get(0),
            )?;
            self.commitment(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::*;
    use crate::store::testing::{routing, ticket};
    use crate::store::{Activating, ParkRouting};
    use crate::values::clock::fake::FakeClock;
    use crate::values::ids::Timestamp;

    /// Removes a store's files when dropped.
    struct Files(PathBuf);

    impl Drop for Files {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }

    /// The test team, with `flywheel` a role that yardd starts.
    fn activating() -> ParkRouting {
        let mut routing = routing();
        routing.activating.insert(
            "flywheel".to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_tokens_per_day: Some(1_000_000),
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        routing
    }

    fn open(path: &Path) -> Store {
        Store::open(path, Arc::new(FakeClock::new(Timestamp(1_000))))
            .unwrap()
            .with_routing(activating())
    }

    /// A store in a file of its own, which a check's connection can open.
    fn on_disk(name: &str) -> (Store, Files) {
        let path = crate::store::testing::temp_path(&format!("count-{name}.db"));
        drop(Files(path.clone()));
        (open(&path), Files(path))
    }

    /// Check every open commitment as the dispatcher does, in this process.
    fn check(store: &Store) {
        for one in store.count_checks().unwrap() {
            let read = store
                .count_as(&one.role, &one.query)
                .map_err(|error| error.to_string());
            store.record_count(one.id, read).unwrap();
        }
    }

    fn number(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn dues(store: &Store) -> Vec<String> {
        let mut statement = store
            .conn
            .prepare("SELECT body FROM posts WHERE kind = 'due' ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// How many runs of the role are queued.
    fn queued(store: &Store) -> i64 {
        number(
            store,
            "SELECT count(*) FROM activations WHERE role = 'flywheel' AND state = 'queued'",
        )
    }

    /// The number of open tickets, which `file` raises and `close` lowers.
    const OPEN: &str = "select count(*) from tickets where state = 'open'";

    fn add(store: &Store, trigger: &str, sql: &str, repeat: bool) -> Commitment {
        let budget = repeat.then_some(1_000_000);
        store
            .add_count_commitment("flywheel", trigger, sql, "look", 10, repeat, budget)
            .unwrap()
    }

    fn close_all(store: &Store) {
        store
            .conn
            .execute("UPDATE tickets SET state = 'closed'", [])
            .unwrap();
    }

    #[test]
    fn a_number_below_n_wakes_nobody() {
        let (store, _files) = on_disk("below");
        add(&store, "count:2", OPEN, false);
        ticket(&store, "a", &[]);

        check(&store);

        assert!(dues(&store).is_empty());
        for table in ["activations", "jobs"] {
            let rows = format!("SELECT count(*) FROM {table}");
            assert_eq!(number(&store, &rows), 0, "{table}");
        }
        assert_eq!(number(&store, "SELECT count_last FROM commitments"), 1);
    }

    #[test]
    fn a_one_time_commitment_fires_once_and_names_the_number_and_n() {
        let (store, _files) = on_disk("once");
        let added = add(&store, "count:2", OPEN, false);
        ticket(&store, "a", &[]);
        ticket(&store, "b", &[]);

        check(&store);
        check(&store);

        let dues = dues(&store);
        assert_eq!(dues.len(), 1);
        assert!(dues[0].contains("count is 2, n is 2"), "{}", dues[0]);
        assert_eq!(queued(&store), 1);
        let state = store.commitment(added.id).unwrap().state;
        assert_eq!(state, CommitmentState::Fired);
    }

    #[test]
    fn a_repeating_one_fires_again_only_after_a_check_below_n_across_restarts() {
        let (store, files) = on_disk("repeat");
        add(&store, "count:1", OPEN, true);
        ticket(&store, "a", &[]);
        check(&store);
        assert_eq!(dues(&store).len(), 1);

        drop(store);
        let store = open(&files.0);
        check(&store);
        assert_eq!(dues(&store).len(), 1, "still at n after a restart");

        close_all(&store);
        check(&store);
        ticket(&store, "b", &[]);
        check(&store);
        assert_eq!(dues(&store).len(), 2);
        assert_eq!(queued(&store), 2, "each match is its own run");
    }

    #[test]
    fn with_the_shared_sweep_on_a_match_and_a_report_wait_for_the_next_boundary() {
        let (_, files) = on_disk("sweep");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let mut routing = activating();
        routing.sweep.minutes = 15;
        routing.sweep.max_members = 10;
        let store = Store::open(&files.0, clock.clone())
            .unwrap()
            .with_routing(routing);
        add(&store, "count:1", OPEN, true);
        let failing = add(&store, "count:5", OPEN, false);
        ticket(&store, "a", &[]);
        check(&store);
        for _ in 0..3 {
            store
                .record_count(failing.id, Err("broken".into()))
                .unwrap();
        }
        store.sweep_roles().unwrap();
        assert_eq!(queued(&store), 0, "no run before the boundary");

        clock.step(Timestamp(15 * 60_000));
        store.sweep_roles().unwrap();

        assert_eq!(queued(&store), 1);
        assert_eq!(number(&store, "SELECT count(*) FROM role_batch_members"), 2);
    }

    #[test]
    fn three_failures_in_a_row_report_once_until_a_check_works() {
        let (store, _files) = on_disk("failures");
        let once = add(&store, "count:5", OPEN, false);
        let repeating = add(&store, "count:5", OPEN, true);
        let fail = |id| {
            store
                .record_count(id, Err("no such column: x".to_string()))
                .unwrap()
        };

        for id in [once.id, repeating.id] {
            fail(id);
            fail(id);
        }
        assert!(dues(&store).is_empty());
        for _ in 0..3 {
            fail(once.id);
            fail(repeating.id);
        }

        let reported = dues(&store);
        assert_eq!(reported.len(), 2);
        assert_eq!(queued(&store), 2);
        assert!(
            reported[0].contains("count check failed 3 times in a row: no such column: x"),
            "{}",
            reported[0]
        );
        let state = |id| store.commitment(id).unwrap().state;
        assert_eq!(state(once.id), CommitmentState::Fired);
        assert_eq!(state(repeating.id), CommitmentState::Open);

        store.record_count(repeating.id, Ok(0)).unwrap();
        for _ in 0..3 {
            fail(repeating.id);
        }
        assert_eq!(dues(&store).len(), 3);
    }

    #[test]
    fn three_rejected_sonnet_hard_fixes_on_an_open_ticket_count_three() {
        let (store, _files) = on_disk("real");
        const SQL: &str = "select coalesce(max(n),0) from (select count(*) n from events e
            join (select ticket_id t, min(started_at) s from jobs where kind='fix' and tier='deep'
              and model like 'claude-sonnet%' group by 1) f on f.t=e.ticket_id
            join tickets k on k.id=f.t and k.state='open'
            where e.name='verify.done' and e.at>f.s
              and json_extract(e.payload,'$.outcome')<>'approved' group by e.ticket_id)";
        add(&store, "count:3", SQL, false);
        let id = ticket(&store, "hard", &[]).id.0;
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO jobs (kind, key, started_at, model, tier, caller)
                 VALUES ('fix', 't-{id}-fix-1', 10, 'claude-sonnet-5', 'deep', 'yardd');"
            ))
            .unwrap();
        // `yard query` reads a job's `ticket_id` from its key.
        let verify = |at: i64, outcome: &str| {
            store
                .conn
                .execute(
                    "INSERT INTO events (ticket_id, name, payload, at)
                     VALUES (?1, 'verify.done', json_object('outcome', ?2), ?3)",
                    params![id, outcome, at],
                )
                .unwrap();
        };
        verify(20, "rejected");
        verify(30, "rejected");
        verify(40, "approved");
        check(&store);
        assert!(dues(&store).is_empty());

        verify(50, "rejected");
        check(&store);

        let dues = dues(&store);
        assert_eq!(dues.len(), 1);
        assert!(dues[0].contains("count is 3, n is 3"), "{}", dues[0]);
    }

    #[test]
    fn a_role_is_refused_a_table_its_query_is_refused() {
        let (store, _files) = on_disk("refused");

        let error = store
            .count_as("flywheel", "select count(*) from activation_tokens")
            .unwrap_err();

        assert!(error.to_string().contains("activation_tokens"), "{error}");
    }
}
