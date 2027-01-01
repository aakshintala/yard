//! Diagnostic measurement of the tick's steps on a store of the live size.
//!
//! Edit for: the shape of the seeded store, or what a run prints.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::{JobRunner, fake::FakeJobRunner};

const TICKS: u32 = 10;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const NOW: i64 = 1_798_000_000_000;

struct Roles;

impl Lanes for Roles {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        Failing.pass(ticket, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        Failing.main_ci(repo)
    }

    fn adopt(
        &self,
        ticket: TicketId,
        from: &str,
        to: &str,
        changed: bool,
    ) -> Result<Vec<EventRow>, ConductorError> {
        Failing.adopt(ticket, from, to, changed)
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        Ok(Box::new(FakeJobRunner::new()))
    }
}

/// 3,480 closed tickets and 20 open ones with 3 KB bodies, 10 jobs, 65
/// events and 7 posts each, a check worktree made and removed for each
/// closed one, and 10,000 ended activations.
fn seed(database: &std::path::Path, host: &str) {
    let conn = rusqlite::Connection::open(database).unwrap();
    conn.execute_batch(&format!(
        "BEGIN;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<3500)
         INSERT INTO tickets (id, repo, title, body, state, kind, internal, created_at,
                              github_issue, milestone)
         SELECT x, 'example/widgets', 'Generated ticket ' || x, hex(zeroblob(1500)),
                CASE WHEN x > 3480 THEN 'open' ELSE 'closed' END, 'task', 0,
                {NOW} - {DAY_MS} * 30 + x, x, 'Milestone ' || (x % 12)
         FROM n;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<10500)
         INSERT INTO runs (id, ticket_id, host, started_at, ended_at)
         SELECT x, 1 + (x % 3480), '{host}', {NOW} - {DAY_MS} * 30 + x,
                {NOW} - {DAY_MS} * 29 + x
         FROM n;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<35000)
         INSERT INTO jobs (id, run_id, kind, key, state, started_at, ended_at, model, cost_usd)
         SELECT x, 1 + (x % 10500), CASE WHEN x % 3 = 0 THEN 'check' ELSE 'implement' END,
                'job-' || x, 'succeeded', {NOW} - {DAY_MS} * 30 + x, {NOW} - {DAY_MS} * 29 + x,
                CASE WHEN x % 3 = 0 THEN NULL ELSE 'model-a' END, 0.5
         FROM n;
         INSERT INTO check_receipts (repo, tree, command_hash, tools, host, job, at)
         SELECT 'example/widgets', 'tree-' || id, 'hash', '', '{host}', id, started_at
         FROM jobs WHERE kind = 'check';
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<220000)
         INSERT INTO events (ticket_id, name, payload, at)
         SELECT 1 + (x % 3480),
                CASE WHEN x % 50 = 0 AND x < 215000 THEN 'ci.tests_failed'
                     ELSE 'ticket.edited' END, json_object('revision', x),
                {NOW} - {DAY_MS} * 29 + x
         FROM n;
         INSERT INTO events (ticket_id, name, payload, at)
         SELECT id, 'host_check.worktree_made', json_object('host', '{host}'),
                {NOW} - {DAY_MS} * 20 FROM tickets;
         INSERT INTO events (ticket_id, name, payload, at)
         SELECT id, 'after_merge.check_worktree_removed', json_object('host', '{host}'),
                {NOW} - {DAY_MS} * 19 FROM tickets WHERE state = 'closed';
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<24000)
         INSERT INTO posts (id, at, sender, addressee, kind, ticket, body)
         SELECT x, {NOW} - {DAY_MS} * 29 + x, 'flywheel', 'flywheel', 'post',
                1 + (x % 3480), hex(zeroblob(300))
         FROM n;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<10000)
         INSERT INTO activations (role, subject_kind, subject_id, ticket, state, end_reason,
                                  queued_at, started_at, ended_at, stable_hash)
         SELECT 'flywheel', 'post', x, 1 + (x % 3480), 'ended', 'settled',
                {NOW} - {DAY_MS} * 28 + x, {NOW} - {DAY_MS} * 28 + x,
                {NOW} - {DAY_MS} * 28 + x + 5, 'hash'
         FROM n;
         INSERT INTO status_notes (id, repo, role, by, at, through_event, through_post,
                                   through_ticket)
         SELECT 1, 'example/widgets', 'flywheel', 'yardd', {NOW} - {DAY_MS} * 10,
                (SELECT MAX(seq) FROM events) - 12000, 23000, 3490;
         INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                                  queued_at, started_at, ended_at, stable_hash)
         SELECT 'flywheel', 'status', '1', 'ended', 'settled', {NOW} - {DAY_MS} * 10,
                {NOW} - {DAY_MS} * 10, {NOW} - {DAY_MS} * 10 + 5, 'hash';
         COMMIT;
         ANALYZE;"
    ))
    .unwrap();
}

#[test]
#[ignore = "manual CPU measurement"]
fn live_size_tick_cpu_by_step() {
    let (mut config, dir) = config("tick-measure");
    let charter = dir.join("charter.md");
    std::fs::write(&charter, "# Role\n## May decide\n").unwrap();
    let role: crate::config::Role = toml::from_str(&format!(
        "charter = {charter:?}\nmodel = {{ model = \"model-a\", family = \"family-a\" }}\n\
         max_tokens_per_day = 1000000\nimprove_every_hours = 0\n"
    ))
    .unwrap();
    config.roles = Some([("flywheel".to_string(), role)].into());
    let host = config.service.host.clone();
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .host_checks
        .push(crate::config::HostCheck {
            name: "macos".to_string(),
            host: host.clone(),
            paths: vec![crate::config::Glob::parse("app/**").unwrap()],
            command: "true".to_string(),
            after: None,
        });
    let clock = Arc::new(FakeClock::new(Timestamp(NOW)));
    drop(Store::open(&config.database, clock.clone()).unwrap());
    seed(&config.database, &host);
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Roles),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.backup_write = Some(Arc::new(|_, _| Ok(no_copy())));
    let cpu = |dispatcher: &Dispatcher| -> BTreeMap<String, f64> {
        let (snapshot, _) = dispatcher.shared.work.cpu_snapshot(|| None);
        let kinds = snapshot["kinds"].as_array().unwrap();
        kinds
            .iter()
            .map(|kind| {
                (
                    kind["kind"].as_str().unwrap().to_string(),
                    kind["cpu_ms"].as_f64().unwrap_or_default(),
                )
            })
            .collect()
    };
    // The first ticks fold each ticket's state and settle what was seeded.
    for _ in 0..3 {
        clock.advance(Duration::from_secs(10));
        dispatcher.tick().unwrap();
    }
    let before = cpu(&dispatcher);
    for _ in 0..TICKS {
        clock.advance(Duration::from_secs(10));
        dispatcher.tick().unwrap();
    }
    let after = cpu(&dispatcher);
    let mut steps: Vec<(f64, &String)> = after
        .iter()
        .map(|(kind, ms)| {
            (
                (ms - before.get(kind).unwrap_or(&0.0)) / f64::from(TICKS),
                kind,
            )
        })
        .filter(|(ms, _)| *ms >= 0.1)
        .collect();
    steps.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (ms, step) in steps {
        eprintln!("{ms:8.1} ms a tick  {step}");
    }
}
