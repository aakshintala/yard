//! The views `yard query` offers for figures no listed table holds as a
//! reader would count them (`docs/contracts.md`, "Query views for figures"):
//! what was spent, what merged and what quota is left.
//!
//! Each counts as the console does: `spend` and `merges` as Reports
//! (`report_figures.rs`), `quota` as System (`fuel.rs`). They hold no words
//! of a role, so every reader sees every row.
//!
//! Edit it for: a figure a live page needs and no listed table gives.

/// One view: its name, its columns, and the `SELECT` it stands for.
pub(super) struct FigureView {
    pub(super) name: &'static str,
    pub(super) columns: &'static [&'static str],
    pub(super) sql: &'static str,
}

/// The view over `quota_readings`, which only the hidden view beneath it may read.
pub(super) const QUOTA: &str = "quota";

pub(super) const FIGURE_VIEWS: [FigureView; 3] = [
    // The `WHERE` over `jobs` is that of the index `jobs_figured`. A resumed
    // run that records its session's total adds what the total grew by since
    // the nearest earlier run that recorded one (`last_recorded_cost`).
    FigureView {
        name: "spend",
        columns: &["at", "day", "work", "kind", "model", "cost_usd", "no_cost"],
        sql: "SELECT ended_at AS at,
                 date(ended_at / 1000, 'unixepoch', 'localtime') AS day,
                 CASE WHEN kind IN ('build', 'fix') THEN kind
                      WHEN kind IN ('review', 'review-behaviour', 'verify') THEN 'review'
                      WHEN kind IN ('questions', 'diagnose', 'plan', 'plan-verify') THEN 'prepare'
                      WHEN kind IN ('activation', 'helper') THEN 'roles'
                      ELSE 'other' END AS work,
                 kind, model, cost_usd,
                 cost_usd IS NULL AND (log IS NULL OR log NOT LIKE 'not started: %') AS no_cost
             FROM main.jobs
             WHERE ended_at IS NOT NULL
               AND (cost_usd IS NOT NULL OR (kind != 'check' AND reason IS NOT 'not started'))
             UNION ALL
             SELECT a.ended_at, date(a.ended_at / 1000, 'unixepoch', 'localtime'),
                 'roles', 'activation', a.model,
                 a.cost_usd - CASE WHEN a.cost_per_session = 1 AND a.resumed = 1 THEN coalesce((
                     WITH RECURSIVE earlier(cost, resumed, resumes, step) AS (
                         SELECT cost_usd, resumed, resumes, 1
                         FROM main.activations WHERE id = a.resumes
                         UNION ALL
                         SELECT b.cost_usd, b.resumed, b.resumes, step + 1
                         FROM earlier JOIN main.activations b ON b.id = earlier.resumes
                         WHERE earlier.cost IS NULL AND earlier.resumed = 1)
                     SELECT cost FROM earlier WHERE cost IS NOT NULL ORDER BY step LIMIT 1
                 ), 0) ELSE 0 END,
                 a.cost_usd IS NULL AND a.started_at IS NOT NULL
             FROM main.activations a
             WHERE a.state = 'ended' AND a.ended_at IS NOT NULL",
    },
    // A ticket's merge is its first `merge.done`.
    FigureView {
        name: "merges",
        columns: &["at", "day", "ticket", "repo"],
        sql: "SELECT e.at, date(e.at / 1000, 'unixepoch', 'localtime') AS day,
                 t.id AS ticket, t.repo
             FROM main.events e JOIN main.tickets t ON t.id = e.ticket_id
             WHERE e.name = 'merge.done'
               AND NOT EXISTS (SELECT 1 FROM main.events f
                   WHERE f.ticket_id = e.ticket_id AND f.name = 'merge.done'
                     AND (f.at < e.at OR (f.at = e.at AND f.seq < e.seq)))",
    },
    FigureView {
        name: QUOTA,
        columns: &["service", "quota", "percent_left", "resets_at", "read_at"],
        sql: "SELECT coalesce(service, substr(provider, 1, instr(provider, '#') - 1)) AS service,
                 coalesce(label, substr(provider, instr(provider, '#') + 1)) AS quota,
                 left_pct AS percent_left, resets_at, at AS read_at
             FROM main.quota_readings
             WHERE source = 'feed' AND instr(provider, '#') > 0 AND left_pct IS NOT NULL",
    },
];
