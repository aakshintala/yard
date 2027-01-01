//! Shared store test fixtures, work counters, and database helpers.
//!
//! Edit this file when changing these shared test helpers.

pub mod history_cost;

#[path = "testing_hermetic.rs"]
pub mod hermetic;
#[path = "../testing/hermetic.rs"]
pub mod hermetic_core;
pub use hermetic::*;

/// Explicit fixture opt-in; compiling test-support alone changes no runtime behavior.
pub fn enable_test_runtime() {
    super::test_runtime::enable();
}

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Store;
use crate::store::{NewTicket, Ticket, TicketKind};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::{TicketId, Timestamp};

pub const REPO: &str = "example/widgets";

/// Full folds for reference assertions in tests, not application readers.
pub trait FactsFold {
    fn fold(events: &[crate::values::event::Event]) -> Self;
}

impl FactsFold for crate::values::position::Facts {
    fn fold(events: &[crate::values::event::Event]) -> Self {
        let mut state = crate::values::position::EventState::default();
        for event in events {
            state.advance(event);
        }
        state.facts
    }
}

/// Place a ticket from a complete reference history in a test.
pub fn position(
    shape: crate::values::position::Shape,
    events: &[crate::values::event::Event],
    pr: Option<&crate::values::github::PrRead>,
) -> crate::values::position::Derived {
    crate::values::position::place(shape, &crate::values::position::Facts::fold(events), pr)
}

/// Full ticket histories for reference assertions in tests, not application readers.
pub trait TicketEvents {
    fn events(&self, ticket: TicketId) -> Result<Vec<super::EventRow>, super::StoreError>;
}

impl TicketEvents for Store {
    fn events(&self, ticket: TicketId) -> Result<Vec<super::EventRow>, super::StoreError> {
        Store::events(self, ticket)
    }
}

pub trait StoreTestEnd {
    fn end_job_with_form(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
    ) -> Result<super::Handoff, super::StoreError>;
}

impl StoreTestEnd for Store {
    /// Finish an unconfigured fixture job with its held split limit.
    fn end_job_with_form(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
    ) -> Result<super::Handoff, super::StoreError> {
        match self.end_job_within(
            lane,
            token_job,
            key,
            outcome,
            form_text,
            &super::SplitLimit::Held,
        )? {
            super::JobEnd::Ended(handoff) => Ok(handoff),
            super::JobEnd::NeedsSplitLimit { .. } => unreachable!("held fixture split limit"),
        }
    }
}

pub fn decision(ticket: Option<TicketId>, body: &str) -> super::NewPost {
    super::NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("flywheel".to_string()),
        kind: super::PostKind::Decision,
        ticket,
        reply_to: None,
        body: body.to_string(),
    }
}

pub fn repo_reach(doc: &str) -> super::NewReach {
    super::NewReach {
        reach: Some(super::ReachKind::Repo),
        doc: Some(doc.to_string()),
        repos: vec![REPO.to_string(), "example/other".to_string()],
        ..super::NewReach::default()
    }
}

/// Raw fixture access for yard-owned integration tests. Production callers
/// must use Store operations; hooks and deliberate corruptions belong here.
pub fn connection(store: &Store) -> &rusqlite::Connection {
    &store.conn
}

/// A mutable fixture connection, for installing SQLite accounting hooks.
pub fn connection_mut(store: &mut Store) -> &mut rusqlite::Connection {
    &mut store.conn
}

/// An ended, settled activation of `role` on a ticketless post subject,
/// started at `started` and ended at `ended` (ms), with `figures` as
/// its tokens in, cache read, cache write, tokens out and wall time,
/// and `hash` as its stable part's hash. Returns its id.
pub fn ended_activation(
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

/// Seed unrelated posts for a test of an activation's write list. The
/// posts trigger records each write just as it does for a normal post.
pub fn seed_activation_posts(store: &Store, activation: i64, count: i64) {
    store.conn.execute(
        "WITH RECURSIVE n(x) AS (SELECT 1 WHERE ?2 > 0 UNION ALL SELECT x + 1 FROM n WHERE x < ?2)
         INSERT INTO posts (at, sender, addressee, kind, body, activation)
         SELECT ?1, 'flywheel', 'surveyor', 'post', 'hello', ?3 FROM n",
        rusqlite::params![store.now().0, count, activation],
    ).unwrap();
}

pub use super::work::{Taken, count_operation};

/// Replace the clock on an in-memory fixture.
pub fn set_clock(store: &mut Store, clock: Arc<dyn crate::values::clock::Clock>) {
    store.clock = clock;
}

/// The work a store does from now on, as [`count_work`] counts it.
#[derive(Clone, Default)]
pub struct Work {
    /// Each `SELECT` the store prepares, subqueries counted: its
    /// statements.
    pub selects: Arc<AtomicUsize>,
    /// Its SQL steps, in thousands.
    pub steps: Arc<AtomicUsize>,
}

impl Work {
    /// `(selects, steps in thousands)` so far.
    pub fn taken(&self) -> (usize, usize) {
        (
            self.selects.load(Ordering::SeqCst),
            self.steps.load(Ordering::SeqCst),
        )
    }
}

/// Count the statements `store` prepares and the SQL steps it runs from
/// now on: the cost of a read, without timing it.
pub fn count_work(store: &mut Store) -> Work {
    use rusqlite::hooks::{AuthAction, Authorization};
    let work = Work::default();
    let selects = work.selects.clone();
    store
        .conn
        .authorizer(Some(move |context: rusqlite::hooks::AuthContext<'_>| {
            if matches!(context.action, AuthAction::Select) {
                selects.fetch_add(1, Ordering::SeqCst);
            }
            Authorization::Allow
        }))
        .unwrap();
    let steps = work.steps.clone();
    store
        .conn
        .progress_handler(
            1000,
            Some(move || {
                steps.fetch_add(1, Ordering::SeqCst);
                false
            }),
        )
        .unwrap();
    work
}

/// Merges the search index into one segment. How many segments the last
/// writes left varies with their number, and SQLite's own lookups in
/// each are counted by [`count_work`]: call it first to compare searches.
pub fn merge_search_index(store: &Store) {
    store
        .conn
        .execute_batch("INSERT INTO board_text (board_text) VALUES ('optimize')")
        .unwrap();
}

/// Makes every later read of the stored settings fail.
pub fn break_settings(store: &Store) {
    store.conn.execute_batch("DROP TABLE settings").unwrap();
}

/// Makes every later read of a piece of work fail with a database error.
pub fn break_works(store: &Store) {
    store.conn.execute_batch("DROP TABLE works").unwrap();
}

/// Make post `post` name `replaces` as the post it replaces, past the
/// store's refusal of a second replacement: data from before it.
pub fn set_replaces(store: &Store, post: i64, replaces: i64) {
    store
        .conn
        .execute(
            "UPDATE posts SET replaces = ?2 WHERE id = ?1",
            [post, replaces],
        )
        .unwrap();
}

/// A `yardd` card in the thread of `topic`, with its headline and
/// detail stored apart from its body, as a park's notice is.
pub fn yardd_reply(
    store: &Store,
    topic: i64,
    to: &str,
    (headline, body, detail): (&str, &str, &str),
) -> super::Post {
    store
        .insert_post(super::Post {
            id: 0,
            at: store.now(),
            sender: super::YARDD.to_string(),
            addressee: to.to_string(),
            kind: super::PostKind::Post,
            ticket: None,
            reply_to: Some(topic),
            body: super::headed(headline, body),
            topic: Some(topic),
            tags: Vec::new(),
            fyi: Vec::new(),
            decision: None,
            detail: Some(detail.to_string()),
            card: None,
            card_text: None,
            card_answer: None,
            turn: false,
            revision: 1,
            edited: false,
        })
        .unwrap()
}

/// `store` with `role` activating, writing as a running activation of
/// it, and that activation's id.
pub fn as_running_activation(store: Store, role: &str) -> (Store, i64) {
    let mut routing = store.routing.clone();
    routing.activating.insert(
        role.to_string(),
        super::Activating {
            wake_on: Vec::new(),
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let subject = super::Subject::parse("improve").unwrap();
    let row = store.start_activation(role, subject, "owner").unwrap();
    let started = super::Started {
        key: row.job_key(),
        ..super::Started::default()
    };
    store.mark_running(row.id, &started).unwrap();
    (store.with_activation(row.id, role), row.id)
}

/// Copy a store built by [`store`] to an independent test connection.
/// Both use the same test routing and fixed initial clock.
pub fn copy_store(source: &Store) -> Store {
    let (mut copy, _) = store();
    let backup = rusqlite::backup::Backup::new(&source.conn, &mut copy.conn).unwrap();
    backup
        .run_to_completion(128, std::time::Duration::ZERO, None)
        .unwrap();
    drop(backup);
    copy
}

pub fn store() -> (Store, Arc<FakeClock>) {
    super::test_runtime::enable();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::in_memory(clock.clone())
        .unwrap()
        .with_routing(routing());
    (store, clock)
}

/// The routing of `yard.example.toml`, its three roles and what each
/// takes, less its repo's role.
pub fn team() -> super::ParkRouting {
    use crate::values::authority::RoleList;
    let switchyard = RoleList::of(&["switchyard"]);
    let flywheel = RoleList::of(&["flywheel"]);
    super::ParkRouting {
        roles: ["surveyor", "flywheel", "switchyard"]
            .map(String::from)
            .to_vec(),
        workflows: vec!["switchyard".to_string()],
        unknown_filer: "surveyor".to_string(),
        triage: "surveyor".to_string(),
        ratifiers: [
            ("surveyor", "flywheel"),
            ("flywheel", "surveyor"),
            ("switchyard", "surveyor"),
        ]
        .map(|(role, ratifier)| (role.to_string(), ratifier.to_string()))
        .into(),
        alerts: crate::values::routing::Alerts {
            host: switchyard.clone(),
            github_repo: switchyard.clone(),
            ci_queued: switchyard.clone(),
            activation_failed: switchyard.clone(),
            token_cap: flywheel.clone(),
            quota: flywheel.clone(),
            idle: flywheel,
            github: RoleList::of(&["switchyard", "flywheel"]),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// [`team`] with its set-up roles, so a card to the owner names them,
/// and with its one repo, `example/widgets`, as flywheel's: a park
/// on a [`new_ticket`] goes to flywheel.
pub fn routing() -> super::ParkRouting {
    super::ParkRouting {
        set_up: ["flywheel", "surveyor", "switchyard"]
            .map(String::from)
            .to_vec(),
        repo_roles: [("example/widgets".to_string(), "flywheel".to_string())].into(),
        ..team()
    }
}

pub fn new_ticket(title: &str, blocked_by: &[TicketId]) -> NewTicket {
    NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        tier: crate::values::ids::Tier::Normal,
        blocked_by: blocked_by.to_vec(),
    }
}

pub fn ticket(store: &Store, title: &str, blocked_by: &[TicketId]) -> Ticket {
    store.new_ticket(&new_ticket(title, blocked_by)).unwrap()
}

/// Every row of every table but `migrations`, in rowid order, as text:
/// two stores with equal dumps hold the same data.
pub fn dump(store: &Store) -> String {
    dump_conn(&store.conn)
}

/// [`dump`] of a connection: a store file before `Store` opens it.
pub fn dump_conn(conn: &rusqlite::Connection) -> String {
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table'
               AND name NOT LIKE 'sqlite_%' AND name <> 'migrations' ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut out = String::new();
    for table in tables {
        let mut statement = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = statement.column_count();
        let mut rows: Vec<String> = statement
            .query_map([], |row| {
                let mut line = String::new();
                for i in 0..columns {
                    let value: rusqlite::types::Value = row.get(i)?;
                    line += &format!("{value:?}|");
                }
                Ok(line)
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        out += &format!("{table}:\n{}\n", rows.join("\n"));
    }
    out
}

/// `count` activations of `role` queued at `at`, each its own row.
pub fn queued_activations(store: &Store, role: &str, count: usize, at: i64) {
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
pub fn running_activation(store: &Store, role: &str) -> i64 {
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
pub fn ended_kept_helper(
    store: Store,
    role: &str,
    token: &str,
    log: &std::path::Path,
) -> (Store, crate::values::ids::JobId) {
    let activation = running_activation(&store, role);
    // Not `improve`, whose activations may not run a job.
    execute(
        &store,
        "UPDATE activations SET subject_kind = 'post', subject_id = 1 WHERE id = ?1",
        [activation],
    );
    let hash = crate::local_effects::hash(token);
    store
        .issue_activation_token(activation, role, &hash, Timestamp(i64::MAX))
        .unwrap();
    let store = store.with_activation(activation, role);
    let (helper, _) = store.new_kept_helper("model-a", 1).unwrap();
    store
        .finish_helper(
            helper.id,
            crate::values::runner::JobState::Succeeded,
            &log.display().to_string(),
            (None, &Default::default()),
            None,
        )
        .unwrap();
    (store, helper.id)
}

/// A running activation of `role` on `ticket`, started at `at`.
pub fn running_on_ticket(store: &Store, role: &str, ticket: i64, at: i64) {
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
pub fn set_resumed(store: &Store, id: i64, resumes: i64) {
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
pub fn set_follows(store: &Store, id: i64, earlier: i64) {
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
pub fn without_triggers<T>(store: &Store, f: impl FnOnce() -> T) -> T {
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
/// The first column of the one row `sql` gives.
pub fn value<T: rusqlite::types::FromSql>(
    store: &Store,
    sql: &str,
    params: impl rusqlite::Params,
) -> T {
    store.conn.query_row(sql, params, |row| row.get(0)).unwrap()
}

pub fn execute(store: &Store, sql: &str, params: impl rusqlite::Params) {
    store.conn.execute(sql, params).unwrap();
}

/// Add `n` of each row that the deliverer's pass and the store's open
/// have no work for: jobs that ended, posts, park notices, park threads
/// that are settled, open threads, and owner's answers with a life.
pub fn seed_settled_rows(store: &Store, n: i64) {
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
pub fn query_plan(store: &Store, sql: &str) -> Vec<String> {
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
pub fn set_applied(store: &Store, id: i64, at: i64) {
    store
        .conn
        .execute(
            "UPDATE lessons SET last_applied_at = ?2 WHERE id = ?1",
            rusqlite::params![id, at],
        )
        .unwrap();
}

/// Give `name` as the display name of host `key`.
pub fn name_host(key: &str, name: &str) {
    crate::values::host_names::publish([(key.to_string(), Some(name.to_string()))]);
}

/// An activation that failed before its harness started.
pub fn activation_failed_to_start(store: &Store) {
    store
        .activation_host_ended(
            crate::store::EndReason::Failed,
            &crate::store::Ended {
                tokens: Some(0),
                startup_error: Some("claude: Permission denied (os error 13)".to_string()),
                ..crate::store::Ended::default()
            },
        )
        .unwrap();
}

/// The open park threads of `ticket`: a park opens none now, so these are
/// threads an old store holds (t-697).
pub fn open_park_roots(store: &Store, ticket: TicketId) -> i64 {
    store
        .conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM posts r WHERE r.kind = 'park' AND r.ticket = ?1
                   AND r.id IN (SELECT root FROM topic_roots)
                   AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {})",
                super::posts::CLOSES
            ),
            [ticket.0],
            |row| row.get(0),
        )
        .unwrap()
}

/// An open park thread on `ticket`, as an old store holds.
pub fn stale_root(store: &Store, ticket: TicketId) {
    store
        .old_park_thread(ticket, "flywheel", &[], "stopped in build: older")
        .unwrap();
}

/// A copy of `testdata/pre_squash.db`, which the build before the newest
/// squash wrote: its baseline and every migration that squash replaced
/// recorded, and one ticket.
pub fn store_from_before(dir: &std::path::Path) -> std::path::PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("yard.db");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/testdata/pre_squash.db"),
        &path,
    )
    .unwrap();
    path
}
/// The store's owner-card builder, for comparison with yard's workflow analysis.
pub fn permissions_question(
    title: &str,
    id: crate::values::ids::TicketId,
    repo: &str,
    changes: &[crate::values::workflow_edit::WorkflowChange],
    max_lines: usize,
) -> super::QuestionBody {
    super::workflow_question::permissions_question(title, id, repo, changes, max_lines)
}
