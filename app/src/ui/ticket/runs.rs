//! The ticket page's Runs: what its jobs cost so far, its session runs, then Spend (console-api.md,
//! "The ticket page"; D-1501-1).

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{Ticket, capital, listed, nothing, reading, section};
use crate::client::ticket::{Detail, Run, Spend};
use crate::ui::State;

/// The cost line, the runs, then Spend once a job has ended. `now` is the time a run still going
/// is measured to.
pub(super) fn runs(t: &Ticket, d: &Detail, now: i64, k: &Kit) -> El {
    let quiet = |words: String| text(words).font(k.ty.small).color(k.c.text_muted).wrap();
    let mut out = col().w_full().gap(24.0);
    let cost = d
        .spend
        .as_ref()
        .and_then(|s| Cost::of(s, d.closed_at.is_some()));
    if let Some(c) = &cost {
        let mut top = col().key("ticket-cost").w_full().gap(2.0).child(
            text(c.line.clone())
                .font(reading(k))
                .color(k.c.text_base)
                .wrap(),
        );
        if let Some(missing) = &c.missing {
            top = top.child(quiet(missing.clone()));
        }
        out = out.child(top);
    }
    let mut list = col().w_full().gap(8.0).child(sessions(t, now, k));
    if let Some(words) = without_session(d.jobs_without_session, d.checks_without_session) {
        list = list.child(quiet(words).key("ticket-no-session"));
    }
    out = out.child(list);
    if let Some(c) = &cost {
        let words = format!("{} ended.", counted(c.ended, "job"));
        out = out.child(
            section("ticket-spend", "Spend", None, k)
                .child(text(words).font(k.ty.body).color(k.c.text_base).wrap()),
        );
    }
    out
}

/// The line for the jobs with no row: "7 checks ran without a session". A model job from before yard
/// kept sessions is a job, never a check. None when every job has a row.
fn without_session(jobs: u32, checks: Option<u32>) -> Option<String> {
    let checks = checks.unwrap_or(0).min(jobs);
    let who = match (checks, jobs - checks) {
        (0, 0) => return None,
        (_, 0) => counted(checks, "check"),
        (0, _) => counted(jobs, "job"),
        (_, others) => format!(
            "{} and {}",
            counted(checks, "check"),
            counted(others, "other job")
        ),
    };
    Some(format!("{who} ran without a session"))
}

/// "1 job", "2 jobs".
fn counted(n: u32, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The cost of a ticket's ended jobs in words. A job still running is not missing its cost.
struct Cost {
    line: String,
    /// The quiet line, when some jobs have a cost and some have none.
    missing: Option<String>,
    /// The jobs counted: those with a cost and those that ended with none.
    ended: u32,
}

impl Cost {
    /// None before a job has a cost or has ended without one.
    fn of(s: &Spend, closed: bool) -> Option<Cost> {
        let none = s.no_cost_jobs.unwrap_or(s.jobs.saturating_sub(s.cost_jobs));
        let cost = format!("${:.2}", s.cost_usd);
        let line = match (s.cost_jobs, none, closed) {
            (0, 0, _) => return None,
            (0, _, _) => "No cost recorded".into(),
            (_, 0, false) => format!("{cost} so far"),
            (_, 0, true) => format!("{cost} in all"),
            (_, _, false) => format!("At least {cost} so far"),
            (_, _, true) => format!("At least {cost}"),
        };
        let missing = (s.cost_jobs > 0 && none > 0)
            .then(|| format!("{} recorded no cost", counted(none, "job")));
        Some(Cost {
            line,
            missing,
            ended: s.cost_jobs + none,
        })
    }
}

/// A row per session run, newest first as served, each opening the run's page.
fn sessions(t: &Ticket, now: i64, k: &Kit) -> El {
    let Some(runs) = &t.runs else {
        return nothing("Could not read the sessions", k).key("ticket-sessions");
    };
    if runs.is_empty() {
        return nothing("No sessions yet.", k).key("ticket-sessions");
    }
    listed(
        "ticket-sessions",
        runs.iter().map(|r| session(r, now, k)).collect(),
        k,
    )
}

/// One run: its kind and how long it took, over a quiet line of where, what and how much. A value
/// yard does not have is left out.
fn session(r: &Run, now: i64, k: &Kit) -> El {
    let mut name = capital(&r.kind);
    if r.side.as_deref() == Some("review") && r.kind != "review" {
        name.push_str(" review");
    }
    let took = took(r, now);
    let ended = match r.outcome.as_deref() {
        Some("failed") => Some("Failed".to_owned()),
        Some("stopped") => Some("Stopped".to_owned()),
        _ => None,
    };
    let cost = r.cost_usd.map(|c| format!("${c:.2}"));
    let detail: Vec<String> = [
        ended,
        // The machines read tells a selected machine from the one it ran on; `host` does not.
        if r.machines.recorded() {
            Some(r.machines.status())
        } else {
            r.host.clone()
        },
        r.model.clone(),
        cost,
        r.started_at.map(crate::ui::when),
    ]
    .into_iter()
    .flatten()
    .collect();
    let said: Vec<String> = [Some(name.clone()), took.clone()]
        .into_iter()
        .flatten()
        .chain(detail.iter().cloned())
        .collect();
    let mut first = row().w_full().flex_wrap().gap(8.0).center_y().child(
        text(name)
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .grow(1.0),
    );
    if let Some(took) = took {
        first = first.child(text(took).font(k.ty.ui).color(k.c.text_base));
    }
    let mut lines = col().grow(1.0).min_w(0.0).gap(2.0).child(first);
    if !detail.is_empty() {
        lines = lines.child(
            text(detail.join(" · "))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let run = r.id;
    row()
        .key(format!("session-{run}"))
        .w_full()
        .gap(8.0)
        .py(8.0)
        .center_y()
        .role("button")
        .label(said.join(", "))
        .on_press(move |st: &mut State| crate::ui::session::open(st, run, None))
        .child(lines)
        .child(crate::ui::icons::mark(
            &crate::ui::icons::OPENS,
            crate::ui::icons::GLYPH,
            k.c.text_faint,
        ))
}

/// How long a run took: "9 min", or "Running · 9 min" while it goes. None when yard has no end
/// for a run whose job is over.
pub(super) fn took(r: &Run, now: i64) -> Option<String> {
    let since = |end: i64| {
        r.started_at
            .map(|at| crate::ui::system_page::span(end - at))
    };
    match (r.ended_at, &r.outcome) {
        (Some(end), _) => since(end),
        (None, Some(_)) => None,
        (None, None) => Some(since(now).map_or("Running".into(), |s| format!("Running · {s}"))),
    }
}
