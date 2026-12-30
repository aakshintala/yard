//! `GET /api/rounds?days=<n>` (`docs/design/review-rounds.md`, section 1e):
//! `tickets`, `per_ticket[]` and `by_cause[]` over the tickets that merged in
//! the window, and `description_notes`, the missing-part notes sent over the
//! window, counted per filer as the ticket stores it
//! (`docs/design/descriptions.md`, section 3), and `park_moves[]`
//! (`docs/design/parks.md`, section 5), with `parks[]`, `waits[]`,
//! `waits_from` and `unassisted` from the same section (D-158-1), and
//! `held[]`, `unseen_secs` and `held_from`, where waiting went
//! (`docs/design/worker.md`, section 6b), and `blocked[]` and
//! `blocked_from`, blocked time by the ticket that blocks
//! (`docs/design/parks.md`, section 5a), and `round_models[]`, the model
//! each round was picked on (`docs/design/models.md`, section 5). It also
//! builds the model measures `GET /api/system` carries as `models`.

use serde_json::{Value, json};

use crate::store::{Store, StoreError};
use crate::types::Timestamp;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Days of the window when the request gives none, and the most it may ask.
const DEFAULT_DAYS: i64 = 7;
const MAX_DAYS: i64 = 90;

/// The window in days from a query string; `None` for a `days` that is not a
/// whole number from 1 to 90.
pub(crate) fn days(query: &str) -> Option<i64> {
    let mut days = DEFAULT_DAYS;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        if let Some(("days", value)) = pair.split_once('=') {
            days = value.parse().ok().filter(|n| (1..=MAX_DAYS).contains(n))?;
        }
    }
    Some(days)
}

/// `GET /api/rounds` over the last `days` days: `tickets`, `per_ticket[]`
/// (`{rounds, tickets}`, buckets `0` to `4+`), `fix_ci_rounds`, `by_cause[]` (`{cause, rounds,
/// share}`, most rounds first) and `description_notes[]`, each `{filer,
/// notes}`, most notes first, and `park_moves[]`, each `{reason, from, to,
/// moves}`, most moves first; `parks[]` (`{reason, count, median_secs,
/// p90_secs, repeat_share, total_secs}`, most parks first), `waits[]` (`{condition,
/// opened, open_secs, peak_tickets}`, longest open first), `waits_from` (ms:
/// where the wait record starts for this window) and `unassisted`
/// (`{count, total}`); `held[]` (`{reason, host, tickets, total_secs,
/// median_secs, p90_secs, peak_tickets, lane_secs}`, largest total first,
/// an open row counted to now), `unseen_secs` (the window's time no run of
/// `yardd` recorded) and `held_from` (ms: where the record of `held[]`
/// starts for this window); `blocked[]` (`{ticket, title, state, tickets,
/// total_secs, sole_secs}`, most sole time first) and `blocked_from` (ms:
/// where the record of `blocked[]` starts for this window); `round_models[]`
/// (`{ticket, round, model, provider, fallback}`, round 0 a build, by ticket
/// then record order).
pub(crate) fn report(store: &Store, days: i64) -> Result<Value, StoreError> {
    let since = Timestamp(store.now().0.saturating_sub(days * DAY_MS));
    let notes: Vec<Value> = store
        .description_notes(since)?
        .into_iter()
        .map(|(filer, notes)| json!({ "filer": filer, "notes": notes }))
        .collect();
    let park_moves: Vec<Value> = store
        .park_moves(since)?
        .into_iter()
        .map(|m| json!({"reason": m.reason, "from": m.from, "to": m.to, "moves": m.moves}))
        .collect();
    let parks: Vec<Value> = store
        .park_report(since)?
        .into_iter()
        .map(|p| {
            json!({
                "reason": p.reason,
                "count": p.count,
                "median_secs": p.median_secs,
                "p90_secs": p.p90_secs,
                "repeat_share": p.repeat_share,
                "total_secs": p.total_secs,
            })
        })
        .collect();
    let (waits, waits_from) = store.wait_report(since)?;
    let waits: Vec<Value> = waits
        .into_iter()
        .map(|w| {
            json!({
                "condition": crate::config::shown_condition(&w.condition),
                "opened": w.opened,
                "open_secs": w.open_secs,
                "peak_tickets": w.peak_tickets,
            })
        })
        .collect();
    let held_report = store.held_report(since)?;
    let blocked_report = store.blocked_report(since)?;
    let (unassisted, merged) = store.unassisted(since)?;
    let rounds = store.rounds_report(since)?;
    let round_models: Vec<Value> = store
        .round_models(since)?
        .into_iter()
        .map(|r| {
            json!({
                "ticket": r.ticket,
                "round": r.round,
                "model": r.model,
                "provider": r.provider,
                "fallback": r.fallback,
            })
        })
        .collect();
    let per_ticket: Vec<Value> = ["0", "1", "2", "3", "4+"]
        .iter()
        .zip(rounds.per_ticket)
        .map(|(rounds, tickets)| json!({ "rounds": rounds, "tickets": tickets }))
        .collect();
    // Every fix round, a CI fix with no findings included.
    let total = f64::from(rounds.fix_rounds);
    let mut causes = rounds.by_cause;
    causes.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(a.0.to_string().cmp(&b.0.to_string()))
    });
    let by_cause: Vec<Value> = causes
        .iter()
        .map(|(cause, n)| {
            json!({
                "cause": cause,
                "rounds": (n * 10.0).round() / 10.0,
                "share": (n / total * 100.0).round() as i64,
            })
        })
        .collect();
    Ok(json!({
        "tickets": rounds.tickets,
        "per_ticket": per_ticket,
        "fix_ci_rounds": rounds.fix_ci_rounds,
        "by_cause": by_cause,
        "description_notes": notes,
        "park_moves": park_moves,
        "parks": parks,
        "waits": waits,
        "waits_from": waits_from.0,
        "unassisted": { "count": unassisted, "total": merged },
        "held": held_report
            .held
            .into_iter()
            .map(|mut line| {
                line.host = line.host.as_deref().map(crate::config::shown_host);
                line
            })
            .collect::<Vec<_>>(),
        "unseen_secs": held_report.unseen_secs,
        "held_from": held_report.held_from.0,
        "blocked": blocked_report.blocked,
        "blocked_from": blocked_report.blocked_from.0,
        "round_models": round_models,
    }))
}

/// `models` of `GET /api/system` (`docs/design/models.md`, section 5) over
/// the last 7 days: `days`; `providers[]`, one per provider a job started
/// on or failed a limit on, by name: `{provider, picks: {started,
/// fallbacks}, tokens, limit_failures}`; `model_moves`: `{moves, tickets,
/// merged_clean, share}`, `share` whole percent of `tickets` or null with
/// none (D-184-1); `waited_minutes[]`: `{step, minutes}`, the whole minutes
/// `quota:<step>` conditions were open within the window, longest first.
pub(crate) fn models(store: &Store) -> Result<Value, StoreError> {
    let since = Timestamp(store.now().0.saturating_sub(DEFAULT_DAYS * DAY_MS));
    let providers: Vec<Value> = store
        .provider_measures(since)?
        .into_iter()
        .map(|p| {
            json!({
                "provider": p.provider,
                "picks": { "started": p.started, "fallbacks": p.fallbacks },
                "tokens": p.tokens,
                "limit_failures": p.limit_failures,
            })
        })
        .collect();
    let moves = store.model_moves(since)?;
    let share = (moves.tickets > 0)
        .then(|| (f64::from(moves.merged_clean) / f64::from(moves.tickets) * 100.0).round() as i64);
    let waited: Vec<Value> = store
        .quota_waited_minutes(since)?
        .into_iter()
        .map(|(step, minutes)| json!({ "step": step, "minutes": minutes }))
        .collect();
    Ok(json!({
        "days": DEFAULT_DAYS,
        "providers": providers,
        "model_moves": {
            "moves": moves.moves,
            "tickets": moves.tickets,
            "merged_clean": moves.merged_clean,
            "share": share,
        },
        "waited_minutes": waited,
    }))
}
