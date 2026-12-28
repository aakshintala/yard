//! Shared store test fixtures for activations, bulk rows, and query plans.
//!
//! Edit this file when changing these shared test helpers.

use super::Store;
use super::testing::ticket;
use crate::types::Timestamp;

/// An ended, settled activation of `role` on a ticketless post subject,
/// started at `started` and ended at `ended` (ms), with `figures` as
/// its tokens in, cache read, cache write, tokens out and wall time,
/// and `hash` as its stable part's hash. Returns its id.
pub(crate) fn ended_activation(
    store: &Store,
    role: &str,
    (started, ended): (i64, i64),
    figures: [Option<i64>; 5],
    hash: &str,
) -> i64 {
    let [tokens_in, cache_read, cache_write, tokens_out, wall_ms] = figures;
    store
        .conn
        .query_row(
            "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                 queued_at, started_at, ended_at, tokens_in, cache_read, cache_write,
                 tokens_out, wall_ms, stable_hash)
             VALUES (?1, 'improve', NULL, 'ended', 'settled', ?2, ?2, ?3, ?4, ?5, ?6, ?7,
                 ?8, ?9)
             RETURNING id",
            rusqlite::params![
                role,
                started,
                ended,
                tokens_in,
                cache_read,
                cache_write,
                tokens_out,
                wall_ms,
                hash
            ],
            |row| row.get(0),
        )
        .unwrap()
}

/// `count` activations of `role` queued at `at`, each its own row.
pub(crate) fn queued_activations(store: &Store, role: &str, count: usize, at: i64) {
    for _ in 0..count {
        let id = ended_activation(store, role, (at, at), [None; 5], "h");
        store
            .conn
            .execute(
                "UPDATE activations SET state = 'queued', end_reason = NULL,
                     started_at = NULL, ended_at = NULL
                 WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
    }
}

/// A running activation of `role` on a ticketless post subject.
/// Returns its id.
pub(crate) fn running_activation(store: &Store, role: &str) -> i64 {
    let id = ended_activation(store, role, (0, 1), [None; 5], "h");
    store
        .conn
        .execute(
            "UPDATE activations SET state = 'running', end_reason = NULL, ended_at = NULL
             WHERE id = ?1",
            rusqlite::params![id],
        )
        .unwrap();
    id
}

/// A kept helper of a running activation of `role`, whose token is
/// `token`, that ended done with its text at `log`.
pub(crate) fn ended_kept_helper(
    store: Store,
    role: &str,
    token: &str,
    log: &std::path::Path,
) -> (Store, crate::types::JobId) {
    let activation = running_activation(&store, role);
    // Not `improve`, whose activations may not run a job.
    execute(
        &store,
        "UPDATE activations SET subject_kind = 'post', subject_id = 1 WHERE id = ?1",
        [activation],
    );
    let hash = crate::service::actor::hash(token);
    store
        .issue_activation_token(activation, role, &hash, Timestamp(i64::MAX))
        .unwrap();
    let store = store.with_activation(activation, role);
    let (helper, _) = store.new_kept_helper("model-a", 1).unwrap();
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            &log.display().to_string(),
            (None, &Default::default()),
            None,
        )
        .unwrap();
    (store, helper.id)
}

/// A running activation of `role` on `ticket`, started at `at`.
pub(crate) fn running_on_ticket(store: &Store, role: &str, ticket: i64, at: i64) {
    let id = ended_activation(store, role, (at, at), [None; 5], "h");
    store
        .conn
        .execute(
            "UPDATE activations SET state = 'running', end_reason = NULL, ended_at = NULL,
                 ticket = ?2
             WHERE id = ?1",
            rusqlite::params![id, ticket],
        )
        .unwrap();
}

/// Mark activation `id` as resuming `resumes`'s harness session, as a
/// resume (`docs/design/roles.md`, section 10) will.
pub(crate) fn set_resumed(store: &Store, id: i64, resumes: i64) {
    store
        .conn
        .execute(
            "UPDATE activations SET resumes = ?2, resumed = 1 WHERE id = ?1",
            rusqlite::params![id, resumes],
        )
        .unwrap();
}

/// Mark activation `id` as following `earlier` without resuming its
/// harness session: a fresh conversation.
pub(crate) fn set_follows(store: &Store, id: i64, earlier: i64) {
    store
        .conn
        .execute(
            "UPDATE activations SET resumes = ?2, resumed = 0 WHERE id = ?1",
            rusqlite::params![id, earlier],
        )
        .unwrap();
}

/// Run a bulk test fixture without per-row triggers. The fixture must
/// explicitly populate their derived rows and compare against real writes.
pub(crate) fn without_triggers<T>(store: &Store, f: impl FnOnce() -> T) -> T {
    use rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER;
    struct Restore<'a>(&'a rusqlite::Connection, bool);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.0
                .set_db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER, self.1)
                .unwrap();
        }
    }
    let enabled = store
        .conn
        .db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER)
        .unwrap();
    store
        .conn
        .set_db_config(SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
        .unwrap();
    let _restore = Restore(&store.conn, enabled);
    f()
}

/// Run `sql` on the store's connection: a fixture no command writes.
pub(crate) fn execute(store: &Store, sql: &str, params: impl rusqlite::Params) {
    store.conn.execute(sql, params).unwrap();
}

/// Add `n` of each row that the deliverer's pass and the store's open
/// have no work for: jobs that ended, posts, park notices, park threads
/// that are settled, open threads, and owner's answers with a life.
pub(crate) fn seed_settled_rows(store: &Store, n: i64) {
    let old = ticket(store, "settled rows", &[]).id;
    let run = store.start_run(old, "lane-host").unwrap();
    let rows = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)";
    let post = "INSERT INTO posts (at, sender, addressee, kind, ticket, body)";
    store
        .atomically(|| {
            execute(
                store,
                &format!(
                    "INSERT INTO jobs (run_id, kind, key, handle, state, started_at, ended_at)
                     {rows} SELECT ?2, 'build', 'settled-' || i, 'settled-' || i, 'done', 1, 2
                     FROM n"
                ),
                [n, run.0],
            );
            for (kind, body) in [
                ("post", "ordinary"),
                ("park", "stopped in build: a notice"),
                ("park", "stopped in build: a thread"),
                ("post", "a thread"),
            ] {
                execute(
                    store,
                    &format!(
                        "{post} {rows} SELECT 1, 'yardd', 'flywheel', '{kind}', ?2, '{body}'
                         FROM n"
                    ),
                    [n, old.0],
                );
            }
            execute(
                store,
                "INSERT INTO topic_roots (root)
                 SELECT id FROM posts WHERE ticket = ?1 AND body LIKE '%a thread'",
                [old.0],
            );
            execute(
                store,
                "INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body, detail)
                 SELECT 1, 'yardd', 'all', 'event', id, id, 'Resolved', 'card resolved'
                 FROM posts WHERE ticket = ?1 AND kind = 'park' AND body LIKE '%a thread'",
                [old.0],
            );
            execute(
                store,
                &format!(
                    "INSERT INTO decisions (ticket_id, n, kind, text, at, recorded_by,
                                            said_at, life)
                     {rows} SELECT ?2, i, 'owner_session', 'Yes.', 1, 'surveyor', 1, 'once'
                     FROM n"
                ),
                [n, old.0],
            );
            Ok::<_, super::StoreError>(())
        })
        .unwrap();
}

/// How SQLite runs `sql`, whose parameters are all bound to 1: a line for
/// each table it reads, naming the index it uses.
pub(crate) fn query_plan(store: &Store, sql: &str) -> Vec<String> {
    let mut explain = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let ones = vec![1; explain.parameter_count()];
    explain
        .query_map(rusqlite::params_from_iter(ones), |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Mark lesson `id` as last loaded into a brief at `at`, as an
/// activation's start will.
pub(crate) fn set_applied(store: &Store, id: i64, at: i64) {
    store
        .conn
        .execute(
            "UPDATE lessons SET last_applied_at = ?2 WHERE id = ?1",
            rusqlite::params![id, at],
        )
        .unwrap();
}
